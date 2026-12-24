//! Running one input in-process: a panic is caught, a time-out is noticed.
//!
//! [`run_guarded`] runs the work on a thread of its own under
//! `catch_unwind` and waits for it at most `timeout`. It never installs a
//! process-wide panic hook: the tests of one binary run on parallel threads
//! and share the hook, so the default hook's line on stderr stays (it is
//! harmless). A thread that runs past its time cannot be stopped from inside
//! the process; it is reported and left running. Only the process model of
//! [`crate::pool`] can kill work that never ends, or survive an abort or a
//! stack overflow.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

/// What became of one guarded run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome<R> {
    /// The work returned this value.
    Done(R),
    /// The work panicked with this message.
    Panicked(String),
    /// The work did not finish within the time-out. Its thread is still
    /// running.
    TimedOut,
    /// No thread could be started for the work (the system refused, for
    /// example out of memory); the work did not run.
    NotStarted(String),
}

/// Run `f` on a new thread with the platform's default stack size, catch a
/// panic, and wait at most `timeout`.
pub fn run_guarded<R: Send + 'static>(
    f: impl FnOnce() -> R + Send + 'static,
    timeout: Duration,
) -> Outcome<R> {
    run_on(thread::Builder::new(), f, timeout)
}

/// [`run_guarded`] on a thread with a stack of `stack_bytes`, for work that
/// recurses deeply (a parser or checker fed nested input).
pub fn run_guarded_with_stack<R: Send + 'static>(
    f: impl FnOnce() -> R + Send + 'static,
    timeout: Duration,
    stack_bytes: usize,
) -> Outcome<R> {
    run_on(thread::Builder::new().stack_size(stack_bytes), f, timeout)
}

fn run_on<R: Send + 'static>(
    builder: thread::Builder,
    f: impl FnOnce() -> R + Send + 'static,
    timeout: Duration,
) -> Outcome<R> {
    let (tx, rx) = mpsc::channel::<Result<R, String>>();
    let spawned = builder.name("fuzzkit-guard".into()).spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(f)).map_err(|p| panic_message(p.as_ref()));
        // The receiver is gone only when the caller timed out; nobody is
        // waiting for the answer then.
        let _ = tx.send(result);
    });
    let handle = match spawned {
        Ok(h) => h,
        Err(e) => return Outcome::NotStarted(format!("cannot start a thread for the work: {e}")),
    };
    match rx.recv_timeout(timeout) {
        Ok(result) => {
            // The thread has sent its last message and ends now.
            let _ = handle.join();
            match result {
                Ok(value) => Outcome::Done(value),
                Err(message) => Outcome::Panicked(message),
            }
        }
        Err(RecvTimeoutError::Timeout) => Outcome::TimedOut,
        Err(RecvTimeoutError::Disconnected) => {
            let _ = handle.join();
            Outcome::Panicked("the work ended without an answer".to_owned())
        }
    }
}

/// The message of a panic payload: the text of `panic!("...")` (a `&str` or
/// a `String`), or a placeholder for any other payload.
pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "a panic whose payload is not text".to_owned()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::time::Instant;

    #[test]
    fn guard_returns_the_value() {
        assert_eq!(
            run_guarded(|| 6 * 7, Duration::from_secs(10)),
            Outcome::Done(42)
        );
    }

    #[test]
    fn guard_reports_a_panic_message() {
        let out = run_guarded(
            || -> u8 { panic!("boom on a static text") },
            Duration::from_secs(10),
        );
        assert_eq!(out, Outcome::Panicked("boom on a static text".to_owned()));

        let n = 17;
        let out = run_guarded(
            move || -> u8 { panic!("boom number {n}") },
            Duration::from_secs(10),
        );
        assert_eq!(out, Outcome::Panicked("boom number 17".to_owned()));

        let out = run_guarded(
            || -> u8 { std::panic::panic_any(5_u32) },
            Duration::from_secs(10),
        );
        assert_eq!(
            out,
            Outcome::Panicked("a panic whose payload is not text".to_owned())
        );
    }

    #[test]
    fn guard_reports_a_timeout() {
        // The work waits for a message that comes only after the check, so
        // the thread ends once the test is done with it.
        let (release, wait) = mpsc::channel::<()>();
        let started = Instant::now();
        let out = run_guarded(
            move || {
                let _ = wait.recv_timeout(Duration::from_secs(30));
                1_u8
            },
            Duration::from_millis(100),
        );
        let waited = started.elapsed();
        assert_eq!(out, Outcome::TimedOut);
        assert!(
            waited >= Duration::from_millis(100),
            "returned early: {waited:?}"
        );
        assert!(
            waited < Duration::from_secs(10),
            "waited far too long: {waited:?}"
        );
        release.send(()).unwrap();
    }

    #[test]
    fn guard_with_a_big_stack_survives_deep_recursion() {
        fn depth(n: u32) -> u32 {
            // Keep a buffer per frame so the recursion really uses stack.
            let buf = std::hint::black_box([n as u8; 256]);
            if n == 0 {
                u32::from(buf[0])
            } else {
                1 + depth(n - 1)
            }
        }
        // About 20 000 frames of at least 256 bytes: over 5 MB, more than a
        // default 2 MiB thread stack holds, well within 64 MiB.
        let out = run_guarded_with_stack(|| depth(20_000), Duration::from_secs(30), 64 << 20);
        assert_eq!(out, Outcome::Done(20_000));
    }
}
