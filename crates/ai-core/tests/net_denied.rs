//! With the assistant off, every network site of ai-core is refused by the
//! network guard before it reaches anything: the transports, the mock
//! sign-in server, the sign-in listener and the credential commands. One
//! test in a process of its own, so no other test can switch the assistant
//! on meanwhile (the guard's state is one per process).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::auth::{Env, SystemEnv};
use ai_core::http::{HttpError, HttpRequest, Transport};
use ai_core::oauth::mock::{MockAuth, MockConfig, PlainHttp};
use ai_core::oauth::{LoopHost, Loopback, OAuthError};
use ai_core::secrets::Helpers;
use netguard::{ASSISTANT_OFF, Purpose, Reach};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// A listener of the test's own on this computer, and the request for it.
fn target() -> (TcpListener, HttpRequest) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let req = HttpRequest::post_json(
        format!("http://127.0.0.1:{port}/v1/messages"),
        &serde_json::json!({}),
    );
    (listener, req)
}

/// Nothing connected to `listener`.
fn untouched(listener: &TcpListener) {
    // A connection made would be waiting by now; give it a moment anyway.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        listener.accept().map(|_| ()).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "something connected past the guard"
    );
}

#[test]
fn every_site_is_refused_while_the_assistant_is_off() {
    assert!(!netguard::policy().assistant);
    let idle = AtomicBool::new(false);

    // The plain transport (every system), a provider call and a sign-in.
    let (listener, req) = target();
    let e = PlainHttp.send(&req, &mut |_| true, &idle).unwrap_err();
    assert_eq!(e, HttpError::Denied(ASSISTANT_OFF.to_owned()));
    let signin = HttpRequest {
        purpose: Purpose::SignIn,
        ..req.clone()
    };
    let e = PlainHttp.send(&signin, &mut |_| true, &idle).unwrap_err();
    assert_eq!(e.to_string(), ASSISTANT_OFF);
    untouched(&listener);

    // The system's transport: WinHTTP on Windows (elsewhere there is none
    // yet, and it sends nothing).
    #[cfg(windows)]
    {
        let e = ai_core::http::system()
            .send(&req, &mut |_| true, &idle)
            .unwrap_err();
        assert_eq!(e, HttpError::Denied(ASSISTANT_OFF.to_owned()));
        untouched(&listener);
    }

    // The mock sign-in server does not open its port.
    assert_eq!(
        MockAuth::start(MockConfig::default()).unwrap_err(),
        ASSISTANT_OFF
    );
    // The browser's answer has no listener (the sentence inside another,
    // without its full stop).
    match Loopback::bind(LoopHost::Ip4, 0, "/cb") {
        Err(OAuthError::Local(why)) => {
            assert!(why.contains(ASSISTANT_OFF.trim_end_matches('.')), "{why}");
        }
        other => panic!("expected the guard's refusal, got {other:?}"),
    }
    // Credential commands do not start: the refusal, not "could not start".
    let argv = vec!["openstation-no-such-program".to_owned()];
    assert_eq!(SystemEnv.run(&argv, false).unwrap_err(), ASSISTANT_OFF);
    assert_eq!(
        Helpers::default()
            .token("exit 0", Duration::from_secs(60))
            .unwrap_err(),
        ASSISTANT_OFF
    );

    // Every attempt is recorded, refused, with its purpose.
    let seen: Vec<(Purpose, bool)> = netguard::attempts()
        .iter()
        .map(|a| (a.purpose, a.allowed))
        .collect();
    let mut want = vec![(Purpose::AiProvider, false), (Purpose::SignIn, false)];
    if cfg!(windows) {
        want.push((Purpose::AiProvider, false));
    }
    want.extend([
        (Purpose::SignIn, false),
        (Purpose::SignIn, false),
        (Purpose::TokenHelper, false),
        (Purpose::TokenHelper, false),
    ]);
    assert_eq!(seen, want);
    assert!(matches!(
        &netguard::attempts()[0].reach,
        Reach::Connect { host, .. } if host == "127.0.0.1"
    ));

    // And the guard was the only thing in the way: with the assistant on,
    // the same request reaches the listener.
    netguard::allow(|p| p.assistant = true);
    let sent = std::thread::spawn(move || {
        let _ = PlainHttp.send(&req, &mut |_| true, &AtomicBool::new(false));
    });
    let mut reached = false;
    for _ in 0..200 {
        if listener.accept().is_ok() {
            reached = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(reached, "the request did not arrive with the assistant on");
    drop(listener);
    let _ = sent.join();
}
