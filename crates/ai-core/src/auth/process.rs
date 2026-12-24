//! Running a program for the sign-in sources (`credential_process`, the AWS
//! CLI, the Azure CLI): the one place in ai-core's `auth` that starts a
//! program, behind both [`super::SystemEnv::run`] and
//! [`super::SystemEnv::run_limited`] (docs/decisions.md, package M8-3b-5c).
//!
//! - No shell: the first element of the command line is started directly,
//!   with the others as its arguments.
//! - Stdin is closed; each output is read by a thread of its own, at most
//!   [`RunLimits::max_output`] bytes of it.
//! - The program is killed and waited for when it runs longer than
//!   [`RunLimits::timeout`], prints more than the cap or Stop is pressed.
//! - What it prints is handed back to the caller and never put into an
//!   error message here: it may be a secret.

use super::{CmdOut, RunLimits};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// How long a program run through [`super::SystemEnv::run`] may run before
/// it is stopped.
// ASSUMPTION: OpenStation's choice. AWS documents no time limit for
// `credential_process`; a minute leaves room for a tool that signs in over
// the network, and stdin is closed, so nothing waits for typing.
pub const RUN_LIMIT: Duration = Duration::from_secs(60);

/// The most bytes of each output of a program run through
/// [`super::SystemEnv::run`] that are read.
// ASSUMPTION: OpenStation's choice; credentials in JSON are well under a
// kilobyte, so 64 KiB rejects only a program that is not answering what was
// asked.
pub const OUTPUT_CAP: usize = 64 * 1024;

/// The limits of [`super::SystemEnv::run`], which is given none:
/// [`RUN_LIMIT`], [`OUTPUT_CAP`] and no Stop flag.
pub const PLAIN: RunLimits<'static> = RunLimits {
    timeout: RUN_LIMIT,
    max_output: OUTPUT_CAP,
    cancel: None,
};

/// How often a running program is looked at (and the Stop flag read).
const POLL: Duration = Duration::from_millis(15);

/// Where a program named without an extension is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// As written only.
    AsWritten,
    /// As written; then, on Windows, as the `.cmd` of that name when no
    /// program of the name is found. The system starts a `.cmd` program
    /// through `cmd.exe` with its arguments quoted for it.
    OrCmd,
}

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
    /// Kill it and wait for it to end. Does nothing more on a program that
    /// has already ended.
    fn stop(&mut self);
}

impl Running for std::process::Child {
    fn try_wait(&mut self) -> std::io::Result<Option<bool>> {
        std::process::Child::try_wait(self).map(|s| s.map(|s| s.success()))
    }

    /// On Windows this ends the program started; a `.cmd` program is
    /// `cmd.exe`, and programs it started may run on until they end.
    fn stop(&mut self) {
        // Already ended, or cannot be killed: the wait still reaps it.
        let _ = self.kill();
        let _ = self.wait();
    }
}

/// Start `cmd` without a console window of its own. The optimized Windows
/// program has no console (it is built for the GUI subsystem), so a console
/// program it starts would otherwise open one for a moment; the pipes work
/// the same either way. Nothing changes on other systems
/// (docs/decisions.md, package REL-b1a).
pub(crate) fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW` (Microsoft's "Process Creation Flags").
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Run `argv` with no input, within `limits`, looking for the program as
/// `lookup` says.
///
/// # Errors
/// The program cannot start, cannot be watched, runs too long, prints too
/// much or is stopped. The text names the program as written (`argv[0]`)
/// and the limit, never its arguments or what it printed.
pub fn run(argv: &[String], limits: &RunLimits<'_>, lookup: Lookup) -> Result<CmdOut, String> {
    let Some((program, args)) = argv.split_first() else {
        return Err("no program to run".to_owned());
    };
    // A credential command may go online itself: the network guard allows
    // it only while the assistant is on. Its name is recorded, never its
    // arguments.
    netguard::check(
        netguard::Purpose::TokenHelper,
        netguard::Reach::Spawn {
            program: program.clone(),
        },
    )
    .map_err(|d| d.to_string())?;
    let start = |name: &str| {
        let mut cmd = Command::new(name);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        no_window(&mut cmd);
        cmd.spawn()
    };
    let could_not_start = |e: std::io::Error| format!("{program} could not start: {e}");
    let mut child = match start(program) {
        Ok(child) => child,
        // ASSUMPTION: the Azure CLI's Windows entry point is `az.cmd` (brief
        // m8-s3-clouds §9); the standard library looks only for `.exe` when
        // a name has no extension.
        Err(e) if lookup == Lookup::OrCmd && retry_as_cmd(program, e.kind(), cfg!(windows)) => {
            start(&format!("{program}.cmd")).map_err(could_not_start)?
        }
        Err(e) => return Err(could_not_start(e)),
    };
    let cap = limits.max_output;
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
    // The readers hold the only senders: the channel closes when both are
    // done.
    drop(tx);
    if readers.iter().any(|r| !matches!(r, Some(Ok(())))) {
        child.stop();
        return Err(format!("the output of {program} could not be read"));
    }
    watch(&mut child, &rx, program, limits)
}

/// Whether a program that failed to start with `kind` is tried again as
/// the `.cmd` of its name: on Windows, when it was not found and its name
/// has no extension.
fn retry_as_cmd(program: &str, kind: std::io::ErrorKind, windows: bool) -> bool {
    windows && kind == std::io::ErrorKind::NotFound && Path::new(program).extension().is_none()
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

/// Follow `proc` to its end and both of its streams to theirs; on every
/// give-up (time limit, too much output, Stop, a failed look) it is killed
/// and waited for, here and nowhere else.
fn watch(
    proc: &mut dyn Running,
    rx: &Receiver<Piece>,
    program: &str,
    limits: &RunLimits<'_>,
) -> Result<CmdOut, String> {
    let followed = follow(proc, rx, program, limits);
    if followed.is_err() {
        proc.stop();
    }
    followed
}

/// The program's answer, or why it was given up. The time limit covers the
/// whole run: a program that has ended while something it started keeps its
/// outputs open is still given up when the time is over.
fn follow(
    proc: &mut dyn Running,
    rx: &Receiver<Piece>,
    program: &str,
    limits: &RunLimits<'_>,
) -> Result<CmdOut, String> {
    let started = Instant::now();
    let mut status: Option<bool> = None;
    let mut out: Option<Vec<u8>> = None;
    let mut err: Option<Vec<u8>> = None;
    // Both readers have reported (or are gone): wait by sleeping.
    let mut closed = false;
    loop {
        if limits.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(format!("{program} was stopped"));
        }
        if status.is_none() {
            status = proc
                .try_wait()
                .map_err(|e| format!("{program} could not be watched: {e}"))?;
        }
        if let Some(ok) = status
            && (closed || (out.is_some() && err.is_some()))
        {
            return Ok(answer(ok, out, err));
        }
        if started.elapsed() >= limits.timeout {
            return Err(format!(
                "{program} did not finish within {} and was stopped",
                duration_text(limits.timeout)
            ));
        }
        if closed {
            std::thread::sleep(POLL);
            continue;
        }
        match rx.recv_timeout(POLL) {
            Ok(Piece::Done(Stream::Out, b)) => out = Some(b),
            Ok(Piece::Done(Stream::Err, b)) => err = Some(b),
            Ok(Piece::TooMuch(which)) => {
                let stream = match which {
                    Stream::Out => "standard output",
                    Stream::Err => "standard error",
                };
                return Err(format!(
                    "{program} printed more than {} to its {stream} and was stopped",
                    size_text(limits.max_output)
                ));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => closed = true,
        }
    }
}

/// What the caller gets: the exit status, standard output and the first
/// line of standard error.
fn answer(ok: bool, out: Option<Vec<u8>>, err: Option<Vec<u8>>) -> CmdOut {
    CmdOut {
        status_ok: ok,
        stdout: String::from_utf8_lossy(&out.unwrap_or_default()).into_owned(),
        stderr_first_line: String::from_utf8_lossy(&err.unwrap_or_default())
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned(),
    }
}

/// A time limit as people read it: "60 seconds", "1 second", "80 ms".
fn duration_text(d: Duration) -> String {
    match d.as_secs() {
        1 if d.subsec_nanos() == 0 => "1 second".to_owned(),
        s if s > 0 && d.subsec_nanos() == 0 => format!("{s} seconds"),
        _ => format!("{} ms", d.as_millis()),
    }
}

/// A size as people read it: "64 KiB", "8 bytes", "1 byte".
fn size_text(bytes: usize) -> String {
    match bytes {
        1 => "1 byte".to_owned(),
        b if b >= 1024 && b % 1024 == 0 => format!("{} KiB", b / 1024),
        b => format!("{b} bytes"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::AtomicBool;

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

    /// A program whose every look fails.
    struct Unwatchable {
        stopped: bool,
    }

    impl Running for Unwatchable {
        fn try_wait(&mut self) -> std::io::Result<Option<bool>> {
            Err(std::io::Error::other("gone"))
        }
        fn stop(&mut self) {
            self.stopped = true;
        }
    }

    fn limits(ms: u64, cap: usize, cancel: Option<&AtomicBool>) -> RunLimits<'_> {
        RunLimits {
            timeout: Duration::from_millis(ms),
            max_output: cap,
            cancel,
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
        // Nothing at all is within any cap.
        match read_capped(Cursor::new(Vec::new()), Stream::Out, 0) {
            Piece::Done(Stream::Out, b) => assert!(b.is_empty()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_program_that_runs_too_long_is_stopped() {
        let (tx, rx) = channel::<Piece>();
        let mut p = fake(None, true);
        let started = Instant::now();
        let e = watch(&mut p, &rx, "slow-tool", &limits(80, 1024, None)).unwrap_err();
        assert!(p.stopped);
        assert!(started.elapsed() >= Duration::from_millis(80));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(e, "slow-tool did not finish within 80 ms and was stopped");
        drop(tx);
    }

    #[test]
    fn a_program_that_prints_too_much_is_stopped_and_its_output_is_not_shown() {
        let (tx, rx) = channel();
        tx.send(Piece::TooMuch(Stream::Out)).unwrap();
        let mut p = fake(None, true);
        let e = watch(&mut p, &rx, "chatty-tool", &limits(30_000, 64 * 1024, None)).unwrap_err();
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
        let out = watch(&mut p, &rx, "tool", &limits(30_000, 1024, None)).unwrap();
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
        let e = watch(&mut p, &rx, "tool", &limits(60, 1024, None)).unwrap_err();
        assert_eq!(e, "tool did not finish within 60 ms and was stopped");
        assert!(
            p.stopped,
            "killed and waited for (nothing to do once ended)"
        );
        drop(tx);
    }

    #[test]
    fn nothing_to_run_is_refused() {
        assert_eq!(
            run(&[], &PLAIN, Lookup::AsWritten).unwrap_err(),
            "no program to run"
        );
        assert_eq!(
            run(&[], &PLAIN, Lookup::OrCmd).unwrap_err(),
            "no program to run"
        );
    }

    /// The limits of a run, over a pretend program: the answer, the time
    /// limit, outputs that never close, the cap, Stop and a failed look,
    /// each with the one sentence both kinds of caller get.
    #[test]
    fn limited_runs_stop_at_the_time_the_cap_and_stop() {
        // Ended with success, both outputs read: its answer.
        let (tx, rx) = channel();
        tx.send(Piece::Done(Stream::Err, b"warn\nmore".to_vec()))
            .unwrap();
        tx.send(Piece::Done(Stream::Out, b"{}".to_vec())).unwrap();
        let mut p = fake(Some(2), true);
        assert_eq!(
            watch(&mut p, &rx, "az", &limits(5_000, 8, None)),
            Ok(CmdOut {
                status_ok: true,
                stdout: "{}".to_owned(),
                stderr_first_line: "warn".to_owned(),
            })
        );
        assert!(!p.stopped);
        // Ended with an error: said so, with what it printed (the caller
        // decides what to show).
        tx.send(Piece::Done(Stream::Out, Vec::new())).unwrap();
        tx.send(Piece::Done(Stream::Err, b"e".to_vec())).unwrap();
        let mut p = fake(Some(0), false);
        let out = watch(&mut p, &rx, "az", &limits(5_000, 8, None)).unwrap();
        assert!(!out.status_ok && out.stdout.is_empty() && out.stderr_first_line == "e");
        // Never ends: given up at the time limit.
        let started = Instant::now();
        let mut p = fake(None, true);
        assert_eq!(
            watch(&mut p, &rx, "az", &limits(60, 8, None)),
            Err("az did not finish within 60 ms and was stopped".to_owned())
        );
        assert!(started.elapsed() >= Duration::from_millis(60));
        assert!(p.stopped);
        // Ended, but its outputs never close (a child of it holds them).
        let mut p = fake(Some(0), true);
        assert_eq!(
            watch(&mut p, &rx, "az", &limits(40, 8, None)),
            Err("az did not finish within 40 ms and was stopped".to_owned())
        );
        // Printed more than the cap: given up at once.
        tx.send(Piece::TooMuch(Stream::Out)).unwrap();
        let mut p = fake(None, true);
        assert_eq!(
            watch(&mut p, &rx, "az", &limits(5_000, 8, None)),
            Err("az printed more than 8 bytes to its standard output and was stopped".to_owned())
        );
        assert!(p.stopped);
        // Stop pressed.
        let stop = AtomicBool::new(true);
        let mut p = fake(None, true);
        assert_eq!(
            watch(&mut p, &rx, "az", &limits(5_000, 8, Some(&stop))),
            Err("az was stopped".to_owned())
        );
        assert!(p.stopped);
        // Cannot be watched.
        let mut p = Unwatchable { stopped: false };
        assert_eq!(
            watch(&mut p, &rx, "az", &limits(5_000, 8, None)),
            Err("az could not be watched: gone".to_owned())
        );
        assert!(p.stopped);
        drop(tx);
    }

    #[test]
    fn stop_pressed_while_it_runs_or_holds_its_outputs_stops_it() {
        for polls_left in [None, Some(0)] {
            // Running (`None`), or ended with its outputs held open.
            let (tx, rx) = channel::<Piece>();
            let stop = AtomicBool::new(false);
            let mut p = fake(polls_left, true);
            let started = Instant::now();
            let e = std::thread::scope(|s| {
                s.spawn(|| {
                    std::thread::sleep(Duration::from_millis(50));
                    stop.store(true, Ordering::Relaxed);
                });
                watch(&mut p, &rx, "az", &limits(30_000, 8, Some(&stop))).unwrap_err()
            });
            assert_eq!(e, "az was stopped", "{polls_left:?}");
            assert!(p.stopped);
            assert!(started.elapsed() < Duration::from_secs(10));
            drop(tx);
        }
    }

    #[test]
    fn the_cmd_lookup_is_for_windows_names_without_an_extension_not_found() {
        use std::io::ErrorKind::{NotFound, PermissionDenied};
        assert!(retry_as_cmd("az", NotFound, true));
        assert!(!retry_as_cmd("az", NotFound, false), "Windows only");
        assert!(!retry_as_cmd("az.exe", NotFound, true));
        assert!(!retry_as_cmd("tool.cmd", NotFound, true));
        assert!(
            !retry_as_cmd("az", PermissionDenied, true),
            "found but not startable"
        );
    }

    #[test]
    fn limits_read_as_sentences() {
        assert_eq!(duration_text(RUN_LIMIT), "60 seconds");
        assert_eq!(duration_text(Duration::from_secs(1)), "1 second");
        assert_eq!(duration_text(Duration::from_millis(1500)), "1500 ms");
        assert_eq!(duration_text(Duration::ZERO), "0 ms");
        assert_eq!(size_text(OUTPUT_CAP), "64 KiB");
        assert_eq!(size_text(8), "8 bytes");
        assert_eq!(size_text(1), "1 byte");
        assert_eq!(size_text(1500), "1500 bytes");
        assert_eq!(
            (PLAIN.timeout, PLAIN.max_output, PLAIN.cancel.is_none()),
            (RUN_LIMIT, OUTPUT_CAP, true)
        );
    }

    #[test]
    fn a_program_that_is_not_there_could_not_start_through_both_doors() {
        crate::assistant_on();
        use crate::auth::{Env, SystemEnv};
        // Nothing of this name exists, so nothing is run.
        let name = "openstation-no-such-sign-in-program-for-this-test";
        let argv = vec![name.to_owned(), "--secret-looking-argument".to_owned()];
        let stop = AtomicBool::new(false);
        for e in [
            SystemEnv.run(&argv, false).unwrap_err(),
            SystemEnv.run(&argv, true).unwrap_err(),
            SystemEnv
                .run_limited(&argv, &limits(5_000, 1024, Some(&stop)))
                .unwrap_err(),
        ] {
            assert!(e.starts_with(&format!("{name} could not start: ")), "{e}");
            assert!(!e.contains("--secret-looking-argument"), "{e}");
            assert!(!e.contains(".cmd"), "the name as written: {e}");
        }
    }

    /// The `.cmd` second start, for real: a `.cmd` program named without its
    /// extension is found with [`Lookup::OrCmd`] (what [`Env::run`] with
    /// `shell` and [`Env::run_limited`] use) and not with
    /// [`Lookup::AsWritten`] (what [`Env::run`] without `shell` uses).
    ///
    /// [`Env::run`]: crate::auth::Env::run
    /// [`Env::run_limited`]: crate::auth::Env::run_limited
    #[cfg(windows)]
    #[test]
    fn a_cmd_program_named_without_its_extension_starts_only_through_the_cmd_door() {
        crate::assistant_on();
        use crate::auth::{Env, SystemEnv};
        let dir =
            std::env::temp_dir().join(format!("openstation-auth-cmd-door-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("signin-door.cmd"), "@echo ok\r\n").unwrap();
        let bare = dir.join("signin-door").to_string_lossy().into_owned();
        let argv = vec![bare.clone()];
        let stop = AtomicBool::new(false);
        let found = |r: Result<CmdOut, String>| {
            let out = r.unwrap();
            assert!(out.status_ok, "{out:?}");
            assert_eq!(out.stdout.trim(), "ok");
        };
        let not_found = |r: Result<CmdOut, String>| {
            let e = r.unwrap_err();
            assert!(e.starts_with(&format!("{bare} could not start: ")), "{e}");
        };
        found(run(&argv, &limits(30_000, 1024, None), Lookup::OrCmd));
        not_found(run(&argv, &limits(30_000, 1024, None), Lookup::AsWritten));
        found(SystemEnv.run(&argv, true));
        not_found(SystemEnv.run(&argv, false));
        found(SystemEnv.run_limited(&argv, &limits(30_000, 1024, Some(&stop))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The marker that makes [`child`] act; see
    /// [`a_real_program_is_answered_stopped_or_capped`].
    const CHILD: &str = "openstation-sign-in-child=";

    /// Does nothing in a normal test run. Started again by
    /// [`a_real_program_is_answered_stopped_or_capped`] as a real program
    /// (this test binary, running only this test) with the marker
    /// `openstation-sign-in-child=<what>` among its arguments, it answers,
    /// hangs, floods its output or fails.
    #[test]
    fn child() {
        use std::io::Write;
        let Some(what) = std::env::args().find_map(|a| a.strip_prefix(CHILD).map(str::to_owned))
        else {
            return;
        };
        match what.as_str() {
            "answer" => {
                let _ = std::io::stderr().write_all(b"first err\nsecond err\n");
                let _ = std::io::stdout().write_all(b"child-answer\n");
            }
            "hang" => std::thread::sleep(Duration::from_secs(120)),
            "flood" => {
                let block = vec![b'x'; 16 * 1024];
                let mut out = std::io::stdout();
                for _ in 0..64 {
                    let _ = out.write_all(&block);
                }
                std::thread::sleep(Duration::from_secs(120));
            }
            "fail" => std::process::exit(3),
            other => panic!("unknown child mode {other}"),
        }
    }

    /// The real start, pipes, kill and wait: this test binary started again
    /// through [`run`], running only [`child`] (the marker is a second test
    /// name filter, which matches no test).
    #[test]
    fn a_real_program_is_answered_stopped_or_capped() {
        crate::assistant_on();
        let exe = std::env::current_exe().unwrap();
        let argv = |what: &str| {
            vec![
                exe.to_string_lossy().into_owned(),
                "--exact".to_owned(),
                "auth::process::tests::child".to_owned(),
                format!("{CHILD}{what}"),
                "--nocapture".to_owned(),
            ]
        };
        let shown = exe.to_string_lossy().into_owned();
        // It answers: its output and the first line of its errors.
        let out = run(
            &argv("answer"),
            &limits(60_000, OUTPUT_CAP, None),
            Lookup::AsWritten,
        )
        .unwrap();
        assert!(out.status_ok, "{out:?}");
        assert!(out.stdout.contains("child-answer"), "{out:?}");
        assert_eq!(out.stderr_first_line, "first err");
        // It fails: the status says so.
        let out = run(
            &argv("fail"),
            &limits(60_000, OUTPUT_CAP, None),
            Lookup::AsWritten,
        )
        .unwrap();
        assert!(!out.status_ok, "{out:?}");
        // It hangs: killed at the time limit and waited for (run returns
        // only after the wait).
        let started = Instant::now();
        let e = run(
            &argv("hang"),
            &limits(1_000, OUTPUT_CAP, None),
            Lookup::AsWritten,
        )
        .unwrap_err();
        assert_eq!(
            e,
            format!("{shown} did not finish within 1 second and was stopped")
        );
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "not left to its two minutes"
        );
        // It floods its output: killed at the cap; nothing it printed is in
        // the sentence.
        let started = Instant::now();
        let e = run(
            &argv("flood"),
            &limits(60_000, 4 * 1024, None),
            Lookup::AsWritten,
        )
        .unwrap_err();
        assert_eq!(
            e,
            format!("{shown} printed more than 4 KiB to its standard output and was stopped")
        );
        assert!(!e.contains("xxxx"));
        assert!(started.elapsed() < Duration::from_secs(60));
        // Env::run keeps to the shared limits (PLAIN): the 64 KiB cap.
        use crate::auth::{Env, SystemEnv};
        let e = SystemEnv.run(&argv("flood"), false).unwrap_err();
        assert_eq!(
            e,
            format!("{shown} printed more than 64 KiB to its standard output and was stopped")
        );
        // Stop pressed while it hangs: killed and waited for.
        let stop = AtomicBool::new(false);
        let started = Instant::now();
        let e = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                stop.store(true, Ordering::Relaxed);
            });
            run(
                &argv("hang"),
                &limits(60_000, OUTPUT_CAP, Some(&stop)),
                Lookup::AsWritten,
            )
            .unwrap_err()
        });
        assert_eq!(e, format!("{shown} was stopped"));
        assert!(started.elapsed() < Duration::from_secs(60));
    }

    /// One place starts a program in ai-core's sign-in code: exactly one
    /// constructor call, in this file.
    #[test]
    fn one_place_starts_a_program_in_auth() {
        // Built from two pieces, so this test does not count itself.
        let needle = concat!("Command", "::new");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/auth");
        let mut found: Vec<(String, usize)> = Vec::new();
        let mut scanned: Vec<String> = Vec::new();
        let mut folders = vec![root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let name = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let n = std::fs::read_to_string(&path)
                    .unwrap()
                    .matches(needle)
                    .count();
                if n > 0 {
                    found.push((name.clone(), n));
                }
                scanned.push(name);
            }
        }
        assert_eq!(found, vec![("process.rs".to_owned(), 1)]);
        // The scan looked where it means to.
        for name in ["mod.rs", "process.rs", "aws.rs", "azure.rs", "aws/sso.rs"] {
            assert!(scanned.iter().any(|n| n == name), "{name} was not scanned");
        }
    }
}
