//! The bounded runner for the key-store programs (`security` on macOS,
//! `secret-tool` elsewhere on Unix): the one place the key stores start a
//! program.
//!
//! - The network guard is asked first, as a program on this computer that
//!   opens no connection (`Purpose::Spawn`: always allowed, recorded). Its
//!   name is recorded, never its arguments.
//! - No shell: the program is started directly with its arguments, which
//!   never hold a secret. A secret goes to its standard input, written by a
//!   thread of its own; then the input is closed.
//! - All three streams are piped, so no terminal is inherited and no prompt
//!   on one can wait for an answer. Each output is read by a thread of its
//!   own: at most [`OUTPUT_CAP`] bytes of standard output, the first
//!   [`ERR_KEEP`] bytes of standard error.
//! - A time limit covers the whole run. A program that runs past it, prints
//!   too much or cannot be watched is killed and waited for; a run that ends
//!   any other way (an error here, a panic) drops the running program,
//!   which kills and waits for it too. No program is left behind.
//! - What the program prints is handed back to the store, never put into a
//!   sentence here: it may be a secret.
//!
//! The existing runners did not fit: `auth::process::run` closes standard
//! input (the stores hand the secret over on it) and asks the guard for a
//! credential command that may go online (`TokenHelper`, refused while the
//! assistant is off, while keys must be kept and read with it off), and
//! the curl transport's runner is made for HTTP answers. The full story:
//! docs/decisions.md, package REL-c3a.

use std::fmt;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// How long a key-store program may run.
// ASSUMPTION: OpenStation's choice (the brief's 60 s): a read may raise the
// desktop's unlock dialog ("If necessary an item will be unlocked", the
// secret-tool manual page), and a person needs time to type a password.
pub(crate) const LIMIT: Duration = Duration::from_secs(60);

/// The most bytes of standard output read (1 MiB).
// ASSUMPTION: OpenStation's choice; a key or a token is far smaller, so a
// program printing more is not answering what was asked.
pub(crate) const OUTPUT_CAP: usize = 1 << 20;

/// How much of standard error is kept (an error is a line or two).
pub(crate) const ERR_KEEP: usize = 8 * 1024;

/// How often a running program is looked at.
const POLL: Duration = Duration::from_millis(15);

/// What a program that ended gave back.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Output {
    /// It ended with success.
    pub ok: bool,
    /// Its exit code, when it has one (none when a signal ended it).
    pub code: Option<i32>,
    /// Its standard output, whole (at most [`OUTPUT_CAP`] bytes).
    pub stdout: Vec<u8>,
    /// The start of its standard error (at most [`ERR_KEEP`] bytes).
    pub stderr: Vec<u8>,
}

impl fmt::Debug for Output {
    /// The sizes of the outputs, never what they hold.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Output")
            .field("ok", &self.ok)
            .field("code", &self.code)
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .finish()
    }
}

impl Output {
    /// The first line of standard error that holds text, trimmed; empty
    /// when there is none. Not yet scrubbed of secrets.
    pub fn err_line(&self) -> String {
        String::from_utf8_lossy(&self.stderr)
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or_default()
            .to_owned()
    }
}

/// Why a run gave no [`Output`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// There is no such program.
    NotFound,
    /// The network guard refused the start (it never refuses this purpose;
    /// handled all the same). The sentence to show.
    Refused(String),
    /// The program could not start for another reason.
    Start(String),
    /// It ran past the time limit and was killed.
    TimedOut(Duration),
    /// It printed more than [`OUTPUT_CAP`] bytes and was killed.
    TooMuch,
    /// It ended with success without reading the whole input (the key may
    /// have been kept cut short).
    InputNotRead,
    /// Something on this computer failed while it ran.
    Io(String),
}

impl Failure {
    /// The sentence for the user. `program` names the program as started;
    /// [`Failure::NotFound`] is better said by the store, which knows how
    /// to install its program.
    pub fn sentence(&self, program: &Path) -> String {
        let program = program.display();
        match self {
            Self::NotFound => format!("{program} was not found"),
            Self::Refused(why) => why.clone(),
            Self::Start(e) => format!("{program} could not start: {e}"),
            Self::TimedOut(d) => format!(
                "the key store did not answer in {} (is it locked?)",
                duration_text(*d)
            ),
            Self::TooMuch => format!(
                "{program} printed more than {} KiB and was stopped",
                OUTPUT_CAP / 1024
            ),
            Self::InputNotRead => format!("{program} did not read the whole key"),
            Self::Io(e) => e.clone(),
        }
    }
}

/// A time as people read it: "60 s", "1 s", "1500 ms".
fn duration_text(d: Duration) -> String {
    if d.subsec_nanos() == 0 && d.as_secs() > 0 {
        format!("{} s", d.as_secs())
    } else {
        format!("{} ms", d.as_millis())
    }
}

/// Starts a program for a key store and waits for its answer. The stores
/// hold one; their tests give them a scripted one.
pub(crate) trait Run: Send + Sync + fmt::Debug {
    /// Run `program` with `args`, `input` on its standard input (then
    /// closed; empty: closed at once).
    ///
    /// # Errors
    /// See [`Failure`].
    fn run(&self, program: &Path, args: &[&str], input: &[u8]) -> Result<Output, Failure>;
}

/// The real runner, with its time limit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Runner {
    /// How long a run may take, all of it.
    pub limit: Duration,
}

impl Default for Runner {
    fn default() -> Self {
        Self { limit: LIMIT }
    }
}

/// A running program. Dropped before it was seen to end, it is killed and
/// waited for: every way out of [`Runner::run`], a panic included, leaves
/// no program running.
struct Running {
    child: Child,
    reaped: bool,
}

impl Running {
    /// Kill it and wait for it to end (nothing more if it already has).
    fn stop(&mut self) {
        if !self.reaped {
            // Already ended, or cannot be killed: the wait still reaps it.
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.reaped = true;
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What one helper thread reports.
enum Piece {
    /// Standard output, whole.
    Out(Vec<u8>),
    /// Standard output went past the cap.
    OutTooMuch,
    /// The start of standard error.
    Err(Vec<u8>),
    /// The input was written and closed, or why not.
    Written(io::Result<()>),
}

impl Run for Runner {
    fn run(&self, program: &Path, args: &[&str], input: &[u8]) -> Result<Output, Failure> {
        netguard::check(
            netguard::Purpose::Spawn,
            netguard::Reach::Spawn {
                program: program.display().to_string(),
            },
        )
        .map_err(|d| Failure::Refused(d.to_string()))?;
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    Failure::NotFound
                } else {
                    Failure::Start(e.to_string())
                }
            })?;
        #[cfg(test)]
        tests::note_started(child.id());
        let mut running = Running {
            child,
            reaped: false,
        };
        let started = Instant::now();
        let (Some(stdin), Some(stdout), Some(stderr)) = (
            running.child.stdin.take(),
            running.child.stdout.take(),
            running.child.stderr.take(),
        ) else {
            return Err(Failure::Io(format!(
                "the streams of {} could not be opened",
                program.display()
            )));
        };
        let thread_failed =
            |e: io::Error| Failure::Io(format!("OpenStation could not start a thread: {e}"));
        let (tx, rx) = mpsc::channel();
        // The readers first, then the input: a program that writes before
        // it reads would otherwise hold both sides on a full pipe.
        spawn_named("openstation-keystore-out", read_out(stdout, tx.clone()))
            .map_err(thread_failed)?;
        spawn_named("openstation-keystore-err", read_err(stderr, tx.clone()))
            .map_err(thread_failed)?;
        let input = input.to_vec();
        spawn_named("openstation-keystore-in", move || {
            let mut stdin = stdin;
            let written = stdin.write_all(&input).and_then(|()| stdin.flush());
            drop(stdin);
            let _ = tx.send(Piece::Written(written));
        })
        .map_err(thread_failed)?;
        let followed = follow(&mut running, &rx, started, self.limit);
        if followed.is_err() {
            running.stop();
        }
        followed
    }
}

/// Start `work` on a thread of its own.
fn spawn_named(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .map(|_| ())
}

/// Read standard output to its end, at most [`OUTPUT_CAP`] bytes.
fn read_out(stream: impl Read + Send + 'static, tx: Sender<Piece>) -> impl FnOnce() + Send {
    move || {
        let mut buf = Vec::new();
        let limit = u64::try_from(OUTPUT_CAP)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        // A read error keeps what came before it: the exit status decides.
        let _ = stream.take(limit).read_to_end(&mut buf);
        // The receiver may be gone (the run gave up): fine.
        let _ = tx.send(if buf.len() > OUTPUT_CAP {
            Piece::OutTooMuch
        } else {
            Piece::Out(buf)
        });
    }
}

/// Read standard error to its end, keeping its first [`ERR_KEEP`] bytes
/// (the rest is read and dropped, so the program never waits on a full
/// pipe).
fn read_err(mut stream: impl Read + Send + 'static, tx: Sender<Piece>) -> impl FnOnce() + Send {
    move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let room = ERR_KEEP.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = tx.send(Piece::Err(kept));
    }
}

/// Follow the program to its end, and its three helper threads to theirs,
/// within `limit` from `started`. The caller kills it on an error.
fn follow(
    running: &mut Running,
    rx: &Receiver<Piece>,
    started: Instant,
    limit: Duration,
) -> Result<Output, Failure> {
    let mut status = None;
    let mut out: Option<Vec<u8>> = None;
    let mut err: Option<Vec<u8>> = None;
    let mut written: Option<io::Result<()>> = None;
    // Every helper has reported (or is gone).
    let mut closed = false;
    loop {
        if status.is_none() {
            status = running
                .child
                .try_wait()
                .map_err(|e| Failure::Io(format!("the key store could not be watched: {e}")))?;
            if status.is_some() {
                running.reaped = true;
            }
        }
        if let Some(s) = status
            && (closed || (out.is_some() && err.is_some() && written.is_some()))
        {
            // A write that failed because the program had ended is fine when
            // it says it failed; one that says it succeeded did not get the
            // whole key.
            if s.success() && matches!(written, Some(Err(_))) {
                return Err(Failure::InputNotRead);
            }
            return Ok(Output {
                ok: s.success(),
                code: s.code(),
                stdout: out.unwrap_or_default(),
                stderr: err.unwrap_or_default(),
            });
        }
        let Some(left) = limit
            .checked_sub(started.elapsed())
            .filter(|l| !l.is_zero())
        else {
            return Err(Failure::TimedOut(limit));
        };
        if closed {
            std::thread::sleep(left.min(POLL));
            continue;
        }
        match rx.recv_timeout(left.min(POLL)) {
            Ok(Piece::Out(b)) => out = Some(b),
            Ok(Piece::OutTooMuch) => return Err(Failure::TooMuch),
            Ok(Piece::Err(b)) => err = Some(b),
            Ok(Piece::Written(w)) => written = Some(w),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => closed = true,
        }
    }
}

/// A scripted runner for the stores' tests: it records every call and
/// gives back the answers it was handed, in order; it starts nothing.
#[cfg(test)]
pub(crate) mod script {
    use super::{Failure, Output, Run};
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// One call of [`Script::run`](Run::run).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct Call {
        pub program: PathBuf,
        pub args: Vec<String>,
        pub input: Vec<u8>,
    }

    /// The scripted runner.
    #[derive(Debug, Default)]
    pub(crate) struct Script {
        calls: Mutex<Vec<Call>>,
        answers: Mutex<VecDeque<Result<Output, Failure>>>,
    }

    impl Script {
        /// A runner that gives these answers, one per call.
        pub(crate) fn new(answers: impl IntoIterator<Item = Result<Output, Failure>>) -> Self {
            Self {
                calls: Mutex::default(),
                answers: Mutex::new(answers.into_iter().collect()),
            }
        }

        /// The calls so far.
        pub(crate) fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }
    }

    /// A program that ended with `code`, printing `stdout` and `stderr`.
    pub(crate) fn ended(code: i32, stdout: &[u8], stderr: &str) -> Result<Output, Failure> {
        Ok(Output {
            ok: code == 0,
            code: Some(code),
            stdout: stdout.to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        })
    }

    impl Run for Script {
        fn run(&self, program: &Path, args: &[&str], input: &[u8]) -> Result<Output, Failure> {
            self.calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Call {
                    program: program.to_owned(),
                    args: args.iter().map(|a| (*a).to_owned()).collect(),
                    input: input.to_vec(),
                });
            self.answers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front()
                .unwrap_or_else(|| Err(Failure::Io("the script has no more answers".to_owned())))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        /// The process ids of the programs this test thread started.
        static STARTED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn note_started(pid: u32) {
        STARTED.with(|s| s.borrow_mut().push(pid));
    }

    fn take_started() -> Vec<u32> {
        STARTED.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }

    /// Whether a process with this id runs on this computer.
    fn alive(pid: u32) -> bool {
        if cfg!(windows) {
            let out = Command::new("tasklist")
                .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).contains(&format!(",\"{pid}\","))
        } else {
            Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        }
    }

    /// The marker that makes [`fake_child`] act.
    const MARK: &str = "openstation-keystore-child=";

    /// Where [`fake_child`] puts what it echoes, so the test framework's
    /// own lines around it do not count.
    const OPEN: &str = "<<<";
    const CLOSE: &str = ">>>";

    /// Does nothing in a normal test run. Started again by the tests below
    /// as a real program (this test binary, running only this test) with
    /// the marker `openstation-keystore-child=<mode>` among its arguments,
    /// it plays a key-store program: it echoes its input, fails, hangs,
    /// floods its output or ends without reading its input.
    #[test]
    fn fake_child() {
        let Some(mode) = std::env::args().find_map(|a| a.strip_prefix(MARK).map(str::to_owned))
        else {
            return;
        };
        let mut out = io::stdout();
        match mode.as_str() {
            "echo" => {
                let mut input = Vec::new();
                io::stdin().read_to_end(&mut input).unwrap();
                let _ = out.write_all(OPEN.as_bytes());
                let _ = out.write_all(&input);
                let _ = out.write_all(CLOSE.as_bytes());
                let _ = out.flush();
                let _ = io::stderr().write_all(b"\n  echo warning  \nsecond line\n");
            }
            "fail" => {
                let _ = io::stderr().write_all(b"failed: osk-child-secret-0123456789\n");
                std::process::exit(3);
            }
            "sleep" => std::thread::sleep(Duration::from_secs(120)),
            "flood" => {
                let block = vec![b'x'; 64 * 1024];
                for _ in 0..(2 * OUTPUT_CAP / block.len()) {
                    let _ = out.write_all(&block);
                }
                std::thread::sleep(Duration::from_secs(120));
            }
            // Ends at once with success, its input never read.
            "deaf" => std::process::exit(0),
            // Ends at once with an error, its input never read.
            "deaf-fail" => std::process::exit(4),
            other => panic!("unknown child mode {other}"),
        }
    }

    /// This test binary as a key-store program in `mode`.
    fn fake(mode: &str) -> (std::path::PathBuf, Vec<String>) {
        let exe = std::env::current_exe().unwrap();
        let args = vec![
            "--exact".to_owned(),
            "secrets::child::tests::fake_child".to_owned(),
            format!("{MARK}{mode}"),
            "--nocapture".to_owned(),
        ];
        (exe, args)
    }

    fn run_fake(runner: &Runner, mode: &str, input: &[u8]) -> (Result<Output, Failure>, Vec<u32>) {
        crate::assistant_on();
        let (exe, args) = fake(mode);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        take_started();
        let r = runner.run(&exe, &args, input);
        (r, take_started())
    }

    fn echoed(out: &Output) -> Vec<u8> {
        let text = out.stdout.as_slice();
        let start = text
            .windows(OPEN.len())
            .position(|w| w == OPEN.as_bytes())
            .unwrap()
            + OPEN.len();
        let end = text
            .windows(CLOSE.len())
            .rposition(|w| w == CLOSE.as_bytes())
            .unwrap();
        text[start..end].to_vec()
    }

    #[test]
    fn the_input_arrives_exactly_and_both_outputs_come_back() {
        let runner = Runner::default();
        // Bytes a terminal would change, no line end added.
        let input = "a b\"c\\d\t\u{e9}\u{2713}".as_bytes();
        let (r, pids) = run_fake(&runner, "echo", input);
        let out = r.unwrap();
        assert!(out.ok, "{out:?}");
        assert_eq!(out.code, Some(0));
        assert_eq!(echoed(&out), input);
        assert_eq!(out.err_line(), "echo warning");
        // A large input (more than a pipe holds) arrives whole too.
        let big: Vec<u8> = (0..256 * 1024).map(|i| b'a' + (i % 26) as u8).collect();
        let (r, more) = run_fake(&runner, "echo", &big);
        assert_eq!(echoed(&r.unwrap()), big);
        for pid in pids.into_iter().chain(more) {
            assert!(!alive(pid), "process {pid} is still running");
        }
    }

    /// The time limit, for real: this test binary hangs, and is killed at
    /// the limit and waited for. The limit is the runner's parameter, so the
    /// test takes a second.
    #[test]
    fn store_child_times_out() {
        let runner = Runner {
            limit: Duration::from_secs(1),
        };
        let started = Instant::now();
        let (r, pids) = run_fake(&runner, "sleep", b"sk-never-read");
        assert_eq!(r, Err(Failure::TimedOut(Duration::from_secs(1))));
        assert!(started.elapsed() >= Duration::from_secs(1));
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "not left to its two minutes"
        );
        assert_eq!(pids.len(), 1);
        assert!(!alive(pids[0]), "the timed-out program is still running");
        assert_eq!(
            Failure::TimedOut(LIMIT).sentence(Path::new("secret-tool")),
            "the key store did not answer in 60 s (is it locked?)"
        );
        assert_eq!(
            Failure::TimedOut(Duration::from_secs(1)).sentence(Path::new("security")),
            "the key store did not answer in 1 s (is it locked?)"
        );
    }

    /// Every way a run ends leaves no program behind: an answer, a failure,
    /// too much output, an input never read (with success and with an
    /// error), the time limit.
    #[test]
    fn no_program_is_left_behind_on_any_path() {
        let runner = Runner {
            limit: Duration::from_secs(20),
        };
        let mut all = Vec::new();
        let (r, pids) = run_fake(&runner, "fail", b"");
        let out = r.unwrap();
        assert!(!out.ok);
        assert_eq!(out.code, Some(3));
        assert_eq!(out.err_line(), "failed: osk-child-secret-0123456789");
        all.extend(pids);
        let started = Instant::now();
        let (r, pids) = run_fake(&runner, "flood", b"");
        assert_eq!(r, Err(Failure::TooMuch));
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "stopped at the cap"
        );
        all.extend(pids);
        // An input larger than a pipe holds, to a program that never reads
        // it: the write fails, and the exit status decides.
        let big = vec![b'k'; 4 * 1024 * 1024];
        let (r, pids) = run_fake(&runner, "deaf-fail", &big);
        let out = r.unwrap();
        assert_eq!((out.ok, out.code), (false, Some(4)));
        all.extend(pids);
        let (r, pids) = run_fake(&runner, "deaf", &big);
        assert_eq!(r, Err(Failure::InputNotRead));
        all.extend(pids);
        let short = Runner {
            limit: Duration::from_millis(500),
        };
        let (r, pids) = run_fake(&short, "sleep", b"");
        assert_eq!(r, Err(Failure::TimedOut(Duration::from_millis(500))));
        all.extend(pids);
        assert_eq!(all.len(), 5, "one program per run");
        for pid in all {
            assert!(!alive(pid), "process {pid} is still running");
        }
    }

    #[test]
    fn a_missing_program_starts_nothing() {
        crate::assistant_on();
        take_started();
        let r = Runner::default().run(
            Path::new("openstation-no-such-key-store-program"),
            &["lookup"],
            b"sk-x",
        );
        assert_eq!(r, Err(Failure::NotFound));
        assert!(take_started().is_empty());
    }

    #[test]
    fn sentences_name_the_program_never_the_output() {
        let p = Path::new("/usr/bin/security");
        assert_eq!(
            Failure::TooMuch.sentence(p),
            "/usr/bin/security printed more than 1024 KiB and was stopped"
        );
        assert_eq!(
            Failure::InputNotRead.sentence(p),
            "/usr/bin/security did not read the whole key"
        );
        assert_eq!(
            Failure::Start("access is denied".to_owned()).sentence(p),
            "/usr/bin/security could not start: access is denied"
        );
        assert_eq!(duration_text(Duration::from_millis(1500)), "1500 ms");
        // An output is shown by its sizes only.
        let out = Output {
            ok: true,
            code: Some(0),
            stdout: b"sk-secret-value-in-debug".to_vec(),
            stderr: Vec::new(),
        };
        let shown = format!("{out:?}");
        assert!(!shown.contains("sk-secret"), "{shown}");
        assert!(shown.contains("stdout_bytes: 24"), "{shown}");
    }
}
