//! The real transports against a server on this computer, every test run
//! for each transport the system has ([`each`]): WinHTTP (Windows) and the
//! system's `curl` program (on Windows System32's curl.exe, which must be
//! there; elsewhere a missing curl is said and skipped). A streamed answer
//! arrives in pieces as written, an error status comes with its body, Stop
//! ends a stream (also a silent one, through curl), a refused port and a
//! silent server are told apart ([`Reach`]), big and non-ASCII bodies
//! arrive exactly, and `{}[]` in an address are sent, not globbed. No
//! transport follows a redirect; `send_following` follows one hop by hop,
//! each hop through the transport and the network guard. No internet
//! needed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use ai_core::curl::Curl;
use ai_core::http::{HttpError, HttpHead, HttpRequest, Reach, Transport, send_following};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Provider requests are allowed in this test process (for the network
/// guard, "Use the assistant" is on). Nothing here reaches beyond this
/// computer unless OPENSTATION_TEST_NETWORK=1.
fn assistant_on() {
    netguard::allow(|p| p.assistant = true);
}

/// The system's curl, if it is there. Windows 10 and 11 ship curl.exe, so
/// on Windows a missing curl fails the test instead of skipping it.
fn curl() -> Option<Curl> {
    assistant_on();
    let curl = Curl::system();
    if let Some(v) = curl.version() {
        eprintln!("curl transport: {v}");
        return Some(curl);
    }
    if cfg!(windows) {
        panic!(
            "Windows 10/11 ship curl.exe; it was not found at {}",
            curl.program().display()
        );
    }
    eprintln!(
        "curl was not found at {}: the curl transport is not tested here",
        curl.program().display()
    );
    None
}

/// Run `test` for every transport of this system: WinHTTP on Windows, and
/// curl wherever it is found. Each run first prints the transport's name,
/// so a failure says which one failed.
fn each(test: fn(&str, &dyn Transport)) {
    assistant_on();
    let mut list: Vec<(&'static str, Box<dyn Transport>)> = Vec::new();
    #[cfg(windows)]
    list.push(("WinHTTP", Box::new(ai_core::winhttp::WinHttp)));
    if let Some(c) = curl() {
        list.push(("curl", Box::new(c)));
    }
    for (name, t) in list {
        eprintln!("transport: {name}");
        test(name, t.as_ref());
    }
}

/// End an answer politely: no more writing, then read until the client
/// closes (at most 5 s). Closing a socket at once can reset the connection
/// before the client has read the end of the answer.
fn close_after_answer(mut w: std::net::TcpStream) {
    let _ = w.flush();
    let _ = w.shutdown(std::net::Shutdown::Write);
    let _ = w.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 4096];
    while matches!(w.read(&mut buf), Ok(n) if n > 0) {}
}

/// Serve one request: check it, then answer with `status` and `chunks`
/// (each written after `gap`).
fn serve(
    status: u16,
    chunks: Vec<&'static str>,
    gap: Duration,
) -> (u16, std::thread::JoinHandle<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut head = String::new();
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            if line.to_ascii_lowercase().starts_with("content-length:") {
                len = line[15..].trim().parse().unwrap();
            }
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        let mut body = vec![0u8; len];
        r.read_exact(&mut body).unwrap();
        head.push_str(&String::from_utf8_lossy(&body));
        let mut w = s;
        let reason = if status == 200 { "OK" } else { "Error" };
        let _ = write!(
            w,
            "HTTP/1.1 {status} {reason}\r\nContent-Type: text/event-stream\r\nretry-after: 0\r\nConnection: close\r\n\r\n"
        );
        let _ = w.flush();
        for c in chunks {
            std::thread::sleep(gap);
            if w.write_all(c.as_bytes()).and_then(|()| w.flush()).is_err() {
                break;
            }
        }
        close_after_answer(w);
        head
    });
    (port, h)
}

#[test]
fn a_stream_arrives_in_pieces_and_errors_carry_their_body() {
    each(stream_arrives_in_pieces_and_errors_carry_their_body);
}

fn stream_arrives_in_pieces_and_errors_carry_their_body(_: &str, t: &dyn Transport) {
    let (port, h) = serve(
        200,
        vec!["data: one\n\n", "data: two\n\n", "data: three\n\n"],
        Duration::from_millis(150),
    );
    let req = HttpRequest::post_json(
        format!("http://127.0.0.1:{port}/v1/messages"),
        &serde_json::json!({"hello": "world"}),
    )
    .header("x-api-key", "k");
    let started = Instant::now();
    let mut times = Vec::new();
    let mut all = Vec::new();
    let head = t
        .send(
            &req,
            &mut |c| {
                times.push(started.elapsed());
                all.extend_from_slice(c);
                true
            },
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(head.header("content-type"), Some("text/event-stream"));
    assert_eq!(
        String::from_utf8(all).unwrap(),
        "data: one\n\ndata: two\n\ndata: three\n\n"
    );
    assert!(
        times.len() >= 2,
        "streamed in pieces, not at the end: {times:?}"
    );
    let seen = h.join().unwrap();
    assert!(seen.starts_with("POST /v1/messages HTTP/1.1"), "{seen}");
    assert!(seen.to_ascii_lowercase().contains("x-api-key: k"));
    assert!(seen.ends_with("{\"hello\":\"world\"}"));

    let (port, h) = serve(
        429,
        vec![r#"{"error":{"message":"slow down"}}"#],
        Duration::ZERO,
    );
    let req = HttpRequest::post_json(format!("http://127.0.0.1:{port}/x"), &serde_json::json!({}));
    let mut body = Vec::new();
    let head = t
        .send(
            &req,
            &mut |c| {
                body.extend_from_slice(c);
                true
            },
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(head.status, 429);
    assert_eq!(head.header("retry-after"), Some("0"));
    assert_eq!(ai_core::providers::error_message(&body), "slow down");
    h.join().unwrap();
}

#[test]
fn stop_ends_a_stream() {
    each(stop_ends_a_stream_through);
}

fn stop_ends_a_stream_through(_: &str, t: &dyn Transport) {
    let (port, h) = serve(
        200,
        vec!["data: a\n\n", "data: b\n\n", "data: c\n\n", "data: d\n\n"],
        Duration::from_millis(250),
    );
    let req = HttpRequest::post_json(format!("http://127.0.0.1:{port}/s"), &serde_json::json!({}));
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = Arc::clone(&cancel);
    let mut got = 0;
    let r = t.send(
        &req,
        &mut |_| {
            got += 1;
            c2.store(true, Ordering::Relaxed);
            true
        },
        &cancel,
    );
    assert_eq!(r.unwrap_err(), HttpError::Cancelled);
    assert_eq!(got, 1);
    let _ = h.join();
    // A port nobody listens on: a clear error, not a hang
    // (`refused_port_is_no_connection` says which).
    let req = HttpRequest::post_json("http://127.0.0.1:1/nothing", &serde_json::json!({}));
    let e = t
        .send(&req, &mut |_| true, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(e, HttpError::Unreachable { .. }), "{e:?}");
}

/// Stop while the server sends nothing at all after the head: curl's
/// transport looks at Stop every 100 ms, so it ends within a second.
/// (WinHTTP looks at Stop only between pieces of the answer.)
#[test]
fn stop_ends_a_silent_stream_quickly() {
    let Some(t) = curl() else { return };
    // The head, then nothing for 12 s.
    let (port, h) = serve(200, vec!["data: late\n\n"], Duration::from_secs(12));
    let req = HttpRequest::post_json(
        format!("http://127.0.0.1:{port}/v1/messages"),
        &serde_json::json!({}),
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = Arc::clone(&cancel);
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        c2.store(true, Ordering::Relaxed);
        Instant::now()
    });
    let mut got = Vec::new();
    let e = t
        .send(
            &req,
            &mut |c| {
                got.extend_from_slice(c);
                true
            },
            &cancel,
        )
        .unwrap_err();
    let ended = Instant::now();
    let stopped_at = stopper.join().unwrap();
    assert_eq!(e, HttpError::Cancelled);
    assert!(got.is_empty());
    let answer = ended.duration_since(stopped_at);
    eprintln!("curl: Stop answered after {answer:?}");
    assert!(answer < Duration::from_secs(1), "{answer:?}");
    // The server's late write fails on the closed connection; it is not
    // waited for.
    drop(h);
}

#[test]
fn refused_port_is_no_connection() {
    each(refused_port_is_no_connection_through);
}

fn refused_port_is_no_connection_through(_: &str, t: &dyn Transport) {
    // Port 1 (tcpmux), which nothing on a test machine listens on, as in
    // `stop_ends_a_stream`: a port bound and let go could be taken by
    // another program before the request reaches it.
    // A key in the query: the error names the host alone.
    let req = HttpRequest::post_json(
        "http://127.0.0.1:1/v1/messages?key=SECRET-IN-QUERY",
        &serde_json::json!({}),
    );
    let started = Instant::now();
    let e = t
        .send(&req, &mut |_| true, &AtomicBool::new(false))
        .unwrap_err();
    assert_eq!(
        e,
        HttpError::Unreachable {
            host: "127.0.0.1".to_owned(),
            why: Reach::NoConnection
        }
    );
    assert!(!e.to_string().contains("SECRET"), "{e}");
    assert!(
        e.to_string()
            .starts_with("cannot reach 127.0.0.1: the connection to the server failed;"),
        "{e}"
    );
    // Refused at once, not after the connect time-out.
    assert!(
        started.elapsed() < Duration::from_secs(25),
        "{:?}",
        started.elapsed()
    );
}

// WinHTTP ends a timed-out wait later than asked: on the development PC a
// time-out of 1 s or 2 s ended after about 4 s, one of 6 s after about 8 s
// (as if it looked at its clocks every 4 s). curl's `speed-time` measures
// the speed over its last few seconds, so it ends later too (on the
// development PC about 7 to 8 s for 1 s while waiting for the head, about
// 3 s inside a silent stream). The tests below therefore ask for 1 s and
// accept anything from 0.9 s to well before the server's own limit.

#[test]
fn a_silent_server_times_out() {
    each(a_silent_server_times_out_through);
}

fn a_silent_server_times_out_through(name: &str, t: &dyn Transport) {
    // A server that takes the request and never answers; it keeps the
    // connection until the client gives up (or 20 s pass).
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut buf = [0u8; 4096];
        while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
    });
    let req = HttpRequest {
        timeout_ms: Some(1_000),
        ..HttpRequest::post_json(
            format!("http://127.0.0.1:{port}/v1/messages"),
            &serde_json::json!({"hello": "world"}),
        )
    };
    let started = Instant::now();
    let e = t
        .send(&req, &mut |_| true, &AtomicBool::new(false))
        .unwrap_err();
    let waited = started.elapsed();
    eprintln!("{name}: a silent server timed out after {waited:?}");
    assert_eq!(
        e,
        HttpError::Unreachable {
            host: "127.0.0.1".to_owned(),
            why: Reach::TimedOut
        }
    );
    // Not at once, and long before the server gives up (or the five-minute
    // default would end it).
    assert!(waited >= Duration::from_millis(900), "{waited:?}");
    assert!(waited < Duration::from_secs(15), "{waited:?}");
    // Not waited for: a client that timed out before it connected (a slow
    // start on a busy computer) leaves the server waiting in accept.
    drop(h);
}

#[test]
fn a_stream_that_falls_silent_times_out() {
    each(a_stream_that_falls_silent_times_out_through);
}

fn a_stream_that_falls_silent_times_out_through(name: &str, t: &dyn Transport) {
    // The head arrives, then the body stays silent for 12 s: the same
    // time-out ends the wait for its first piece.
    let (port, h) = serve(200, vec!["data: late\n\n"], Duration::from_secs(12));
    let req = HttpRequest {
        timeout_ms: Some(1_000),
        ..HttpRequest::post_json(
            format!("http://127.0.0.1:{port}/v1/messages"),
            &serde_json::json!({}),
        )
    };
    let started = Instant::now();
    let mut got = Vec::new();
    let e = t
        .send(
            &req,
            &mut |c| {
                got.extend_from_slice(c);
                true
            },
            &AtomicBool::new(false),
        )
        .unwrap_err();
    let waited = started.elapsed();
    eprintln!("{name}: a silent stream timed out after {waited:?}");
    assert_eq!(
        e,
        HttpError::Unreachable {
            host: "127.0.0.1".to_owned(),
            why: Reach::TimedOut
        }
    );
    assert!(got.is_empty());
    assert!(waited >= Duration::from_millis(900), "{waited:?}");
    assert!(waited < Duration::from_secs(10), "{waited:?}");
    // The server's late write fails on the closed connection; it is not
    // waited for.
    drop(h);
}

/// Serve one request by answering with exactly the bytes of its body.
fn echo() -> (u16, std::thread::JoinHandle<Vec<u8>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            if line.to_ascii_lowercase().starts_with("content-length:") {
                len = line[15..].trim().parse().unwrap();
            }
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0u8; len];
        r.read_exact(&mut body).unwrap();
        let mut w = s;
        let _ = write!(
            w,
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = w.write_all(&body);
        close_after_answer(w);
        body
    });
    (port, h)
}

/// Send `req` through `t` and collect the whole answer.
fn collect(t: &dyn Transport, req: &HttpRequest) -> (u16, Vec<u8>) {
    let mut body = Vec::new();
    let head = t
        .send(
            req,
            &mut |c| {
                body.extend_from_slice(c);
                true
            },
            &AtomicBool::new(false),
        )
        .unwrap();
    (head.status, body)
}

/// A body of 2 MiB arrives whole: through curl it goes by a private
/// temporary file (over 1 MiB), through WinHTTP in one piece.
#[test]
fn large_body_reaches_the_server() {
    each(large_body_reaches_the_server_through);
}

fn large_body_reaches_the_server_through(_: &str, t: &dyn Transport) {
    let (port, h) = echo();
    let req = HttpRequest::post_json(
        format!("http://127.0.0.1:{port}/v1/messages"),
        &serde_json::json!({ "text": "x".repeat(2 * 1024 * 1024) }),
    );
    let sent = req.body.clone();
    assert!(sent.len() > 2 * 1024 * 1024);
    let (status, body) = collect(t, &req);
    assert_eq!(status, 200);
    let seen = h.join().unwrap();
    assert_eq!(seen.len(), sent.len());
    assert!(seen == sent, "the server got other bytes");
    assert_eq!(body.len(), sent.len(), "the echo came back whole");
}

/// Text beyond ASCII keeps its UTF-8 bytes: through curl the body is
/// written into the configuration curl reads, and must arrive byte for
/// byte (also through Windows' curl.exe).
#[test]
fn non_ascii_body_arrives_exactly() {
    each(non_ascii_body_arrives_exactly_through);
}

fn non_ascii_body_arrives_exactly_through(_: &str, t: &dyn Transport) {
    let (port, h) = echo();
    let req = HttpRequest::post_json(
        format!("http://127.0.0.1:{port}/v1/messages"),
        &serde_json::json!({
            "text": "Gr\u{f6}\u{df}e, \u{b0} \u{2713} \u{1f916} caf\u{e9}",
            "quote": "a \"b\" \\ c\td",
        }),
    );
    let sent = req.body.clone();
    let (status, body) = collect(t, &req);
    assert_eq!(status, 200);
    assert_eq!(h.join().unwrap(), sent);
    assert_eq!(body, sent);
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("Gr\u{f6}\u{df}e, \u{b0} \u{2713}")
    );
}

/// A name that cannot resolve (`.invalid` is reserved as a name that never
/// does, RFC 6761). It asks this computer's resolver, which may ask the
/// network, so it runs only with OPENSTATION_TEST_NETWORK=1, like the HTTPS
/// test below.
#[test]
fn unresolvable_name_is_no_name() {
    if std::env::var("OPENSTATION_TEST_NETWORK").as_deref() != Ok("1") {
        return;
    }
    each(unresolvable_name_is_no_name_through);
}

fn unresolvable_name_is_no_name_through(_: &str, t: &dyn Transport) {
    let req = HttpRequest::post_json(
        "https://openstation.invalid/v1/messages?key=SECRET-IN-QUERY",
        &serde_json::json!({}),
    );
    let e = t
        .send(&req, &mut |_| true, &AtomicBool::new(false))
        .unwrap_err();
    assert_eq!(
        e,
        HttpError::Unreachable {
            host: "openstation.invalid".to_owned(),
            why: Reach::NoName
        }
    );
    assert!(!e.to_string().contains("SECRET"), "{e}");
}

/// A signed AWS request is signed over the path as written (a model id's
/// `:` as `%3A`), so the server must receive that path byte for byte:
/// WinHTTP escapes no `%` by default ("By default, all unsafe characters
/// except the percent symbol are converted to an escape sequence",
/// `WinHttpOpenRequest`), and curl sends the address's path as given. The
/// host line carries the port, which the signature covers too. A server on
/// this computer; no internet needed.
#[test]
fn encoded_path_reaches_the_server_unchanged() {
    each(encoded_path_reaches_the_server_unchanged_through);
}

fn encoded_path_reaches_the_server_unchanged_through(_: &str, t: &dyn Transport) {
    let (port, h) = serve(200, vec!["ok"], Duration::ZERO);
    let p = ai_core::Provider {
        base_url: format!("http://127.0.0.1:{port}"),
        model: "a.b-v1:0".into(),
        ..ai_core::providers::presets()
            .into_iter()
            .find(|x| x.provider.id == "bedrock-converse")
            .unwrap()
            .provider
    };
    let req = ai_core::providers::request(
        &p,
        &ai_core::ChatRequest {
            model: &p.model,
            system: "",
            messages: &[ai_core::Message::user("q")],
            tools: &[],
            max_output: 1,
            effort: None,
        },
    );
    assert!(
        req.url.ends_with("/model/a.b-v1%3A0/converse-stream"),
        "{}",
        req.url
    );
    let head = t
        .send(&req, &mut |_| true, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(head.status, 200);
    let seen = h.join().unwrap();
    assert!(
        seen.starts_with("POST /model/a.b-v1%3A0/converse-stream HTTP/1.1\r\n"),
        "{seen}"
    );
    let host = seen
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("host:"))
        .unwrap();
    assert_eq!(host[5..].trim(), format!("127.0.0.1:{port}"));
}

/// Brackets and braces in an address are letters, not curl's URL globbing
/// (ranges `[1-3]`, sets `{a,b}`): curl gets `globoff`, so the request
/// reaches the server once, with the path and query as written. WinHTTP
/// sends them escaped (`%7B`, `%5B`, ...: "By default, all unsafe
/// characters except the percent symbol are converted to an escape
/// sequence", `WinHttpOpenRequest`; seen in this test), so for WinHTTP
/// those four escapes are read back before comparing. A server on this
/// computer; no internet needed.
#[test]
fn brackets_and_braces_reach_the_server_unchanged() {
    each(brackets_and_braces_reach_the_server_unchanged_through);
}

fn brackets_and_braces_reach_the_server_unchanged_through(name: &str, t: &dyn Transport) {
    let (port, h) = serve(200, vec!["ok"], Duration::ZERO);
    let target = "/v1/x{resource}/y?filter[a]=1&r=[1-3]&s={b,c}";
    let req = HttpRequest {
        method: "GET".to_owned(),
        url: format!("http://127.0.0.1:{port}{target}"),
        ..HttpRequest::default()
    };
    let (status, body) = collect(t, &req);
    assert_eq!(status, 200, "{name}");
    assert_eq!(body, b"ok", "{name}");
    let seen = h.join().unwrap();
    let line = seen.lines().next().unwrap_or_default();
    eprintln!("{name}: {line}");
    let line = if name == "WinHTTP" {
        line.replace("%7B", "{")
            .replace("%7D", "}")
            .replace("%5B", "[")
            .replace("%5D", "]")
    } else {
        line.to_owned()
    };
    assert_eq!(line, format!("GET {target} HTTP/1.1"), "{name}");
}

/// What a [`Site`] answers: status, headers, body.
type Page = (u16, Vec<(String, String)>, String);

/// A `Location` header.
fn loc(to: &str) -> (String, String) {
    ("Location".to_owned(), to.to_owned())
}

/// A server on this computer that answers every request by its path, each
/// connection on a thread of its own, until it is dropped. It counts the
/// connections it accepted and keeps the head of every request.
struct Site {
    port: u16,
    accepted: Arc<AtomicUsize>,
    heads: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Site {
    fn start(answer: impl Fn(&str) -> Page + Send + Sync + 'static) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let port = l.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let answer = Arc::new(answer);
        let (a, h, s) = (Arc::clone(&accepted), Arc::clone(&heads), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((conn, _)) => {
                        a.fetch_add(1, Ordering::SeqCst);
                        conn.set_nonblocking(false).unwrap();
                        let (h, answer) = (Arc::clone(&h), Arc::clone(&answer));
                        std::thread::spawn(move || Self::serve_one(conn, &h, answer.as_ref()));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            accepted,
            heads,
            stop,
            thread: Some(thread),
        }
    }

    fn serve_one(
        conn: std::net::TcpStream,
        heads: &Mutex<Vec<String>>,
        answer: &(dyn Fn(&str) -> Page + Send + Sync),
    ) {
        let mut r = BufReader::new(conn.try_clone().unwrap());
        let mut head = String::new();
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            if line.to_ascii_lowercase().starts_with("content-length:") {
                len = line[15..].trim().parse().unwrap();
            }
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        let mut body = vec![0u8; len];
        r.read_exact(&mut body).unwrap();
        let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
        heads.lock().unwrap().push(head);
        let (status, headers, text) = answer(&path);
        let reason = match status {
            200 => "OK",
            301 => "Moved Permanently",
            302 => "Found",
            307 => "Temporary Redirect",
            _ => "Other",
        };
        let mut w = conn;
        let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
        for (k, v) in headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        ));
        let _ = w.write_all(out.as_bytes());
        close_after_answer(w);
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }

    /// The heads of the requests asked so far, in order.
    fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }

    /// The first line of each request asked so far.
    fn request_lines(&self) -> Vec<String> {
        self.heads()
            .iter()
            .map(|h| h.lines().next().unwrap_or_default().to_owned())
            .collect()
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A plain GET of `url` for a provider (nothing secret in it).
fn get(url: String) -> HttpRequest {
    HttpRequest {
        method: "GET".to_owned(),
        url,
        purpose: netguard::Purpose::AiProvider,
        ..HttpRequest::default()
    }
}

/// No transport follows a redirect: a provider's request with its key,
/// answered with 302, comes back as 302 with its `Location` and its own
/// body, and the address it points to (a second server, which counts the
/// connections it accepts) is never asked. Had WinHTTP followed (its
/// default), the key would have gone there too.
#[test]
fn a_redirect_is_handed_back() {
    each(a_redirect_is_handed_back_through);
}

fn a_redirect_is_handed_back_through(name: &str, t: &dyn Transport) {
    let target = Site::start(|_| (200, Vec::new(), "you followed".to_owned()));
    let to = target.url("/file");
    let to_for_start = to.clone();
    let start = Site::start(move |_| {
        (
            302,
            vec![loc(&to_for_start)],
            "<html>moved</html>".to_owned(),
        )
    });
    let req = HttpRequest::post_json(start.url("/v1/messages"), &serde_json::json!({"q": 1}))
        .header("x-api-key", "KEY-FOR-THIS-SERVER-ONLY");
    let mut body = Vec::new();
    let head = t
        .send(
            &req,
            &mut |c| {
                body.extend_from_slice(c);
                true
            },
            &AtomicBool::new(false),
        )
        .unwrap();
    eprintln!("{name}: answered HTTP {}", head.status);
    assert_eq!(head.status, 302, "{name}");
    assert_eq!(head.header("location"), Some(to.as_str()), "{name}");
    assert_eq!(String::from_utf8(body).unwrap(), "<html>moved</html>");
    assert_eq!(start.accepted(), 1, "{name}");
    assert_eq!(start.request_lines(), ["POST /v1/messages HTTP/1.1"]);
    assert_eq!(
        target.accepted(),
        0,
        "{name}: the address the redirect points to was asked"
    );
}

/// Two hops, one `Location` relative to the address just asked and one
/// absolute on another port, each a fresh GET without the first request's
/// headers; the file arrives, and no redirect's own body reaches the sink.
#[test]
fn send_following_reaches_the_file() {
    each(send_following_reaches_the_file_through);
}

fn send_following_reaches_the_file_through(name: &str, t: &dyn Transport) {
    let file = Site::start(|_| (200, Vec::new(), "the file".to_owned()));
    let file_url = file.url("/downloads/uv.zip");
    let start = Site::start(move |path| match path {
        "/start" => (302, vec![loc("hop")], "<html>moved</html>".to_owned()),
        _ => (
            301,
            vec![loc(&file_url)],
            "<html>moved again</html>".to_owned(),
        ),
    });
    let req = get(start.url("/start")).header("X-Trace", "first-request-only");
    let mut body = Vec::new();
    let head = send_following(
        t,
        &req,
        5,
        &mut |c| {
            body.extend_from_slice(c);
            true
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(head.status, 200, "{name}");
    assert_eq!(String::from_utf8(body).unwrap(), "the file", "{name}");
    assert_eq!(
        start.request_lines(),
        ["GET /start HTTP/1.1", "GET /hop HTTP/1.1"],
        "{name}"
    );
    assert_eq!(
        file.request_lines(),
        ["GET /downloads/uv.zip HTTP/1.1"],
        "{name}"
    );
    // The first request's header went to the first address only.
    let traced = |h: &String| h.to_ascii_lowercase().contains("x-trace:");
    let heads: Vec<String> = start.heads().into_iter().chain(file.heads()).collect();
    assert_eq!(
        heads.iter().map(traced).collect::<Vec<_>>(),
        [true, false, false],
        "{name}: {heads:?}"
    );
}

/// A chain longer than its hops ends with a sentence that names the
/// address it stopped at, after exactly 1 + hops requests.
#[test]
fn send_following_stops_after_its_hops() {
    each(send_following_stops_after_its_hops_through);
}

fn send_following_stops_after_its_hops_through(name: &str, t: &dyn Transport) {
    let site = Site::start(|_| (302, vec![loc("/again")], String::new()));
    let mut body = Vec::new();
    let e = send_following(
        t,
        &get(site.url("/first")),
        2,
        &mut |c| {
            body.extend_from_slice(c);
            true
        },
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(
        e,
        HttpError::Io(format!(
            "\"{}\" redirects again after 2 redirects; stopped there",
            site.url("/again")
        )),
        "{name}"
    );
    assert_eq!(
        site.request_lines(),
        [
            "GET /first HTTP/1.1",
            "GET /again HTTP/1.1",
            "GET /again HTTP/1.1"
        ],
        "{name}"
    );
    assert!(body.is_empty(), "{name}");
}

/// Every hop goes through the transport, so the network guard is asked
/// for each host and port the chain reaches, in order, with the first
/// request's purpose.
#[test]
fn every_hop_asks_the_guard() {
    each(every_hop_asks_the_guard_through);
}

fn every_hop_asks_the_guard_through(name: &str, t: &dyn Transport) {
    let second = Site::start(|_| (200, Vec::new(), "ok".to_owned()));
    let second_url = second.url("/f");
    let first = Site::start(move |_| (307, vec![loc(&second_url)], String::new()));
    let req = HttpRequest {
        purpose: netguard::Purpose::SignIn,
        ..get(first.url("/s"))
    };
    // The guard's list is one per process and other tests of this binary
    // (and this test's run with the other transport) may have used these
    // port numbers before the two servers took them. Both ports are held
    // from here on, so only attempts recorded after this snapshot are this
    // test's.
    let ours = || -> Vec<(u16, netguard::Purpose, bool)> {
        netguard::attempts()
            .iter()
            .filter_map(|a| match &a.reach {
                netguard::Reach::Connect { host, port }
                    if host == "127.0.0.1" && (*port == first.port || *port == second.port) =>
                {
                    Some((*port, a.purpose, a.allowed))
                }
                _ => None,
            })
            .collect()
    };
    let before = ours().len();
    let head = send_following(t, &req, 5, &mut |_| true, &AtomicBool::new(false)).unwrap();
    assert_eq!(head.status, 200, "{name}");
    let seen = ours();
    assert_eq!(
        seen.get(before..).unwrap_or_default(),
        [
            (first.port, netguard::Purpose::SignIn, true),
            (second.port, netguard::Purpose::SignIn, true),
        ],
        "{name}: {seen:?} (the first {before} from before)"
    );
}

/// A body that shows where every byte belongs: `len` bytes of numbered
/// lines, so a byte lost, doubled or moved changes the text.
fn numbered(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 16);
    let mut i = 0u32;
    while out.len() < len {
        out.extend_from_slice(format!("{i:07}\n").as_bytes());
        i += 1;
    }
    out.truncate(len);
    out
}

/// One answer of [`InPieces`]: a status, an optional `Location`, and the
/// pieces of the body.
type PiecesAnswer = (u16, Option<&'static str>, Vec<Vec<u8>>);

/// Answers of a status, an optional `Location` and a body given to the
/// sink in the pieces listed; keeps every request. Sends nothing anywhere.
struct InPieces {
    answers: Mutex<Vec<PiecesAnswer>>,
    sent: Mutex<Vec<HttpRequest>>,
}

impl InPieces {
    fn new(answers: Vec<PiecesAnswer>) -> Self {
        Self {
            answers: Mutex::new(answers),
            sent: Mutex::new(Vec::new()),
        }
    }
}

impl Transport for InPieces {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        self.sent.lock().unwrap().push(req.clone());
        let (status, location, pieces) = self.answers.lock().unwrap().remove(0);
        for p in &pieces {
            if !sink(p) {
                return Err(HttpError::Cancelled);
            }
        }
        Ok(HttpHead {
            status,
            headers: location.map(|l| vec![loc(l)]).unwrap_or_default(),
        })
    }
}

/// A body past the 64 KiB `send_following` holds back: the pieces held so
/// far reach the sink once, before the piece that passed the limit, and
/// every later piece as it comes, so the file arrives exact and in order
/// (pieces of 20 000 bytes: three are held, the fourth passes; and one
/// first piece larger than 64 KiB by itself). A redirect with such a body
/// is not followed; what passed the limit has reached the sink by then.
#[test]
fn send_following_passes_a_large_body_on_in_order() {
    let idle = AtomicBool::new(false);
    let file = numbered(300_000);
    for piece in [20_000usize, 70_000] {
        let pieces: Vec<Vec<u8>> = file.chunks(piece).map(<[u8]>::to_vec).collect();
        let t = InPieces::new(vec![
            (302, Some("/file"), vec![b"<html>moved</html>".to_vec()]),
            (200, None, pieces),
        ]);
        let mut body = Vec::new();
        let mut calls = 0usize;
        let head = send_following(
            &t,
            &get("http://files.example/start".to_owned()),
            5,
            &mut |c| {
                calls += 1;
                body.extend_from_slice(c);
                true
            },
            &idle,
        )
        .unwrap();
        assert_eq!(head.status, 200, "pieces of {piece}");
        assert_eq!(body.len(), file.len(), "pieces of {piece}");
        assert!(body == file, "pieces of {piece}: the bytes differ");
        // Held pieces go to the sink in one call, then one call per piece.
        let held = 65_536 / piece;
        let want = if held == 0 {
            file.len().div_ceil(piece)
        } else {
            1 + file.len().div_ceil(piece) - held
        };
        assert_eq!(calls, want, "pieces of {piece}");
        assert_eq!(t.sent.lock().unwrap().len(), 2, "pieces of {piece}");
    }

    let big = numbered(100_000);
    let t = InPieces::new(vec![(
        302,
        Some("/elsewhere"),
        big.chunks(20_000).map(<[u8]>::to_vec).collect(),
    )]);
    let mut body = Vec::new();
    let e = send_following(
        &t,
        &get("http://files.example/start?token=SECRET".to_owned()),
        5,
        &mut |c| {
            body.extend_from_slice(c);
            true
        },
        &idle,
    )
    .unwrap_err();
    assert_eq!(
        e,
        HttpError::Io(
            "\"http://files.example/start?token=\u{2022}\u{2022}\u{2022}\u{2022}\" answered \
             HTTP 302 with a body longer than 64 KiB; the redirect was not followed"
                .to_owned()
        )
    );
    assert_eq!(t.sent.lock().unwrap().len(), 1, "the redirect was followed");
    assert!(
        body == big,
        "what passed the limit reached the sink in order"
    );
}

/// The same through the real transports: a file of 300 000 bytes behind a
/// redirect arrives exact, and a redirect whose body is longer than 64 KiB
/// is not followed (the address it names is never asked).
#[test]
fn send_following_passes_a_large_body_on_through_a_server() {
    each(send_following_passes_a_large_body_on_through_a_server_through);
}

fn send_following_passes_a_large_body_on_through_a_server_through(name: &str, t: &dyn Transport) {
    let file = String::from_utf8(numbered(300_000)).unwrap();
    let served = file.clone();
    let site = Site::start(move |path| match path {
        "/start" => (302, vec![loc("/file")], "<html>moved</html>".to_owned()),
        "/big-redirect" => (302, vec![loc("/never")], "x".repeat(100_000)),
        _ => (200, Vec::new(), served.clone()),
    });
    let mut body = Vec::new();
    let head = send_following(
        t,
        &get(site.url("/start")),
        5,
        &mut |c| {
            body.extend_from_slice(c);
            true
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(head.status, 200, "{name}");
    assert!(body == file.as_bytes(), "{name}: the bytes differ");

    let e = send_following(
        t,
        &get(site.url("/big-redirect")),
        5,
        &mut |_| true,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(
        matches!(&e, HttpError::Io(why) if why.contains("a body longer than 64 KiB")),
        "{name}: {e:?}"
    );
    assert_eq!(
        site.request_lines(),
        [
            "GET /start HTTP/1.1",
            "GET /file HTTP/1.1",
            "GET /big-redirect HTTP/1.1"
        ],
        "{name}"
    );
}

/// Scripted answers, each a status, a `Location` and a body; keeps every
/// request it was given. Sends nothing anywhere.
struct Scripted {
    answers: Mutex<Vec<(u16, Option<&'static str>, &'static str)>>,
    sent: Mutex<Vec<HttpRequest>>,
}

impl Scripted {
    fn new(answers: Vec<(u16, Option<&'static str>, &'static str)>) -> Self {
        Self {
            answers: Mutex::new(answers),
            sent: Mutex::new(Vec::new()),
        }
    }

    fn sent(&self) -> Vec<HttpRequest> {
        self.sent.lock().unwrap().clone()
    }
}

impl Transport for Scripted {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        self.sent.lock().unwrap().push(req.clone());
        let (status, location, body) = self.answers.lock().unwrap().remove(0);
        if !sink(body.as_bytes()) {
            return Err(HttpError::Cancelled);
        }
        Ok(HttpHead {
            status,
            headers: location.map(|l| vec![loc(l)]).unwrap_or_default(),
        })
    }
}

/// The rule, without a server: from https to http is never followed (and
/// the sentence hides the address's secret parameters); to https on
/// another host is, and so is from http to https; a request that carries a
/// key is refused before anything is sent.
#[test]
fn send_following_refuses_to_leave_https() {
    let idle = AtomicBool::new(false);
    let t = Scripted::new(vec![(302, Some("http://plain.example/f.zip"), "")]);
    let e = send_following(
        &t,
        &get("https://secure.example/start?token=SECRET-IN-QUERY".to_owned()),
        5,
        &mut |_| true,
        &idle,
    )
    .unwrap_err();
    let HttpError::Unsupported(why) = &e else {
        panic!("expected a refusal, got {e:?}");
    };
    assert_eq!(
        why,
        "\"https://secure.example/start?token=\u{2022}\u{2022}\u{2022}\u{2022}\" redirects from \
         https to http (\"http://plain.example/f.zip\"); OpenStation does not follow that"
    );
    assert_eq!(t.sent().len(), 1);

    // https to https on another host, and http to https: followed, each a
    // bare GET with the first request's purpose.
    let t = Scripted::new(vec![
        (308, Some("https://other.example/f"), "moved"),
        (200, None, "file"),
    ]);
    let mut body = Vec::new();
    let head = send_following(
        &t,
        &get("https://secure.example/start".to_owned()).header("Accept", "*/*"),
        5,
        &mut |c| {
            body.extend_from_slice(c);
            true
        },
        &idle,
    )
    .unwrap();
    assert_eq!((head.status, body.as_slice()), (200, &b"file"[..]));
    let sent = t.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1],
        HttpRequest {
            method: "GET".to_owned(),
            url: "https://other.example/f".to_owned(),
            purpose: netguard::Purpose::AiProvider,
            ..HttpRequest::default()
        }
    );
    let t = Scripted::new(vec![
        (303, Some("https://secure.example/f"), ""),
        (200, None, ""),
    ]);
    let head = send_following(
        &t,
        &get("http://plain.example/f".to_owned()),
        5,
        &mut |_| true,
        &idle,
    )
    .unwrap();
    assert_eq!(head.status, 200);

    // A key header: nothing is sent at all.
    let t = Scripted::new(Vec::new());
    let e = send_following(
        &t,
        &get("https://secure.example/f".to_owned()).header("x-api-key", "SECRET-KEY"),
        5,
        &mut |_| true,
        &idle,
    )
    .unwrap_err();
    assert!(
        matches!(&e, HttpError::Unsupported(why) if why.contains("x-api-key") && !why.contains("SECRET")),
        "{e:?}"
    );
    assert!(t.sent().is_empty());
}

/// HTTPS through the system (certificates, proxy): one request with no
/// key and no data to a provider's public API, which must refuse it with
/// 401. Only with OPENSTATION_TEST_NETWORK=1 (ordinary runs stay offline).
#[test]
fn https_reaches_a_provider_when_asked() {
    if std::env::var("OPENSTATION_TEST_NETWORK").as_deref() != Ok("1") {
        return;
    }
    each(https_reaches_a_provider_when_asked_through);
}

fn https_reaches_a_provider_when_asked_through(_: &str, t: &dyn Transport) {
    let req = HttpRequest {
        method: "GET".into(),
        url: "https://api.anthropic.com/v1/models".into(),
        headers: vec![(
            "anthropic-version".into(),
            ai_core::providers::anthropic::VERSION.into(),
        )],
        ..HttpRequest::default()
    };
    let mut body = Vec::new();
    let head = t
        .send(
            &req,
            &mut |c| {
                body.extend_from_slice(c);
                true
            },
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(head.status, 401, "{}", String::from_utf8_lossy(&body));
    assert!(!ai_core::providers::error_message(&body).is_empty());
}
