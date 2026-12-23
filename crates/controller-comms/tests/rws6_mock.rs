//! The mock controller, driven over real connections on this computer the
//! way a Robot Web Services client drives a controller: sign-in, the
//! documented resources, a program that is loaded and "run", events on a
//! WebSocket, and each failure the mock can act out.
//!
//! These tests show that the mock answers as written, so that the client's
//! tests can stand on it. Where the mock's answer is its own choice (the
//! manual does not say what a controller does), the test says so: such a
//! test proves nothing about a controller.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use controller_comms::digest::{DigestState, cnonce, digest_header};
use controller_comms::xhtml::{self, Doc};
use controller_comms::{
    Doing, ElogRow, Fault, Gate, MockController, MockOptions, Phase, Request, Response, RmmpScript,
    RmmpState, RwsError, Secret, Session, TcpTransport, Transport, TransportError, form,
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

fn mock() -> MockController {
    MockController::start(MockOptions::default()).unwrap()
}

fn mock_with(change: impl FnOnce(&mut MockOptions)) -> MockController {
    let mut options = MockOptions::default();
    change(&mut options);
    MockController::start(options).unwrap()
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

    let mock = MockController::start(options).unwrap();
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
    let error = MockController::start(options).unwrap_err();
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
