//! The real transport (WinHTTP) against a server on this computer: a
//! streamed answer arrives in pieces as written, an error status comes
//! with its body, and Stop ends a silent stream. No internet needed.

#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::http::{HttpError, HttpRequest};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Provider requests are allowed in this test process (for the network
/// guard, "Use the assistant" is on). Nothing here reaches beyond this
/// computer unless OPENSTATION_TEST_NETWORK=1.
fn assistant_on() {
    netguard::allow(|p| p.assistant = true);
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
        head
    });
    (port, h)
}

#[test]
fn a_stream_arrives_in_pieces_and_errors_carry_their_body() {
    assistant_on();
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
    let t = ai_core::http::system();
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
    assistant_on();
    let (port, h) = serve(
        200,
        vec!["data: a\n\n", "data: b\n\n", "data: c\n\n", "data: d\n\n"],
        Duration::from_millis(250),
    );
    let req = HttpRequest::post_json(format!("http://127.0.0.1:{port}/s"), &serde_json::json!({}));
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = Arc::clone(&cancel);
    let mut got = 0;
    let r = ai_core::http::system().send(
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
    // A port nobody listens on: a clear error, not a hang.
    let req = HttpRequest::post_json("http://127.0.0.1:1/nothing", &serde_json::json!({}));
    let e = ai_core::http::system()
        .send(&req, &mut |_| true, &AtomicBool::new(false))
        .unwrap_err();
    assert!(matches!(e, HttpError::Io(_)), "{e:?}");
}

/// A signed AWS request is signed over the path as written (a model id's
/// `:` as `%3A`), so the server must receive that path byte for byte:
/// WinHTTP escapes no `%` by default ("By default, all unsafe characters
/// except the percent symbol are converted to an escape sequence",
/// `WinHttpOpenRequest`). The host line carries the port, which the
/// signature covers too. A server on this computer; no internet needed.
#[test]
fn encoded_path_reaches_the_server_unchanged() {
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
    let head = ai_core::http::system()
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

/// HTTPS through the system (certificates, proxy): one request with no
/// key and no data to a provider's public API, which must refuse it with
/// 401. Only with OPENSTATION_TEST_NETWORK=1 (ordinary runs stay offline).
#[test]
fn https_reaches_a_provider_when_asked() {
    if std::env::var("OPENSTATION_TEST_NETWORK").as_deref() != Ok("1") {
        return;
    }
    assistant_on();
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
    let head = ai_core::http::system()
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
