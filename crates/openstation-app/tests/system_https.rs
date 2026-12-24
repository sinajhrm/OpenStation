//! E2E SC-M8-30: AI providers through the system's own HTTPS client and
//! key store. The assistant talks to a scripted provider on `127.0.0.1`
//! through the `curl` transport (macOS and Linux use it; Windows ships
//! `curl.exe`, so the same code runs here), with its key in a store in
//! memory: a turn streams in pieces, a second one is stopped during its
//! stream, a third is refused with 401.
//!
//! No real key store and no internet: the key is made up and kept in a
//! store in memory (`AiSettings::with_store`), the server is this test's
//! own on `127.0.0.1`, and the network guard allows provider requests in
//! this process only. On Windows a missing `curl.exe` fails the test
//! (Windows 10 and 11 ship it); elsewhere a missing curl is said and the
//! test returns (CI installs curl on Linux).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

#[path = "common/fake_provider.rs"]
#[allow(dead_code)]
mod fake_provider;

use ai_core::curl::Curl;
use ai_core::http::Transport;
use ai_core::secrets::{MemoryStore, Redactor, SecretStore, key_name};
use fake_provider::{FakeProvider, Reply};
use openstation_app::assistant::{self, AiSettings, Session, Shown};
use openstation_app::hook::AppAutomation;
use openstation_app::settings::PermissionMode;
use openstation_app::state::AppState;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The system's curl. Windows 10 and 11 ship curl.exe, so on Windows a
/// missing curl fails the test instead of skipping it.
fn system_curl() -> Option<Curl> {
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
        "curl was not found at {}: SC-M8-30 is not run here",
        curl.program().display()
    );
    None
}

/// Waits until `done` holds, for at most `limit`; whether it did.
fn within(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while !done() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn sc_m8_30_system_https_and_keys() {
    // Provider requests are allowed in this test process ("Use the
    // assistant" on, for the network guard); the server is on 127.0.0.1.
    netguard::allow(|p| p.assistant = true);
    let Some(curl) = system_curl() else { return };
    let curl: Arc<dyn Transport> = Arc::new(curl);
    // The whole command line curl is started with: nothing else, so the
    // key, the address and the body go through its standard input only.
    assert_eq!(Curl::argv(), ["-q", "-K", "-"]);

    // A made-up key, never a real one.
    let key = "osk-scm830-4f3e2d1c0b9a-made-up";
    let pieces = ["The table ", "is a fixture ", "left of the robot."];
    let model = "claude-opus-5-5";
    // The third answer's error repeats the key, as some servers do: what
    // the user is shown has it masked.
    let refused = format!("invalid x-api-key {key}");
    let server = FakeProvider::start(vec![
        Reply::Answer {
            status: 200,
            content_type: "text/event-stream",
            pieces: fake_provider::anthropic_stream(model, &pieces),
            gap: Duration::from_millis(150),
        },
        Reply::Held {
            pieces: vec![
                fake_provider::anthropic_start(model)
                    + &fake_provider::anthropic_text("The plate "),
            ],
            gap: Duration::ZERO,
            limit: Duration::from_secs(10),
        },
        Reply::Answer {
            status: 401,
            content_type: "application/json",
            pieces: vec![fake_provider::anthropic_error(
                "authentication_error",
                &refused,
            )],
            gap: Duration::ZERO,
        },
    ]);

    // GIVEN a provider at the scripted server, its key in a store in memory.
    let store = Arc::new(MemoryStore::default());
    let mut ai = AiSettings::with_store(None, store.clone());
    let mut p = ai_core::providers::presets()
        .into_iter()
        .map(|x| x.provider)
        .find(|x| x.id == "anthropic")
        .expect("the anthropic preset");
    p.base_url = server.base_url();
    ai.providers.push(p.clone());
    store.set(&key_name(&p.id), key).unwrap();
    assert!(Redactor::scrub(key) == key, "registered before any request");
    let mut app = AppAutomation::new(AppState::demo());

    // WHEN the assistant sends a turn, THEN the answer arrives in pieces.
    let started = Instant::now();
    let mut texts: Vec<(Duration, String)> = Vec::new();
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        Arc::clone(&curl),
        &p,
        "Where is the table?",
        PermissionMode::Ask,
        4,
        &mut |e| {
            if let ai_core::Event::Text(t) = e {
                texts.push((started.elapsed(), t.clone()));
            }
        },
    )
    .unwrap();
    let joined: String = texts.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(joined, pieces.concat());
    assert!(texts.len() >= pieces.len(), "{texts:?}");
    // The server waited 150 ms before each piece: pieces that came at once
    // would mean the stream was held back to its end.
    let spread = texts[texts.len() - 1].0 - texts[0].0;
    assert!(
        spread >= Duration::from_millis(250),
        "the pieces arrived together ({spread:?}): {texts:?}"
    );
    assert!(
        matches!(chat.transcript.last(), Some(Shown::Assistant { text, .. }) if *text == pieces.concat()),
        "{:?}",
        chat.transcript.last()
    );

    // WHEN a second turn is stopped during its stream, THEN Stop ends it:
    // curl is ended and the server sees the connection go within a second.
    let mut s = Session::new(&ai, p.clone(), Arc::clone(&curl), Arc::new(|| {}));
    s.send(&mut app, "And the plate?").unwrap();
    assert!(
        within(Duration::from_secs(10), || {
            s.poll(false, &mut |_| {});
            !s.live.text.is_empty()
        }),
        "the second answer never began"
    );
    assert_eq!(s.live.text, "The plate ");
    let stopped_at = Instant::now();
    s.stop();
    assert!(!s.busy());
    assert!(
        matches!(s.chat.transcript.last(), Some(Shown::Notice(n)) if n == "stopped"),
        "{:?}",
        s.chat.transcript.last()
    );

    // WHEN a third turn is refused with 401, THEN the provider's message is
    // shown, with the key masked.
    let e = assistant::ask_headless(
        &mut app,
        &ai,
        Arc::clone(&curl),
        &p,
        "Hello again",
        PermissionMode::Ask,
        4,
        &mut |_| {},
    )
    .unwrap_err();
    // (A failure prints the sentence scrubbed: the key never reaches the
    // test's output.)
    assert!(!e.contains(key), "the error shows the key");
    assert!(
        e.contains("invalid x-api-key ••••"),
        "{}",
        Redactor::scrub(&e)
    );

    // THEN the server saw the key header on every request, the Messages
    // address, and the second connection closed within a second of Stop.
    let seen = server.finish();
    assert_eq!(seen.len(), 3);
    for one in &seen {
        assert_eq!(one.request_line, "POST /v1/messages HTTP/1.1");
        // Compared, never printed.
        assert!(
            one.header("x-api-key") == Some(key),
            "the key header was not the key"
        );
        assert!(
            one.header("anthropic-version").is_some(),
            "no anthropic-version header"
        );
        assert!(
            serde_json::from_slice::<serde_json::Value>(&one.body).is_ok(),
            "the body arrived whole"
        );
    }
    let gone = seen[1]
        .gone_at
        .expect("the stopped request's connection was never closed");
    let answer = gone.saturating_duration_since(stopped_at);
    eprintln!("Stop ended the stream's connection after {answer:?}");
    assert!(answer < Duration::from_secs(1), "{answer:?}");
    // The key read for the requests is scrubbed from every text now.
    assert!(
        Redactor::scrub(&format!("[{key}]")) == "[••••]",
        "the key is not registered with the Redactor"
    );
    assert!(
        !assistant::chat_text(&chat, assistant::ChatForm::Json).contains(key),
        "the chat holds the key"
    );
    // The guard saw three provider requests to this computer, all allowed.
    let asked: Vec<_> = netguard::attempts()
        .into_iter()
        .filter(|a| a.purpose == netguard::Purpose::AiProvider)
        .collect();
    assert_eq!(asked.len(), 3, "{asked:?}");
    for a in &asked {
        assert!(a.allowed, "{a:?}");
        assert!(
            matches!(&a.reach, netguard::Reach::Connect { host, .. } if host == "127.0.0.1"),
            "{a:?}"
        );
    }
}
