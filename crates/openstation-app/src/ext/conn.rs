//! The connection to one extension's process: its standard input and output
//! carry JSON-RPC 2.0 messages, one per line (UTF-8, at most
//! [`MAX_MESSAGE`] bytes, the limit of `mcp::stdio`); its error stream is
//! the extension's log.
//!
//! Every stream is read on a thread of its own, so a full pipe never stops
//! the child or OpenStation ("Writing more than a pipe buffer's worth of
//! input to stdin without also reading stdout and stderr at the same time
//! may cause a deadlock", the Rust documentation of `Stdio::piped`). The
//! messages reach whoever drives a run through a channel ([`Peer::recv`]);
//! the error stream's lines go, scrubbed of every secret OpenStation knows
//! (`ai_core::secrets::Redactor`), into a ring of the last lines and into
//! the extension's log file, kept below a size.
//!
//! The process is started after the network guard's check (a local program:
//! `Purpose::Spawn`), without a console window, in a job object of its own
//! ([`crate::procjob`]).

use super::ExtError;
use crate::procjob::ProcJob;
use mcp::rpc::{self, Incoming};
use netguard::{Purpose, Reach};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The longest message line (32 MiB, as `mcp::stdio`); a longer one is
/// dropped whole and reported.
pub const MAX_MESSAGE: usize = 32 * 1024 * 1024;

/// The longest line of the error stream kept whole (longer ones are cut).
const MAX_LOG_LINE: usize = 64 * 1024;

/// The last lines of the error stream kept in memory.
pub const RING_LINES: usize = 2_000;

/// The size at which an extension's log file is moved aside (`.log.1`) and
/// started again.
pub const LOG_FILE_LIMIT: u64 = 1024 * 1024;

/// One piece read by [`LineReader`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A whole line, without its line end.
    Line(String),
    /// A line longer than the limit was dropped (its length so far).
    TooLong(usize),
    /// The stream ended.
    End,
}

/// Lines from a byte stream that may arrive in any pieces: a line split over
/// several reads is joined, several lines in one read are given one by one,
/// and a line longer than the limit is dropped whole (its end included) and
/// reported once.
pub struct LineReader<R> {
    inner: R,
    buf: Vec<u8>,
    max: usize,
    /// Inside a line that was too long: everything up to its end is dropped.
    skipping: bool,
    ended: bool,
}

impl<R: Read> LineReader<R> {
    /// Lines of `inner`, each at most `max` bytes.
    pub fn new(inner: R, max: usize) -> Self {
        Self {
            inner,
            buf: Vec::new(),
            max,
            skipping: false,
            ended: false,
        }
    }

    /// The next line, a report of a dropped one, or the end.
    ///
    /// # Errors
    /// Reading the stream failed.
    pub fn next_frame(&mut self) -> std::io::Result<Frame> {
        loop {
            if let Some(at) = self.buf.iter().position(|&b| b == b'\n') {
                let mut line: Vec<u8> = self.buf.drain(..=at).collect();
                line.pop();
                if self.skipping {
                    self.skipping = false;
                    continue;
                }
                if line.len() > self.max {
                    return Ok(Frame::TooLong(line.len()));
                }
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(Frame::Line(String::from_utf8_lossy(&line).into_owned()));
            }
            if !self.skipping && self.buf.len() > self.max {
                let n = self.buf.len();
                self.buf.clear();
                self.skipping = true;
                return Ok(Frame::TooLong(n));
            }
            if self.skipping {
                self.buf.clear();
            }
            if self.ended {
                if self.buf.is_empty() || self.skipping {
                    self.buf.clear();
                    return Ok(Frame::End);
                }
                // The last line, without a line end.
                let line = std::mem::take(&mut self.buf);
                return Ok(Frame::Line(String::from_utf8_lossy(&line).into_owned()));
            }
            let mut chunk = [0u8; 64 * 1024];
            match self.inner.read(&mut chunk) {
                Ok(0) => self.ended = true,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// What waiting for the next message gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Recv {
    /// A message.
    Message(Incoming),
    /// A line that is no JSON-RPC message, or one too long (what was wrong).
    Bad(String),
    /// The other side closed its output (the process ended).
    Closed,
    /// Nothing within the time.
    Timeout,
}

/// The other side of a connection: what a run is driven through
/// ([`super::drive`]). A process ([`Process`]) or, in tests, any pair of
/// streams ([`Pipes`]).
pub trait Peer: Send + Sync {
    /// Send one message.
    ///
    /// # Errors
    /// The other side is gone.
    fn send(&self, message: &Value) -> Result<(), String>;

    /// The next message, waiting at most `wait`.
    fn recv(&self, wait: Duration) -> Recv;
}

/// A connection over two streams: messages written to one, lines read from
/// the other on a thread of its own.
pub struct Pipes {
    writer: Mutex<Box<dyn Write + Send>>,
    rx: Mutex<Receiver<Recv>>,
}

impl Pipes {
    /// The connection over `reader` (the other side's output) and `writer`
    /// (its input); the reader's thread ends when the stream ends.
    pub fn new(reader: impl Read + Send + 'static, writer: impl Write + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || read_messages(reader, &tx));
        Self {
            writer: Mutex::new(Box::new(writer)),
            rx: Mutex::new(rx),
        }
    }
}

/// The reader's thread: lines become messages until the stream ends.
fn read_messages(reader: impl Read, tx: &Sender<Recv>) {
    let mut lines = LineReader::new(reader, MAX_MESSAGE);
    loop {
        let got = match lines.next_frame() {
            Ok(Frame::Line(l)) if l.trim().is_empty() => continue,
            Ok(Frame::Line(l)) => match rpc::parse(&l) {
                Ok(m) => Recv::Message(m),
                Err(e) => Recv::Bad(
                    e.pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("not a JSON-RPC message")
                        .to_owned(),
                ),
            },
            Ok(Frame::TooLong(n)) => Recv::Bad(format!(
                "a message of more than {n} bytes was dropped (at most {MAX_MESSAGE})"
            )),
            Ok(Frame::End) | Err(_) => {
                let _ = tx.send(Recv::Closed);
                return;
            }
        };
        if tx.send(got).is_err() {
            return;
        }
    }
}

impl Peer for Pipes {
    fn send(&self, message: &Value) -> Result<(), String> {
        let mut line = message.to_string();
        line.push('\n');
        let mut w = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        w.write_all(line.as_bytes())
            .and_then(|()| w.flush())
            .map_err(|e| format!("the extension no longer reads its input: {e}"))
    }

    fn recv(&self, wait: Duration) -> Recv {
        let rx = self.rx.lock().unwrap_or_else(PoisonError::into_inner);
        match rx.recv_timeout(wait) {
            Ok(r) => r,
            Err(RecvTimeoutError::Timeout) => Recv::Timeout,
            Err(RecvTimeoutError::Disconnected) => Recv::Closed,
        }
    }
}

/// The extension's log: the last lines in memory, every line in a file.
#[derive(Debug, Default)]
pub struct LogBook {
    ring: VecDeque<String>,
    /// Lines written since the start (the ring's first line is number
    /// `count - ring.len()`).
    count: u64,
    file: Option<PathBuf>,
}

impl LogBook {
    /// A log kept in `file` too, when given.
    #[must_use]
    pub fn new(file: Option<PathBuf>) -> Self {
        Self {
            file,
            ..Self::default()
        }
    }

    /// Add one line, scrubbed of every known secret.
    pub fn push(&mut self, line: &str) {
        let line = ai_core::secrets::Redactor::scrub(line).into_owned();
        if let Some(f) = &self.file {
            write_log_line(f, &line);
        }
        self.ring.push_back(line);
        while self.ring.len() > RING_LINES {
            self.ring.pop_front();
        }
        self.count += 1;
    }

    /// How many lines were written so far (a mark for [`LogBook::since`]).
    #[must_use]
    pub fn count(&self) -> u64 {
        self.count
    }

    /// The lines written after `mark`, the last `max` of them.
    #[must_use]
    pub fn since(&self, mark: u64, max: usize) -> Vec<String> {
        let first = self.count - self.ring.len() as u64;
        let skip = usize::try_from(mark.saturating_sub(first)).unwrap_or(usize::MAX);
        let lines: Vec<String> = self.ring.iter().skip(skip).cloned().collect();
        let from = lines.len().saturating_sub(max);
        lines[from..].to_vec()
    }
}

/// Append a line to a log file, moving a full one aside first (`.log.1`).
/// A file that cannot be written is left alone: the ring keeps the line.
fn write_log_line(file: &Path, line: &str) {
    if std::fs::metadata(file).is_ok_and(|m| m.len() >= LOG_FILE_LIMIT) {
        let _ = std::fs::rename(file, file.with_extension("log.1"));
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// A running extension process.
pub struct Process {
    /// Its error stream has ended (every line of it is in the log).
    log_done: Arc<AtomicBool>,
    pid: u32,
    child: Mutex<Child>,
    /// Its job object (`None` when the system refused one: the process then
    /// runs without it and its log says so).
    job: Option<ProcJob>,
    pipes: Pipes,
    log: Arc<Mutex<LogBook>>,
}

/// What to start: the program, its arguments and its working folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// The program.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<std::ffi::OsString>,
    /// Its working folder.
    pub dir: PathBuf,
}

impl Process {
    /// Start `launch` with its streams connected, after the network guard's
    /// check, in a job of its own; its error stream goes to `log`.
    ///
    /// # Errors
    /// The guard refused, or the program could not be started.
    pub fn spawn(launch: &Launch, log: Arc<Mutex<LogBook>>) -> Result<Self, ExtError> {
        let program = launch
            .program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        netguard::check(
            Purpose::Spawn,
            Reach::Spawn {
                program: program.clone(),
            },
        )?;
        let mut cmd = Command::new(&launch.program);
        cmd.args(&launch.args).current_dir(&launch.dir);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        super::runtime::no_window(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| ExtError::Io(format!("{program} could not be started: {e}")))?;
        let job = match ProcJob::attach(&child) {
            Ok(j) => Some(j),
            Err(e) => {
                lock(&log).push(&format!(
                    "OpenStation: the extension runs without a job object ({e}); programs it \
                     starts may outlive it"
                ));
                None
            }
        };
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ExtError::Io(format!(
                "{program} was started without its streams"
            )));
        };
        let book = Arc::clone(&log);
        let log_done = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&log_done);
        std::thread::spawn(move || {
            read_log(stderr, &book);
            done.store(true, Ordering::SeqCst);
        });
        Ok(Self {
            log_done,
            pid: child.id(),
            child: Mutex::new(child),
            job,
            pipes: Pipes::new(stdout, stdin),
            log,
        })
    }

    /// Wait at most `wait` for the end of the error stream of a process that
    /// ended, so that its last lines (a traceback) are in the log.
    pub fn wait_log_end(&self, wait: Duration) {
        let deadline = std::time::Instant::now() + wait;
        while !self.log_done.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The system's id of the process.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The extension's log.
    #[must_use]
    pub fn log(&self) -> &Arc<Mutex<LogBook>> {
        &self.log
    }

    /// The process has ended.
    #[must_use]
    pub fn exited(&self) -> bool {
        let mut c = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        !matches!(c.try_wait(), Ok(None))
    }

    /// End the process and everything it started (its job), and wait for
    /// it.
    pub fn kill(&self) {
        if let Some(j) = &self.job {
            let _ = j.terminate();
        }
        let mut c = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = c.kill();
        let _ = c.wait();
    }

    /// The process is in its job object (Windows).
    #[must_use]
    pub fn in_job(&self) -> bool {
        let c = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        self.job.as_ref().is_some_and(|j| j.holds(&c))
    }
}

impl Peer for Process {
    fn send(&self, message: &Value) -> Result<(), String> {
        self.pipes.send(message)
    }

    fn recv(&self, wait: Duration) -> Recv {
        self.pipes.recv(wait)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The log book, whatever a thread that panicked holding it left.
pub(crate) fn lock(log: &Mutex<LogBook>) -> std::sync::MutexGuard<'_, LogBook> {
    log.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The error stream's thread: every line into the log book.
fn read_log(stderr: impl Read, log: &Mutex<LogBook>) {
    let mut lines = LineReader::new(stderr, MAX_LOG_LINE);
    loop {
        match lines.next_frame() {
            Ok(Frame::Line(l)) => lock(log).push(&l),
            Ok(Frame::TooLong(n)) => lock(log).push(&format!(
                "OpenStation: a line of more than {n} bytes was left out of the log"
            )),
            Ok(Frame::End) | Err(_) => return,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver as Rx, Sender as Tx};

    /// A stream that gives its bytes a few at a time.
    struct Trickle {
        data: Vec<u8>,
        at: usize,
        step: usize,
    }

    impl Read for Trickle {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let n = self.step.min(out.len()).min(self.data.len() - self.at);
            out[..n].copy_from_slice(&self.data[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }

    fn frames(data: &[u8], step: usize, max: usize) -> Vec<Frame> {
        let mut r = LineReader::new(
            Trickle {
                data: data.to_vec(),
                at: 0,
                step,
            },
            max,
        );
        let mut out = Vec::new();
        loop {
            let f = r.next_frame().unwrap();
            let end = f == Frame::End;
            out.push(f);
            if end {
                return out;
            }
        }
    }

    #[test]
    fn framing_handles_split_and_long_lines() {
        let line = |s: &str| Frame::Line(s.to_owned());
        // Lines split over reads of 1, 2 and 3 bytes, several in one read,
        // a CRLF end, the last line without an end.
        for step in [1, 2, 3, 64] {
            assert_eq!(
                frames(b"{\"a\":1}\n{\"b\":2}\r\n\nlast", step, 100),
                [
                    line("{\"a\":1}"),
                    line("{\"b\":2}"),
                    line(""),
                    line("last"),
                    Frame::End
                ],
                "step {step}"
            );
        }
        // A line over the limit is dropped whole, end included, reported
        // once; the next line comes through.
        let long = format!("{}\nok\n", "x".repeat(50));
        for step in [1, 7, 64] {
            let got = frames(long.as_bytes(), step, 10);
            assert!(
                matches!(got.first(), Some(Frame::TooLong(n)) if *n > 10),
                "step {step}: {got:?}"
            );
            assert_eq!(got[1..], [line("ok"), Frame::End], "step {step}");
        }
        // A too-long last line without an end leaves nothing behind.
        let got = frames("y".repeat(40).as_bytes(), 5, 10);
        assert!(matches!(got[0], Frame::TooLong(_)), "{got:?}");
        assert_eq!(got[1..], [Frame::End]);
        // Bytes that are not UTF-8 are replaced, not refused.
        assert_eq!(frames(b"a\xffb\n", 1, 10), [line("a\u{fffd}b"), Frame::End]);
    }

    /// One end of an in-memory pipe that reads what the other end's
    /// [`ChanWrite`] sent.
    pub(crate) struct ChanRead {
        rx: Rx<Vec<u8>>,
        buf: Vec<u8>,
    }

    impl Read for ChanRead {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.buf.is_empty() {
                match self.rx.recv() {
                    Ok(b) => self.buf = b,
                    Err(_) => return Ok(0),
                }
            }
            let n = out.len().min(self.buf.len());
            out[..n].copy_from_slice(&self.buf[..n]);
            self.buf.drain(..n);
            Ok(n)
        }
    }

    /// The writing end of an in-memory pipe.
    pub(crate) struct ChanWrite(Tx<Vec<u8>>);

    impl Write for ChanWrite {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0
                .send(b.to_vec())
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// An in-memory pipe.
    pub(crate) fn pipe() -> (ChanWrite, ChanRead) {
        let (tx, rx) = mpsc::channel();
        (
            ChanWrite(tx),
            ChanRead {
                rx,
                buf: Vec::new(),
            },
        )
    }

    #[test]
    fn pipes_carry_messages_and_report_bad_lines_and_the_end() {
        let (to_us, from_them) = pipe();
        let (to_them, mut their_input) = pipe();
        let peer = Pipes::new(from_them, to_them);
        peer.send(&rpc::notification("x", serde_json::json!({})))
            .unwrap();
        let mut got = [0u8; 256];
        let n = their_input.read(&mut got).unwrap();
        assert!(String::from_utf8_lossy(&got[..n]).ends_with("}\n"));
        let mut w = to_us;
        w.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\nnot json\n")
            .unwrap();
        assert!(matches!(
            peer.recv(Duration::from_secs(5)),
            Recv::Message(Incoming::Response { .. })
        ));
        assert!(
            matches!(peer.recv(Duration::from_secs(5)), Recv::Bad(ref m) if m.contains("not JSON")),
        );
        assert_eq!(peer.recv(Duration::from_millis(20)), Recv::Timeout);
        drop(w);
        assert_eq!(peer.recv(Duration::from_secs(5)), Recv::Closed);
    }

    #[test]
    fn the_log_keeps_its_last_lines_and_scrubs_secrets() {
        let secret = format!("osk-conn-{}", mcp::random_hex());
        ai_core::secrets::Redactor::register(&secret);
        let dir = std::env::temp_dir().join(format!(
            "openstation-extconn-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let file = dir.join("demo.log");
        let mut book = LogBook::new(Some(file.clone()));
        book.push(&format!("token {secret} here"));
        let mark = book.count();
        for i in 0..(RING_LINES + 5) {
            book.push(&format!("line {i}"));
        }
        assert_eq!(book.since(0, usize::MAX).len(), RING_LINES);
        assert_eq!(book.since(mark, 2), ["line 2003", "line 2004"]);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&secret), "the secret reached the file");
        assert!(text.starts_with(&format!("token {} here", ai_core::secrets::Redactor::MASK)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
