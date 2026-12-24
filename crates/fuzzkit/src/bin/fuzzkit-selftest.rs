//! A worker for fuzzkit's own pool tests (`tests/pool.rs`).
//!
//! It serves requests on standard input with [`fuzzkit::pool::serve`] and
//! does what the first byte of each input says:
//!
//! - `o` answer clean, `n` answer novel;
//! - `f` report a failure whose record is the rest of the input;
//! - `t` report a failure whose record names the request's tag (`tag=<n>`);
//! - `p` panic (caught by `serve` and answered as a failure);
//! - `x` exit at once with code 101 (stands in for an abort, without the
//!   error dialog a real abort can open on Windows);
//! - `s` sleep for 60 seconds (the pool must kill it as a hang).
//!
//! Anything else is answered clean.
//!
//! Started with `--stall` it sleeps for 60 seconds before it reads anything
//! (a worker stuck in its set-up: the pool must not block writing to it).
//!
//! It is a test fixture, not a tool.

use std::io;
use std::process::ExitCode;
use std::time::Duration;

fn main() -> ExitCode {
    // Panics are answered as failures; the default hook's message on
    // standard error would only add noise to the test output.
    std::panic::set_hook(Box::new(|_| {}));
    if std::env::args().skip(1).any(|a| a == "--stall") {
        std::thread::sleep(Duration::from_secs(60));
    }
    let served =
        fuzzkit::pool::serve(
            io::stdin().lock(),
            io::stdout().lock(),
            |input, tag| match input.first() {
                Some(b'n') => Ok(true),
                Some(b'f') => {
                    Err(String::from_utf8_lossy(input.get(1..).unwrap_or_default()).into_owned())
                }
                Some(b't') => Err(format!("tag={tag}")),
                Some(b'p') => planted_panic(),
                Some(b'x') => std::process::exit(101),
                Some(b's') => {
                    std::thread::sleep(Duration::from_secs(60));
                    Ok(false)
                }
                _ => Ok(false),
            },
        );
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(2),
    }
}

/// The panic the `p` request asks for: the very thing the pool test checks.
#[allow(
    clippy::panic,
    reason = "a test fixture whose job is to panic on request"
)]
fn planted_panic() -> ! {
    panic!("selftest panic on request")
}
