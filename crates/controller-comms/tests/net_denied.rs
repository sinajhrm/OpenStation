//! Without a Controller permit the network guard refuses every connection
//! and listener of this crate before anything is reached; with one (as
//! `controller.connect` holds it) the same connection goes through, and
//! after it is dropped the refusal is back. One test in a process of its
//! own: the guard's state is one per process.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use controller_comms::{
    MockController, MockOptions, Request, TcpTransport, Transport, TransportError,
};
use netguard::{Purpose, Reach};
use std::net::TcpListener;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

/// Nothing connected to `listener`.
fn untouched(listener: &TcpListener) {
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        listener.accept().map(|_| ()).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "something connected past the guard"
    );
}

#[test]
fn connect_without_a_permit_is_denied() {
    let refused = Purpose::Controller.refusal();
    // A listener of the test's own on this computer stands in for a
    // controller.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let get = Request::new("GET", "/rw/system");

    let error = TcpTransport::new("127.0.0.1", port)
        .send(&get, WAIT)
        .unwrap_err();
    assert_eq!(error, TransportError::Denied(refused.to_string()));
    untouched(&listener);
    // A name is not even looked up (`.invalid` never resolves, RFC 2606:
    // a lookup would give another error).
    let error = TcpTransport::new("controller.invalid", 80)
        .send(&get, WAIT)
        .unwrap_err();
    assert_eq!(error, TransportError::Denied(refused.to_string()));
    // The mock controller opens no port either.
    let error = MockController::start(MockOptions::default()).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(error.to_string(), refused);

    let seen: Vec<(Purpose, bool, Reach)> = netguard::attempts()
        .into_iter()
        .map(|a| (a.purpose, a.allowed, a.reach))
        .collect();
    assert_eq!(
        seen,
        [
            (
                Purpose::Controller,
                false,
                Reach::Connect {
                    host: "127.0.0.1".to_string(),
                    port
                }
            ),
            (
                Purpose::Controller,
                false,
                Reach::Connect {
                    host: "controller.invalid".to_string(),
                    port: 80
                }
            ),
            (Purpose::Controller, false, Reach::Listen { port: 0 }),
        ]
    );

    // With a permit, the mock controller starts and a connection reaches
    // it ...
    let permit = netguard::permit(Purpose::Controller).unwrap();
    let mock = MockController::start(MockOptions::default()).unwrap();
    let answer = TcpTransport::new("127.0.0.1", mock.port())
        .send(&get, WAIT)
        .unwrap();
    // The mock asks for a sign-in first: an answer all the same.
    assert!(
        answer.status == 200 || answer.status == 401,
        "{}",
        answer.status
    );
    drop(mock);
    // ... and once it is dropped, the refusal is back.
    drop(permit);
    let error = TcpTransport::new("127.0.0.1", port)
        .send(&get, WAIT)
        .unwrap_err();
    assert_eq!(error, TransportError::Denied(refused.to_string()));
    untouched(&listener);
}
