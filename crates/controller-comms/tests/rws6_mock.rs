//! The mock controller, driven over real connections on this computer the
//! way a Robot Web Services client drives a controller: sign-in, the
//! documented resources, a program that is loaded and "run", events on a
//! WebSocket, and each failure the mock can act out.
//!
//! These tests show that the mock answers as written, so that the client's
//! tests can stand on it. Where the mock's answer is its own choice (the
//! manual does not say what a controller does), the test says so: such a
//! test proves nothing about a controller.
//!
//! The second half drives the typed client (`Rws`) against the mock: one
//! test for each request it makes, then each failure with the exact
//! message a person gets. They prove that the client sends what the manual
//! documents and reads what the manual shows; whether a controller agrees
//! is for the live controller checklist.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use controller_api::{
    Capabilities, ControllerError, ControllerEvent, ControllerIdentity, ControllerKind,
    ControllerState, ErrorKind, ExecState as ApiExec, LoadReport, ModuleSource, OperatingMode,
    PointerPos, ProgramSource, RobotController, RunMode, SignalState, SourcePos, StartMode,
    StopCause, StopMode as ApiStopMode, SymbolRef, WatchValue,
};
use controller_comms::digest::{DigestState, cnonce, digest_header};
use controller_comms::xhtml::{self, Doc};
use controller_comms::{
    BaseFrame, Config, CtrlState, Cycle, Dialect, Doing, Domain, ElogKind, ElogRow, EventKind,
    Exchange, ExecState, Execution, Fault, Gate, Hello, MockBackend, MockController, MockOptions,
    ModuleInfo, ModuleKind, ModuleLoad, NotAllowed, OpMode, PageRef, Panel, Phase, Pointer,
    Pointers, Position, Priority, Privilege, RemoteAccess, RemotePath, ReportedCycle, Request,
    Response, RmmpScript, RmmpState, Rws, RwsController, RwsError, Secret, Session, Signal,
    SignalKind, SignalPath, StopMode, TaskExecState, TaskState, TcpTransport, Transport,
    TransportError, TransportFactory, decode_events, form,
};

const WAIT: Duration = Duration::from_secs(10);
const USER: &str = "Default User";
const PASSWORD: &str = "robotics";
const FORM: &str = "application/x-www-form-urlencoded";

const INVALIDARG: i64 = -1_073_445_879;
const MASTER_REJECT: i64 = -1_073_445_859;
const RESOURCE_HELD: i64 = -1_073_445_862;
const MODE_REJECT: i64 = -1_073_445_860;
const EXEC_STATE: i64 = -1_073_442_809;
const RAPID_SYNTAX_ERROR: i64 = -1_073_442_803;
const NO_SUCH_REQUEST: i64 = -1_073_445_870;
const MAX_LIMIT_REACHED: i64 = -1_073_445_871;

/// A module for the mock to keep. The mock looks for its `MODULE` line and
/// its `PROC` lines only: `main` is lines 3 to 5, `other` is line 8.
const STATION: &str = "MODULE Station\n  PROC main()\n    MoveJ p10, v1000, z50, tool0;\n    \
    MoveL p20, v1000, z50, tool0;\n    MoveL p30, v1000, fine, tool0;\n  ENDPROC\n  PROC other()\n    \
    Stop;\n  ENDPROC\nENDMODULE\n";

const LOAD: &str = "/rw/rapid/tasks/T_ROB1?action=loadmod";
const START: &str = "/rw/rapid/execution?action=start";

/// The six fields of a start, all "Required" (page
/// `rapid_execution_start_page`).
fn start_fields(cycle: &str) -> [(&str, &str); 6] {
    [
        ("regain", "continue"),
        ("execmode", "continue"),
        ("cycle", cycle),
        ("condition", "none"),
        ("stopatbp", "disabled"),
        ("alltaskbytsp", "false"),
    ]
}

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

/// Start a mock controller (after taking the process's permit).
fn start_mock(options: MockOptions) -> std::io::Result<MockController> {
    controller_permit();
    MockController::start(options)
}

fn mock() -> MockController {
    start_mock(MockOptions::default()).unwrap()
}

fn mock_with(change: impl FnOnce(&mut MockOptions)) -> MockController {
    let mut options = MockOptions::default();
    change(&mut options);
    start_mock(options).unwrap()
}

fn connection(mock: &MockController) -> TcpTransport {
    TcpTransport::new("127.0.0.1", mock.port())
}

/// A client of the mock: one connection and one signed-in session, as the
/// Robot Web Services client will hold them.
struct Client {
    transport: TcpTransport,
    session: Session,
}

impl Client {
    fn new(mock: &MockController) -> Self {
        Self::with(mock, USER, PASSWORD)
    }

    fn with(mock: &MockController, user: &str, password: &str) -> Self {
        let transport = connection(mock);
        let session = Session::digest(transport.address(), user, Secret::new(password));
        Self { transport, session }
    }

    fn try_send(&mut self, request: Request) -> Result<Response, RwsError> {
        self.session
            .send(&mut self.transport, request, "testing", WAIT)
    }

    fn get(&mut self, target: &str) -> Response {
        self.try_send(Request::new("GET", target)).unwrap()
    }

    fn post(&mut self, target: &str, fields: &[(&str, &str)]) -> Response {
        let mut request = Request::new("POST", target);
        if !fields.is_empty() {
            request = request
                .with_header("Content-Type", FORM)
                .with_body(form::encode(fields));
        }
        self.try_send(request).unwrap()
    }

    fn put(&mut self, target: &str, bytes: &[u8]) -> Response {
        self.try_send(Request::new("PUT", target).with_body(bytes))
            .unwrap()
    }

    fn delete(&mut self, target: &str) -> Response {
        self.try_send(Request::new("DELETE", target)).unwrap()
    }

    /// The session cookies as a `Cookie` header value.
    fn cookies(&self) -> String {
        self.session.cookies().header().unwrap()
    }

    /// Uploads [`STATION`] and loads it under rapid mastership. The upload
    /// is 201 for a new file and 200 over one that was there ("HTTP_OK(200),
    /// CREATED(201)", page `fs_file_upload_page`).
    fn load_station(&mut self) {
        let uploaded = self
            .put("/fileservice/$home/Station.mod", STATION.as_bytes())
            .status;
        assert!(matches!(uploaded, 200 | 201), "upload answered {uploaded}");
        assert_eq!(
            self.post("/rw/mastership/rapid?action=request", &[]).status,
            204
        );
        let load = [("modulepath", "$HOME/Station.mod"), ("replace", "true")];
        assert_eq!(self.post(LOAD, &load).status, 204);
        assert_eq!(
            self.post("/rw/mastership/rapid?action=release", &[]).status,
            204
        );
    }

    /// Subscribes to `resources` (each with its priority) and returns the
    /// answer.
    fn subscribe(&mut self, resources: &[(&str, &str)]) -> Response {
        let numbers: Vec<String> = (1..=resources.len()).map(|n| n.to_string()).collect();
        let priorities: Vec<String> = numbers.iter().map(|n| format!("{n}-p")).collect();
        let mut fields = Vec::new();
        for (index, (resource, priority)) in resources.iter().enumerate() {
            fields.push(("resources", numbers[index].as_str()));
            fields.push((numbers[index].as_str(), *resource));
            fields.push((priorities[index].as_str(), *priority));
        }
        self.post("/subscription", &fields)
    }
}

fn doc(response: &Response) -> Doc {
    xhtml::parse(&response.body).unwrap()
}

/// The property `name` of the first item of `class` in an answer.
fn span(response: &Response, class: &str, name: &str) -> String {
    let doc = doc(response);
    let item = doc.item(class).unwrap_or_else(|| {
        panic!(
            "no {class} in {:?}",
            String::from_utf8_lossy(&response.body)
        )
    });
    item.span(name)
        .unwrap_or_else(|| panic!("no {name} in {class}"))
        .to_string()
}

/// The return code of a refusal.
fn code(response: &Response) -> Option<i64> {
    doc(response).status.and_then(|status| status.code)
}

/// The controller's message of a refusal.
fn msg(response: &Response) -> String {
    doc(response)
        .status
        .and_then(|status| status.msg)
        .unwrap_or_default()
}

fn privilege(client: &mut Client) -> String {
    span(&client.get("/users/rmmp"), "user-rmmp", "privilege")
}

/// Waits until `done` says so, looking every few milliseconds.
fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < until, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---- A WebSocket, written out by hand ----------------------------------------

/// The key and the accept value of RFC 6455 section 1.3's own example.
const WS_KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
const WS_ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
const WS_PROTOCOL: &str = "robapi2_subscription";

/// What came over a WebSocket.
#[derive(Debug, PartialEq, Eq)]
enum Got {
    Text(String),
    Pong(Vec<u8>),
    /// A close frame with its status code.
    Close(u16),
    /// The connection ended without a close frame.
    Ended,
    /// Nothing within the wait.
    Quiet,
}

struct Ws {
    stream: TcpStream,
    unread: Vec<u8>,
}

/// The status and headers of the answer to a WebSocket handshake on
/// `path`, and the connection.
fn ws_handshake(
    mock: &MockController,
    path: &str,
    cookies: Option<&str>,
    extra: &[(&str, &str)],
) -> (u16, Vec<(String, String)>, Ws) {
    let mut stream = TcpStream::connect(mock.addr()).unwrap();
    let mut request = format!("GET {path} HTTP/1.1\r\nHost: {}\r\n", mock.addr());
    for (name, value) in extra {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(cookies) = cookies {
        request.push_str(&format!("Cookie: {cookies}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut seen = Vec::new();
    let end = loop {
        if let Some(at) = seen.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let mut piece = [0u8; 1024];
        let count = stream.read(&mut piece).unwrap();
        assert!(count > 0, "the connection ended inside the answer's head");
        seen.extend_from_slice(&piece[..count]);
    };
    let head = String::from_utf8(seen[..end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap();
    let headers = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    let unread = seen[end + 4..].to_vec();
    (status, headers, Ws { stream, unread })
}

/// The headers of a proper handshake.
fn ws_headers(protocol: &str) -> [(&'static str, &str); 5] {
    [
        ("Upgrade", "websocket"),
        ("Connection", "Upgrade"),
        ("Sec-WebSocket-Key", WS_KEY),
        ("Sec-WebSocket-Version", "13"),
        ("Sec-WebSocket-Protocol", protocol),
    ]
}

impl Ws {
    /// Opens the WebSocket at `location` (the `Location` of a
    /// subscription's answer) with the session's cookies.
    fn open(mock: &MockController, location: &str, cookies: &str) -> Self {
        let path = location
            .strip_prefix(&format!("ws://{}", mock.addr()))
            .unwrap_or_else(|| panic!("the WebSocket address is {location}"));
        let (status, headers, ws) =
            ws_handshake(mock, path, Some(cookies), &ws_headers(WS_PROTOCOL));
        assert_eq!(status, 101);
        let header = |name: &str| {
            headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(header("Sec-WebSocket-Accept"), Some(WS_ACCEPT));
        assert_eq!(header("Sec-WebSocket-Protocol"), Some(WS_PROTOCOL));
        assert_eq!(header("Upgrade"), Some("websocket"));
        ws
    }

    /// The next frame from the server, within `wait`.
    fn next(&mut self, wait: Duration) -> Got {
        let until = Instant::now() + wait;
        loop {
            if let Some(got) = self.take_frame() {
                return got;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Got::Quiet;
            }
            self.stream.set_read_timeout(Some(left)).unwrap();
            let mut piece = [0u8; 4096];
            match self.stream.read(&mut piece) {
                Ok(0) => return Got::Ended,
                Ok(count) => self.unread.extend_from_slice(&piece[..count]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    ) =>
                {
                    return Got::Quiet;
                }
                Err(_) => return Got::Ended,
            }
        }
    }

    /// One whole frame from what was read so far.
    fn take_frame(&mut self) -> Option<Got> {
        let [first, second, ..] = self.unread[..] else {
            return None;
        };
        assert_eq!(first & 0x80, 0x80, "the mock sends whole frames");
        assert_eq!(
            second & 0x80,
            0,
            "a server must not mask its frames (RFC 6455 section 5.1)"
        );
        let (length, header) = match second {
            126 => {
                let bytes = self.unread.get(2..4)?;
                (usize::from(u16::from_be_bytes([bytes[0], bytes[1]])), 4)
            }
            127 => {
                let bytes: [u8; 8] = self.unread.get(2..10)?.try_into().unwrap();
                (usize::try_from(u64::from_be_bytes(bytes)).unwrap(), 10)
            }
            short => (usize::from(short), 2),
        };
        if self.unread.len() < header + length {
            return None;
        }
        let payload: Vec<u8> = self.unread.drain(..header + length).skip(header).collect();
        Some(match first & 0x0f {
            0x1 => Got::Text(String::from_utf8(payload).unwrap()),
            0x8 => Got::Close(u16::from_be_bytes([payload[0], payload[1]])),
            0xA => Got::Pong(payload),
            other => panic!("the mock sent a frame with opcode {other}"),
        })
    }

    /// Sends one short frame, masked as a client must, or not.
    fn send(&mut self, opcode: u8, payload: &[u8], masked: bool) {
        let mask = [0x37, 0xfa, 0x21, 0x3d];
        let length = u8::try_from(payload.len()).unwrap();
        assert!(length < 126);
        let mut frame = vec![0x80 | opcode];
        if masked {
            frame.push(0x80 | length);
            frame.extend_from_slice(&mask);
            frame.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, k)| b ^ k));
        } else {
            frame.push(length);
            frame.extend_from_slice(payload);
        }
        self.stream.write_all(&frame).unwrap();
    }

    /// The next event: its class and its properties.
    fn event(&mut self) -> (String, Vec<(String, String)>) {
        match self.next(WAIT) {
            Got::Text(text) => {
                let doc = xhtml::parse(text.as_bytes()).unwrap();
                assert_eq!(doc.items.len(), 1, "{text}");
                let item = &doc.items[0];
                (item.class.clone(), item.spans.clone())
            }
            other => panic!("no event came: {other:?}"),
        }
    }
}

fn pair(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

// ---- Signing in ---------------------------------------------------------------

/// A request without credentials is answered 401 with the digest
/// challenge; the answer to it brings the two session cookies; and from
/// then on the cookies alone carry the session.
#[test]
fn mock_challenges_then_sets_cookies() {
    let mock = mock();
    assert!(mock.addr().ip().is_loopback());

    let mut bare = connection(&mock);
    let first = bare.send(&Request::new("GET", "/rw/system"), WAIT).unwrap();
    assert_eq!(first.status, 401);
    let challenge = first.header("WWW-Authenticate").unwrap();
    assert!(
        challenge.starts_with("Digest realm=\"validusers@robapi.abb\", nonce=\""),
        "{challenge}"
    );
    assert!(
        challenge.ends_with("\", qop=\"auth\", algorithm=MD5"),
        "{challenge}"
    );
    assert_eq!(first.set_cookies().count(), 0, "a cookie before sign-in");

    let mut client = Client::new(&mock);
    let system = client.get("/rw/system");
    assert_eq!(system.status, 200);
    assert_eq!(system.set_cookies().count(), 2);
    let names: Vec<&str> = client.session.cookies().names().collect();
    assert_eq!(names, ["-http-session-", "ABBCX"]);
    assert_eq!(span(&system, "sys-system-li", "rwversion"), "6.10.0100");
    assert_eq!(mock.sessions(), 1);

    // The next request: once, with the cookies, without a new challenge
    // and without new cookies.
    let state = client.get("/rw/panel/ctrlstate");
    assert_eq!(state.status, 200);
    assert_eq!(state.set_cookies().count(), 0);
    assert_eq!(
        mock.log(),
        [
            "GET /rw/system 401",
            "GET /rw/system 401",
            "GET /rw/system 200",
            "GET /rw/panel/ctrlstate 200",
        ]
    );
    let connections: Vec<u64> = mock.exchanges().iter().map(|e| e.connection).collect();
    assert_eq!(connections, [1, 2, 2, 2]);

    // A cookie the mock never gave, or one of the two alone, is no session.
    let token = client.session.cookies().get("-http-session-").unwrap();
    for cookies in [
        "-http-session-=made-up; ABBCX=1".to_string(),
        format!("-http-session-={token}"),
        format!("-http-session-={token}; ABBCX=999"),
    ] {
        let request = Request::new("GET", "/rw/system").with_header("Cookie", cookies.as_str());
        assert_eq!(bare.send(&request, WAIT).unwrap().status, 401, "{cookies}");
    }
    assert_eq!(mock.sessions(), 1);

    // A wrong password, and a wrong user, are refused with the message.
    for (user, password) in [(USER, "robotic"), ("Default Use", PASSWORD)] {
        let error = Client::with(&mock, user, password)
            .try_send(Request::new("GET", "/rw/system"))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "The controller at 127.0.0.1:{} refused the user name or password (HTTP 401). \
                 Check the user and password in the controller's user list (UAS) and connect \
                 again.",
                mock.port()
            )
        );
    }
    assert_eq!(mock.sessions(), 1);
}

/// The mock checks the digest answer itself: the right answer for one
/// request does not open another, and an answer to a challenge the mock
/// never sent opens nothing.
#[test]
fn mock_checks_the_digest_answer() {
    let mock = mock();
    let mut bare = connection(&mock);
    let first = bare.send(&Request::new("GET", "/rw/system"), WAIT).unwrap();
    let challenge = first.header("WWW-Authenticate").unwrap().to_string();
    let answer = |method: &str, target: &str, challenge: &str| {
        let mut state = DigestState::choose([challenge]).unwrap();
        digest_header(
            USER,
            &Secret::new(PASSWORD),
            method,
            target,
            &mut state,
            &cnonce(),
        )
    };
    let signed = |target: &'static str, authorization: String| {
        Request::new("GET", target).with_header("Authorization", authorization)
    };

    // Signed for /rw/system, sent to another path: refused.
    let for_system = answer("GET", "/rw/system", &challenge);
    let moved = signed("/rw/panel/opmode", for_system.clone());
    assert_eq!(bare.send(&moved, WAIT).unwrap().status, 401);
    // Signed for another method: refused.
    let for_post = answer("POST", "/rw/system", &challenge);
    assert_eq!(
        bare.send(&signed("/rw/system", for_post), WAIT)
            .unwrap()
            .status,
        401
    );
    // A nonce of the client's own making: refused.
    let invented = "Digest realm=\"validusers@robapi.abb\", nonce=\"0123456789abcdef\", \
                    qop=\"auth\", algorithm=MD5";
    let for_invented = answer("GET", "/rw/system", invented);
    assert_eq!(
        bare.send(&signed("/rw/system", for_invented), WAIT)
            .unwrap()
            .status,
        401
    );
    assert_eq!(mock.sessions(), 0);
    // The answer where it belongs: signed in.
    let ok = bare.send(&signed("/rw/system", for_system), WAIT).unwrap();
    assert_eq!(ok.status, 200);
    assert_eq!(ok.set_cookies().count(), 2);
    assert_eq!(mock.sessions(), 1);
}

/// "A single session can accommodate a maximum of three connections, that
/// is two HTTP connections and one Websocket connection."
///
/// OpenStation mock choice (R15): the manual gives the limit and not the
/// answer when it is passed; the mock answers a third HTTP connection of
/// one session with 503. This test shows the mock does that, and nothing
/// about a controller.
#[test]
fn mock_503_on_third_http_connection() {
    let mock = mock();
    let mut first = Client::new(&mock);
    assert_eq!(first.get("/rw/system").status, 200);
    let cookies = first.cookies();
    let request =
        || Request::new("GET", "/rw/panel/opmode").with_header("Cookie", cookies.as_str());

    let mut second = connection(&mock);
    let mut third = connection(&mock);
    assert_eq!(second.send(&request(), WAIT).unwrap().status, 200);
    let refused = third.send(&request(), WAIT).unwrap();
    assert_eq!(refused.status, 503);
    assert!(
        msg(&refused).contains("two HTTP connections"),
        "{}",
        msg(&refused)
    );

    // The two go on, and the third stays out however often it asks.
    assert_eq!(first.get("/rw/panel/opmode").status, 200);
    assert_eq!(second.send(&request(), WAIT).unwrap().status, 200);
    assert_eq!(third.send(&request(), WAIT).unwrap().status, 503);

    // Another session's connections are counted apart.
    let mut other = Client::new(&mock);
    assert_eq!(other.get("/rw/panel/opmode").status, 200);

    // When one of the two is closed, the third is let in.
    second.close();
    eventually("the third connection is let in", || {
        third.send(&request(), WAIT).unwrap().status == 200
    });
}

/// "a total of 5 sessions ... are allowed per IP address": the sixth
/// sign-in is answered 503, and a logout makes room.
#[test]
fn mock_takes_five_sessions() {
    let mock = mock();
    let mut clients: Vec<Client> = (0..5).map(|_| Client::new(&mock)).collect();
    for client in &mut clients {
        assert_eq!(client.get("/rw/system").status, 200);
    }
    assert_eq!(mock.sessions(), 5);
    let mut sixth = Client::new(&mock);
    let error = sixth
        .try_send(Request::new("GET", "/rw/system"))
        .unwrap_err();
    assert_eq!(
        error,
        RwsError::SessionLimit {
            addr: format!("127.0.0.1:{}", mock.port())
        }
    );
    assert_eq!(clients[0].get("/logout").status, 204);
    assert_eq!(mock.sessions(), 4);
    assert_eq!(sixth.get("/rw/system").status, 200);
}

// ---- Every documented resource ---------------------------------------------------

/// Each resource answers with the document the manual shows for it: the
/// class of its item and the properties the client reads.
#[test]
fn mock_serves_every_documented_resource() {
    let mock = mock_with(|o| {
        o.ctrl_name = "Cell-7".to_string();
        o.rwversion = "6.16.0001".to_string();
        o.rwversionname = "6.16.00.01".to_string();
    });
    let mut client = Client::new(&mock);

    let identity = client.get("/ctrl/identity");
    assert_eq!(span(&identity, "ctrl-identity-info", "ctrl-name"), "Cell-7");
    assert_eq!(
        span(&identity, "ctrl-identity-info", "ctrl-type"),
        "Virtual Controller"
    );

    let system = client.get("/rw/system");
    assert_eq!(span(&system, "sys-system-li", "rwversion"), "6.16.0001");
    assert_eq!(
        span(&system, "sys-system-li", "rwversionname"),
        "6.16.00.01"
    );
    assert_eq!(span(&system, "sys-system-li", "name"), "6.16.0001");
    assert_eq!(span(&system, "sys-system-li", "major"), "6");
    assert_eq!(span(&system, "sys-system-li", "minor"), "16");
    assert_eq!(span(&system, "sys-system-li", "build"), "0001");
    assert_eq!(
        span(&system, "sys-system-li", "sysid"),
        "{00000000-0000-0000-0000-000000000000}"
    );
    assert_eq!(doc(&system).items_of("sys-option-li").count(), 2);

    assert_eq!(
        span(
            &client.get("/rw/panel/ctrlstate"),
            "pnl-ctrlstate",
            "ctrlstate"
        ),
        "motoron"
    );
    assert_eq!(
        span(&client.get("/rw/panel/opmode"), "pnl-opmode", "opmode"),
        "AUTO"
    );
    assert_eq!(
        span(
            &client.get("/rw/panel/speedratio"),
            "pnl-speedratio",
            "speedratio"
        ),
        "100"
    );

    let execution = client.get("/rw/rapid/execution");
    assert_eq!(
        span(&execution, "rap-execution", "ctrlexecstate"),
        "stopped"
    );
    assert_eq!(span(&execution, "rap-execution", "cycle"), "forever");

    let tasks = client.get("/rw/rapid/tasks");
    assert_eq!(doc(&tasks).items_of("rap-task-li").count(), 1);
    assert_eq!(span(&tasks, "rap-task-li", "name"), "T_ROB1");
    assert_eq!(span(&tasks, "rap-task-li", "motiontask"), "TRUE");
    assert_eq!(span(&tasks, "rap-task-li", "excstate"), "ready");

    // The modules of the manual's example before anything is loaded.
    let modules = client.get("/rw/rapid/modules?task=T_ROB1");
    let listed: Vec<(String, String)> = doc(&modules)
        .items_of("rap-module-info-li")
        .map(|i| pair(i.span("name").unwrap(), i.span("type").unwrap()))
        .collect();
    assert_eq!(listed, [pair("user", "SysMod"), pair("BASE", "SysMod")]);
    assert_eq!(client.get("/rw/rapid/modules").status, 400);
    assert_eq!(client.get("/rw/rapid/modules?task=T_ROB9").status, 404);

    // Both pointers, with the manual's `modulemame` and `begposition`;
    // nothing is set yet.
    let pointers = doc(&client.get("/rw/rapid/tasks/T_ROB1/pcp"));
    let titles: Vec<_> = pointers
        .items_of("pcp-info")
        .map(|i| i.title.clone().unwrap())
        .collect();
    assert_eq!(titles, ["progpointer", "motionpointer"]);
    assert_eq!(pointers.items[0].span("modulemame"), Some(""));
    assert_eq!(pointers.items[0].span("endposition"), Some(""));
    assert_eq!(pointers.items[1].span("begposition"), Some(""));
    assert_eq!(pointers.items[1].span("endposition"), None);
    assert_eq!(client.get("/rw/rapid/tasks/T_ROB9/pcp").status, 404);

    let domains: Vec<_> = doc(&client.get("/rw/mastership"))
        .items_of("msh-resource-li")
        .map(|i| i.title.clone().unwrap())
        .collect();
    assert_eq!(domains, ["cfg", "motion", "rapid"]);

    let rmmp = client.get("/users/rmmp");
    assert_eq!(span(&rmmp, "user-rmmp", "privilege"), "none");
    assert_eq!(span(&rmmp, "user-rmmp", "rmmpheldbyme"), "true");
    // The manual's one example of the poll: no request.
    let poll = client.get("/users/rmmp/poll");
    assert_eq!(
        span(&poll, "user-rmmp-poll", "code"),
        NO_SUCH_REQUEST.to_string()
    );
    assert_eq!(span(&poll, "user-rmmp-poll", "status"), "NO SUCH REQUEST");

    let signal = client.get("/rw/iosystem/signals/Virtual1/Board1/do1");
    assert_eq!(span(&signal, "ios-signal", "name"), "do1");
    assert_eq!(span(&signal, "ios-signal", "type"), "DO");
    assert_eq!(span(&signal, "ios-signal", "lvalue"), "0");
    assert_eq!(span(&signal, "ios-signal", "lstate"), "not simulated");
    assert_eq!(
        doc(&signal).items[0].title.as_deref(),
        Some("Virtual1/Board1/do1")
    );

    // The event log: newest first, the texts only when a language is named,
    // and only what came after a given number.
    assert_eq!(doc(&client.get("/rw/elog/0")).items.len(), 0);
    for (code, title) in [(10_011, "first"), (10_012, "second"), (10_013, "third")] {
        mock.push_elog(
            0,
            ElogRow {
                msgtype: 1,
                code,
                src_name: "MC0".to_string(),
                tstamp: "2026-01-01 T 00:00:00".to_string(),
                title: title.to_string(),
                desc: format!("{title} <text>"),
            },
        );
    }
    let log = doc(&client.get("/rw/elog/0"));
    let rows: Vec<_> = log
        .items_of("elog-message-li")
        .map(|i| {
            (
                i.title.clone().unwrap(),
                i.span("code").unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("/rw/elog/0/3".to_string(), "10013".to_string()),
            ("/rw/elog/0/2".to_string(), "10012".to_string()),
            ("/rw/elog/0/1".to_string(), "10011".to_string()),
        ]
    );
    assert_eq!(log.items[0].span("msgtype"), Some("1"));
    assert_eq!(log.items[0].span("src-name"), Some("MC0"));
    assert_eq!(log.items[0].span("title"), None);
    let later = doc(&client.get("/rw/elog/0?elogseqnum=1&lang=en&order=fifo"));
    let titles: Vec<_> = later
        .items_of("elog-message-li")
        .map(|i| i.span("title").unwrap().to_string())
        .collect();
    assert_eq!(titles, ["second", "third"]);
    assert_eq!(later.items[1].span("desc"), Some("third <text>"));
    assert_eq!(doc(&client.get("/rw/elog/1")).items.len(), 0);
    assert_eq!(client.get("/rw/elog/0?order=sideways").status, 400);

    mock.set_joints([10.0, -20.5, 30.0, 0.0, 45.25, -90.0]);
    let joints = client.get("/rw/motionsystem/mechunits/ROB_1/jointtarget");
    let axes: Vec<String> = (1..=6)
        .map(|n| span(&joints, "ms-jointtarget", &format!("rax_{n}")))
        .collect();
    assert_eq!(axes, ["10", "-20.5", "30", "0", "45.25", "-90"]);
    mock.set_base_frame([100.0, 0.0, -50.5, 1.0, 0.0, 0.0, 0.0]);
    let frame = client.get("/rw/motionsystem/mechunits/ROB_1/baseframe");
    let values: Vec<String> = ["x", "y", "z", "q1", "q2", "q3", "q4"]
        .iter()
        .map(|name| span(&frame, "ms-mechunit-baseframe", name))
        .collect();
    assert_eq!(values, ["100", "0", "-50.5", "1", "0", "0", "0"]);

    // "POST /users": all four fields, as a remote user.
    let user = [
        ("username", "OpenStation"),
        ("application", "OpenStation"),
        ("location", "test"),
        ("ulocale", "remote"),
    ];
    assert_eq!(client.post("/users", &user).status, 201);
    assert_eq!(client.post("/users", &user[..3]).status, 400);

    // Anything the mock does not have is 404; form data under another
    // content type is 415.
    let missing = client.get("/rw/no/such/resource");
    assert_eq!(missing.status, 404);
    assert!(msg(&missing).contains("GET /rw/no/such/resource"));
    assert_eq!(client.get("/rw/panel/ctrlstate?action=show").status, 404);
    let json = Request::new("POST", "/rw/panel/speedratio?action=setspeedratio")
        .with_header("Content-Type", "application/json")
        .with_body("{\"speed-ratio\":10}");
    assert_eq!(client.try_send(json).unwrap().status, 415);
    assert_eq!(mock.speed_ratio(), 100);
}

// ---- Files and modules -------------------------------------------------------------

/// A file is kept byte for byte, an upload over it replaces it, and a
/// delete takes it away.
#[test]
fn mock_keeps_uploaded_files_byte_for_byte() {
    let mock = mock();
    let mut client = Client::new(&mock);
    // ISO Latin-1 bytes that are not UTF-8, and a body in several pieces.
    let latin1: Vec<u8> = b"MODULE Caf\xe9\nENDMODULE\n".to_vec();
    let large: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();

    assert_eq!(client.put("/fileservice/$home/a.mod", &latin1).status, 201);
    assert_eq!(client.put("/fileservice/$home/big.mod", &large).status, 201);
    let files = mock.files();
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        ["$home/a.mod", "$home/big.mod"]
    );
    assert_eq!(files["$home/a.mod"], latin1);
    assert_eq!(files["$home/big.mod"], large);

    // "If the file exists, the file is overwritten".
    assert_eq!(client.put("/fileservice/$home/a.mod", b"new").status, 200);
    assert_eq!(mock.files()["$home/a.mod"], b"new");

    assert_eq!(client.delete("/fileservice/$home/a.mod").status, 204);
    assert_eq!(client.delete("/fileservice/$home/a.mod").status, 404);
    assert_eq!(mock.files().len(), 1);

    // A path that climbs out, or has no file name, is refused.
    for target in ["/fileservice/$home/%2E%2E/a.mod", "/fileservice/a.mod"] {
        let refused = client.put(target, b"x");
        assert_eq!(refused.status, 400, "{target}");
        assert_eq!(code(&refused), Some(INVALIDARG));
    }
    assert_eq!(mock.files().len(), 1);
    // The first upload was answered 401 (no session yet), then sent again
    // signed in; the rest went with the session's cookies.
    assert_eq!(
        mock.log()[..4],
        [
            "PUT /fileservice/$home/a.mod 401",
            "PUT /fileservice/$home/a.mod 201",
            "PUT /fileservice/$home/big.mod 201",
            "PUT /fileservice/$home/a.mod 200"
        ]
    );
}

/// Loading and unloading a module say "Rapid Mastership Required".
///
/// OpenStation mock choice (R15): the manual does not say what comes back
/// without mastership; the mock answers 403 with SYS_CTRL_E_MASTER_REJECT.
/// This test shows the mock does that, and nothing about a controller.
#[test]
fn mock_loadmod_needs_mastership() {
    let mock = mock();
    let mut client = Client::new(&mock);
    let mut other = Client::new(&mock);
    let request = "/rw/mastership/rapid?action=request";
    let release = "/rw/mastership/rapid?action=release";
    let unload = "/rw/rapid/tasks/T_ROB1?action=unloadmod";
    let load = [("modulepath", "$HOME/Station.mod"), ("replace", "true")];
    assert_eq!(
        client
            .put("/fileservice/$home/Station.mod", STATION.as_bytes())
            .status,
        201
    );

    let refused = client.post(LOAD, &load);
    assert_eq!(refused.status, 403);
    assert_eq!(code(&refused), Some(MASTER_REJECT));
    assert!(mock.loaded("T_ROB1").is_empty());

    // Mastership held by another client does not count, and cannot be
    // taken while it is held.
    assert_eq!(other.post(request, &[]).status, 204);
    assert!(mock.mastership_held("rapid"));
    assert_eq!(code(&client.post(LOAD, &load)), Some(MASTER_REJECT));
    let held = client.post(request, &[]);
    assert_eq!(held.status, 403);
    assert_eq!(code(&held), Some(RESOURCE_HELD));
    assert_eq!(other.post(release, &[]).status, 204);
    assert!(!mock.mastership_held("rapid"));

    // With it, the module loads under the name on its MODULE line.
    assert_eq!(client.post(request, &[]).status, 204);
    assert_eq!(client.post(LOAD, &load).status, 204);
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
    assert!(mock.loaded("T_ROB2").is_empty());
    let modules = client.get("/rw/rapid/modules?task=T_ROB1");
    let listed: Vec<(String, String)> = doc(&modules)
        .items_of("rap-module-info-li")
        .map(|i| pair(i.span("name").unwrap(), i.span("type").unwrap()))
        .collect();
    assert_eq!(
        listed,
        [
            pair("user", "SysMod"),
            pair("BASE", "SysMod"),
            pair("Station", "ProgMod")
        ]
    );

    // The same module again loads only with replace=true ("Default value
    // is false").
    let again = client.post(LOAD, &load[..1]);
    assert_eq!(again.status, 400);
    assert!(msg(&again).contains("already loaded"), "{}", msg(&again));
    assert_eq!(client.post(LOAD, &load).status, 204);
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);

    // What cannot be loaded: no such file, a file without a MODULE line,
    // an unknown task.
    let no_file = client.post(LOAD, &[("modulepath", "$HOME/Missing.mod")]);
    assert_eq!((no_file.status, code(&no_file)), (400, Some(INVALIDARG)));
    assert_eq!(
        client
            .put("/fileservice/$home/Empty.mod", b"! nothing\n")
            .status,
        201
    );
    let no_module = client.post(LOAD, &[("modulepath", "$HOME/Empty.mod")]);
    assert_eq!(
        (no_module.status, code(&no_module)),
        (400, Some(RAPID_SYNTAX_ERROR))
    );
    // OpenStation mock choice (R5): `$HOME` and `$home` name one folder,
    // whichever spelling the upload and the module path use.
    assert_eq!(
        client
            .put("/fileservice/$HOME/Station.mod", STATION.as_bytes())
            .status,
        200,
        "the same file as $home/Station.mod"
    );
    assert!(mock.files().contains_key("$home/Station.mod"));
    assert!(!mock.files().contains_key("$HOME/Station.mod"));
    let lower = [("modulepath", "$home/Station.mod"), ("replace", "true")];
    assert_eq!(client.post(LOAD, &lower).status, 204);
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
    assert_eq!(
        client
            .post("/rw/rapid/tasks/T_ROB9?action=loadmod", &load)
            .status,
        404
    );

    // Unloading needs mastership too.
    assert_eq!(client.post(release, &[]).status, 204);
    let refused = client.post(unload, &[("module", "Station")]);
    assert_eq!((refused.status, code(&refused)), (403, Some(MASTER_REJECT)));
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
    assert_eq!(client.post(request, &[]).status, 204);
    assert_eq!(client.post(unload, &[("module", "Station")]).status, 204);
    assert!(mock.loaded("T_ROB1").is_empty());
    assert_eq!(client.post(unload, &[("module", "Station")]).status, 404);

    // Releasing what is not held is refused; all domains go in one call.
    assert_eq!(client.post(release, &[]).status, 204);
    assert_eq!(client.post(release, &[]).status, 400);
    assert_eq!(
        client.post("/rw/mastership?action=request", &[]).status,
        204
    );
    for domain in ["cfg", "motion", "rapid"] {
        assert!(mock.mastership_held(domain), "{domain}");
    }
    assert_eq!(
        client.post("/rw/mastership?action=release", &[]).status,
        204
    );
    assert!(!mock.mastership_held("motion"));
    assert_eq!(
        client
            .post("/rw/mastership/edit?action=request", &[])
            .status,
        404
    );
}

// ---- Running ---------------------------------------------------------------------------

/// The mock's "run": the pointer goes to main, a start reports running,
/// the pointer walks main's lines, and the run stops by itself. All of it
/// arrives as events on the WebSocket, in order.
#[test]
fn mock_runs_a_loaded_program_and_tells_subscribers() {
    let mock = mock_with(|o| o.run_ms = 1500);
    let mut client = Client::new(&mock);

    // No module, no main: "400 + INVALIDARG".
    let reset = "/rw/rapid/execution?action=resetpp";
    let no_main = client.post(reset, &[]);
    assert_eq!((no_main.status, code(&no_main)), (400, Some(INVALIDARG)));

    client.load_station();
    assert_eq!(client.post(reset, &[]).status, 204);
    let pointers = doc(&client.get("/rw/rapid/tasks/T_ROB1/pcp"));
    let program = &pointers.items[0];
    assert_eq!(program.span("modulemame"), Some("Station"));
    assert_eq!(program.span("routinename"), Some("main"));
    assert_eq!(program.span("beginposition"), Some("3,5"));
    assert_eq!(program.span("endposition"), Some("3,34"));
    assert_eq!(pointers.items[1].span("begposition"), Some("3,34"));

    let pointer = "/rw/rapid/tasks/T_ROB1/pcp;programpointerchange";
    let subscribed =
        client.subscribe(&[("/rw/rapid/execution;ctrlexecstate", "1"), (pointer, "1")]);
    assert_eq!(subscribed.status, 201);
    let location = subscribed.header("Location").unwrap().to_string();
    assert_eq!(location, format!("ws://{}/poll/1", mock.addr()));
    // The answer: the group, the WebSocket address, and the execution
    // state now. The pointer is not in it.
    let answer = doc(&subscribed);
    assert_eq!(answer.link("group"), Some("subscription/1"));
    assert_eq!(answer.link("self"), Some(location.as_str()));
    assert_eq!(answer.items.len(), 1);
    assert_eq!(answer.items[0].class, "rap-ctrlexecstate-ev");
    assert_eq!(answer.items[0].span("ctrlexecstate"), Some("stopped"));

    let mut ws = Ws::open(&mock, &location, &client.cookies());
    let place = |line: &str, begin: &str, end: &str| {
        (
            "rap-pp-ev".to_string(),
            vec![
                pair("module-name", "Station"),
                pair("routine-name", "main"),
                pair("BegPosLine", line),
                pair("BegPosCol", begin),
                pair("EndPosLine", line),
                pair("EndPosCol", end),
            ],
        )
    };
    let exec = |state: &str| {
        (
            "rap-ctrlexecstate-ev".to_string(),
            vec![pair("ctrlexecstate", state)],
        )
    };
    // "On subscription an empty initial event will be generated followed
    // by the current value."
    let (class, empty) = ws.event();
    assert_eq!(class, "rap-pp-ev");
    assert!(empty.iter().all(|(_, value)| value.is_empty()), "{empty:?}");
    assert_eq!(empty.len(), 6);
    assert_eq!(ws.event(), place("3", "5", "34"));

    let started = Instant::now();
    assert_eq!(client.post(START, &start_fields("once")).status, 204);
    assert_eq!(ws.event(), exec("running"));
    assert!(mock.is_running());
    assert_eq!(
        span(&client.get("/rw/rapid/execution"), "rap-execution", "cycle"),
        "once"
    );
    assert_eq!(
        span(&client.get("/rw/rapid/tasks"), "rap-task-li", "excstate"),
        "started"
    );
    assert_eq!(ws.event(), place("4", "5", "34"));
    assert_eq!(ws.event(), place("5", "5", "35"));
    assert_eq!(ws.event(), exec("stopped"));
    assert!(
        started.elapsed() >= Duration::from_millis(1500),
        "the run ended after {:?}",
        started.elapsed()
    );
    assert!(!mock.is_running());
    let execution = client.get("/rw/rapid/execution");
    assert_eq!(
        span(&execution, "rap-execution", "ctrlexecstate"),
        "stopped"
    );
    assert_eq!(
        span(&client.get("/rw/rapid/tasks"), "rap-task-li", "excstate"),
        "stopped"
    );
    // The pointer stays on main's last line.
    let after = doc(&client.get("/rw/rapid/tasks/T_ROB1/pcp"));
    assert_eq!(after.items[0].span("beginposition"), Some("5,5"));

    // A stop ends a run before its time, in any of the four modes.
    assert_eq!(client.post(START, &start_fields("forever")).status, 204);
    assert_eq!(ws.event(), exec("running"));
    let stop = "/rw/rapid/execution?action=stop";
    assert_eq!(client.post(stop, &[("stopmode", "now")]).status, 400);
    assert!(mock.is_running());
    assert_eq!(client.post(stop, &[("stopmode", "qstop")]).status, 204);
    assert!(!mock.is_running());
    // Whatever pointer steps came in between, the last event is the stop.
    let mut last = ws.event();
    while last.0 == "rap-pp-ev" {
        last = ws.event();
    }
    assert_eq!(last, exec("stopped"));
    // A stop with nothing running, and without a body, is fine.
    assert_eq!(client.post(stop, &[]).status, 204);
    assert_eq!(ws.next(Duration::from_millis(300)), Got::Quiet);

    // A run "for ever" goes round main again and, like every run of the
    // mock, stops by itself after run_ms (the brief: "runs for run_ms ...
    // then stops").
    assert_eq!(client.post(reset, &[]).status, 204);
    assert_eq!(ws.event(), place("3", "5", "34"));
    let started = Instant::now();
    assert_eq!(client.post(START, &start_fields("forever")).status, 204);
    assert_eq!(ws.event(), exec("running"));
    let mut lines = Vec::new();
    let mut last = ws.event();
    while last.0 == "rap-pp-ev" {
        lines.push(last.1[2].1.clone());
        last = ws.event();
    }
    assert_eq!(last, exec("stopped"));
    assert!(started.elapsed() >= Duration::from_millis(1500));
    assert!(!mock.is_running());
    assert_eq!(&lines[..4], ["4", "5", "3", "4"], "{lines:?}");
}

/// A start takes the six fields the manual calls "Required", and the mock
/// keeps what was sent for a test to look at.
#[test]
fn mock_start_takes_the_six_documented_fields() {
    let mock = mock_with(|o| o.run_ms = 50);
    let mut client = Client::new(&mock);
    let all = start_fields("once");
    for left_out in 0..all.len() {
        let mut fields = all.to_vec();
        let (name, _) = fields.remove(left_out);
        let refused = client.post(START, &fields);
        assert_eq!((refused.status, code(&refused)), (400, Some(INVALIDARG)));
        assert!(msg(&refused).contains(name), "{name}: {}", msg(&refused));
        assert!(!mock.is_running());
    }
    let mut wrong = all.to_vec();
    wrong[2] = ("cycle", "twice");
    assert_eq!(client.post(START, &wrong).status, 400);
    assert_eq!(client.post(START, &[]).status, 400);

    assert_eq!(client.post(START, &all).status, 204);
    let sent = mock.exchanges().pop().unwrap();
    assert_eq!(sent.to_string(), format!("POST {START} 204"));
    let fields: Vec<(&str, &str)> = sent
        .form
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    assert_eq!(fields, all);
    assert_eq!(sent.field("cycle"), Some("once"));
    assert_eq!(sent.field("no-such-field"), None);
    eventually("the run of 50 ms ends", || !mock.is_running());
}

/// OpenStation mock choice (R15): a start with the motors off is answered
/// 400 with SYS_CTRL_E_EXEC_STATE. The manual does not say what a
/// controller answers; this test shows what the mock does.
#[test]
fn mock_start_needs_motors() {
    let mock = mock_with(|o| o.ctrlstate = "motoroff");
    let mut client = Client::new(&mock);
    let refused = client.post(START, &start_fields("forever"));
    assert_eq!(refused.status, 400);
    assert_eq!(code(&refused), Some(EXEC_STATE));
    assert!(!mock.is_running());
    assert_eq!(
        span(
            &client.get("/rw/rapid/execution"),
            "rap-execution",
            "ctrlexecstate"
        ),
        "stopped"
    );

    // "ctrl-state = The controller state {motoron | motoroff} Required".
    let motors = "/rw/panel/ctrlstate?action=setctrlstate";
    assert_eq!(client.post(motors, &[("ctrl-state", "on")]).status, 400);
    assert_eq!(client.post(motors, &[]).status, 400);
    assert_eq!(
        client.post(motors, &[("ctrl-state", "motoron")]).status,
        204
    );
    assert_eq!(
        span(
            &client.get("/rw/panel/ctrlstate"),
            "pnl-ctrlstate",
            "ctrlstate"
        ),
        "motoron"
    );
    assert_eq!(client.post(START, &start_fields("forever")).status, 204);
    assert!(mock.is_running());

    // The mock ends a run when the motors go off.
    assert_eq!(
        client.post(motors, &[("ctrl-state", "motoroff")]).status,
        204
    );
    assert!(!mock.is_running());
}

/// "Only supported in auto mode."
///
/// OpenStation mock choice (R15): outside automatic mode the mock answers
/// 403 with SYS_CTRL_E_MODE_REJECT; the manual lists 403 among the errors
/// and names no code. This test shows what the mock does.
#[test]
fn mock_speedratio_auto_only() {
    let mock = mock_with(|o| o.opmode = "MANR");
    let mut client = Client::new(&mock);
    let set = "/rw/panel/speedratio?action=setspeedratio";
    let refused = client.post(set, &[("speed-ratio", "10")]);
    assert_eq!(refused.status, 403);
    assert_eq!(code(&refused), Some(MODE_REJECT));
    assert_eq!(mock.speed_ratio(), 100);

    mock.set_panel("AUTO", "motoron");
    assert_eq!(
        span(&client.get("/rw/panel/opmode"), "pnl-opmode", "opmode"),
        "AUTO"
    );
    assert_eq!(client.post(set, &[("speed-ratio", "10")]).status, 204);
    assert_eq!(mock.speed_ratio(), 10);
    assert_eq!(
        span(
            &client.get("/rw/panel/speedratio"),
            "pnl-speedratio",
            "speedratio"
        ),
        "10"
    );
    // "The speed ratio value between 0 and 100".
    for wrong in ["101", "-1", "ten", "5.5", ""] {
        let refused = client.post(set, &[("speed-ratio", wrong)]);
        assert_eq!(
            (refused.status, code(&refused)),
            (400, Some(INVALIDARG)),
            "{wrong}"
        );
    }
    assert_eq!(client.post(set, &[]).status, 400);
    assert_eq!(mock.speed_ratio(), 10);
    assert_eq!(client.post(set, &[("speed-ratio", "0")]).status, 204);
    assert_eq!(client.post(set, &[("speed-ratio", "100")]).status, 204);
    assert_eq!(mock.speed_ratio(), 100);
}

/// The pointer goes to a routine by name: "Controller needs to be in auto
/// mode." (Outside it the mock answers as for the speed ratio, its own
/// choice.)
#[test]
fn mock_sets_the_pointer_to_a_routine_in_auto_only() {
    let mock = mock_with(|o| o.opmode = "MANF");
    let mut client = Client::new(&mock);
    mock.set_rmmp(RmmpState::Granted);
    client.load_station();
    let set = "/rw/rapid/tasks/T_ROB1/pcp?action=set-pp-routine";
    let other = [
        ("module", "Station"),
        ("routine", "other"),
        ("userlevel", "true"),
    ];
    let refused = client.post(set, &other);
    assert_eq!((refused.status, code(&refused)), (403, Some(MODE_REJECT)));

    mock.set_panel("AUTO", "motoron");
    assert_eq!(client.post(set, &other).status, 204);
    let pointers = doc(&client.get("/rw/rapid/tasks/T_ROB1/pcp"));
    assert_eq!(pointers.items[0].span("routinename"), Some("other"));
    assert_eq!(pointers.items[0].span("beginposition"), Some("8,5"));
    assert_eq!(pointers.items[0].span("endposition"), Some("8,10"));

    for wrong in [
        vec![("module", "Station"), ("routine", "missing")],
        vec![("module", "Other"), ("routine", "main")],
        vec![("module", "Station")],
        vec![
            ("module", "Station"),
            ("routine", "main"),
            ("userlevel", "maybe"),
        ],
    ] {
        let refused = client.post(set, &wrong);
        assert_eq!(
            (refused.status, code(&refused)),
            (400, Some(INVALIDARG)),
            "{wrong:?}"
        );
    }
    // The pointer is where it was put.
    let pointers = doc(&client.get("/rw/rapid/tasks/T_ROB1/pcp"));
    assert_eq!(pointers.items[0].span("routinename"), Some("other"));
}

// ---- Remote access in manual mode ------------------------------------------------------

/// A request for remote access waits ("pending modify") until the person
/// at the FlexPendant grants it ("modify"); here a test stands in for that
/// person. Until then, mastership cannot be taken in manual mode ("In
/// manual mode, mastership can be gained after getting RMMP"; the 403 with
/// SYS_CTRL_E_MODE_REJECT is the mock's own choice).
#[test]
fn mock_rmmp_pending_then_granted() {
    let mock = mock_with(|o| {
        o.opmode = "MANR";
        o.rmmp = RmmpScript::NeverAnswer;
    });
    let mut client = Client::new(&mock);
    let mastership = "/rw/mastership/rapid?action=request";
    assert_eq!(privilege(&mut client), "none");
    let early = client.post(mastership, &[]);
    assert_eq!((early.status, code(&early)), (403, Some(MODE_REJECT)));

    // "privilege={modify|exec} Required", "ACCEPTED(202)".
    assert_eq!(client.post("/users/rmmp", &[]).status, 400);
    assert_eq!(
        client.post("/users/rmmp", &[("privilege", "all")]).status,
        400
    );
    assert_eq!(
        client
            .post("/users/rmmp", &[("privilege", "modify")])
            .status,
        202
    );
    let waiting = client.get("/users/rmmp");
    assert_eq!(span(&waiting, "user-rmmp", "privilege"), "pending modify");
    assert_eq!(span(&waiting, "user-rmmp", "rmmpheldbyme"), "true");
    assert_eq!(client.post(mastership, &[]).status, 403);
    assert!(!mock.mastership_held("rapid"));
    // Another client sees the request, and that it is not its own.
    let mut other = Client::new(&mock);
    let seen = other.get("/users/rmmp");
    assert_eq!(span(&seen, "user-rmmp", "privilege"), "pending modify");
    assert_eq!(span(&seen, "user-rmmp", "rmmpheldbyme"), "false");
    assert_eq!(
        other.post("/users/rmmp", &[("privilege", "modify")]).status,
        403
    );

    mock.set_rmmp(RmmpState::Granted);
    assert_eq!(privilege(&mut client), "modify");
    assert_eq!(
        other.post(mastership, &[]).status,
        403,
        "granted to another"
    );
    assert_eq!(client.post(mastership, &[]).status, 204);
    assert!(mock.mastership_held("rapid"));

    // "POST /users/rmmp?action=cancel", 204, for the client's own grant.
    // Another client cannot cancel it (the 400 is the mock's own choice).
    let cancel = "/users/rmmp?action=cancel";
    let foreign = other.post(cancel, &[]);
    assert_eq!(
        (foreign.status, code(&foreign)),
        (400, Some(NO_SUCH_REQUEST))
    );
    assert_eq!(privilege(&mut client), "modify");
    assert_eq!(client.post(cancel, &[]).status, 204);
    assert_eq!(privilege(&mut client), "none");
    assert_eq!(client.post(cancel, &[]).status, 400);

    // The hook alone, with no request made: pending, granted, gone.
    mock.set_rmmp(RmmpState::Pending);
    assert_eq!(privilege(&mut client), "pending modify");
    mock.set_rmmp(RmmpState::Granted);
    assert_eq!(privilege(&mut client), "modify");
    mock.set_rmmp(RmmpState::None);
    assert_eq!(privilege(&mut client), "none");
}

/// The three scripts: granted at once (the default), denied after a time,
/// never answered.
#[test]
fn mock_rmmp_scripts_grant_deny_or_never_answer() {
    let ask = |client: &mut Client| {
        assert_eq!(
            client
                .post("/users/rmmp", &[("privilege", "modify")])
                .status,
            202
        );
    };

    let granting = mock_with(|o| o.opmode = "MANR");
    let mut client = Client::new(&granting);
    ask(&mut client);
    assert_eq!(privilege(&mut client), "modify");
    assert_eq!(
        client
            .post("/rw/mastership/rapid?action=request", &[])
            .status,
        204
    );

    let denying = mock_with(|o| o.rmmp = RmmpScript::DenyAfter(Duration::from_millis(300)));
    let mut client = Client::new(&denying);
    let asked = Instant::now();
    ask(&mut client);
    let mut seen = Vec::new();
    eventually("the request is denied", || {
        seen.push(privilege(&mut client));
        seen.last().is_some_and(|last| last == "none")
    });
    assert!(asked.elapsed() >= Duration::from_millis(300));
    assert!(
        seen.iter().all(|p| p == "pending modify" || p == "none"),
        "{seen:?}"
    );
    // The poll after a denial: no such request.
    assert_eq!(
        span(&client.get("/users/rmmp/poll"), "user-rmmp-poll", "code"),
        NO_SUCH_REQUEST.to_string()
    );

    let silent = mock_with(|o| o.rmmp = RmmpScript::NeverAnswer);
    let mut client = Client::new(&silent);
    ask(&mut client);
    let until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < until {
        assert_eq!(privilege(&mut client), "pending modify");
        std::thread::sleep(Duration::from_millis(50));
    }
}

// ---- Signals -----------------------------------------------------------------------------

/// The signal list comes in pages with a `next` link; a signal is read,
/// written with `lvalue`, and a write reaches a subscriber.
#[test]
fn mock_pages_signals_writes_them_and_tells_subscribers() {
    let mock = mock();
    let mut client = Client::new(&mock);
    mock.add_signal("Local", "DRV_1", "go1", "GO", "0");
    mock.add_signal("Local", "DRV_1", "ao1", "AO", "0");
    mock.add_signal("Local", "DRV_1", "do2", "DO", "1");

    // Five signals, two to a page.
    let mut names = Vec::new();
    let mut target = "/rw/iosystem/signals?start=0&limit=2".to_string();
    let mut pages = 0;
    loop {
        let page = doc(&client.get(&target));
        pages += 1;
        assert!(page.items.len() <= 2);
        for item in page.items_of("ios-signal-li") {
            names.push(item.title.clone().unwrap());
            assert_eq!(
                item.link("self").map(str::to_string),
                Some(format!("signals/{}", item.title.as_deref().unwrap()))
            );
        }
        match page.link("next") {
            Some(next) => target = format!("/rw/iosystem/{next}"),
            None => break,
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(
        names,
        [
            "Virtual1/Board1/do1",
            "Virtual1/Board1/di1",
            "Local/DRV_1/go1",
            "Local/DRV_1/ao1",
            "Local/DRV_1/do2"
        ]
    );
    // Without `limit` all five fit one page, and no `next` is offered.
    let all = doc(&client.get("/rw/iosystem/signals"));
    assert_eq!((all.items.len(), all.link("next")), (5, None));
    assert_eq!(client.get("/rw/iosystem/signals?start=x").status, 400);

    // "a request of a non-existing IO-signal will return the HTTP error
    // 400 (Bad Request)", code -1073445879.
    let missing = client.get("/rw/iosystem/signals/Virtual1/Board1/do9");
    assert_eq!((missing.status, code(&missing)), (400, Some(INVALIDARG)));

    let do1 = "/rw/iosystem/signals/Virtual1/Board1/do1";
    // "…/{signal};state will return only the IO signal value". The shape
    // of that document is the mock's assumption (fixtures, SIGNAL_STATE).
    let value = client.get(&format!("{do1};state"));
    assert_eq!(value.status, 200);
    let state = doc(&value);
    assert_eq!(state.items.len(), 1);
    assert_eq!(state.items[0].class, "ios-signalstate");
    assert_eq!(state.items[0].span("lvalue"), Some("0"));
    assert_eq!(state.items[0].span("type"), None, "only the value");
    let ao1 = client.get("/rw/iosystem/signals/Local/DRV_1/ao1;state");
    assert_eq!(doc(&ao1).items[0].span("lvalue"), Some("0"));
    let missing = client.get("/rw/iosystem/signals/Virtual1/Board1/do9;state");
    assert_eq!((missing.status, code(&missing)), (400, Some(INVALIDARG)));

    let subscribed = client.subscribe(&[(&format!("{do1};state"), "2")]);
    assert_eq!(subscribed.status, 201);
    let first = doc(&subscribed);
    assert_eq!(first.items[0].class, "ios-signalstate-ev");
    assert_eq!(first.items[0].span("lvalue"), Some("0"));
    assert_eq!(
        first.items[0].link("self"),
        Some(format!("{do1};state").as_str())
    );
    let mut ws = Ws::open(
        &mock,
        subscribed.header("Location").unwrap(),
        &client.cookies(),
    );

    // The manual's sample: -d "lvalue=1" ... "?action=set".
    let set = format!("{do1}?action=set");
    assert_eq!(client.post(&set, &[("lvalue", "1")]).status, 204);
    assert_eq!(mock.signal("Virtual1/Board1/do1").as_deref(), Some("1"));
    assert_eq!(span(&client.get(do1), "ios-signal", "lvalue"), "1");
    assert_eq!(
        ws.event(),
        (
            "ios-signalstate-ev".to_string(),
            vec![pair("lvalue", "1"), pair("lstate", "not simulated")]
        )
    );
    // The same value again is no change, and no event.
    assert_eq!(client.post(&set, &[("lvalue", "1")]).status, 204);
    assert_eq!(ws.next(Duration::from_millis(200)), Got::Quiet);

    // What is not a value of the signal is refused; so is a missing value.
    for (signal, wrong) in [("Virtual1/Board1/do1", "2"), ("Local/DRV_1/go1", "-1")] {
        let target = format!("/rw/iosystem/signals/{signal}?action=set");
        let refused = client.post(&target, &[("lvalue", wrong)]);
        assert_eq!(
            (refused.status, code(&refused)),
            (400, Some(INVALIDARG)),
            "{signal}"
        );
    }
    assert_eq!(client.post(&set, &[]).status, 400);
    assert_eq!(
        client
            .post(&set, &[("lvalue", "0"), ("mode", "pulse")])
            .status,
        400
    );
    assert_eq!(mock.signal("Virtual1/Board1/do1").as_deref(), Some("1"));
    let group = "/rw/iosystem/signals/Local/DRV_1/go1?action=set";
    assert_eq!(client.post(group, &[("lvalue", "255")]).status, 204);
    let analog = "/rw/iosystem/signals/Local/DRV_1/ao1?action=set";
    assert_eq!(client.post(analog, &[("lvalue", "2.5")]).status, 204);
    assert_eq!(mock.signal("Local/DRV_1/go1").as_deref(), Some("255"));
    assert_eq!(mock.signal("Local/DRV_1/ao1").as_deref(), Some("2.5"));
    assert_eq!(mock.signal("Local/DRV_1/missing"), None);
}

// ---- Subscriptions ---------------------------------------------------------------------

/// What a subscription takes and refuses, the panel events, and the end
/// of a subscription.
#[test]
fn mock_subscriptions_follow_the_documented_rules() {
    let mock = mock();
    let mut client = Client::new(&mock);
    let exec = "/rw/rapid/execution;ctrlexecstate";

    // "only low priority subscription(-p=0) and medium priority
    // subscription(-p=1) are allowed" for the execution state.
    for (resources, what) in [
        (vec![(exec, "2")], "high priority for the execution state"),
        (
            vec![("/rw/panel/opmode", "2")],
            "high priority for the panel",
        ),
        (vec![(exec, "3")], "a priority that does not exist"),
        (
            vec![("/rw/rapid/symbols", "1")],
            "a resource the mock lacks",
        ),
        (
            vec![("/rw/iosystem/signals/Virtual1/Board1/do9;state", "1")],
            "a signal that does not exist",
        ),
    ] {
        let refused = client.subscribe(&resources);
        assert_eq!(
            (refused.status, code(&refused)),
            (400, Some(INVALIDARG)),
            "{what}"
        );
    }
    assert_eq!(client.post("/subscription", &[]).status, 400);
    assert_eq!(
        client.post("/subscription", &[("resources", "1")]).status,
        400
    );

    // The three panel resources in one group, with their values now.
    let panel = client.subscribe(&[
        ("/rw/panel/speedratio", "1"),
        ("/rw/panel/ctrlstate", "1"),
        ("/rw/panel/opmode", "0"),
    ]);
    assert_eq!(panel.status, 201);
    let initial: Vec<(String, Vec<(String, String)>)> = doc(&panel)
        .items
        .iter()
        .map(|i| (i.class.clone(), i.spans.clone()))
        .collect();
    assert_eq!(
        initial,
        [
            (
                "pnl-speedratio-ev".to_string(),
                vec![pair("speedratio", "100")]
            ),
            (
                "pnl-ctrlstate-ev".to_string(),
                vec![pair("ctrlstate", "motoron")]
            ),
            ("pnl-opmode-ev".to_string(), vec![pair("opmode", "AUTO")]),
        ]
    );
    let mut ws = Ws::open(&mock, panel.header("Location").unwrap(), &client.cookies());
    let set = "/rw/panel/speedratio?action=setspeedratio";
    assert_eq!(client.post(set, &[("speed-ratio", "25")]).status, 204);
    assert_eq!(
        ws.event(),
        (
            "pnl-speedratio-ev".to_string(),
            vec![pair("speedratio", "25")]
        )
    );
    mock.set_panel("MANR", "motoroff");
    assert_eq!(
        ws.event(),
        ("pnl-opmode-ev".to_string(), vec![pair("opmode", "MANR")])
    );
    assert_eq!(
        ws.event(),
        (
            "pnl-ctrlstate-ev".to_string(),
            vec![pair("ctrlstate", "motoroff")]
        )
    );

    // One resource is taken out of the group: its events stop, the
    // others go on.
    assert_eq!(client.delete("/subscription/1/rw/panel/opmode").status, 200);
    assert_eq!(client.delete("/subscription/1/rw/panel/opmode").status, 404);
    mock.set_panel("AUTO", "motoron");
    assert_eq!(
        ws.event(),
        (
            "pnl-ctrlstate-ev".to_string(),
            vec![pair("ctrlstate", "motoron")]
        )
    );
    assert_eq!(ws.next(Duration::from_millis(200)), Got::Quiet);

    // "A single client can create a maximum of two subscriptions
    // (groups)"; the answer to a third is the mock's own choice.
    assert_eq!(client.subscribe(&[(exec, "1")]).status, 201);
    let third = client.subscribe(&[(exec, "0")]);
    assert_eq!((third.status, code(&third)), (400, Some(MAX_LIMIT_REACHED)));
    // Another client has its own two, and cannot end this client's.
    let mut other = Client::new(&mock);
    assert_eq!(other.subscribe(&[(exec, "1")]).status, 201);
    assert_eq!(other.delete("/subscription/1").status, 404);

    // "DELETE /subscription/{group-id}", "HTTP_OK (200)": the WebSocket
    // of the group gets a normal goodbye, and the group is gone.
    assert_eq!(client.delete("/subscription/1").status, 200);
    assert_eq!(ws.next(WAIT), Got::Close(1000));
    assert_eq!(client.delete("/subscription/1").status, 404);
    assert_eq!(client.subscribe(&[(exec, "0")]).status, 201);
}

/// The WebSocket of a subscription: the handshake of RFC 6455 with the
/// session's cookies and the documented subprotocol, a pong for a ping,
/// and one WebSocket for a session.
#[test]
fn mock_websocket_handshake_and_ping() {
    let mock = mock();
    let mut client = Client::new(&mock);
    let subscribed = client.subscribe(&[("/rw/rapid/execution;ctrlexecstate", "1")]);
    let cookies = client.cookies();
    let good = ws_headers(WS_PROTOCOL);

    // Without the session's cookies: the challenge, as for any request.
    let (status, _, _) = ws_handshake(&mock, "/poll/1", None, &good);
    assert_eq!(status, 401);
    // Another subprotocol (RobotWare 7's), another version, no upgrade,
    // a key that is not 16 bytes: refused.
    let (status, _, _) = ws_handshake(
        &mock,
        "/poll/1",
        Some(&cookies),
        &ws_headers("rws_subscription"),
    );
    assert_eq!(status, 400);
    let mut old = good;
    old[3] = ("Sec-WebSocket-Version", "8");
    let (status, headers, _) = ws_handshake(&mock, "/poll/1", Some(&cookies), &old);
    assert_eq!(status, 426);
    assert!(headers.contains(&pair("Sec-WebSocket-Version", "13")));
    let (status, _, _) = ws_handshake(&mock, "/poll/1", Some(&cookies), &good[2..]);
    assert_eq!(status, 400);
    let mut short_key = good;
    short_key[2] = ("Sec-WebSocket-Key", "c2hvcnQ=");
    let (status, _, _) = ws_handshake(&mock, "/poll/1", Some(&cookies), &short_key);
    assert_eq!(status, 400);
    // A group that does not exist.
    let (status, _, _) = ws_handshake(&mock, "/poll/7", Some(&cookies), &good);
    assert_eq!(status, 404);

    // The real one. `open` checks the accept value of RFC 6455's example.
    let mut ws = Ws::open(&mock, subscribed.header("Location").unwrap(), &cookies);
    ws.send(0x9, b"are you there", true);
    assert_eq!(ws.next(WAIT), Got::Pong(b"are you there".to_vec()));
    ws.send(0x9, b"", true);
    assert_eq!(ws.next(WAIT), Got::Pong(Vec::new()));

    // A second WebSocket of the same session is refused (503, the mock's
    // own choice, as for a third HTTP connection). The first goes on, and
    // the two HTTP connections beside it are not used up by it.
    let (status, _, _) = ws_handshake(&mock, "/poll/1", Some(&cookies), &good);
    assert_eq!(status, 503);
    let mut second = connection(&mock);
    let request = Request::new("GET", "/rw/panel/opmode").with_header("Cookie", cookies.as_str());
    assert_eq!(second.send(&request, WAIT).unwrap().status, 200);
    assert_eq!(client.post(START, &start_fields("forever")).status, 204);
    let (class, state) = ws.event();
    assert_eq!(
        (class.as_str(), state),
        (
            "rap-ctrlexecstate-ev",
            vec![pair("ctrlexecstate", "running")]
        )
    );

    // "a client MUST mask all frames that it sends to the server": an
    // unmasked frame ends the connection with a protocol error.
    ws.send(0x9, b"plain", false);
    assert_eq!(ws.next(WAIT), Got::Close(1002));
    assert_eq!(ws.next(WAIT), Got::Ended);

    // After that the session can open its WebSocket again, and a close
    // from the client is answered with a close.
    let mut again = Ws::open(&mock, subscribed.header("Location").unwrap(), &cookies);
    again.send(0x8, &1000u16.to_be_bytes(), true);
    assert_eq!(again.next(WAIT), Got::Close(1000));
    assert_eq!(again.next(WAIT), Got::Ended);
    assert!(mock.log().contains(&"GET /poll/1 101".to_string()));
}

/// "Logs out the user and removes the associated session"; with it go its
/// "resources such as subscriptions, mastership etc.".
#[test]
fn mock_logout_ends_the_session_and_frees_what_it_held() {
    let mock = mock_with(|o| o.rmmp = RmmpScript::NeverAnswer);
    let mut client = Client::new(&mock);
    assert_eq!(
        client.post("/rw/mastership?action=request", &[]).status,
        204
    );
    assert_eq!(
        client.post("/users/rmmp", &[("privilege", "exec")]).status,
        202
    );
    assert_eq!(privilege(&mut client), "pending exec");
    let subscribed = client.subscribe(&[("/rw/panel/ctrlstate", "1")]);
    let cookies = client.cookies();
    let mut ws = Ws::open(&mock, subscribed.header("Location").unwrap(), &cookies);
    assert!(mock.mastership_held("rapid"));
    assert_eq!(mock.sessions(), 1);

    assert_eq!(client.get("/logout").status, 204);
    assert_eq!(mock.sessions(), 0);
    for domain in ["cfg", "motion", "rapid"] {
        assert!(!mock.mastership_held(domain), "{domain}");
    }
    assert_eq!(ws.next(WAIT), Got::Close(1000));

    // The old cookies are no session any more.
    let mut bare = connection(&mock);
    let old = Request::new("GET", "/rw/system").with_header("Cookie", cookies.as_str());
    assert_eq!(bare.send(&old, WAIT).unwrap().status, 401);
    assert_eq!(mock.log().last().unwrap(), "GET /rw/system 401");

    // The same client signs in anew with its next request; its request
    // for remote access went with the old session.
    client.session.forget();
    assert_eq!(privilege(&mut client), "none");
    assert_eq!(mock.sessions(), 1);
    assert!(mock.log().contains(&"GET /logout 204".to_string()));
}

// ---- Faults ----------------------------------------------------------------------------

/// `Fault::BadPassword`: nobody signs in, the client says so, and the
/// password went out once.
#[test]
fn fault_bad_password() {
    let mock = mock();
    let mut before = Client::new(&mock);
    assert_eq!(before.get("/rw/system").status, 200);
    let requests = mock.log().len();

    mock.inject(Fault::BadPassword);
    let mut client = Client::new(&mock);
    let error = client
        .try_send(Request::new("GET", "/rw/system"))
        .unwrap_err();
    assert_eq!(
        error,
        RwsError::Auth {
            addr: format!("127.0.0.1:{}", mock.port())
        }
    );
    assert_eq!(
        error.to_string(),
        format!(
            "The controller at 127.0.0.1:{} refused the user name or password (HTTP 401). Check \
             the user and password in the controller's user list (UAS) and connect again.",
            mock.port()
        )
    );
    assert_eq!(
        mock.log()[requests..],
        ["GET /rw/system 401", "GET /rw/system 401"]
    );
    assert_eq!(mock.sessions(), 1);
    // A session that was signed in goes on.
    assert_eq!(before.get("/rw/panel/opmode").status, 200);

    mock.clear_faults();
    assert_eq!(client.get("/rw/system").status, 200);
    assert_eq!(mock.sessions(), 2);
}

/// `Fault::Silent`: the request is taken and never answered; the client
/// gives up after its own time and says what to check.
#[test]
fn fault_silent() {
    let mock = mock();
    mock.inject(Fault::Silent {
        path_prefix: "/rw/system".to_string(),
    });
    let wait = Duration::from_millis(300);

    let mut transport = connection(&mock);
    let started = Instant::now();
    let error = transport
        .send(&Request::new("GET", "/rw/system"), wait)
        .unwrap_err();
    assert_eq!(
        error,
        TransportError::Timeout {
            phase: Phase::Head,
            after: wait
        }
    );
    assert!(started.elapsed() >= wait, "gave up early");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "waited far too long"
    );
    assert_eq!(mock.log(), ["GET /rw/system no answer"]);
    assert_eq!(mock.exchanges()[0].status, None);

    // Through a session: the message a user would see.
    let mut session = Session::digest(transport.address(), USER, Secret::new(PASSWORD));
    let mut again = connection(&mock);
    let error = session
        .send(
            &mut again,
            Request::new("GET", "/rw/system?json=1"),
            "reading the system",
            wait,
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "The controller at 127.0.0.1:{} did not answer within 300 ms while reading the \
             system. Check the address, the cable and that the controller is on, then try again.",
            mock.port()
        )
    );

    // Other paths are answered as ever, and clearing the fault ends it for
    // new requests.
    let mut client = Client::new(&mock);
    assert_eq!(client.get("/rw/panel/opmode").status, 200);
    mock.clear_faults();
    assert_eq!(client.get("/rw/system").status, 200);
}

/// `Fault::RefuseUpload`: the upload is refused with the given status,
/// code and message, nothing is stored, and the client's message carries
/// the controller's words.
#[test]
fn fault_refuse_upload() {
    let mock = mock();
    mock.inject(Fault::RefuseUpload {
        status: 403,
        code: INVALIDARG,
        msg: "fileservice: write failed (mock)".to_string(),
    });
    let mut client = Client::new(&mock);
    let target = "/fileservice/$home/Station.mod";
    let refused = client.put(target, STATION.as_bytes());
    assert_eq!(refused.status, 403);
    let status = doc(&refused).status.unwrap();
    assert_eq!(status.code, Some(INVALIDARG));
    assert_eq!(
        status.msg.as_deref(),
        Some("fileservice: write failed (mock)")
    );
    assert!(mock.files().is_empty());
    let error = RwsError::controller(
        refused.status,
        target,
        Doing::Request("the upload".to_string()),
        Some(&status),
    );
    assert_eq!(
        error.to_string(),
        "The controller refused the file Station.mod (HTTP 403, SYS_CTRL_E_INVALIDARG \
         (-1073445879)). Controller says: fileservice: write failed (mock)"
    );
    // Only uploads are refused.
    assert_eq!(client.get("/rw/system").status, 200);

    mock.clear_faults();
    assert_eq!(client.put(target, STATION.as_bytes()).status, 201);
    assert_eq!(mock.files()["$home/Station.mod"], STATION.as_bytes());
}

/// `Fault::RefuseLoad`: the load is refused with 400, the given code and
/// message; nothing is loaded; the mastership the client took is still
/// its own to release.
#[test]
fn fault_refuse_load() {
    let mock = mock();
    mock.inject(Fault::RefuseLoad {
        code: RAPID_SYNTAX_ERROR,
        msg: "rapid load: syntax error in module (mock)".to_string(),
    });
    let mut client = Client::new(&mock);
    assert_eq!(
        client
            .put("/fileservice/$home/Station.mod", STATION.as_bytes())
            .status,
        201
    );
    assert_eq!(
        client
            .post("/rw/mastership/rapid?action=request", &[])
            .status,
        204
    );
    let load = [("modulepath", "$HOME/Station.mod"), ("replace", "true")];
    let refused = client.post(LOAD, &load);
    assert_eq!(refused.status, 400);
    let status = doc(&refused).status.unwrap();
    assert_eq!(status.code, Some(RAPID_SYNTAX_ERROR));
    assert!(mock.loaded("T_ROB1").is_empty());
    let error = RwsError::controller(
        refused.status,
        LOAD,
        Doing::LoadModule {
            module: "Station".to_string(),
            task: "T_ROB1".to_string(),
        },
        Some(&status),
    );
    assert_eq!(
        error.to_string(),
        "The controller refused to load module Station into T_ROB1: \
         SYS_CTRL_E_RAPID_SYNTAX_ERROR (-1073442803): Operation not allowed due to syntax \
         error(s). Controller says: rapid load: syntax error in module (mock)"
    );
    assert!(mock.mastership_held("rapid"));
    assert_eq!(
        client
            .post("/rw/mastership/rapid?action=release", &[])
            .status,
        204
    );
    assert_eq!(
        mock.log().last().unwrap(),
        "POST /rw/mastership/rapid?action=release 204"
    );

    mock.clear_faults();
    client.load_station();
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
}

/// `Fault::MastershipHeld`: every mastership request is refused with 403
/// and SYS_CTRL_E_RESOURCE_HELD (-1073445862).
#[test]
fn fault_mastership_held() {
    let mock = mock();
    mock.inject(Fault::MastershipHeld);
    let mut client = Client::new(&mock);
    for target in [
        "/rw/mastership/rapid?action=request",
        "/rw/mastership?action=request",
    ] {
        let refused = client.post(target, &[]);
        assert_eq!(refused.status, 403, "{target}");
        let status = doc(&refused).status.unwrap();
        assert_eq!(status.code, Some(RESOURCE_HELD));
        let error = RwsError::controller(
            refused.status,
            target,
            Doing::Request("the mastership request".to_string()),
            Some(&status),
        );
        assert!(
            error.to_string().starts_with(
                "The controller refused the mastership request (HTTP 403): \
                 SYS_CTRL_E_RESOURCE_HELD (-1073445862): Requested resource is held by someone \
                 else. Controller says: "
            ),
            "{error}"
        );
    }
    assert!(!mock.mastership_held("rapid"));

    mock.clear_faults();
    assert_eq!(
        client
            .post("/rw/mastership/rapid?action=request", &[])
            .status,
        204
    );
    assert!(mock.mastership_held("rapid"));
}

/// `Fault::SessionsFull`: every request is answered 503. A new client
/// gets the session-limit message at once; a signed-in client tries one
/// new sign-in, then the same message.
#[test]
fn fault_sessions_full() {
    let mock = mock();
    let mut signed_in = Client::new(&mock);
    assert_eq!(signed_in.get("/rw/system").status, 200);
    let before = mock.log().len();
    let limit = RwsError::SessionLimit {
        addr: format!("127.0.0.1:{}", mock.port()),
    };

    mock.inject(Fault::SessionsFull);
    let error = Client::new(&mock)
        .try_send(Request::new("GET", "/rw/system"))
        .unwrap_err();
    assert_eq!(error, limit);
    assert_eq!(
        error.to_string(),
        "The controller has no free Robot Web Services session (HTTP 503). Close other RWS \
         clients or wait 5 minutes for idle sessions to end."
    );
    assert_eq!(mock.log()[before..], ["GET /rw/system 503"]);

    let error = signed_in
        .try_send(Request::new("GET", "/rw/panel/opmode"))
        .unwrap_err();
    assert_eq!(error, limit);
    assert_eq!(
        mock.log()[before + 1..],
        ["GET /rw/panel/opmode 503", "GET /rw/panel/opmode 503"]
    );

    mock.clear_faults();
    assert_eq!(signed_in.get("/rw/panel/opmode").status, 200);
}

/// `Fault::DropWebSocket`: the WebSocket carries one event and is then
/// cut, without a close frame.
#[test]
fn fault_drop_websocket() {
    // A long run, so that it is still running when the test stops it.
    let mock = mock_with(|o| o.run_ms = 60_000);
    let mut client = Client::new(&mock);
    let subscribed = client.subscribe(&[("/rw/rapid/execution;ctrlexecstate", "1")]);
    let mut ws = Ws::open(
        &mock,
        subscribed.header("Location").unwrap(),
        &client.cookies(),
    );
    // Open and quiet until something happens.
    mock.inject(Fault::DropWebSocket);
    assert_eq!(ws.next(Duration::from_millis(200)), Got::Quiet);

    assert_eq!(client.post(START, &start_fields("forever")).status, 204);
    let (class, state) = ws.event();
    assert_eq!(class, "rap-ctrlexecstate-ev");
    assert_eq!(state, [pair("ctrlexecstate", "running")]);
    assert_eq!(ws.next(WAIT), Got::Ended);

    // The session and its HTTP connection are untouched: the state can
    // still be read, which is what a client falls back to.
    assert_eq!(
        span(
            &client.get("/rw/rapid/execution"),
            "rap-execution",
            "ctrlexecstate"
        ),
        "running"
    );
    // With the fault cleared, the WebSocket can be opened again and stays.
    mock.clear_faults();
    let mut again = Ws::open(
        &mock,
        subscribed.header("Location").unwrap(),
        &client.cookies(),
    );
    assert_eq!(
        client.post("/rw/rapid/execution?action=stop", &[]).status,
        204
    );
    assert_eq!(again.event().1, [pair("ctrlexecstate", "stopped")]);
    assert_eq!(again.next(Duration::from_millis(200)), Got::Quiet);
}

/// When the mock ends a WebSocket (a dropped one, or a protocol error), the
/// session has forgotten it by the time the client sees the end, so a
/// client that reconnects at once is not refused with the 503 for a second
/// WebSocket. Repeated, because the order of the two used to be a race.
#[test]
fn websocket_reopens_at_once_after_the_mock_ends_it() {
    // A long run, so that each start is still running at the next stop.
    let mock = mock_with(|o| o.run_ms = 60_000);
    let mut client = Client::new(&mock);
    let subscribed = client.subscribe(&[("/rw/rapid/execution;ctrlexecstate", "1")]);
    let location = subscribed.header("Location").unwrap().to_string();
    let cookies = client.cookies();
    for round in 0..25 {
        let mut ws = Ws::open(&mock, &location, &cookies);
        ws.send(0x9, b"plain", false);
        assert_eq!(ws.next(WAIT), Got::Close(1002), "round {round}");
        assert_eq!(ws.next(WAIT), Got::Ended, "round {round}");
    }
    mock.inject(Fault::DropWebSocket);
    let start = start_fields("once");
    for round in 0..10 {
        let mut ws = Ws::open(&mock, &location, &cookies);
        // Each round changes the execution state once: start, stop, ...
        let answer = if round % 2 == 0 {
            client.post(START, &start)
        } else {
            client.post("/rw/rapid/execution?action=stop", &[])
        };
        assert_eq!(answer.status, 204, "round {round}");
        assert!(matches!(ws.next(WAIT), Got::Text(_)), "round {round}");
        assert_eq!(ws.next(WAIT), Got::Ended, "round {round}");
    }
}

// ---- The mock itself ---------------------------------------------------------------------

/// Nothing the mock shows about itself holds the password or a session
/// cookie.
#[test]
fn mock_log_has_no_secret() {
    const PLANTED: &str = "planted-password-73";
    let options = MockOptions {
        password: PLANTED.to_string(),
        ..MockOptions::default()
    };
    let shown = format!("{options:?}");
    assert!(shown.contains("password: \"••••\""), "{shown}");
    assert!(!shown.contains(PLANTED), "{shown}");

    let mock = start_mock(options).unwrap();
    let mut client = Client::with(&mock, USER, PLANTED);
    assert_eq!(client.get("/rw/system").status, 200);
    let user = [
        ("username", USER),
        ("application", "OpenStation"),
        ("location", "test"),
        ("ulocale", "remote"),
    ];
    assert_eq!(client.post("/users", &user).status, 201);
    let token = client
        .session
        .cookies()
        .get("-http-session-")
        .unwrap()
        .to_string();
    assert!(token.len() >= 16);

    let mut everything = mock.log().join("\n");
    everything.push_str(&format!("{:?}{mock:?}", mock.exchanges()));
    assert!(everything.contains("POST /users 201"));
    assert!(
        everything.contains("OpenStation"),
        "the form fields are kept"
    );
    assert!(!everything.contains(PLANTED), "{everything}");
    assert!(!everything.contains(&token), "{everything}");
}

/// The mock listens on the loopback address only, asks its gate first,
/// and when it is dropped nothing answers there any more: not the port,
/// and not a connection that was open.
#[test]
fn mock_is_loopback_only_and_ends_when_dropped() {
    let refuse: Gate = std::sync::Arc::new(|host: &str, port: u16| {
        Err(format!("Not allowed to listen on {host}:{port}."))
    });
    let options = MockOptions {
        gate: Some(refuse),
        ..MockOptions::default()
    };
    let error = start_mock(options).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(error.to_string(), "Not allowed to listen on 127.0.0.1:0.");

    let mock = mock();
    assert_eq!(mock.addr().ip().to_string(), "127.0.0.1");
    assert_eq!(mock.addr().port(), mock.port());
    let address = mock.addr();
    mock.inject(Fault::Silent {
        path_prefix: "/rw/elog".to_string(),
    });

    let mut client = Client::new(&mock);
    let subscribed = client.subscribe(&[("/rw/panel/opmode", "1")]);
    let mut ws = Ws::open(
        &mock,
        subscribed.header("Location").unwrap(),
        &client.cookies(),
    );
    // A connection the mock keeps silent, with its request under way.
    let mut silent = TcpStream::connect(address).unwrap();
    silent
        .write_all(b"GET /rw/elog/0 HTTP/1.1\r\nHost: mock\r\n\r\n")
        .unwrap();
    eventually("the silent request arrives", || {
        mock.log()
            .last()
            .is_some_and(|l| l == "GET /rw/elog/0 no answer")
    });

    let started = Instant::now();
    drop(mock);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "ending the mock took {:?}",
        started.elapsed()
    );
    // The WebSocket and the silent connection are closed.
    assert_eq!(ws.next(WAIT), Got::Ended);
    silent.set_read_timeout(Some(WAIT)).unwrap();
    let mut rest = Vec::new();
    // Closed, by an end of stream or by a reset; never an answer.
    let _ = silent.read_to_end(&mut rest);
    assert!(rest.is_empty(), "the silent connection got an answer");
    // The kept connection is gone and the port takes no new one.
    let error = client
        .transport
        .send(&Request::new("GET", "/rw/system"), Duration::from_secs(20))
        .unwrap_err();
    assert!(
        matches!(error, TransportError::Refused(_) | TransportError::Io(_)),
        "{error:?}"
    );
    let error = TcpTransport::new("127.0.0.1", address.port())
        .send(&Request::new("GET", "/rw/system"), Duration::from_secs(20))
        .unwrap_err();
    assert_eq!(
        error,
        TransportError::Refused("the connection was refused".to_string())
    );
}

/// Bytes that are not a request the mock reads get an answer that says so
/// and a closed connection, and the mock goes on serving.
#[test]
fn mock_refuses_what_is_not_a_request() {
    let mock = mock();
    let exchange = |bytes: &[u8]| {
        let mut stream = TcpStream::connect(mock.addr()).unwrap();
        stream.write_all(bytes).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        String::from_utf8(answer).unwrap()
    };
    for (bytes, status) in [
        (&b"hello there\r\n\r\n"[..], "400"),
        (b"GET /rw/system HTTP/1.1 extra\r\n\r\n", "400"),
        (b"GET rw/system HTTP/1.1\r\n\r\n", "400"),
        (b"GET /rw/system HTTP/1.1\r\nno colon\r\n\r\n", "400"),
        (
            b"POST /x HTTP/1.1\r\nContent-Length: 99999999999\r\n\r\n",
            "400",
        ),
        (b"POST /x HTTP/1.1\r\nContent-Length: many\r\n\r\n", "400"),
        (
            b"POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "501",
        ),
    ] {
        let answer = exchange(bytes);
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status} ")),
            "{:?} got {answer}",
            String::from_utf8_lossy(bytes)
        );
        assert!(answer.contains("\r\nConnection: close\r\n"), "{answer}");
    }
    // A client that connects and leaves, or stops half way, harms nothing.
    drop(TcpStream::connect(mock.addr()).unwrap());
    let mut half = TcpStream::connect(mock.addr()).unwrap();
    half.write_all(b"GET /rw/sys").unwrap();
    drop(half);
    assert_eq!(Client::new(&mock).get("/rw/system").status, 200);
    // A path that cannot be read is refused, not served.
    let mut client = Client::new(&mock);
    assert_eq!(client.get("/rw/panel/%zz").status, 400);
    assert_eq!(client.get("/rw/panel/opmode?action=%zz").status, 400);
}

// ==== The typed client ============================================================

const RESET_PP: &str = "/rw/rapid/execution?action=resetpp";
const STOP: &str = "/rw/rapid/execution?action=stop";
const PP_ROUTINE: &str = "/rw/rapid/tasks/T_ROB1/pcp?action=set-pp-routine";
const TAKE_RAPID: &str = "POST /rw/mastership/rapid?action=request 204";
const GIVE_RAPID: &str = "POST /rw/mastership/rapid?action=release 204";
/// A release the mock refuses ([`Fault::RefuseRelease`]).
const KEPT_RAPID: &str = "POST /rw/mastership/rapid?action=release 403";

fn address(mock: &MockController) -> String {
    format!("127.0.0.1:{}", mock.port())
}

fn config(mock: &MockController) -> Config {
    Config::new(address(mock), USER, Secret::new(PASSWORD))
}

fn try_connect(mock: &MockController, config: Config) -> Result<(Rws, Hello), RwsError> {
    Rws::connect(config, Box::new(connection(mock)))
}

/// A typed client, signed in to the mock. Signing in is three requests:
/// the challenge, the identity, the system.
fn rws(mock: &MockController) -> Rws {
    try_connect(mock, config(mock)).unwrap().0
}

/// The log lines from line `from` on.
fn log_from(mock: &MockController, from: usize) -> Vec<String> {
    mock.log()[from..].to_vec()
}

/// The latest request to `target`.
fn last_exchange(mock: &MockController, target: &str) -> Exchange {
    mock.exchanges()
        .into_iter()
        .rev()
        .find(|exchange| exchange.target == target)
        .unwrap_or_else(|| panic!("no request to {target}"))
}

fn count(mock: &MockController, line: &str) -> usize {
    mock.log().iter().filter(|l| *l == line).count()
}

fn station_file() -> RemotePath {
    RemotePath::home("Station.mod").unwrap()
}

/// [`STATION`] as a module to send and load.
fn station_load(file: &RemotePath) -> ModuleLoad<'_> {
    ModuleLoad {
        task: "T_ROB1",
        file,
        module: "Station",
        bytes: STATION.as_bytes(),
        unload: &[],
        replace: true,
    }
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn load_station(rws: &mut Rws) {
    let file = station_file();
    rws.upload_and_load(&station_load(&file), &never()).unwrap();
}

/// The sentence of a request that was held back before anything was sent.
fn held_back(result: Result<impl std::fmt::Debug, RwsError>) -> String {
    match result {
        Err(RwsError::NotAllowed {
            reason: NotAllowed::NotSent(text),
        }) => text,
        other => panic!("not held back: {other:?}"),
    }
}

fn place(line: u32, col: u32) -> Position {
    Position { line, col }
}

// ---- Who and what --------------------------------------------------------------------

/// `GET /ctrl/identity`: signing in reads it, and it reads the same again.
#[test]
fn identity() {
    let mock = mock_with(|o| o.ctrl_name = "Cell-7 <A&B>".to_string());
    let (mut rws, hello) = try_connect(&mock, config(&mock)).unwrap();
    assert_eq!(hello.identity.name, "Cell-7 <A&B>");
    assert_eq!(
        hello.identity.ctrl_type.as_deref(),
        Some("Virtual Controller")
    );
    // "available only for RC": the mock has none.
    assert_eq!(hello.identity.id, None);
    assert_eq!(hello.identity.mac.as_deref(), Some("00:00:00:00:00:00"));
    assert_eq!(hello.identity.level.as_deref(), Some("System Level"));
    assert_eq!(hello.dialect, Dialect::Rw6);
    assert_eq!(
        mock.log(),
        [
            "GET /ctrl/identity 401",
            "GET /ctrl/identity 200",
            "GET /rw/system 200"
        ]
    );
    assert_eq!(mock.sessions(), 1);
    assert_eq!(rws.identity().unwrap(), hello.identity);
    assert_eq!(rws.address(), address(&mock));
}

/// `GET /rw/system`: the RobotWare version, its name, the system id and
/// the options.
#[test]
fn system_version() {
    let mock = mock();
    let (mut rws, hello) = try_connect(&mock, config(&mock)).unwrap();
    assert_eq!(hello.system.rwversion, "6.10.0100");
    assert_eq!(hello.system.rwversionname.as_deref(), Some("6.10.01.00"));
    assert_eq!(hello.system.name.as_deref(), Some("6.10.0100"));
    assert_eq!(
        hello.system.sysid.as_deref(),
        Some("{00000000-0000-0000-0000-000000000000}")
    );
    assert_eq!(hello.system.options, ["RobotWare Base", "English"]);
    assert_eq!(rws.system().unwrap(), hello.system);
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/system 200")
    );
}

/// `GET /rw/panel/ctrlstate`, `/opmode` and `/speedratio`: the panel, as
/// it stands and after the key switch and the motors change. A word the
/// manual does not list is kept, not refused.
#[test]
fn panel_state() {
    let mock = mock();
    let mut rws = rws(&mock);
    let from = mock.log().len();
    assert_eq!(
        rws.panel().unwrap(),
        Panel {
            ctrlstate: CtrlState::MotorOn,
            opmode: OpMode::Auto,
            speed_ratio: 100,
        }
    );
    assert_eq!(
        log_from(&mock, from),
        [
            "GET /rw/panel/ctrlstate 200",
            "GET /rw/panel/opmode 200",
            "GET /rw/panel/speedratio 200"
        ]
    );
    mock.set_panel("MANR", "motoroff");
    let manual = rws.panel().unwrap();
    assert_eq!(
        (manual.ctrlstate, manual.opmode),
        (CtrlState::MotorOff, OpMode::ManR)
    );
    mock.set_panel("AUTO", "guardstop");
    assert_eq!(rws.ctrl_state().unwrap(), CtrlState::GuardStop);
    assert_eq!(rws.op_mode().unwrap(), OpMode::Auto);
    mock.set_panel("SERVICE", "standby");
    assert_eq!(
        rws.op_mode().unwrap(),
        OpMode::Unknown("SERVICE".to_string())
    );
    assert_eq!(
        rws.ctrl_state().unwrap(),
        CtrlState::Unknown("standby".to_string())
    );
}

/// `GET /rw/rapid/execution`: stopped, running after a start, stopped
/// again when the run is over; and the cycle.
#[test]
fn execution_state() {
    let mock = mock_with(|o| o.run_ms = 1500);
    let mut rws = rws(&mock);
    // The cycle of the manual's example document.
    assert_eq!(
        rws.execution().unwrap(),
        Execution {
            state: ExecState::Stopped,
            cycle: ReportedCycle::Forever,
        }
    );
    load_station(&mut rws);
    rws.reset_pp().unwrap();
    rws.start(Cycle::Once).unwrap();
    assert_eq!(
        rws.execution().unwrap(),
        Execution {
            state: ExecState::Running,
            cycle: ReportedCycle::Once,
        }
    );
    eventually("the run ends", || !mock.is_running());
    assert_eq!(rws.execution().unwrap().state, ExecState::Stopped);
}

/// `GET /rw/rapid/tasks`: the task, whether it moves a robot, and its
/// words as the program is started and stopped.
#[test]
fn tasks() {
    let mock = mock_with(|o| o.run_ms = 5000);
    let mut rws = rws(&mock);
    let listed = rws.tasks().unwrap();
    assert_eq!(listed.len(), 1);
    let task = &listed[0];
    assert_eq!(task.name, "T_ROB1");
    assert_eq!(task.kind, "norm");
    assert_eq!(task.state, TaskState::Linked);
    assert_eq!(task.exec, TaskExecState::Ready);
    assert_eq!(task.active, "On");
    assert_eq!(task.motiontask, "TRUE");
    assert!(task.is_motion_task());

    load_station(&mut rws);
    rws.reset_pp().unwrap();
    rws.start(Cycle::Once).unwrap();
    assert_eq!(rws.tasks().unwrap()[0].exec, TaskExecState::Started);
    rws.stop(StopMode::Stop).unwrap();
    assert_eq!(rws.tasks().unwrap()[0].exec, TaskExecState::Stopped);
}

/// `GET /rw/rapid/modules?task=`: the system modules, then what was
/// loaded; an unknown task is the controller's refusal, and a name that is
/// no task name is not sent at all.
#[test]
fn modules() {
    let mock = mock();
    let mut rws = rws(&mock);
    let module = |name: &str, kind: ModuleKind| ModuleInfo {
        name: name.to_string(),
        kind,
    };
    assert_eq!(
        rws.modules("T_ROB1").unwrap(),
        [
            module("user", ModuleKind::System),
            module("BASE", ModuleKind::System)
        ]
    );
    load_station(&mut rws);
    assert_eq!(
        rws.modules("T_ROB1").unwrap(),
        [
            module("user", ModuleKind::System),
            module("BASE", ModuleKind::System),
            module("Station", ModuleKind::Program)
        ]
    );
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/rapid/modules?task=T_ROB1 200")
    );

    assert_eq!(
        rws.modules("T_ROB9").unwrap_err().to_string(),
        "The controller refused to list the modules of task T_ROB9 (HTTP 404). Controller says: \
         no task T_ROB9 (mock)"
    );
    let sent = mock.log().len();
    for bad in ["", "T ROB1", "T_ROB1&x=1", "../T_ROB1", "1st"] {
        let text = held_back(rws.modules(bad));
        assert!(text.contains("is not a task name."), "{bad:?}: {text}");
    }
    assert_eq!(mock.log().len(), sent, "a bad name was sent");
}

/// `GET /rw/rapid/tasks/{task}/pcp`: no pointer before one is set, then
/// the module, the routine and the place of the program pointer.
#[test]
fn pointers() {
    let mock = mock();
    let mut rws = rws(&mock);
    assert_eq!(
        rws.pointers("T_ROB1").unwrap(),
        Pointers {
            program: None,
            motion: None,
        }
    );
    load_station(&mut rws);
    rws.reset_pp().unwrap();
    let read = rws.pointers("T_ROB1").unwrap();
    assert_eq!(
        read.program,
        Some(Pointer {
            module: "Station".to_string(),
            routine: "main".to_string(),
            begin: place(3, 5),
            end: place(3, 34),
        })
    );
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/rapid/tasks/T_ROB1/pcp 200")
    );
    assert_eq!(
        rws.pointers("T_ROB9").unwrap_err().to_string(),
        "The controller refused to give the program pointer of task T_ROB9 (HTTP 404). \
         Controller says: no task T_ROB9 (mock)"
    );
}

/// The manual's example document gives the motion pointer's end as
/// `begposition` (the program pointer has `endposition`) and spells the
/// module `modulemame`. The mock sends it so, and the client reads it.
#[test]
fn pointers_motionpointer_begposition() {
    let mock = mock();
    let mut rws = rws(&mock);
    load_station(&mut rws);
    rws.pp_to_routine("T_ROB1", "Station", "other").unwrap();

    // What is on the wire: the motion pointer has no `endposition`.
    let mut raw = Client::new(&mock);
    let wire = doc(&raw.get("/rw/rapid/tasks/T_ROB1/pcp"));
    let motion = wire
        .items
        .iter()
        .find(|item| item.title.as_deref() == Some("motionpointer"))
        .unwrap();
    assert_eq!(motion.span("endposition"), None);
    assert_eq!(motion.span("begposition"), Some("8,10"));
    assert_eq!(motion.span("modulename"), None);
    assert_eq!(motion.span("modulemame"), Some("Station"));

    let read = rws.pointers("T_ROB1").unwrap();
    let want = Pointer {
        module: "Station".to_string(),
        routine: "other".to_string(),
        begin: place(8, 5),
        end: place(8, 10),
    };
    assert_eq!(read.motion, Some(want.clone()));
    assert_eq!(read.program, Some(want));
}

// ---- Files, modules, mastership ----------------------------------------------------------

/// `PUT /fileservice/$home/{file}`: the bytes arrive as they are, and a
/// second upload overwrites the first.
#[test]
fn upload_put() {
    let mock = mock();
    let mut rws = rws(&mock);
    let file = station_file();
    rws.upload(&file, STATION.as_bytes()).unwrap();
    assert_eq!(
        mock.files().get("$home/Station.mod").map(Vec::as_slice),
        Some(STATION.as_bytes())
    );
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("PUT /fileservice/$home/Station.mod 201")
    );
    // ISO Latin-1 bytes and CRLF line ends, as a module file is stored:
    // byte for byte, not as text.
    let latin1: &[u8] = b"MODULE Station\r\n  ! gr\xf6\xdfe \xe9\r\nENDMODULE\r\n";
    rws.upload(&file, latin1).unwrap();
    assert_eq!(
        mock.files().get("$home/Station.mod").map(Vec::as_slice),
        Some(latin1)
    );
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("PUT /fileservice/$home/Station.mod 200")
    );
    assert_eq!(mock.files().len(), 1);

    let sent = mock.log().len();
    assert_eq!(
        held_back(rws.upload(&file, b"")),
        "Not sent: the file Station.mod would be empty."
    );
    assert_eq!(mock.log().len(), sent);
}

/// `POST /rw/rapid/tasks/{task}?action=loadmod` and `...=unloadmod`, under
/// mastership of the rapid domain: the form fields as the manual names
/// them, the module path spelled `$HOME/...`.
#[test]
fn load_and_unload() {
    let mock = mock();
    let mut rws = rws(&mock);
    rws.upload(&station_file(), STATION.as_bytes()).unwrap();
    let unload = "/rw/rapid/tasks/T_ROB1?action=unloadmod";
    {
        let mut guard = rws.mastership(Domain::Rapid).unwrap();
        guard
            .load_module("T_ROB1", "$HOME/Station.mod", true)
            .unwrap();
        assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
        let sent = last_exchange(&mock, LOAD);
        assert_eq!(sent.status, Some(204));
        assert_eq!(
            sent.form,
            [
                pair("modulepath", "$HOME/Station.mod"),
                pair("replace", "true")
            ]
        );
        // Written `$home/...`, it goes out as the page writes a module
        // path all the same.
        guard
            .load_module("T_ROB1", "$home/Station.mod", true)
            .unwrap();
        assert_eq!(
            last_exchange(&mock, LOAD).field("modulepath"),
            Some("$HOME/Station.mod")
        );
        // Without `replace`, a module that is loaded stays.
        let kept = guard
            .load_module("T_ROB1", "$HOME/Station.mod", false)
            .unwrap_err();
        assert_eq!(last_exchange(&mock, LOAD).field("replace"), Some("false"));
        assert_eq!(
            kept.to_string(),
            "The controller refused to load module Station into T_ROB1: SYS_CTRL_E_INVALIDARG \
             (-1073445879): An argument specified by the client is not valid for this type of \
             operation. Controller says: rapid load: module Station is already loaded and \
             replace is not true (mock)"
        );

        guard.unload_module("T_ROB1", "Station").unwrap();
        assert!(mock.loaded("T_ROB1").is_empty());
        let sent = last_exchange(&mock, unload);
        assert_eq!(sent.status, Some(204));
        assert_eq!(sent.form, [pair("module", "Station")]);
        assert_eq!(
            guard
                .unload_module("T_ROB1", "Station")
                .unwrap_err()
                .to_string(),
            "The controller refused to unload module Station from task T_ROB1 (HTTP 404). \
             Controller says: no module Station is loaded (mock)"
        );
        guard.release().unwrap();
    }
    // "Rapid Mastership Required": without it the controller refuses.
    assert_eq!(
        rws.load_module("T_ROB1", "$HOME/Station.mod", true)
            .unwrap_err()
            .to_string(),
        "The controller refused to load module Station into T_ROB1: SYS_CTRL_E_MASTER_REJECT \
         (-1073445859): The user does not have required mastership for the operation. \
         Controller says: this needs mastership of the rapid domain (mock)"
    );
    // A path outside the home folder, or a task that is no name, is not
    // sent.
    let sent = mock.log().len();
    for (task, path) in [
        ("T_ROB1", "$HOME/../Station.mod"),
        ("T_ROB1", "/hd0a/Station.mod"),
        ("T_ROB1", "$HOME/Station.exe"),
        ("T ROB1", "$HOME/Station.mod"),
    ] {
        held_back(rws.load_module(task, path, true));
    }
    held_back(rws.unload_module("T_ROB1", "Sta tion"));
    assert_eq!(mock.log().len(), sent);
}

/// `POST /rw/mastership/{domain}?action=request` and `...=release`: the
/// guard gives the mastership back when it is released, when it goes out
/// of scope, and when an error leaves through `?`.
#[test]
fn mastership_guard_releases_on_drop() {
    let mock = mock();
    let mut rws = rws(&mock);
    {
        let guard = rws.mastership(Domain::Rapid).unwrap();
        assert!(mock.mastership_held("rapid"));
        assert!(!mock.mastership_held("motion"));
        assert_eq!(guard.domain(), Domain::Rapid);
        assert_eq!(mock.log().last().map(String::as_str), Some(TAKE_RAPID));
    }
    assert!(!mock.mastership_held("rapid"));
    assert_eq!(mock.log().last().map(String::as_str), Some(GIVE_RAPID));

    // Released by hand, it is not released a second time at the end.
    let guard = rws.mastership(Domain::Motion).unwrap();
    assert!(mock.mastership_held("motion"));
    guard.release().unwrap();
    assert!(!mock.mastership_held("motion"));
    assert_eq!(
        count(&mock, "POST /rw/mastership/motion?action=release 204"),
        1
    );
    assert_eq!(
        mock.log()
            .iter()
            .filter(|line| line.contains("action=release"))
            .count(),
        2
    );

    // An error on the way out releases too.
    fn fails(rws: &mut Rws) -> Result<(), RwsError> {
        let mut guard = rws.mastership(Domain::Rapid)?;
        guard.unload_module("T_ROB1", "Nothing")?;
        guard.release()
    }
    let error = fails(&mut rws).unwrap_err();
    assert!(
        matches!(error, RwsError::Controller { status: 404, .. }),
        "{error:?}"
    );
    assert!(!mock.mastership_held("rapid"));
    assert_eq!(mock.log().last().map(String::as_str), Some(GIVE_RAPID));

    // All three domains by their names.
    for (domain, word) in [
        (Domain::Cfg, "cfg"),
        (Domain::Motion, "motion"),
        (Domain::Rapid, "rapid"),
    ] {
        let guard = rws.mastership(domain).unwrap();
        assert!(mock.mastership_held(word), "{word}");
        guard.release().unwrap();
        assert!(!mock.mastership_held(word), "{word}");
    }
}

// ---- Remote access in manual mode -----------------------------------------------------------

/// `POST /users/rmmp`, `GET /users/rmmp/poll` with `GET /users/rmmp`, and
/// `POST /users/rmmp?action=cancel`.
#[test]
fn rmmp_request_poll_cancel() {
    let mock = mock_with(|o| {
        o.opmode = "MANR";
        o.rmmp = RmmpScript::NeverAnswer;
    });
    let mut rws = rws(&mock);

    // Nothing asked: the manual's own poll example.
    let nothing = rws.rmmp_poll().unwrap();
    assert_eq!(nothing.access, RemoteAccess::None);
    assert_eq!(nothing.code, Some(NO_SUCH_REQUEST));
    assert_eq!(nothing.status.as_deref(), Some("NO SUCH REQUEST"));
    assert_eq!(nothing.http_status, 200);
    assert_eq!(nothing.privilege, "none");
    assert_eq!(nothing.held_by_me, Some(true));

    rws.rmmp_request(Privilege::Modify).unwrap();
    let asked = last_exchange(&mock, "/users/rmmp");
    assert_eq!(asked.method, "POST");
    // "ACCEPTED(202)".
    assert_eq!(asked.status, Some(202));
    assert_eq!(asked.form, [pair("privilege", "modify")]);

    let from = mock.log().len();
    let pending = rws.rmmp_poll().unwrap();
    assert_eq!(pending.access, RemoteAccess::Pending);
    assert_eq!(pending.privilege, "pending modify");
    // The poll keeps the request alive; the privilege tells how it stands.
    assert_eq!(
        log_from(&mock, from),
        ["GET /users/rmmp/poll 200", "GET /users/rmmp 200"]
    );

    rws.rmmp_cancel().unwrap();
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("POST /users/rmmp?action=cancel 204")
    );
    assert_eq!(rws.rmmp_poll().unwrap().access, RemoteAccess::None);

    rws.rmmp_request(Privilege::Exec).unwrap();
    assert_eq!(
        last_exchange(&mock, "/users/rmmp").form,
        [pair("privilege", "exec")]
    );
    assert_eq!(rws.rmmp_poll().unwrap().access, RemoteAccess::Pending);
    rws.rmmp_cancel().unwrap();
    // With nothing to cancel, the controller says so.
    assert_eq!(
        rws.rmmp_cancel().unwrap_err().to_string(),
        "The controller refused to withdraw the request for remote access in manual mode (HTTP \
         400): SYS_CTRL_E_NO_SUCH_REQUEST (-1073445870): No request active for the given user. \
         Controller says: this client has no request for remote access to cancel (mock)"
    );
}

/// `POST /users`: the four fields, with the session's user and
/// `ulocale=remote`.
#[test]
fn register_remote() {
    let mock = mock();
    let mut rws = rws(&mock);
    rws.register_remote("OpenStation", "Cell 7 & more").unwrap();
    let sent = last_exchange(&mock, "/users");
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.status, Some(201));
    assert_eq!(
        sent.form,
        [
            pair("username", USER),
            pair("application", "OpenStation"),
            pair("location", "Cell 7 & more"),
            pair("ulocale", "remote")
        ]
    );
    let before = mock.log().len();
    let long = "x".repeat(65);
    for (app, location) in [
        ("", "x"),
        ("x", "  "),
        ("x", "a\r\nb"),
        (long.as_str(), "x"),
    ] {
        let text = held_back(rws.register_remote(app, location));
        assert!(text.starts_with("Not sent: the "), "{text}");
    }
    assert_eq!(mock.log().len(), before);
}

/// The whole flow in manual mode, with the person at the FlexPendant
/// saying yes: registered, asked, polled, and the grant read from the
/// privilege of `GET /users/rmmp`; then mastership, the load, the release
/// and the look at the module list. A second module asks nobody again.
///
/// OpenStation mock choice: that mastership in manual mode needs remote
/// access first is the mock's reading of "In manual mode, mastership can be
/// gained after getting RMMP".
#[test]
fn rmmp_granted_via_privilege() {
    let mock = mock_with(|o| {
        o.opmode = "MANR";
        o.rmmp = RmmpScript::GrantAfter(Duration::ZERO);
    });
    let mut rws = rws(&mock);
    let from = mock.log().len();
    load_station(&mut rws);
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
    assert_eq!(
        log_from(&mock, from),
        [
            "GET /rw/rapid/execution 200",
            "PUT /fileservice/$home/Station.mod 201",
            "GET /rw/panel/opmode 200",
            "GET /users/rmmp 200",
            "POST /users 201",
            "POST /users/rmmp 202",
            "GET /users/rmmp/poll 200",
            "GET /users/rmmp 200",
            TAKE_RAPID,
            "POST /rw/rapid/tasks/T_ROB1?action=loadmod 204",
            GIVE_RAPID,
            "GET /rw/rapid/modules?task=T_ROB1 200",
        ]
    );
    assert_eq!(
        last_exchange(&mock, "/users/rmmp").method,
        "GET",
        "the privilege was read last"
    );
    let granted = rws.rmmp_poll().unwrap();
    assert_eq!(granted.access, RemoteAccess::Granted);
    assert_eq!(granted.privilege, "modify");
    assert!(!mock.mastership_held("rapid"));

    // The access is still there: no second question at the FlexPendant.
    let second = RemotePath::home("Second.mod").unwrap();
    let from = mock.log().len();
    rws.upload_and_load(
        &ModuleLoad {
            task: "T_ROB1",
            file: &second,
            module: "Second",
            bytes: b"MODULE Second\nENDMODULE\n",
            unload: &[],
            replace: true,
        },
        &never(),
    )
    .unwrap();
    assert_eq!(mock.loaded("T_ROB1"), ["Station", "Second"]);
    let after = log_from(&mock, from);
    assert!(after.contains(&"GET /users/rmmp 200".to_string()));
    assert!(!after.iter().any(|line| line.starts_with("POST /users")));

    // The controller removes the session, and the access with it. The
    // client signs in again by itself, and the new session registers and
    // asks anew.
    mock.end_sessions();
    let from = mock.log().len();
    load_station(&mut rws);
    let anew = log_from(&mock, from);
    let times = |line: &str| anew.iter().filter(|l| *l == line).count();
    assert_eq!(times("POST /users 201"), 1, "{anew:?}");
    assert_eq!(times("POST /users/rmmp 202"), 1, "{anew:?}");
    assert_eq!(
        anew.last().map(String::as_str),
        Some("GET /rw/rapid/modules?task=T_ROB1 200")
    );
}

/// The person at the FlexPendant says no (or the request runs out): the
/// load ends with a message that says so and carries the poll's own code
/// and text. Nothing is loaded, and no mastership was asked for.
#[test]
fn rmmp_denied_message() {
    let mock = mock_with(|o| {
        o.opmode = "MANR";
        o.rmmp = RmmpScript::DenyAfter(Duration::ZERO);
    });
    let mut rws = rws(&mock);
    let file = station_file();
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "The controller refused remote access in manual mode: it was denied on the FlexPendant, \
         or nobody answered there in time (HTTP 200): SYS_CTRL_E_NO_SUCH_REQUEST (-1073445870): \
         No request active for the given user. Controller says: NO SUCH REQUEST"
    );
    assert!(mock.loaded("T_ROB1").is_empty());
    assert!(
        !mock.log().iter().any(|line| line.contains("mastership")),
        "{:?}",
        mock.log()
    );
    assert_eq!(count(&mock, "POST /users/rmmp 202"), 1);
}

/// The user cancels while OpenStation waits for the FlexPendant: the wait
/// ends at once, the request is withdrawn, and nothing is loaded. A cancel
/// before the start sends nothing at all.
#[test]
fn rmmp_cancelled_by_user() {
    let mock = mock_with(|o| {
        o.opmode = "MANR";
        o.rmmp = RmmpScript::NeverAnswer;
    });
    let mut rws = rws(&mock);
    let file = station_file();
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            eventually("the client waits for the FlexPendant", || {
                count(&mock, "GET /users/rmmp/poll 200") > 0
            });
            cancel.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let error = rws
            .upload_and_load(&station_load(&file), &cancel)
            .unwrap_err();
        assert_eq!(error, RwsError::Cancelled);
        assert_eq!(
            error.to_string(),
            "Cancelled before the controller finished."
        );
        // Not the two minutes it would wait, nor one poll interval more
        // than once.
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "the cancel took {:?}",
            started.elapsed()
        );
    });
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("POST /users/rmmp?action=cancel 204")
    );
    assert_eq!(rws.rmmp_poll().unwrap().access, RemoteAccess::None);
    assert!(mock.loaded("T_ROB1").is_empty());
    assert!(!mock.log().iter().any(|line| line.contains("mastership")));

    let from = mock.log().len();
    assert_eq!(
        rws.upload_and_load(&station_load(&file), &cancel),
        Err(RwsError::Cancelled)
    );
    assert!(log_from(&mock, from).is_empty(), "a cancelled load sent");
}

// ---- Running ---------------------------------------------------------------------------------

/// `POST /rw/rapid/execution?action=resetpp`: "Data Params None"; the
/// pointer is at `main` afterwards. Without a `main` the controller's
/// refusal is the message.
#[test]
fn reset_pp() {
    let mock = mock();
    let mut rws = rws(&mock);
    assert_eq!(
        rws.reset_pp().unwrap_err().to_string(),
        "The controller refused to set the program pointer to main (HTTP 400): \
         SYS_CTRL_E_INVALIDARG (-1073445879): An argument specified by the client is not valid \
         for this type of operation. Controller says: no loaded module has a routine main (mock)"
    );
    load_station(&mut rws);
    let from = mock.log().len();
    rws.reset_pp().unwrap();
    // One request, without mastership: the manual names none for it.
    assert_eq!(
        log_from(&mock, from),
        ["POST /rw/rapid/execution?action=resetpp 204"]
    );
    assert!(last_exchange(&mock, RESET_PP).form.is_empty());
    let pointer = rws.pointers("T_ROB1").unwrap().program.unwrap();
    assert_eq!(
        (pointer.routine.as_str(), pointer.begin),
        ("main", place(3, 5))
    );
}

/// `POST /rw/rapid/tasks/{task}/pcp?action=set-pp-routine`: `module` and
/// `routine`, the two fields the page marks Required, and nothing else.
/// Outside automatic mode the controller's refusal is the message.
#[test]
fn pp_to_routine() {
    let mock = mock();
    let mut rws = rws(&mock);
    load_station(&mut rws);
    rws.pp_to_routine("T_ROB1", "Station", "other").unwrap();
    let sent = last_exchange(&mock, PP_ROUTINE);
    assert_eq!(sent.status, Some(204));
    assert_eq!(
        sent.form,
        [pair("module", "Station"), pair("routine", "other")]
    );
    assert_eq!(
        rws.pointers("T_ROB1").unwrap().program,
        Some(Pointer {
            module: "Station".to_string(),
            routine: "other".to_string(),
            begin: place(8, 5),
            end: place(8, 10),
        })
    );

    // "Controller needs to be in auto mode." (the answer is the mock's
    // choice, R15).
    mock.set_panel("MANR", "motoron");
    assert_eq!(
        rws.pp_to_routine("T_ROB1", "Station", "main")
            .unwrap_err()
            .to_string(),
        "The controller refused to set the program pointer to routine main of module Station \
         (HTTP 403): SYS_CTRL_E_MODE_REJECT (-1073445860): The operation is not allowed in \
         current operation mode. For example, a remote user may not be allowed to perform the \
         operation in manual mode. Controller says: the program pointer can be set to a routine \
         in automatic mode only (mock)"
    );
    let sent = mock.log().len();
    held_back(rws.pp_to_routine("T ROB1", "Station", "main"));
    held_back(rws.pp_to_routine("T_ROB1", "Sta/tion", "main"));
    held_back(rws.pp_to_routine("T_ROB1", "Station", "main()"));
    assert_eq!(mock.log().len(), sent);
}

/// `POST /rw/rapid/execution?action=start`: exactly the six fields the
/// page marks "Required", in its order, with the values OpenStation
/// starts a program with; only the cycle changes.
#[test]
fn start_form_fields_exact() {
    let mock = mock_with(|o| o.run_ms = 5000);
    let mut rws = rws(&mock);
    load_station(&mut rws);
    rws.reset_pp().unwrap();
    for (cycle, word) in [
        (Cycle::Once, "once"),
        (Cycle::Forever, "forever"),
        (Cycle::AsIs, "asis"),
    ] {
        rws.start(cycle).unwrap();
        let sent = last_exchange(&mock, START);
        assert_eq!(sent.method, "POST");
        assert_eq!(sent.status, Some(204));
        assert_eq!(
            sent.form,
            [
                pair("regain", "continue"),
                pair("execmode", "continue"),
                pair("cycle", word),
                pair("condition", "none"),
                pair("stopatbp", "disabled"),
                pair("alltaskbytsp", "false")
            ],
            "{word}"
        );
        assert!(mock.is_running(), "{word}");
        rws.stop(StopMode::Stop).unwrap();
        assert!(!mock.is_running(), "{word}");
    }
    // The motors are off: the controller's refusal, in its words (the
    // answer is the mock's choice, R15).
    mock.set_panel("AUTO", "motoroff");
    assert_eq!(
        rws.start(Cycle::Once).unwrap_err().to_string(),
        "The controller refused to start the program (HTTP 400): SYS_CTRL_E_EXEC_STATE \
         (-1073442809): Operation is illegal in current execution state. Controller says: start \
         needs the motors on (mock)"
    );
}

/// `POST /rw/rapid/execution?action=stop`: each of the four stop modes
/// under its word, with the page's default for `usetsp`.
#[test]
fn stop_modes() {
    let mock = mock_with(|o| o.run_ms = 5000);
    let mut rws = rws(&mock);
    load_station(&mut rws);
    rws.reset_pp().unwrap();
    for (mode, word) in [
        (StopMode::Stop, "stop"),
        (StopMode::Cycle, "cycle"),
        (StopMode::Instruction, "instr"),
        (StopMode::Quick, "qstop"),
    ] {
        rws.start(Cycle::Forever).unwrap();
        assert!(mock.is_running(), "{word}");
        rws.stop(mode).unwrap();
        assert!(!mock.is_running(), "{word}");
        let sent = last_exchange(&mock, STOP);
        assert_eq!(sent.status, Some(204));
        assert_eq!(
            sent.form,
            [pair("stopmode", word), pair("usetsp", "normal")],
            "{word}"
        );
    }
    // A stop with nothing running is fine.
    rws.stop(StopMode::Stop).unwrap();
}

/// `POST /rw/panel/speedratio?action=setspeedratio` and `GET
/// /rw/panel/speedratio`. Over 100 is not sent; outside automatic mode the
/// controller's refusal is the message.
#[test]
fn speed_ratio_set_and_read() {
    let mock = mock();
    let mut rws = rws(&mock);
    let set = "/rw/panel/speedratio?action=setspeedratio";
    for pct in [37, 0, 100] {
        rws.set_speed_ratio(pct).unwrap();
        assert_eq!(mock.speed_ratio(), pct);
        assert_eq!(rws.speed_ratio().unwrap(), pct);
        let sent = last_exchange(&mock, set);
        assert_eq!(sent.status, Some(204));
        assert_eq!(sent.form, [pair("speed-ratio", &pct.to_string())]);
    }
    let sent = mock.log().len();
    assert_eq!(
        held_back(rws.set_speed_ratio(101)),
        "Not sent: 101 is not a speed ratio. The speed ratio is a whole number from 0 to 100."
    );
    assert_eq!(mock.log().len(), sent);

    // "Only supported in auto mode." (the answer is the mock's choice,
    // R15).
    mock.set_panel("MANR", "motoron");
    assert_eq!(
        rws.set_speed_ratio(50).unwrap_err().to_string(),
        "The controller refused to set the speed ratio to 50 % (HTTP 403): \
         SYS_CTRL_E_MODE_REJECT (-1073445860): The operation is not allowed in current \
         operation mode. For example, a remote user may not be allowed to perform the operation \
         in manual mode. Controller says: the speed ratio can be set in automatic mode only \
         (mock)"
    );
    assert_eq!(mock.speed_ratio(), 100);
}

/// `POST /rw/panel/ctrlstate?action=setctrlstate`: `ctrl-state` is
/// `motoroff` or `motoron`.
#[test]
fn motors_on_off() {
    let mock = mock();
    let mut rws = rws(&mock);
    let set = "/rw/panel/ctrlstate?action=setctrlstate";
    rws.set_motors(false).unwrap();
    assert_eq!(rws.ctrl_state().unwrap(), CtrlState::MotorOff);
    let sent = last_exchange(&mock, set);
    assert_eq!(sent.status, Some(204));
    assert_eq!(sent.form, [pair("ctrl-state", "motoroff")]);
    rws.set_motors(true).unwrap();
    assert_eq!(rws.ctrl_state().unwrap(), CtrlState::MotorOn);
    assert_eq!(
        last_exchange(&mock, set).form,
        [pair("ctrl-state", "motoron")]
    );
}

/// The manual names no mastership for resetpp, set-pp-routine and start
/// (R2), so they go out without. When a controller answers "the user does
/// not have required mastership", the client takes mastership of the
/// program, sends the request once more, and gives the mastership back.
///
/// OpenStation mock choice: the refusal is the mock's (a fault made for
/// this test); it shows the client's answer to it, nothing about a
/// controller.
#[test]
fn retry_with_mastership_on_master_reject() {
    let mock = mock_with(|o| o.run_ms = 5000);
    let mut rws = rws(&mock);
    load_station(&mut rws);
    mock.inject(Fault::ExecutionNeedsMastership);

    type Action = fn(&mut Rws) -> Result<(), RwsError>;
    let actions: [(&str, Action); 3] = [
        (RESET_PP, |rws| rws.reset_pp()),
        (PP_ROUTINE, |rws| {
            rws.pp_to_routine("T_ROB1", "Station", "main")
        }),
        (START, |rws| rws.start(Cycle::Once)),
    ];
    for (target, action) in actions {
        let from = mock.log().len();
        action(&mut rws).unwrap();
        assert_eq!(
            log_from(&mock, from),
            [
                format!("POST {target} 403"),
                TAKE_RAPID.to_string(),
                format!("POST {target} 204"),
                GIVE_RAPID.to_string(),
            ],
            "{target}"
        );
        assert!(!mock.mastership_held("rapid"), "{target}");
    }
    assert!(mock.is_running(), "the start did not start");
    rws.stop(StopMode::Stop).unwrap();

    // The request worked the second time and the controller refuses to
    // take the mastership back: the request's own result is reported.
    // (The refused release is a fault of the mock made for this.)
    mock.inject(Fault::RefuseRelease);
    let from = mock.log().len();
    rws.reset_pp().unwrap();
    assert_eq!(
        log_from(&mock, from),
        [
            format!("POST {RESET_PP} 403"),
            TAKE_RAPID.to_string(),
            format!("POST {RESET_PP} 204"),
            KEPT_RAPID.to_string(),
        ]
    );
    assert!(mock.mastership_held("rapid"));
    // Without the fault the mock takes it back, and the rest starts from
    // a client that holds nothing.
    mock.clear_faults();
    rws.mastership(Domain::Rapid).unwrap().release().unwrap();
    assert!(!mock.mastership_held("rapid"));
    mock.inject(Fault::ExecutionNeedsMastership);

    // Someone else holds the mastership: that refusal is the message, and
    // the request is not sent a second time.
    mock.inject(Fault::MastershipHeld);
    let from = mock.log().len();
    assert_eq!(
        rws.reset_pp().unwrap_err().to_string(),
        "The controller refused the mastership request (HTTP 403): SYS_CTRL_E_RESOURCE_HELD \
         (-1073445862): Requested resource is held by someone else. Controller says: mastership \
         is held by another client (mock)"
    );
    assert_eq!(
        log_from(&mock, from),
        [
            "POST /rw/rapid/execution?action=resetpp 403",
            "POST /rw/mastership/rapid?action=request 403"
        ]
    );

    // A refusal for another reason (the wrong mode) is not answered with
    // mastership: one request, and its own message.
    mock.clear_faults();
    mock.set_panel("MANR", "motoron");
    let from = mock.log().len();
    let error = rws.pp_to_routine("T_ROB1", "Station", "main").unwrap_err();
    assert!(
        matches!(
            error,
            RwsError::Controller {
                status: 403,
                code: Some(MODE_REJECT),
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(log_from(&mock, from), [format!("POST {PP_ROUTINE} 403")]);
}

// ---- Signals, event log, motion ----------------------------------------------------------------

/// `GET /rw/iosystem/signals` in pages: `start` and `limit`, and the
/// `rel="next"` link followed until the list ends.
#[test]
fn signals_paged_rel_next() {
    let mock = mock();
    for n in 0..450 {
        mock.add_signal("Virtual1", "Board2", &format!("sig{n:03}"), "DI", "0");
    }
    let mut rws = rws(&mock);

    let page = rws.signals(0, 3).unwrap();
    assert_eq!(
        page.signals
            .iter()
            .map(|s| s.path.as_str())
            .collect::<Vec<_>>(),
        [
            "Virtual1/Board1/do1",
            "Virtual1/Board1/di1",
            "Virtual1/Board2/sig000"
        ]
    );
    assert_eq!(page.next, Some(PageRef { start: 3, limit: 3 }));
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/iosystem/signals?start=0&limit=3 200")
    );
    let second = rws.signals(3, 3).unwrap();
    assert_eq!(second.signals[0].name, "sig001");
    assert_eq!(second.next, Some(PageRef { start: 6, limit: 3 }));
    let last = rws.signals(450, 200).unwrap();
    assert_eq!(last.signals.len(), 2);
    assert_eq!(last.next, None);

    // The whole list: the first page as the controller cuts it (200 on
    // the mock), then each next link.
    let from = mock.log().len();
    let all = rws.all_signals().unwrap();
    assert_eq!(all.len(), 452);
    assert_eq!(
        all[0],
        Signal {
            path: "Virtual1/Board1/do1".to_string(),
            name: "do1".to_string(),
            kind: SignalKind::Do,
            lvalue: "0".to_string(),
            lstate: Some("not simulated".to_string()),
            pvalue: None,
            quality: None,
        }
    );
    assert_eq!(all[1].kind, SignalKind::Di);
    assert_eq!(all[451].name, "sig449");
    let names: std::collections::BTreeSet<&str> = all.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(names.len(), 452, "a signal came twice");
    assert_eq!(
        log_from(&mock, from),
        [
            "GET /rw/iosystem/signals 200",
            "GET /rw/iosystem/signals?start=200&limit=200 200",
            "GET /rw/iosystem/signals?start=400&limit=200 200"
        ]
    );

    let sent = mock.log().len();
    assert_eq!(
        held_back(rws.signals(0, 0)),
        "Not sent: a page of the signal list has at least one signal."
    );
    assert_eq!(mock.log().len(), sent);
}

/// `POST /rw/iosystem/signals/{network}/{device}/{signal}?action=set`
/// with `lvalue` and nothing else, and `GET` of the same signal.
#[test]
fn set_signal_lvalue() {
    let mock = mock();
    mock.add_signal("Virtual1", "Board1", "ao1", "AO", "0");
    let mut rws = rws(&mock);
    let do1 = SignalPath::parse("Virtual1/Board1/do1").unwrap();
    rws.set_signal(&do1, "1").unwrap();
    assert_eq!(mock.signal("Virtual1/Board1/do1").as_deref(), Some("1"));
    let sent = last_exchange(&mock, "/rw/iosystem/signals/Virtual1/Board1/do1?action=set");
    assert_eq!(sent.status, Some(204));
    assert_eq!(sent.form, [pair("lvalue", "1")]);
    assert_eq!(
        rws.signal(&do1).unwrap(),
        Signal {
            path: "Virtual1/Board1/do1".to_string(),
            name: "do1".to_string(),
            kind: SignalKind::Do,
            lvalue: "1".to_string(),
            lstate: Some("not simulated".to_string()),
            pvalue: Some("1".to_string()),
            quality: Some("1".to_string()),
        }
    );
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/iosystem/signals/Virtual1/Board1/do1 200")
    );
    let ao1 = SignalPath::new("Virtual1", "Board1", "ao1").unwrap();
    rws.set_signal(&ao1, "2.5").unwrap();
    assert_eq!(rws.signal(&ao1).unwrap().lvalue, "2.5");
    assert_eq!(rws.signal(&ao1).unwrap().kind, SignalKind::Ao);

    // What is not a number is not sent.
    let before = mock.log().len();
    for bad in ["", "on", "1 ", "1&mode=pulse", "NaN", "0x1"] {
        let text = held_back(rws.set_signal(&do1, bad));
        assert!(text.contains("is not a signal value."), "{bad:?}: {text}");
    }
    assert_eq!(mock.log().len(), before);
    // A number the signal cannot take, and a signal that does not exist,
    // are the controller's refusals ("a request of a non-existing
    // IO-signal will return the HTTP error 400").
    assert_eq!(
        rws.set_signal(&do1, "2").unwrap_err().to_string(),
        "The controller refused to set signal Virtual1/Board1/do1 to 2 (HTTP 400): \
         SYS_CTRL_E_INVALIDARG (-1073445879): An argument specified by the client is not valid \
         for this type of operation. Controller says: 2 is not a value of signal \
         Virtual1/Board1/do1 (mock)"
    );
    let nowhere = SignalPath::parse("Virtual1/Board1/nope").unwrap();
    assert_eq!(
        rws.signal(&nowhere).unwrap_err().to_string(),
        "The controller refused to read signal Virtual1/Board1/nope (HTTP 400): \
         SYS_CTRL_E_INVALIDARG (-1073445879): An argument specified by the client is not valid \
         for this type of operation. Controller says: no signal Virtual1/Board1/nope (mock)"
    );
}

/// `GET /rw/elog/{domain}`: the messages oldest first, only the newer
/// ones with `since`, and the texts with a language.
#[test]
fn elog_since() {
    let mock = mock();
    let row = |msgtype: u8, code: u32, title: &str| ElogRow {
        msgtype,
        code,
        src_name: "MC0".to_string(),
        tstamp: format!("2026-01-01 T 10:00:0{msgtype}"),
        title: title.to_string(),
        desc: format!("{title}, described"),
    };
    mock.push_elog(0, row(1, 10010, "Motors off"));
    mock.push_elog(0, row(2, 10011, "Motors on"));
    mock.push_elog(0, row(3, 10125, "Program stopped"));
    mock.push_elog(1, row(1, 20000, "Another domain"));
    let mut rws = rws(&mock);

    // The mock lists the newest first, as the manual's example does; the
    // client hands them back in the order they happened.
    let all = rws.elog(0, None, None).unwrap();
    assert_eq!(all.iter().map(|m| m.seq).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(
        all.iter().map(|m| m.kind.clone()).collect::<Vec<_>>(),
        [ElogKind::StateChange, ElogKind::Warning, ElogKind::Error]
    );
    assert_eq!(all[2].code, Some(10125));
    assert_eq!(all[2].src_name.as_deref(), Some("MC0"));
    assert_eq!(all[2].tstamp.as_deref(), Some("2026-01-01 T 10:00:03"));
    // "only when lang parameter is provided".
    assert_eq!(all[2].title, None);
    assert_eq!(all[2].desc, None);
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/elog/0 200")
    );

    let newer = rws.elog(0, Some(2), Some("en")).unwrap();
    assert_eq!(newer.len(), 1);
    assert_eq!(newer[0].seq, 3);
    assert_eq!(newer[0].title.as_deref(), Some("Program stopped"));
    assert_eq!(newer[0].desc.as_deref(), Some("Program stopped, described"));
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/elog/0?lang=en&elogseqnum=2 200")
    );
    assert!(rws.elog(0, Some(3), None).unwrap().is_empty());
    let other = rws.elog(1, None, None).unwrap();
    assert_eq!(
        other.iter().map(|m| m.code).collect::<Vec<_>>(),
        [Some(20000)]
    );
    assert!(rws.elog(7, None, None).unwrap().is_empty());

    let sent = mock.log().len();
    for bad in ["", "e", "en&x=1", "e n", "english-language"] {
        let text = held_back(rws.elog(0, None, Some(bad)));
        assert!(
            text.contains("is not a language of the event log."),
            "{text}"
        );
    }
    assert_eq!(mock.log().len(), sent);
}

/// `GET /rw/motionsystem/mechunits/{mechunit}/jointtarget`: the six robot
/// axes.
#[test]
fn joints() {
    let mock = mock();
    let mut rws = rws(&mock);
    assert_eq!(rws.joints("ROB_1").unwrap(), [0.0; 6]);
    let pose = [10.5, -20.25, 30.0, 0.0, 45.125, -90.0];
    mock.set_joints(pose);
    assert_eq!(rws.joints("ROB_1").unwrap(), pose);
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/motionsystem/mechunits/ROB_1/jointtarget 200")
    );
    let sent = mock.log().len();
    let text = held_back(rws.joints("ROB 1/../x"));
    assert!(text.contains("is not a mechanical unit name."), "{text}");
    assert_eq!(mock.log().len(), sent);
}

/// `GET /rw/motionsystem/mechunits/{mechunit}/baseframe`: `x y z q1 q2 q3
/// q4`.
#[test]
fn base_frame() {
    let mock = mock();
    let mut rws = rws(&mock);
    assert_eq!(
        rws.base_frame("ROB_1").unwrap(),
        BaseFrame {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            q1: 1.0,
            q2: 0.0,
            q3: 0.0,
            q4: 0.0,
        }
    );
    mock.set_base_frame([1250.0, -300.5, 12.25, 0.5, 0.5, -0.5, 0.5]);
    assert_eq!(
        rws.base_frame("ROB_1").unwrap(),
        BaseFrame {
            x: 1250.0,
            y: -300.5,
            z: 12.25,
            q1: 0.5,
            q2: 0.5,
            q3: -0.5,
            q4: 0.5,
        }
    );
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /rw/motionsystem/mechunits/ROB_1/baseframe 200")
    );
    held_back(rws.base_frame(""));
}

// ---- Subscriptions ------------------------------------------------------------------------------

/// `POST /subscription` and `DELETE /subscription/{group}`: the body as
/// the manual writes it, the group, the path of the WebSocket, and the
/// values at the time. The WebSocket opens with the session's cookies and
/// carries events the client's decoder reads.
#[test]
fn subscribe_and_unsubscribe() {
    let mock = mock();
    let mut rws = rws(&mock);
    let medium = |resource: &str| (resource.to_string(), Priority::Medium);
    let resources = vec![
        medium("/rw/rapid/execution;ctrlexecstate"),
        medium("/rw/panel/ctrlstate"),
        medium("/rw/panel/opmode"),
        medium("/rw/panel/speedratio"),
        medium("/rw/rapid/tasks/T_ROB1/pcp;programpointerchange"),
        (
            "/rw/iosystem/signals/Virtual1/Board1/do1;state".to_string(),
            Priority::High,
        ),
    ];
    let subscription = rws.subscribe(&resources).unwrap();
    assert_eq!(subscription.group, "1");
    // The mock's Location is ws://127.0.0.1:<port>/poll/1; only its path
    // is kept.
    assert_eq!(subscription.ws_path, "/poll/1");
    // The pointer is not among the first values: it is not set.
    assert_eq!(
        subscription.initial,
        [
            EventKind::Exec(ExecState::Stopped),
            EventKind::Ctrl(CtrlState::MotorOn),
            EventKind::OpMode(OpMode::Auto),
            EventKind::Speed(100),
            EventKind::Signal {
                path: "Virtual1/Board1/do1".to_string(),
                lvalue: "0".to_string(),
            },
        ]
    );
    let sent = last_exchange(&mock, "/subscription");
    assert_eq!(sent.status, Some(201));
    assert_eq!(
        sent.form[..6],
        [
            pair("resources", "1"),
            pair("1", "/rw/rapid/execution;ctrlexecstate"),
            pair("1-p", "1"),
            pair("resources", "2"),
            pair("2", "/rw/panel/ctrlstate"),
            pair("2-p", "1"),
        ]
    );
    assert_eq!(
        sent.form[15..],
        [
            pair("resources", "6"),
            pair("6", "/rw/iosystem/signals/Virtual1/Board1/do1;state"),
            pair("6-p", "2"),
        ]
    );

    let cookies = rws.session().cookies().header().unwrap();
    let location = format!("ws://{}{}", mock.addr(), subscription.ws_path);
    let mut ws = Ws::open(&mock, &location, &cookies);
    let next_events = |ws: &mut Ws| match ws.next(WAIT) {
        Got::Text(text) => decode_events(text.as_bytes()).unwrap(),
        other => panic!("no event came: {other:?}"),
    };
    // "On subscription an empty initial event will be generated": it is
    // no event for OpenStation.
    assert!(next_events(&mut ws).is_empty());
    rws.set_speed_ratio(40).unwrap();
    assert_eq!(next_events(&mut ws), [EventKind::Speed(40)]);
    mock.set_panel("MANR", "motoroff");
    assert_eq!(next_events(&mut ws), [EventKind::OpMode(OpMode::ManR)]);
    assert_eq!(next_events(&mut ws), [EventKind::Ctrl(CtrlState::MotorOff)]);

    rws.unsubscribe(&subscription.group).unwrap();
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("DELETE /subscription/1 200")
    );
    assert_eq!(ws.next(WAIT), Got::Close(1000));
    assert_eq!(
        rws.unsubscribe("1").unwrap_err().to_string(),
        "The controller refused to end the subscription (HTTP 404). Controller says: no \
         subscription group 1 (mock)"
    );

    // A high priority where the manual allows none is the controller's
    // refusal.
    assert_eq!(
        rws.subscribe(&[("/rw/panel/opmode".to_string(), Priority::High)])
            .unwrap_err()
            .to_string(),
        "The controller refused the subscription to its events (HTTP 400): \
         SYS_CTRL_E_INVALIDARG (-1073445879): An argument specified by the client is not valid \
         for this type of operation. Controller says: /rw/panel/opmode takes priority 0 or 1 \
         only (mock)"
    );
    // What is not sent: no resource, more than 64 of high priority, a
    // resource that is no path, a group id that is none.
    let before = mock.log().len();
    held_back(rws.subscribe(&[]));
    let many: Vec<(String, Priority)> = (0..65)
        .map(|n| {
            (
                format!("/rw/iosystem/signals/V/B/s{n};state"),
                Priority::High,
            )
        })
        .collect();
    assert_eq!(
        held_back(rws.subscribe(&many)),
        "Not sent: 65 resources of high priority are more than the 64 Robot Web Services takes \
         in one subscription."
    );
    held_back(rws.subscribe(&[("rw/panel/opmode".to_string(), Priority::Low)]));
    held_back(rws.subscribe(&[("/rw/panel/op mode".to_string(), Priority::Low)]));
    held_back(rws.unsubscribe("1/../2"));
    held_back(rws.unsubscribe(""));
    assert_eq!(mock.log().len(), before);
}

/// The manual's page of the program pointer event calls its class
/// `rap-pp-ev` in the example and `rap-pcp-ev` in its list of resources:
/// both are read. The mock's own event, over a WebSocket, reads the same.
#[test]
fn pp_event_both_class_names() {
    let event = |class: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><html \
             xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>Event</title><base \
             href=\"http://localhost/\"/></head><body><div class=\"state\"><a \
             href=\"subscription/4\" rel=\"group\"/><ul><li class=\"{class}\" title=\"pp\"><a \
             href=\"/rw/rapid/tasks/T_ROB1/pcp;programpointerchange\" rel=\"self\"/><span \
             class=\"module-name\">MainModule</span><span \
             class=\"routine-name\">routine1</span><span class=\"BegPosLine\">3</span><span \
             class=\"BegPosCol\">3</span><span class=\"EndPosLine\">3</span><span \
             class=\"EndPosCol\">122</span></li></ul></div></body></html>"
        )
    };
    let want = EventKind::ProgramPointer(Pointer {
        module: "MainModule".to_string(),
        routine: "routine1".to_string(),
        begin: place(3, 3),
        end: place(3, 122),
    });
    for class in ["rap-pp-ev", "rap-pcp-ev"] {
        assert_eq!(
            decode_events(event(class).as_bytes()).unwrap(),
            std::slice::from_ref(&want),
            "{class}"
        );
    }
    // Another class is not a pointer event.
    assert!(
        decode_events(event("rap-pointer-ev").as_bytes())
            .unwrap()
            .is_empty()
    );

    let mock = mock();
    let mut rws = rws(&mock);
    load_station(&mut rws);
    let subscription = rws
        .subscribe(&[(
            "/rw/rapid/tasks/T_ROB1/pcp;programpointerchange".to_string(),
            Priority::Medium,
        )])
        .unwrap();
    assert!(subscription.initial.is_empty());
    let cookies = rws.session().cookies().header().unwrap();
    let location = format!("ws://{}{}", mock.addr(), subscription.ws_path);
    let mut ws = Ws::open(&mock, &location, &cookies);
    rws.reset_pp().unwrap();
    let mut seen = Vec::new();
    while seen.is_empty() {
        match ws.next(WAIT) {
            Got::Text(text) => seen = decode_events(text.as_bytes()).unwrap(),
            other => panic!("no pointer event came: {other:?}"),
        }
    }
    assert_eq!(
        seen,
        [EventKind::ProgramPointer(Pointer {
            module: "Station".to_string(),
            routine: "main".to_string(),
            begin: place(3, 5),
            end: place(3, 34),
        })]
    );
}

// ---- The session ---------------------------------------------------------------------------------

/// `GET /logout`: the session is gone from the controller.
#[test]
fn logout_ends_session() {
    let mock = mock();
    let rws = rws(&mock);
    assert_eq!(mock.sessions(), 1);
    rws.logout().unwrap();
    assert_eq!(
        mock.log().last().map(String::as_str),
        Some("GET /logout 204")
    );
    assert_eq!(mock.sessions(), 0);
}

/// A 503 in a running session: the cookies are dropped, the client signs
/// in again, once, and the request is repeated (R19). A second 503 is "no
/// free session", and it is not tried a third time.
///
/// OpenStation mock choice: 503 for the cookies of a session the mock has
/// ended is the mock's answer; it shows the client's handling of a 503,
/// nothing about a controller.
#[test]
fn relogin_once_on_503_then_session_limit() {
    let mock = mock();
    let mut rws = rws(&mock);
    mock.end_sessions();
    assert_eq!(mock.sessions(), 0);

    let from = mock.log().len();
    assert_eq!(rws.execution().unwrap().state, ExecState::Stopped);
    assert_eq!(
        log_from(&mock, from),
        [
            "GET /rw/rapid/execution 503",
            "GET /rw/rapid/execution 401",
            "GET /rw/rapid/execution 200"
        ]
    );
    assert_eq!(mock.sessions(), 1);
    // The new session carries on by its cookies alone.
    let from = mock.log().len();
    rws.execution().unwrap();
    assert_eq!(log_from(&mock, from), ["GET /rw/rapid/execution 200"]);

    mock.inject(Fault::SessionsFull);
    let from = mock.log().len();
    let error = rws.execution().unwrap_err();
    assert_eq!(
        error,
        RwsError::SessionLimit {
            addr: address(&mock)
        }
    );
    assert_eq!(
        error.to_string(),
        "The controller has no free Robot Web Services session (HTTP 503). Close other RWS \
         clients or wait 5 minutes for idle sessions to end."
    );
    assert_eq!(
        log_from(&mock, from),
        ["GET /rw/rapid/execution 503", "GET /rw/rapid/execution 503"]
    );
    // When the controller has room again, the next request signs in by
    // itself.
    mock.clear_faults();
    assert_eq!(rws.execution().unwrap().state, ExecState::Stopped);
}

/// A return code that is not in OpenStation's table is asked for at `GET
/// /rw/retcode?code=`, once, and its description goes into the message.
///
/// The shape of that answer is OpenStation's guess (the manual prints
/// none), and the mock answers in the guessed shape: this shows that the
/// client asks once and keeps the answer, nothing about a controller.
#[test]
fn retcode_lookup_for_unknown_code() {
    const ODD: i64 = -1_073_436_000;
    const ODDER: i64 = -1_073_436_001;
    let mock = mock();
    mock.add_retcode(
        ODD,
        "SYS_CTRL_E_MOCK_ONLY",
        "The module file could not be opened (mock).",
    );
    let mut rws = rws(&mock);
    rws.upload(&station_file(), STATION.as_bytes()).unwrap();
    let mut guard = rws.mastership(Domain::Rapid).unwrap();
    let refuse = |code: i64| {
        mock.clear_faults();
        mock.inject(Fault::RefuseLoad {
            code,
            msg: "rapid load: refused (mock)".to_string(),
        });
    };
    let refused_load = "POST /rw/rapid/tasks/T_ROB1?action=loadmod 400";

    refuse(ODD);
    let from = mock.log().len();
    let error = guard
        .load_module("T_ROB1", "$HOME/Station.mod", true)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "The controller refused to load module Station into T_ROB1: code -1073436000: The \
         module file could not be opened (mock). Controller says: rapid load: refused (mock)"
    );
    assert_eq!(
        log_from(&mock, from),
        [refused_load, "GET /rw/retcode?code=-1073436000 200"]
    );
    // The same code again: the description is remembered, not asked for.
    let from = mock.log().len();
    let again = guard
        .load_module("T_ROB1", "$HOME/Station.mod", true)
        .unwrap_err();
    assert_eq!(again, error);
    assert_eq!(log_from(&mock, from), [refused_load]);

    // A code of the built-in table is never asked for.
    refuse(RAPID_SYNTAX_ERROR);
    let from = mock.log().len();
    guard
        .load_module("T_ROB1", "$HOME/Station.mod", true)
        .unwrap_err();
    assert_eq!(log_from(&mock, from), [refused_load]);

    // A code the controller cannot describe either: the message goes
    // without, and that too is asked only once.
    refuse(ODDER);
    let from = mock.log().len();
    let bare = guard
        .load_module("T_ROB1", "$HOME/Station.mod", true)
        .unwrap_err();
    assert_eq!(
        bare.to_string(),
        "The controller refused to load module Station into T_ROB1: code -1073436001. \
         Controller says: rapid load: refused (mock)"
    );
    assert_eq!(
        log_from(&mock, from),
        [refused_load, "GET /rw/retcode?code=-1073436001 400"]
    );
    let from = mock.log().len();
    guard
        .load_module("T_ROB1", "$HOME/Station.mod", true)
        .unwrap_err();
    assert_eq!(log_from(&mock, from), [refused_load]);
}

/// A load that the controller answers 204 and does not do (R17): the
/// module list is looked at afterwards, and a module that is not there is
/// reported. The name is compared without regard to case.
///
/// OpenStation mock choice: the lost load is a fault of the mock made for
/// this test.
#[test]
fn load_verifies_module_listed() {
    let mock = mock();
    let mut rws = rws(&mock);
    let file = station_file();
    mock.inject(Fault::LoadDropsModule);
    let from = mock.log().len();
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Unexpected answer from the controller: it took module Station for task T_ROB1 without \
         an error, but its module list does not show Station afterwards. Look at the \
         controller's event log for what went wrong with the module."
    );
    assert_eq!(
        log_from(&mock, from)[3..],
        [
            TAKE_RAPID,
            "POST /rw/rapid/tasks/T_ROB1?action=loadmod 204",
            GIVE_RAPID,
            "GET /rw/rapid/modules?task=T_ROB1 200"
        ]
    );
    assert!(!mock.mastership_held("rapid"));

    mock.clear_faults();
    // The module is `Station` in the file and in the list.
    let shouted = ModuleLoad {
        module: "STATION",
        ..station_load(&file)
    };
    rws.upload_and_load(&shouted, &never()).unwrap();
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
    // A name the file does not hold is not in the list either.
    let misnamed = ModuleLoad {
        module: "Elsewhere",
        ..station_load(&file)
    };
    let error = rws.upload_and_load(&misnamed, &never()).unwrap_err();
    assert!(
        matches!(&error, RwsError::Protocol(text) if text.contains("does not show Elsewhere")),
        "{error:?}"
    );
}

/// A refused load, or a refused unload before it, gives the mastership
/// back: the release is the last request, and nothing stays locked. And
/// the other way round: a release the controller refuses changes nothing
/// about what is reported of the load.
#[test]
fn mastership_released_on_load_error() {
    let mock = mock_with(|o| o.run_ms = 5000);
    let mut rws = rws(&mock);
    let file = station_file();
    mock.inject(Fault::RefuseLoad {
        code: RAPID_SYNTAX_ERROR,
        msg: "rapid load: syntax error in module (mock)".to_string(),
    });
    let from = mock.log().len();
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert!(
        matches!(error, RwsError::Controller { status: 400, .. }),
        "{error:?}"
    );
    assert_eq!(
        log_from(&mock, from),
        [
            "GET /rw/rapid/execution 200",
            "PUT /fileservice/$home/Station.mod 201",
            "GET /rw/panel/opmode 200",
            TAKE_RAPID,
            "POST /rw/rapid/tasks/T_ROB1?action=loadmod 400",
            GIVE_RAPID,
        ]
    );
    assert!(!mock.mastership_held("rapid"));
    assert!(mock.loaded("T_ROB1").is_empty());

    // An unload that fails stops the walk before the load, and releases.
    mock.clear_faults();
    let unload = ["Missing".to_string()];
    let with_unload = ModuleLoad {
        unload: &unload,
        ..station_load(&file)
    };
    let from = mock.log().len();
    let error = rws.upload_and_load(&with_unload, &never()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "The controller refused to unload module Missing from task T_ROB1 (HTTP 404). \
         Controller says: no module Missing is loaded (mock)"
    );
    assert_eq!(
        log_from(&mock, from)[3..],
        [
            TAKE_RAPID,
            "POST /rw/rapid/tasks/T_ROB1?action=unloadmod 404",
            GIVE_RAPID
        ]
    );
    assert!(!mock.mastership_held("rapid"));

    // With the module to unload in place, the same call unloads, loads
    // and releases.
    load_station(&mut rws);
    let unload = ["Station".to_string()];
    let swap = ModuleLoad {
        unload: &unload,
        replace: false,
        ..station_load(&file)
    };
    let from = mock.log().len();
    rws.upload_and_load(&swap, &never()).unwrap();
    assert_eq!(
        log_from(&mock, from)[3..],
        [
            TAKE_RAPID,
            "POST /rw/rapid/tasks/T_ROB1?action=unloadmod 204",
            "POST /rw/rapid/tasks/T_ROB1?action=loadmod 204",
            GIVE_RAPID,
            "GET /rw/rapid/modules?task=T_ROB1 200"
        ]
    );
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);

    // `replace` goes out as the caller gives it. Without it, and without
    // unloading first, a module that is loaded is the controller's to
    // refuse, and the mastership is given back all the same.
    let keep = ModuleLoad {
        replace: false,
        ..station_load(&file)
    };
    let from = mock.log().len();
    let error = rws.upload_and_load(&keep, &never()).unwrap_err();
    assert_eq!(last_exchange(&mock, LOAD).field("replace"), Some("false"));
    assert_eq!(
        error.to_string(),
        "The controller refused to load module Station into T_ROB1: SYS_CTRL_E_INVALIDARG \
         (-1073445879): An argument specified by the client is not valid for this type of \
         operation. Controller says: rapid load: module Station is already loaded and replace is \
         not true (mock)"
    );
    assert_eq!(
        log_from(&mock, from)[3..],
        [
            TAKE_RAPID,
            "POST /rw/rapid/tasks/T_ROB1?action=loadmod 400",
            GIVE_RAPID
        ]
    );
    rws.upload_and_load(&station_load(&file), &never()).unwrap();
    assert_eq!(last_exchange(&mock, LOAD).field("replace"), Some("true"));

    // A controller that refuses to take the mastership back after a load
    // that worked: the module is loaded and listed, and that is what is
    // reported. An error here would make a caller send the module again.
    //
    // OpenStation mock choice: the refused release is a fault of the mock
    // made for this test.
    mock.inject(Fault::RefuseRelease);
    let from = mock.log().len();
    rws.upload_and_load(&station_load(&file), &never()).unwrap();
    assert_eq!(
        log_from(&mock, from)[3..],
        [
            TAKE_RAPID,
            "POST /rw/rapid/tasks/T_ROB1?action=loadmod 204",
            KEPT_RAPID,
            "GET /rw/rapid/modules?task=T_ROB1 200"
        ]
    );
    assert_eq!(mock.loaded("T_ROB1"), ["Station"]);
    assert!(mock.mastership_held("rapid"));
    // A load that is refused keeps its own error, not the release's.
    mock.inject(Fault::RefuseLoad {
        code: RAPID_SYNTAX_ERROR,
        msg: "rapid load: syntax error in module (mock)".to_string(),
    });
    let from = mock.log().len();
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert!(
        matches!(
            error,
            RwsError::Controller {
                status: 400,
                code: Some(RAPID_SYNTAX_ERROR),
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        log_from(&mock, from)[3..],
        [
            TAKE_RAPID,
            "POST /rw/rapid/tasks/T_ROB1?action=loadmod 400",
            KEPT_RAPID
        ]
    );
    // Once the mock takes it back again, the next load leaves nothing
    // held. (That a second request by the holder is accepted is the
    // mock's behaviour.)
    mock.clear_faults();
    load_station(&mut rws);
    assert!(!mock.mastership_held("rapid"));

    // While a program runs, nothing is sent to the controller's files.
    rws.reset_pp().unwrap();
    rws.start(Cycle::Forever).unwrap();
    let from = mock.log().len();
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Refused: a program is running on the controller. Stop it first, then try again."
    );
    assert_eq!(log_from(&mock, from), ["GET /rw/rapid/execution 200"]);
    rws.stop(StopMode::Stop).unwrap();
}

// ---- Failures, each with the message a person gets ------------------------------------------------

/// A wrong password: tried once, not in a loop, and the message says what
/// to check. No session is left on the controller.
#[test]
fn bad_password_message() {
    let mock = mock();
    let wrong = Config::new(address(&mock), USER, Secret::new("planted-wrong-password"));
    let error = try_connect(&mock, wrong).unwrap_err();
    assert_eq!(
        error,
        RwsError::Auth {
            addr: address(&mock)
        }
    );
    assert_eq!(
        error.to_string(),
        format!(
            "The controller at 127.0.0.1:{} refused the user name or password (HTTP 401). Check \
             the user and password in the controller's user list (UAS) and connect again.",
            mock.port()
        )
    );
    assert_eq!(
        mock.log(),
        ["GET /ctrl/identity 401", "GET /ctrl/identity 401"]
    );
    assert_eq!(mock.sessions(), 0);
    assert!(!format!("{error:?} {error}").contains("planted-wrong-password"));

    // The right password, and a controller that takes none.
    mock.inject(Fault::BadPassword);
    assert_eq!(
        try_connect(&mock, config(&mock)).unwrap_err(),
        RwsError::Auth {
            addr: address(&mock)
        }
    );
    assert_eq!(mock.log().len(), 4);
    // An unknown user is the same refusal.
    mock.clear_faults();
    let stranger = Config::new(address(&mock), "Nobody", Secret::new(PASSWORD));
    assert!(matches!(
        try_connect(&mock, stranger),
        Err(RwsError::Auth { .. })
    ));
}

/// A controller that takes a request and says nothing: the wait ends
/// after the client's own time (300 ms here), and the message names the
/// time and what was being done. A connect that fails this way leaves no
/// session behind.
#[test]
fn silent_controller_times_out_message() {
    let quick = Duration::from_millis(300);
    let mock = mock();
    mock.inject(Fault::Silent {
        path_prefix: "/rw/system".to_string(),
    });
    let started = Instant::now();
    let error = try_connect(&mock, config(&mock).with_timeout(quick)).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "The controller at 127.0.0.1:{} did not answer within 300 ms while reading the \
             RobotWare version. Check the address, the cable and that the controller is on, \
             then try again.",
            mock.port()
        )
    );
    assert!(started.elapsed() >= quick, "gave up early");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "waited {:?}",
        started.elapsed()
    );
    // The failed connect's logout is sent before `try_connect` returns,
    // but on a slow machine the client's own 300 ms can pass before the
    // mock has handled it (CI run 51676050905, macOS): the client gives up
    // waiting for the answer, and the request still arrives.
    eventually("the failed connect's logout reaches the mock", || {
        mock.log().len() >= 4
    });
    let log = mock.log();
    assert_eq!(
        log[2..],
        ["GET /rw/system no answer", "GET /logout 204"],
        "{log:?}"
    );
    assert_eq!(mock.sessions(), 0);

    // The same inside a running session, which goes on afterwards.
    mock.clear_faults();
    let (mut rws, _) = try_connect(&mock, config(&mock).with_timeout(quick)).unwrap();
    assert_eq!(rws.timeout(), quick);
    mock.inject(Fault::Silent {
        path_prefix: "/rw/rapid/execution".to_string(),
    });
    let error = rws.execution().unwrap_err();
    assert_eq!(
        error,
        RwsError::Timeout {
            addr: address(&mock),
            doing: "reading the execution state",
            after: quick,
        }
    );
    assert_eq!(
        error.to_string(),
        format!(
            "The controller at 127.0.0.1:{} did not answer within 300 ms while reading the \
             execution state. Check the address, the cable and that the controller is on, then \
             try again.",
            mock.port()
        )
    );
    mock.clear_faults();
    assert_eq!(rws.ctrl_state().unwrap(), CtrlState::MotorOn);
    assert_eq!(rws.execution().unwrap().state, ExecState::Stopped);
}

/// A refused upload: the message names the file and carries the
/// controller's own text. In the whole flow nothing follows the refusal.
#[test]
fn refused_upload_message_has_controller_text() {
    let mock = mock();
    let mut rws = rws(&mock);
    let file = station_file();
    mock.inject(Fault::RefuseUpload {
        status: 403,
        code: INVALIDARG,
        msg: "fileservice: write failed (mock)".to_string(),
    });
    let want = "The controller refused the file Station.mod (HTTP 403, SYS_CTRL_E_INVALIDARG \
                (-1073445879)). Controller says: fileservice: write failed (mock)";
    assert_eq!(
        rws.upload(&file, STATION.as_bytes())
            .unwrap_err()
            .to_string(),
        want
    );
    assert!(mock.files().is_empty());

    let from = mock.log().len();
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert_eq!(error.to_string(), want);
    assert_eq!(
        log_from(&mock, from),
        [
            "GET /rw/rapid/execution 200",
            "PUT /fileservice/$home/Station.mod 403"
        ]
    );
}

/// A refused load: the message has the module, the task, the return
/// code's name and number, its description, and the controller's own
/// text.
#[test]
fn refused_load_message_has_name_code_description_msg() {
    let mock = mock();
    let mut rws = rws(&mock);
    let file = station_file();
    mock.inject(Fault::RefuseLoad {
        code: RAPID_SYNTAX_ERROR,
        msg: "rapid load: syntax error in module (mock)".to_string(),
    });
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "The controller refused to load module Station into T_ROB1: \
         SYS_CTRL_E_RAPID_SYNTAX_ERROR (-1073442803): Operation not allowed due to syntax \
         error(s). Controller says: rapid load: syntax error in module (mock)"
    );
    let RwsError::Controller {
        status,
        path,
        doing,
        code,
        name,
        description,
        msg,
    } = error
    else {
        panic!("not a controller refusal");
    };
    assert_eq!(status, 400);
    assert_eq!(path, LOAD);
    assert_eq!(
        *doing,
        Doing::LoadModule {
            module: "Station".to_string(),
            task: "T_ROB1".to_string(),
        }
    );
    assert_eq!(code, Some(RAPID_SYNTAX_ERROR));
    assert_eq!(name, Some("SYS_CTRL_E_RAPID_SYNTAX_ERROR"));
    assert_eq!(
        description.as_deref(),
        Some("Operation not allowed due to syntax error(s).")
    );
    assert_eq!(
        msg.as_deref(),
        Some("rapid load: syntax error in module (mock)")
    );
}

/// Mastership held by someone else: the controller's refusal with its
/// code, in the request itself and in the load that needs it. The file is
/// stored, and nothing is loaded.
#[test]
fn mastership_held_message() {
    let mock = mock();
    let mut rws = rws(&mock);
    let file = station_file();
    mock.inject(Fault::MastershipHeld);
    let want = "The controller refused the mastership request (HTTP 403): \
                SYS_CTRL_E_RESOURCE_HELD (-1073445862): Requested resource is held by someone \
                else. Controller says: mastership is held by another client (mock)";
    assert_eq!(rws.mastership(Domain::Rapid).unwrap_err().to_string(), want);
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert_eq!(error.to_string(), want);
    assert!(mock.files().contains_key("$home/Station.mod"));
    assert!(mock.loaded("T_ROB1").is_empty());
    assert!(
        !mock.log().iter().any(|line| line.contains("loadmod")),
        "a load was sent without mastership"
    );
}

/// No free session when connecting: said at once, without a second try.
#[test]
fn sessions_full_message() {
    let mock = mock();
    mock.inject(Fault::SessionsFull);
    let error = try_connect(&mock, config(&mock)).unwrap_err();
    assert_eq!(
        error,
        RwsError::SessionLimit {
            addr: address(&mock)
        }
    );
    assert_eq!(
        error.to_string(),
        "The controller has no free Robot Web Services session (HTTP 503). Close other RWS \
         clients or wait 5 minutes for idle sessions to end."
    );
    assert_eq!(mock.log(), ["GET /ctrl/identity 503"]);
    assert_eq!(mock.sessions(), 0);
}

// ==== A controller behind the mock (decision D21) ===================================
//
// `controller-comms` never depends on the virtual controller, so these tests
// put a small scripted controller of their own behind the mock. The
// application's tests put the virtual controller there.

/// What the fake controller behind the mock was given, and what the test
/// asks it to change quietly, shared with the test after the fake is
/// handed to the mock.
#[derive(Default)]
struct FakeSeen {
    /// Every program `load` was called with, in order.
    loads: Vec<ProgramSource>,
    /// The run modes `start` was called with.
    starts: Vec<RunMode>,
    /// Axes the next `update` moves the robot to without reporting an
    /// event, as a long move between two instructions does.
    quiet_joints: Option<[f64; 6]>,
    /// Whether the next `update` switches the motors off without
    /// reporting an event.
    quiet_motors_off: bool,
}

/// A scripted controller: `load` records the modules (or fails with the
/// error it is given), and `start` queues three changes of `do1` at 0.1,
/// 0.25 and 0.4 s of virtual time and the end of the run at 0.5 s, which
/// the next `update` reports, each with its time.
struct FakeController {
    seen: Arc<Mutex<FakeSeen>>,
    fail_load: Option<ControllerError>,
    state: ControllerState,
    signals: Vec<SignalState>,
    queued: VecDeque<ControllerEvent>,
}

impl FakeController {
    fn new(seen: &Arc<Mutex<FakeSeen>>) -> Self {
        let signal = |name: &str, kind: &str| SignalState {
            name: name.to_string(),
            kind: kind.to_string(),
            value: 0.0,
        };
        Self {
            seen: Arc::clone(seen),
            fail_load: None,
            state: ControllerState {
                exec: ApiExec::Stopped,
                cause: None,
                run_mode: RunMode::Once,
                operating_mode: OperatingMode::Auto,
                motors_on: false,
                speed_override_pct: 100,
                loaded: false,
                program_pointer: None,
                motion_pointer: None,
                joints_deg: Some([0.0; 6]),
                virtual_time_s: Some(0.0),
            },
            signals: vec![signal("di1", "DI"), signal("do1", "DO")],
            queued: VecDeque::new(),
        }
    }

    fn at(&self, seconds: f64) -> ControllerState {
        ControllerState {
            virtual_time_s: Some(seconds),
            ..self.state.clone()
        }
    }
}

impl RobotController for FakeController {
    fn identity(&self) -> ControllerIdentity {
        ControllerIdentity {
            name: "fake".to_string(),
            kind: ControllerKind::Virtual,
            robotware: None,
            task: "T_ROB1".to_string(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            motors: true,
            set_signals: true,
            read_signals: true,
            virtual_time: true,
            ..Capabilities::default()
        }
    }

    fn load(&mut self, program: &ProgramSource) -> controller_api::Result<LoadReport> {
        self.seen.lock().unwrap().loads.push(program.clone());
        if let Some(error) = &self.fail_load {
            return Err(error.clone());
        }
        self.state.loaded = true;
        Ok(LoadReport {
            modules: program.modules.iter().map(|m| m.name.clone()).collect(),
            diagnostics: Vec::new(),
        })
    }

    fn pp_to_main(&mut self) -> controller_api::Result<()> {
        if !self.state.loaded {
            return Err(ControllerError::new(
                ErrorKind::NotLoaded,
                "nothing loaded (fake)",
            ));
        }
        self.state.program_pointer = Some(PointerPos {
            module: "Station".to_string(),
            routine: "main".to_string(),
            begin: (3, 5),
            end: (3, 34),
        });
        Ok(())
    }

    fn pp_to_routine(&mut self, _: Option<&str>, _: &str) -> controller_api::Result<()> {
        Err(ControllerError::new(
            ErrorKind::Unsupported,
            "not in the fake",
        ))
    }

    fn pp_to_cursor(&mut self, _: &str, _: &SourcePos) -> controller_api::Result<()> {
        Err(ControllerError::new(
            ErrorKind::Unsupported,
            "not in the fake",
        ))
    }

    fn start(&mut self, _: StartMode, run_mode: RunMode) -> controller_api::Result<()> {
        if !self.state.motors_on {
            return Err(ControllerError::new(
                ErrorKind::InvalidState,
                "the motors are off (fake)",
            ));
        }
        self.seen.lock().unwrap().starts.push(run_mode);
        self.state.exec = ApiExec::Running;
        self.state.run_mode = run_mode;
        self.state.virtual_time_s = Some(0.0);
        for (seconds, value) in [(0.1, 1.0), (0.25, 0.0), (0.4, 1.0)] {
            self.queued.push_back(ControllerEvent::Signal {
                name: "do1".to_string(),
                value,
                virtual_time_s: Some(seconds),
            });
        }
        let mut end = self.at(0.5);
        end.exec = ApiExec::Stopped;
        end.cause = Some(StopCause::ProgramEnd);
        self.queued.push_back(ControllerEvent::State(end));
        Ok(())
    }

    fn stop(&mut self, _: ApiStopMode) -> controller_api::Result<()> {
        self.state.exec = ApiExec::Stopped;
        Ok(())
    }

    fn set_speed_override(&mut self, pct: u8) -> controller_api::Result<()> {
        self.state.speed_override_pct = pct;
        Ok(())
    }

    fn set_motors(&mut self, on: bool) -> controller_api::Result<()> {
        self.state.motors_on = on;
        Ok(())
    }

    fn set_operating_mode(&mut self, _: OperatingMode) -> controller_api::Result<()> {
        Err(ControllerError::new(
            ErrorKind::Unsupported,
            "not in the fake",
        ))
    }

    fn set_signal(&mut self, name: &str, value: f64) -> controller_api::Result<()> {
        let Some(signal) = self.signals.iter_mut().find(|s| s.name == name) else {
            return Err(ControllerError::new(
                ErrorKind::NotFound,
                "no signal (fake)",
            ));
        };
        signal.value = value;
        let seconds = self.state.virtual_time_s;
        self.queued.push_back(ControllerEvent::Signal {
            name: name.to_string(),
            value,
            virtual_time_s: seconds,
        });
        Ok(())
    }

    fn signals(&mut self) -> controller_api::Result<Vec<SignalState>> {
        Ok(self.signals.clone())
    }

    fn watch(&mut self, _: &[SymbolRef]) -> controller_api::Result<Vec<WatchValue>> {
        Err(ControllerError::new(
            ErrorKind::Unsupported,
            "not in the fake",
        ))
    }

    fn state(&self) -> ControllerState {
        self.state.clone()
    }

    fn update(&mut self, _: Duration) -> controller_api::Result<Vec<ControllerEvent>> {
        {
            let mut seen = self.seen.lock().unwrap();
            if let Some(joints) = seen.quiet_joints.take() {
                self.state.joints_deg = Some(joints);
            }
            if std::mem::take(&mut seen.quiet_motors_off) {
                self.state.motors_on = false;
            }
        }
        let events: Vec<ControllerEvent> = self.queued.drain(..).collect();
        // The state moves with what is reported, so that `state()` never
        // runs ahead of the events.
        for event in &events {
            match event {
                ControllerEvent::State(state) => self.state = state.clone(),
                ControllerEvent::Signal {
                    name,
                    value,
                    virtual_time_s,
                } => {
                    self.state.virtual_time_s = *virtual_time_s;
                    if let Some(signal) = self.signals.iter_mut().find(|s| s.name == *name) {
                        signal.value = *value;
                    }
                }
                _ => {}
            }
        }
        Ok(events)
    }
}

/// A mock with `fake` behind it.
fn mock_behind(fake: FakeController) -> MockController {
    mock_with(|o| o.backend = MockBackend::Controller(Box::new(fake)))
}

fn factory(mock: &MockController) -> TransportFactory {
    let port = mock.port();
    Arc::new(move || Box::new(TcpTransport::new("127.0.0.1", port)) as Box<dyn Transport>)
}

/// [`STATION`] as the program the trait loads.
fn station_program() -> ProgramSource {
    ProgramSource {
        task: "T_ROB1".to_string(),
        modules: vec![ModuleSource {
            name: "Station".to_string(),
            text: STATION.to_string(),
        }],
    }
}

/// Calls `update` until `done` holds for the events seen so far, and
/// returns them all.
fn updates_until(
    controller: &mut RwsController,
    what: &str,
    done: impl Fn(&[ControllerEvent]) -> bool,
) -> Vec<ControllerEvent> {
    let until = Instant::now() + WAIT;
    let mut seen = Vec::new();
    loop {
        seen.extend(controller.update(Duration::from_millis(10)).unwrap());
        if done(&seen) {
            return seen;
        }
        assert!(
            Instant::now() < until,
            "never happened: {what}; saw {seen:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn is_exec(event: &ControllerEvent, exec: ApiExec) -> bool {
    matches!(event, ControllerEvent::State(state) if state.exec == exec)
}

/// Where a run shows among `events`: the first state that runs, and the
/// first stopped state after it.
fn run_of(events: &[ControllerEvent]) -> Option<(usize, usize)> {
    let running = events.iter().position(|e| is_exec(e, ApiExec::Running))?;
    let stopped = running
        + events[running..]
            .iter()
            .position(|e| is_exec(e, ApiExec::Stopped))?;
    Some((running, stopped))
}

/// The signal changes among `events`: name, value, virtual time.
fn signal_changes(events: &[ControllerEvent]) -> Vec<(String, f64, Option<f64>)> {
    events
        .iter()
        .filter_map(|event| match event {
            ControllerEvent::Signal {
                name,
                value,
                virtual_time_s,
            } => Some((name.clone(), *value, *virtual_time_s)),
            _ => None,
        })
        .collect()
}

/// A module the client uploads and loads reaches the controller behind
/// the mock as the trait's `ProgramSource`: the bytes read as Latin-1
/// (a character beyond ASCII comes through as itself), the task the load
/// named, and every module of the task now loaded, a replaced one in its
/// place.
#[test]
fn backend_receives_uploaded_modules_as_program_source() {
    let seen = Arc::new(Mutex::new(FakeSeen::default()));
    let mock = mock_behind(FakeController::new(&seen));
    let mut rws = rws(&mock);

    // "Größe" in a comment, as the Latin-1 bytes a controller stores.
    let station_text = format!("{STATION}! Gr\u{f6}\u{df}e\n");
    let station_bytes: Vec<u8> = station_text
        .chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap())
        .collect();
    assert!(station_bytes.contains(&0xf6), "a byte beyond ASCII is sent");
    let file = station_file();
    let load = ModuleLoad {
        bytes: &station_bytes,
        ..station_load(&file)
    };
    rws.upload_and_load(&load, &never()).unwrap();

    let tools_text = "MODULE Tools\n  PROC helper()\n  ENDPROC\nENDMODULE\n";
    let tools_file = RemotePath::home("Tools.mod").unwrap();
    let tools = ModuleLoad {
        task: "T_ROB1",
        file: &tools_file,
        module: "Tools",
        bytes: tools_text.as_bytes(),
        unload: &[],
        replace: true,
    };
    rws.upload_and_load(&tools, &never()).unwrap();
    // Station again, as it was before (the module is replaced in place).
    load_station(&mut rws);

    let module = |name: &str, text: &str| ModuleSource {
        name: name.to_string(),
        text: text.to_string(),
    };
    let program = |modules: Vec<ModuleSource>| ProgramSource {
        task: "T_ROB1".to_string(),
        modules,
    };
    assert_eq!(
        seen.lock().unwrap().loads,
        [
            program(vec![module("Station", &station_text)]),
            program(vec![
                module("Station", &station_text),
                module("Tools", tools_text)
            ]),
            program(vec![
                module("Station", STATION),
                module("Tools", tools_text)
            ]),
        ]
    );
    assert_eq!(mock.loaded("T_ROB1"), ["Station", "Tools"]);
    // The load still needs mastership, as against the scripted mock.
    assert_eq!(count(&mock, TAKE_RAPID), 3);
    assert_eq!(mock.backend_error(), None);
}

/// The controller behind the mock refuses the program (kind `Program`):
/// the client gets `SYS_CTRL_E_RAPID_SYNTAX_ERROR` with the controller's
/// own message, and the module is not listed as loaded.
#[test]
fn backend_program_error_is_rapid_syntax_error() {
    const WHY: &str = "Line 3: MoveJ needs a zone (fake).";
    let seen = Arc::new(Mutex::new(FakeSeen::default()));
    let mut fake = FakeController::new(&seen);
    fake.fail_load = Some(ControllerError::new(ErrorKind::Program, WHY));
    let mock = mock_behind(fake);
    let mut rws = rws(&mock);
    let file = station_file();
    let error = rws
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    match &error {
        RwsError::Controller {
            status,
            code,
            name,
            msg,
            ..
        } => {
            assert_eq!(*status, 400);
            assert_eq!(*code, Some(RAPID_SYNTAX_ERROR));
            assert_eq!(*name, Some("SYS_CTRL_E_RAPID_SYNTAX_ERROR"));
            assert_eq!(msg.as_deref(), Some(WHY));
        }
        other => panic!("not the controller's refusal: {other:?}"),
    }
    assert!(
        error
            .to_string()
            .ends_with(&format!("Controller says: {WHY}")),
        "{error}"
    );
    assert_eq!(seen.lock().unwrap().loads, [station_program()]);
    assert!(mock.loaded("T_ROB1").is_empty());
    // Another kind of refusal is SYS_CTRL_E_INVALIDARG.
    let seen = Arc::new(Mutex::new(FakeSeen::default()));
    let mut fake = FakeController::new(&seen);
    fake.fail_load = Some(ControllerError::new(ErrorKind::Refused, "busy (fake)"));
    let mock = mock_behind(fake);
    let mut client = self::rws(&mock);
    let error = client
        .upload_and_load(&station_load(&file), &never())
        .unwrap_err();
    assert!(
        matches!(&error, RwsError::Controller { code: Some(INVALIDARG), msg: Some(msg), .. }
            if msg == "busy (fake)"),
        "{error:?}"
    );
}

/// The run of the controller behind the mock reaches the client with its
/// virtual time: through `RwsController::update`, the three signal changes
/// with 0.1, 0.25 and 0.4 s, in order, then the stopped state at 0.5 s.
#[test]
fn backend_signals_arrive_with_virtual_time() {
    let seen = Arc::new(Mutex::new(FakeSeen::default()));
    let mock = mock_behind(FakeController::new(&seen));
    let mut controller = RwsController::connect(config(&mock), factory(&mock)).unwrap();
    assert_eq!(
        controller
            .watch_signals(&["Virtual1/Board1/do1".to_string()])
            .unwrap(),
        0
    );
    controller.load(&station_program()).unwrap();
    controller.pp_to_main().unwrap();
    // What came before the start (the values at the subscription) is not
    // part of the run.
    let _ = controller.update(Duration::ZERO).unwrap();

    controller
        .start(StartMode::Continue, RunMode::Once)
        .unwrap();
    let events = updates_until(&mut controller, "the run ended", |events| {
        run_of(events).is_some()
    });
    assert_eq!(seen.lock().unwrap().starts, [RunMode::Once]);
    assert_eq!(
        signal_changes(&events),
        [
            ("do1".to_string(), 1.0, Some(0.1)),
            ("do1".to_string(), 0.0, Some(0.25)),
            ("do1".to_string(), 1.0, Some(0.4)),
        ]
    );
    let (running, stopped) = run_of(&events).unwrap();
    let first_signal = events
        .iter()
        .position(|e| matches!(e, ControllerEvent::Signal { .. }))
        .unwrap();
    let last_signal = events
        .iter()
        .rposition(|e| matches!(e, ControllerEvent::Signal { .. }))
        .unwrap();
    assert!(
        running < first_signal && last_signal < stopped,
        "the signals are not inside the run: {events:?}"
    );
    match (&events[running], &events[stopped]) {
        (ControllerEvent::State(start), ControllerEvent::State(end)) => {
            assert_eq!(start.virtual_time_s, Some(0.0));
            assert_eq!(end.virtual_time_s, Some(0.5));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(controller.state().virtual_time_s, Some(0.5));
    assert!(controller.capabilities().virtual_time);
    assert_eq!(mock.signal("Virtual1/Board1/do1").as_deref(), Some("1"));
    // The mock's own view follows the controller behind it.
    assert!(!mock.is_running());
    assert_eq!(mock.backend_error(), None);
    controller.disconnect().unwrap();
}

/// What the controller behind the mock changes without reporting an event
/// still reaches the client: GET jointtarget answers the axes its `state()`
/// has now (as during one long move, when no pointer moves), and GET
/// ctrlstate and a subscriber see motors it switched off by itself.
#[test]
fn backend_state_is_read_without_an_event() {
    let seen = Arc::new(Mutex::new(FakeSeen::default()));
    let mock = mock_behind(FakeController::new(&seen));
    let mut rws = rws(&mock);
    assert_eq!(rws.joints("ROB_1").unwrap(), [0.0; 6]);
    assert_eq!(rws.ctrl_state().unwrap(), CtrlState::MotorOn);

    let pose = [12.5, -30.0, 41.25, 0.5, 60.0, -175.0];
    seen.lock().unwrap().quiet_joints = Some(pose);
    // Every request moves the controller on first, so the next GET has it.
    assert_eq!(rws.joints("ROB_1").unwrap(), pose);
    let later = [13.0, -29.5, 41.0, 0.5, 59.5, -174.0];
    seen.lock().unwrap().quiet_joints = Some(later);
    assert_eq!(rws.joints("ROB_1").unwrap(), later);

    // Motors off by themselves: the panel and a subscriber both follow.
    let mut client = Client::new(&mock);
    let subscribed = client.subscribe(&[("/rw/panel/ctrlstate", "1")]);
    assert_eq!(subscribed.status, 201);
    let mut ws = Ws::open(
        &mock,
        subscribed.header("Location").unwrap(),
        &client.cookies(),
    );
    seen.lock().unwrap().quiet_motors_off = true;
    let (class, spans) = ws.event();
    assert_eq!(class, "pnl-ctrlstate-ev");
    assert!(spans.contains(&pair("ctrlstate", "motoroff")), "{spans:?}");
    assert_eq!(rws.ctrl_state().unwrap(), CtrlState::MotorOff);
    assert_eq!(mock.backend_error(), None);
}

/// The scripted mock sends no virtual time, as a real controller sends
/// none: no `os-vtime` span on the wire, and through `RwsController` every
/// event and the state stay without a time.
#[test]
fn scripted_backend_events_have_no_virtual_time() {
    let mock = mock_with(|o| o.run_ms = 300);

    // On the wire: a raw subscription sees the events without the span.
    let mut client = Client::new(&mock);
    let subscribed = client.subscribe(&[
        ("/rw/rapid/execution;ctrlexecstate", "1"),
        ("/rw/iosystem/signals/Virtual1/Board1/do1;state", "2"),
    ]);
    assert_eq!(subscribed.status, 201);
    let mut ws = Ws::open(
        &mock,
        subscribed.header("Location").unwrap(),
        &client.cookies(),
    );
    assert_eq!(
        client
            .post(
                "/rw/iosystem/signals/Virtual1/Board1/do1?action=set",
                &[("lvalue", "1")]
            )
            .status,
        204
    );
    let (class, spans) = ws.event();
    assert_eq!(class, "ios-signalstate-ev");
    assert!(
        spans.iter().all(|(name, _)| name != "os-vtime"),
        "{spans:?}"
    );

    // Through the controller: a run and a signal change, all untimed.
    let mut controller = RwsController::connect(config(&mock), factory(&mock)).unwrap();
    controller
        .watch_signals(&["Virtual1/Board1/do1".to_string()])
        .unwrap();
    controller.load(&station_program()).unwrap();
    controller.pp_to_main().unwrap();
    let _ = controller.update(Duration::ZERO).unwrap();
    controller
        .start(StartMode::Continue, RunMode::Once)
        .unwrap();
    controller.set_signal("do1", 0.0).unwrap();
    let events = updates_until(&mut controller, "the run ended", |events| {
        run_of(events).is_some() && !signal_changes(events).is_empty()
    });
    assert!(
        signal_changes(&events)
            .iter()
            .all(|(_, _, seconds)| seconds.is_none()),
        "{events:?}"
    );
    for event in &events {
        if let ControllerEvent::State(state) = event {
            assert_eq!(state.virtual_time_s, None, "{event:?}");
        }
    }
    assert_eq!(controller.state().virtual_time_s, None);
    assert!(!controller.capabilities().virtual_time);
    controller.disconnect().unwrap();
}
