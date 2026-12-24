//! With the assistant off, the curl transport refuses a provider request
//! before it starts curl or writes anything. One test in a process of its
//! own, so no other test can switch the assistant on meanwhile (the network
//! guard's state is one per process).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::curl::Curl;
use ai_core::http::{HttpError, HttpRequest, Transport};
use netguard::{ASSISTANT_OFF, Purpose};
use std::sync::atomic::AtomicBool;

#[test]
fn refused_request_starts_no_curl() {
    assert!(!netguard::policy().assistant);
    // A program that does not exist: had it been started, the answer would
    // be "curl was not found", not the guard's refusal.
    let program = std::env::temp_dir().join("openstation-no-such-curl-for-the-guard-test");
    assert!(!program.exists());
    let curl = Curl::with_program(&program);
    // A body over 1 MiB, which would need a temporary file.
    let req = HttpRequest::post_json(
        "http://127.0.0.1:9/v1/messages",
        &serde_json::json!({ "text": "x".repeat(2 * 1024 * 1024) }),
    );
    let e = curl
        .send(&req, &mut |_| true, &AtomicBool::new(false))
        .unwrap_err();
    assert_eq!(e, HttpError::Denied(ASSISTANT_OFF.to_owned()));
    // One refused provider attempt, and no program started or asked about.
    let seen: Vec<(Purpose, bool)> = netguard::attempts()
        .iter()
        .map(|a| (a.purpose, a.allowed))
        .collect();
    assert_eq!(seen, [(Purpose::AiProvider, false)]);
    // No temporary body file was written for this process.
    let mine = format!("openstation-curl-{}-", std::process::id());
    let left: Vec<_> = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(&mine))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}
