//! Running a program for the sign-in sources (`credential_process`, the AWS
//! CLI, the Azure CLI) with a time limit and a cap on what is read: the body
//! of [`super::SystemEnv::run`], the one place ai-core's cloud sources start
//! a program.
//!
//! What a program prints may be a secret: it is handed back to the caller
//! and never put into an error message here.

use super::CmdOut;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// How long a program may run before it is stopped.
// ASSUMPTION: OpenStation's choice. AWS documents no time limit for
// `credential_process`; a minute leaves room for a tool that signs in over
// the network, and stdin is closed, so nothing waits for typing.
pub const RUN_LIMIT: Duration = Duration::from_secs(60);

/// The most a program may write to standard output, and the most of its
/// standard error that is read (bytes).
// ASSUMPTION: OpenStation's choice; credentials in JSON are well under a
// kilobyte, so 64 KiB rejects only a program that is not answering what was
// asked.
pub const OUTPUT_CAP: usize = 64 * 1024;

/// How often a running program is looked at.
const POLL: Duration = Duration::from_millis(15);

/// A program's output stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stream {
    Out,
    Err,
}

/// What one reader thread found.
#[derive(Debug)]
enum Piece {
    /// The whole stream (at most the cap).
    Done(Stream, Vec<u8>),
    /// The stream went past the cap.
    TooMuch(Stream),
}

/// A running program, as far as watching it needs.
trait Running {
    /// `Some(success)` once it has ended.
    fn try_wait(&mut self) -> std::io::Result<Option<bool>>;
    /// Stop it and wait for it.
    fn stop(&mut self);
}

impl Running for std::process::Child {
    fn try_wait(&mut self) -> std::io::Result<Option<bool>> {
        std::process::Child::try_wait(self).map(|s| s.map(|s| s.success()))
    }

    fn stop(&mut self) {
        // Already ended, or cannot be stopped: nothing more to do.
        let _ = self.kill();
        let _ = self.wait();
    }
}

/// Run `argv` (`shell`: through `cmd /C` on Windows, for `.cmd` programs
/// such as `az`; ignored elsewhere), with stdin closed, at most `limit`
/// long and reading at most `cap` bytes of each output stream.
///
/// # Errors
/// The program cannot start, runs too long or prints too much. The text
/// names the program, never what it printed.
pub fn run_limited(
    argv: &[String],
    shell: bool,
    limit: Duration,
    cap: usize,
) -> Result<CmdOut, String> {
    let Some((program, args)) = argv.split_first() else {
        return Err("no program to run".to_owned());
    };
    let mut cmd = if shell && cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C").args(argv);
        c
    } else {
        let mut c = Command::new(program);
        c.args(args);
        c
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{program} could not start: {e}"))?;
    let (tx, rx) = channel();
    let readers = [
        child
            .stdout
            .take()
            .map(|s| reader(s, Stream::Out, cap, tx.clone())),
        child
            .stderr
            .take()
            .map(|s| reader(s, Stream::Err, cap, tx.clone())),
    ];
    drop(tx);
    if readers.iter().any(|r| !matches!(r, Some(Ok(())))) {
        child.stop();
        return Err(format!("the output of {program} cannot be read"));
    }
    watch(&mut child, &rx, program, limit, cap)
}

/// Read `stream` on a thread of its own, at most `cap` bytes.
fn reader(
    stream: impl Read + Send + 'static,
    which: Stream,
    cap: usize,
    tx: Sender<Piece>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("openstation-signin-output".to_owned())
        .spawn(move || {
            // The receiver may be gone (the program was stopped): fine.
            let _ = tx.send(read_capped(stream, which, cap));
        })
        .map(|_| ())
}

/// The whole stream, or [`Piece::TooMuch`] once it passes `cap` bytes (it
/// is not read further). A read error ends the stream.
fn read_capped(stream: impl Read, which: Stream, cap: usize) -> Piece {
    let mut buf = Vec::new();
    let limit = u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1);
    // A read error keeps what came before it: the program's exit status
    // still decides.
    let _ = stream.take(limit).read_to_end(&mut buf);
    if buf.len() > cap {
        Piece::TooMuch(which)
    } else {
        Piece::Done(which, buf)
    }
}

/// Wait for `proc` to end and for both streams, at most until `limit` has
/// passed; stop it when it runs too long or prints too much.
fn watch(
    proc: &mut dyn Running,
    rx: &Receiver<Piece>,
    program: &str,
    limit: Duration,
    cap: usize,
) -> Result<CmdOut, String> {
    let deadline = Instant::now() + limit;
    let too_long = || {
        let s = limit.as_secs().max(1);
        let unit = if s == 1 { "second" } else { "seconds" };
        format!("{program} did not finish within {s} {unit} and was stopped")
    };
    let too_much = |which: Stream| {
        let stream = match which {
            Stream::Out => "standard output",
            Stream::Err => "standard error",
        };
        format!(
            "{program} printed more than {} KiB to its {stream} and was stopped",
            cap / 1024
        )
    };
    let mut out: Option<Vec<u8>> = None;
    let mut err: Option<Vec<u8>> = None;
    // Keep a reader's stream; the stream that went past the cap, if any.
    let keep = |piece: Piece, out: &mut Option<Vec<u8>>, err: &mut Option<Vec<u8>>| match piece {
        Piece::Done(Stream::Out, b) => {
            *out = Some(b);
            Ok(())
        }
        Piece::Done(Stream::Err, b) => {
            *err = Some(b);
            Ok(())
        }
        Piece::TooMuch(which) => Err(which),
    };
    // Both readers have reported (or are gone): wait by sleeping.
    let mut closed = false;
    let ok = loop {
        if closed {
            std::thread::sleep(POLL);
        } else {
            match rx.recv_timeout(POLL) {
                Ok(piece) => {
                    if let Err(which) = keep(piece, &mut out, &mut err) {
                        proc.stop();
                        return Err(too_much(which));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => closed = true,
            }
        }
        match proc.try_wait() {
            Ok(Some(ok)) => break ok,
            Ok(None) if Instant::now() >= deadline => {
                proc.stop();
                return Err(too_long());
            }
            Ok(None) => {}
            Err(e) => {
                proc.stop();
                return Err(format!("{program} cannot be watched: {e}"));
            }
        }
    };
    // It ended; its streams close with it (unless a program it started
    // keeps them open: then the deadline still holds).
    while out.is_none() || err.is_none() {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.max(POLL)) {
            Ok(piece) => {
                if let Err(which) = keep(piece, &mut out, &mut err) {
                    return Err(too_much(which));
                }
            }
            Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(RecvTimeoutError::Timeout) => return Err(too_long()),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(CmdOut {
        status_ok: ok,
        stdout: String::from_utf8_lossy(&out.unwrap_or_default()).into_owned(),
        stderr_first_line: String::from_utf8_lossy(&err.unwrap_or_default())
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A program that ends after `polls_left` looks (never, with `None`).
    struct Fake {
        polls_left: Option<u32>,
        ok: bool,
        stopped: bool,
    }

    impl Running for Fake {
        fn try_wait(&mut self) -> std::io::Result<Option<bool>> {
            match &mut self.polls_left {
                Some(0) => Ok(Some(self.ok)),
                Some(n) => {
                    *n -= 1;
                    Ok(None)
                }
                None => Ok(None),
            }
        }
        fn stop(&mut self) {
            self.stopped = true;
        }
    }

    fn fake(polls_left: Option<u32>, ok: bool) -> Fake {
        Fake {
            polls_left,
            ok,
            stopped: false,
        }
    }

    /// An endless stream.
    struct Endless;
    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            buf.fill(b'x');
            Ok(buf.len())
        }
    }

    #[test]
    fn output_is_read_up_to_the_cap_and_no_further() {
        match read_capped(Cursor::new(b"0123456789".to_vec()), Stream::Out, 10) {
            Piece::Done(Stream::Out, b) => assert_eq!(b, b"0123456789"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            read_capped(Cursor::new(b"0123456789!".to_vec()), Stream::Err, 10),
            Piece::TooMuch(Stream::Err)
        ));
        // An endless program's output is not read to its end.
        assert!(matches!(
            read_capped(Endless, Stream::Out, 1024),
            Piece::TooMuch(Stream::Out)
        ));
    }

    #[test]
    fn a_program_that_runs_too_long_is_stopped() {
        let (tx, rx) = channel::<Piece>();
        let mut p = fake(None, true);
        let started = Instant::now();
        let e = watch(&mut p, &rx, "slow-tool", Duration::from_millis(80), 1024).unwrap_err();
        assert!(p.stopped);
        assert!(started.elapsed() >= Duration::from_millis(80));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(
            e,
            "slow-tool did not finish within 1 second and was stopped"
        );
        drop(tx);
    }

    #[test]
    fn a_program_that_prints_too_much_is_stopped_and_its_output_is_not_shown() {
        let (tx, rx) = channel();
        tx.send(Piece::TooMuch(Stream::Out)).unwrap();
        let mut p = fake(None, true);
        let e = watch(
            &mut p,
            &rx,
            "chatty-tool",
            Duration::from_secs(30),
            64 * 1024,
        )
        .unwrap_err();
        assert!(p.stopped);
        assert_eq!(
            e,
            "chatty-tool printed more than 64 KiB to its standard output and was stopped"
        );
    }

    #[test]
    fn a_finished_program_hands_back_its_output() {
        let (tx, rx) = channel();
        tx.send(Piece::Done(Stream::Out, b"{\"Version\": 1}\n".to_vec()))
            .unwrap();
        tx.send(Piece::Done(
            Stream::Err,
            b"  first line  \nsecond line\n".to_vec(),
        ))
        .unwrap();
        drop(tx);
        let mut p = fake(Some(2), false);
        let out = watch(&mut p, &rx, "tool", Duration::from_secs(30), 1024).unwrap();
        assert!(!p.stopped);
        assert_eq!(
            out,
            CmdOut {
                status_ok: false,
                stdout: "{\"Version\": 1}\n".to_owned(),
                stderr_first_line: "first line".to_owned(),
            }
        );
    }

    #[test]
    fn streams_held_open_after_the_end_still_meet_the_deadline() {
        // The program ended, but something keeps its output open: the
        // reader never reports, and the wait ends at the deadline.
        let (tx, rx) = channel::<Piece>();
        let mut p = fake(Some(0), true);
        let e = watch(&mut p, &rx, "tool", Duration::from_millis(60), 1024).unwrap_err();
        assert!(e.contains("did not finish"), "{e}");
        drop(tx);
    }

    #[test]
    fn nothing_to_run_is_refused() {
        assert_eq!(
            run_limited(&[], false, RUN_LIMIT, OUTPUT_CAP).unwrap_err(),
            "no program to run"
        );
    }
}
