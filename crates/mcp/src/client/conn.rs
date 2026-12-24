//! How the client reaches a server: one message out, messages in
//! ([`Conn`]), and the stdio form of it ([`StdioConn`]).
//!
//! `StdioConn` never starts a program. The application starts the server
//! (under its own rules for what may run) and hands the running process
//! over with [`StdioConn::from_child`]; tests hand over a pair of pipes
//! with [`StdioConn::from_pipes`].
//!
//! The 2025-11-25 and 2026-07-28 stdio rules used here:
//!
//! - one JSON-RPC message per line, no newline inside a message;
//! - what the server writes to its error output is kept (the last
//!   [`TAIL_LINES`] lines) and is never taken as a failure;
//! - to end: close the server's input, wait, then end the process.
//!
//! Messages are written by a thread of their own, so a server that is
//! not reading its input cannot hold the client: [`Conn::send`] only
//! queues the message, and the client's time limit and stop flag go on
//! working while it waits for the answer.

use super::{ClientError, ServerTool};
use crate::rpc::{self, Incoming};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::process::Child;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Lines of the server's error output kept (the newest).
pub const TAIL_LINES: usize = 200;

/// Longest message read (bytes), the same as the server side reads.
const MAX_MESSAGE: u64 = 32 * 1024 * 1024;
/// Longest piece of one error-output line read at a time (bytes).
const MAX_ERROR_LINE: u64 = 64 * 1024;
/// Characters kept of one line of output.
const MAX_TAIL_CHARS: usize = 2_000;
/// Messages read ahead of the client at most; a server that writes
/// faster waits (its pipe fills), so memory stays bounded.
const QUEUE: usize = 1024;
/// Messages that may wait to be written. More than that waiting means
/// the server is not reading its input, and sending fails.
const OUT_QUEUE: usize = 64;
/// How long a server gets to end by itself once its input is closed.
const GRACE: Duration = Duration::from_secs(2);
/// How often a closing server is looked at.
const LOOK: Duration = Duration::from_millis(20);
/// How long the last lines of error output are waited for when the
/// server's output has ended.
const LAST_WORDS: Duration = Duration::from_millis(200);

/// A connection to one server: one message out, messages in.
pub trait Conn: Send {
    /// Send one JSON-RPC message.
    ///
    /// The client looks at its time limit and its stop flag only while
    /// it waits in [`Conn::recv`], so this should not wait for a server
    /// that is slow to take the message.
    ///
    /// # Errors
    /// The server is gone, or the message could not be written.
    fn send(&mut self, msg: &Value) -> Result<(), ClientError>;

    /// The next message from the server; `None` when none came within
    /// `timeout`.
    ///
    /// # Errors
    /// The server is gone.
    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, ClientError>;

    /// End the connection (for a process: let it end, then end it).
    fn close(&mut self);

    /// What the server wrote besides its messages (a process's error
    /// output), newest last. For the user to read, never a failure by
    /// itself.
    fn output_tail(&self) -> Vec<String> {
        Vec::new()
    }

    /// The session a 2025 Streamable HTTP server gave, while there is
    /// one. stdio has none.
    fn session(&self) -> Option<String> {
        None
    }

    /// Look at a tool of the server's list before the client keeps it:
    /// what this transport needs to know of it, and whether it can be
    /// called this way at all. Streamable HTTP checks the tool's
    /// `x-mcp-header` marks here; stdio ignores them, as 2026-07-28
    /// allows, and keeps every tool.
    ///
    /// # Errors
    /// Why the tool is left out, for the user.
    fn check_tool(&mut self, _tool: &ServerTool) -> Result<(), String> {
        Ok(())
    }
}

/// The newest lines of a server's error output, shared with the threads
/// that read it.
#[derive(Debug, Clone, Default)]
struct Tail(Arc<Mutex<VecDeque<String>>>);

impl Tail {
    fn push(&self, line: &str) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == TAIL_LINES {
            lines.pop_front();
        }
        lines.push_back(line.chars().take(MAX_TAIL_CHARS).collect());
    }

    fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }
}

/// What the threads of a connection tell the client.
enum Event {
    /// A message from the server.
    Message(Incoming),
    /// The server's output has ended.
    Ended,
    /// A message could not be written; the connection's [`Fault`] says
    /// why.
    WriteFailed,
}

/// Why writing to the server stopped, shared with the writing thread.
#[derive(Debug, Clone, Default)]
struct Fault(Arc<Mutex<Option<(ErrorKind, String)>>>);

impl Fault {
    fn set(&self, e: &std::io::Error) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((e.kind(), e.to_string()));
    }

    fn get(&self) -> Option<(ErrorKind, String)> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The server's process, as far as closing needs it.
trait Proc: Send {
    /// It has ended.
    fn ended(&mut self) -> bool;
    /// End it now and wait until it is gone.
    fn end(&mut self);
}

impl Proc for Child {
    fn ended(&mut self) -> bool {
        matches!(self.try_wait(), Ok(Some(_)))
    }

    fn end(&mut self) {
        // Ending a process that has just ended by itself is not an error
        // worth reporting, and there is nobody to report it to.
        let _ = self.kill();
        let _ = self.wait();
    }
}

/// A server reached over its standard input and output.
pub struct StdioConn {
    /// The way to the thread that writes the server's input, one whole
    /// line each; `None` once closed.
    outgoing: Option<SyncSender<Vec<u8>>>,
    /// Disconnects when the writing thread has ended, and with it the
    /// server's input is closed.
    written: Receiver<()>,
    /// Why writing stopped, when it failed.
    fault: Fault,
    /// What the reading and the writing thread report.
    incoming: Receiver<Event>,
    /// The server's output has ended.
    ended: bool,
    /// The server's error output, and notes about its standard output.
    tail: Tail,
    /// Disconnects when the thread reading the error output has ended.
    errors_done: Option<Receiver<()>>,
    /// The process, when there is one to end.
    process: Option<Box<dyn Proc>>,
    /// How long [`Conn::close`] waits for the process to end by itself.
    grace: Duration,
}

impl std::fmt::Debug for StdioConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StdioConn")
            .field("open", &self.outgoing.is_some())
            .field("process", &self.process.is_some())
            .finish_non_exhaustive()
    }
}

impl StdioConn {
    /// Talk to a server process the caller has started with its standard
    /// input, output and error output piped. The process belongs to the
    /// connection from here on: closing or dropping the connection ends
    /// it.
    ///
    /// # Errors
    /// The process was started without piped input and output (it is
    /// ended), or the reading threads could not be started.
    pub fn from_child(mut child: Child) -> Result<Self, ClientError> {
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            child.end();
            return Err(ClientError::Io(
                "the server process was started without a piped standard input and output"
                    .to_owned(),
            ));
        };
        let errors = child
            .stderr
            .take()
            .map(|e| Box::new(e) as Box<dyn Read + Send>);
        match Self::start(output, input, errors) {
            Ok(mut conn) => {
                conn.process = Some(Box::new(child));
                Ok(conn)
            }
            Err(e) => {
                child.end();
                Err(e)
            }
        }
    }

    /// Talk over a pair of byte streams: `reader` is what the server
    /// writes, `writer` is what it reads.
    ///
    /// # Errors
    /// The reading and writing threads could not be started.
    pub fn from_pipes<R, W>(reader: R, writer: W) -> Result<Self, ClientError>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        Self::start(reader, writer, None)
    }

    fn start<R, W>(
        reader: R,
        writer: W,
        errors: Option<Box<dyn Read + Send>>,
    ) -> Result<Self, ClientError>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let no_thread = |e: std::io::Error| {
            ClientError::Io(format!("could not start a thread for the connection: {e}"))
        };
        let tail = Tail::default();
        let (events, incoming) = mpsc::sync_channel(QUEUE);
        let notes = tail.clone();
        let messages = events.clone();
        std::thread::Builder::new()
            .name("mcp-client-stdout".to_owned())
            .spawn(move || {
                read_messages(reader, &messages, &notes);
                // The writing thread holds this channel open too, so the
                // end of the output is said, not left to be noticed.
                let _ = messages.send(Event::Ended);
            })
            .map_err(no_thread)?;
        let (outgoing, lines) = mpsc::sync_channel::<Vec<u8>>(OUT_QUEUE);
        let (writing, written) = mpsc::channel::<()>();
        let fault = Fault::default();
        let why = fault.clone();
        std::thread::Builder::new()
            .name("mcp-client-stdin".to_owned())
            .spawn(move || {
                // Returning drops `writer`: the server's input is closed
                // before `written` says the thread is done.
                write_messages(writer, lines, &events, &why);
                drop(writing);
            })
            .map_err(no_thread)?;
        let errors_done = match errors {
            Some(errors) => {
                let (alive, done) = mpsc::channel::<()>();
                let lines = tail.clone();
                std::thread::Builder::new()
                    .name("mcp-client-stderr".to_owned())
                    .spawn(move || {
                        read_error_output(errors, &lines);
                        drop(alive);
                    })
                    .map_err(no_thread)?;
                Some(done)
            }
            None => None,
        };
        Ok(Self {
            outgoing: Some(outgoing),
            written,
            fault,
            incoming,
            ended: false,
            tail,
            errors_done,
            process: None,
            grace: GRACE,
        })
    }

    /// The server is gone: the error, with its last error output.
    fn exited(&self) -> ClientError {
        // The error output is read on its own thread: give its last lines
        // a moment to arrive, they usually say why the server stopped.
        if let Some(done) = &self.errors_done {
            let _ = done.recv_timeout(LAST_WORDS);
        }
        ClientError::Exited(self.tail.lines().join("\n"))
    }

    /// The writing thread has stopped: the error for it. A server that
    /// closed its input is gone; anything else is said as it is.
    fn write_failed(&self) -> ClientError {
        match self.fault.get() {
            Some((kind, why))
                if !matches!(
                    kind,
                    ErrorKind::BrokenPipe | ErrorKind::WriteZero | ErrorKind::UnexpectedEof
                ) =>
            {
                ClientError::Io(format!("the message could not be written: {why}"))
            }
            _ => self.exited(),
        }
    }
}

impl Conn for StdioConn {
    /// Queue the message for the writing thread. This never waits for
    /// the server: a message that cannot be written shows as an error
    /// from [`Conn::recv`] or from the next `send`.
    fn send(&mut self, msg: &Value) -> Result<(), ClientError> {
        let mut line = serde_json::to_vec(msg)
            .map_err(|e| ClientError::Io(format!("the message could not be written: {e}")))?;
        line.push(b'\n');
        let Some(outgoing) = &self.outgoing else {
            return Err(self.exited());
        };
        match outgoing.try_send(line) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(ClientError::Io(format!(
                "the server is not reading its input: {OUT_QUEUE} messages wait to be written"
            ))),
            Err(TrySendError::Disconnected(_)) => Err(self.write_failed()),
        }
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, ClientError> {
        if self.ended {
            return Err(self.exited());
        }
        match self.incoming.recv_timeout(timeout) {
            Ok(Event::Message(msg)) => Ok(Some(msg)),
            Ok(Event::WriteFailed) => Err(self.write_failed()),
            Ok(Event::Ended) | Err(RecvTimeoutError::Disconnected) => {
                self.ended = true;
                Err(self.exited())
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
        }
    }

    fn close(&mut self) {
        let until = Instant::now() + self.grace;
        // Closing its input is how a stdio server is asked to end. The
        // writing thread closes it once the messages still waiting are
        // written, which is at once unless the server is not reading;
        // such a server gets no longer than the others.
        self.outgoing = None;
        let _ = self
            .written
            .recv_timeout(until.saturating_duration_since(Instant::now()));
        if let Some(mut process) = self.process.take() {
            let mut ended = process.ended();
            while !ended && Instant::now() < until {
                std::thread::sleep(LOOK);
                ended = process.ended();
            }
            if !ended {
                process.end();
            }
        }
    }

    fn output_tail(&self) -> Vec<String> {
        self.tail.lines()
    }
}

impl Drop for StdioConn {
    /// A connection dropped without [`Conn::close`] leaves no server
    /// behind: the process is ended at once, without the wait. Ending
    /// it also frees a writing thread held by a server that was not
    /// reading.
    fn drop(&mut self) {
        self.outgoing = None;
        if let Some(mut process) = self.process.take()
            && !process.ended()
        {
            process.end();
        }
    }
}

/// Write the client's messages, a line each, until no more can come or
/// one cannot be written. Returning closes the server's input.
fn write_messages<W: Write>(
    mut writer: W,
    lines: Receiver<Vec<u8>>,
    events: &SyncSender<Event>,
    fault: &Fault,
) {
    while let Ok(line) = lines.recv() {
        if let Err(e) = writer.write_all(&line).and_then(|()| writer.flush()) {
            fault.set(&e);
            // From here on sending fails with the reason; a client that
            // is waiting for an answer is told too.
            drop(lines);
            let _ = events.send(Event::WriteFailed);
            return;
        }
    }
}

/// Read the server's messages, one per line, until its output ends or
/// nobody listens any more.
fn read_messages<R: Read>(reader: R, out: &SyncSender<Event>, tail: &Tail) {
    let mut reader = BufReader::new(reader);
    loop {
        let mut buf = Vec::new();
        let n = match reader
            .by_ref()
            .take(MAX_MESSAGE)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) => {
                tail.push(&format!("(reading the server's output failed: {e})"));
                return;
            }
        };
        if n as u64 == MAX_MESSAGE && !buf.ends_with(b"\n") {
            tail.push(
                "(the server wrote a message longer than 32 MB; the connection was given up)",
            );
            return;
        }
        let text = String::from_utf8_lossy(&buf);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        match rpc::parse(text) {
            Ok(msg) => {
                if out.send(Event::Message(msg)).is_err() {
                    return;
                }
            }
            // A server must write nothing but messages there; one that
            // does is noted for the user and otherwise ignored.
            Err(_) => tail.push(&format!("(standard output, not an MCP message) {text}")),
        }
    }
}

/// Keep the server's error output, line by line.
fn read_error_output(reader: Box<dyn Read + Send>, tail: &Tail) {
    let mut reader = BufReader::new(reader);
    loop {
        let mut buf = Vec::new();
        match reader
            .by_ref()
            .take(MAX_ERROR_LINE)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf);
                let text = text.trim_end();
                if !text.is_empty() {
                    tail.push(text);
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    type Events = Arc<Mutex<Vec<&'static str>>>;

    /// The server's input: says when it is closed.
    struct Input(Events);

    impl Write for Input {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Drop for Input {
        fn drop(&mut self) {
            self.0.lock().unwrap().push("input closed");
        }
    }

    /// A process that ends by itself at a set time, or never.
    struct FakeProcess {
        ends_at: Option<Instant>,
        events: Events,
    }

    impl Proc for FakeProcess {
        fn ended(&mut self) -> bool {
            self.ends_at.is_some_and(|t| Instant::now() >= t)
        }
        fn end(&mut self) {
            self.events.lock().unwrap().push("ended by force");
        }
    }

    /// A connection to a fake process whose output never says anything.
    fn conn_with(ends_at: Option<Instant>, grace: Duration) -> (StdioConn, Events) {
        let events = Events::default();
        let mut conn = StdioConn::start(std::io::empty(), Input(events.clone()), None).unwrap();
        conn.process = Some(Box::new(FakeProcess {
            ends_at,
            events: events.clone(),
        }));
        conn.grace = grace;
        (conn, events)
    }

    /// Wait until the input is closed (the writing thread does it).
    fn wait_for_input_closed(events: &Events) {
        let patience = Instant::now() + Duration::from_secs(30);
        while !events.lock().unwrap().contains(&"input closed") {
            assert!(Instant::now() < patience, "the input was not closed");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A server's input that takes nothing until it is let go (the
    /// sending half is dropped).
    struct Stuck(Receiver<()>);

    impl Write for Stuck {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A server's input that is broken in the given way.
    struct Broken(ErrorKind);

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(self.0, "the disk is on fire"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn note() -> Value {
        json!({"jsonrpc": "2.0", "method": "x"})
    }

    #[test]
    fn close_drops_the_input_waits_then_ends_the_process() {
        // A server that ends by itself once its input is closed is left
        // to: no force, and no waiting beyond its end. (The clock starts
        // before the connection is set up, so the least time waited does
        // not depend on how long the setup takes.)
        let started = Instant::now();
        let (mut conn, events) = conn_with(
            Some(started + Duration::from_millis(60)),
            Duration::from_secs(30),
        );
        conn.close();
        assert!(started.elapsed() >= Duration::from_millis(60));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(*events.lock().unwrap(), ["input closed"]);
        drop(conn);
        assert_eq!(*events.lock().unwrap(), ["input closed"], "closed once");

        // A server that does not end is given the wait, then ended.
        let (mut conn, events) = conn_with(None, Duration::from_millis(250));
        let started = Instant::now();
        conn.close();
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert_eq!(*events.lock().unwrap(), ["input closed", "ended by force"]);
        // Sending after the close says the server is gone.
        assert!(matches!(conn.send(&note()), Err(ClientError::Exited(_))));
    }

    #[test]
    fn a_dropped_connection_ends_its_process_at_once() {
        let (conn, events) = conn_with(None, Duration::from_secs(30));
        let started = Instant::now();
        drop(conn);
        assert!(started.elapsed() < Duration::from_secs(10), "no wait");
        assert!(events.lock().unwrap().contains(&"ended by force"));
        wait_for_input_closed(&events);
        assert_eq!(events.lock().unwrap().len(), 2);

        // One that has already ended is left alone.
        let (conn, events) = conn_with(Some(Instant::now()), Duration::from_secs(30));
        drop(conn);
        wait_for_input_closed(&events);
        assert_eq!(*events.lock().unwrap(), ["input closed"]);
    }

    #[test]
    fn sending_does_not_wait_for_a_server_that_is_not_reading() {
        let (let_go, held) = mpsc::channel::<()>();
        let (output, _server_out) = std::io::pipe().unwrap();
        let mut conn = StdioConn::from_pipes(output, Stuck(held)).unwrap();
        // The server takes nothing: the messages queue, and the client
        // is not held. One more than the queue holds may be accepted
        // (the one the writing thread is stuck on).
        let started = Instant::now();
        let mut accepted = 0;
        let refused = loop {
            match conn.send(&note()) {
                Ok(()) => accepted += 1,
                Err(e) => break e,
            }
            assert!(accepted <= OUT_QUEUE + 1, "the queue has an end");
        };
        assert!(started.elapsed() < Duration::from_secs(10), "no waiting");
        assert!(accepted >= OUT_QUEUE, "{accepted}");
        let ClientError::Io(why) = refused else {
            panic!("a full queue is its own error: {refused:?}");
        };
        assert!(why.contains("not reading its input"), "{why}");
        // Waiting for an answer goes on working meanwhile.
        assert_eq!(conn.recv(Duration::from_millis(20)).unwrap(), None);

        // The server reads again: there is room again.
        drop(let_go);
        let patience = Instant::now() + Duration::from_secs(30);
        while conn.send(&note()).is_err() {
            assert!(Instant::now() < patience, "the queue was not emptied");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn closing_does_not_wait_for_ever_on_a_server_that_is_not_reading() {
        let (let_go, held) = mpsc::channel::<()>();
        let events = Events::default();
        let mut conn = StdioConn::from_pipes(std::io::empty(), Stuck(held)).unwrap();
        conn.process = Some(Box::new(FakeProcess {
            ends_at: None,
            events: events.clone(),
        }));
        conn.grace = Duration::from_millis(100);
        conn.send(&note()).unwrap();
        let started = Instant::now();
        conn.close();
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(*events.lock().unwrap(), ["ended by force"]);
        drop(let_go);
    }

    #[test]
    fn a_message_that_cannot_be_written_is_reported() {
        // The server closed its input: it is gone. The answer never
        // comes; the wait for it says so.
        let (output, _server_out) = std::io::pipe().unwrap();
        let mut conn = StdioConn::from_pipes(output, Broken(ErrorKind::BrokenPipe)).unwrap();
        conn.send(&note()).unwrap();
        assert_eq!(
            conn.recv(Duration::from_secs(30)).unwrap_err(),
            ClientError::Exited(String::new())
        );
        // And so does the next message.
        assert_eq!(
            conn.send(&note()).unwrap_err(),
            ClientError::Exited(String::new())
        );

        // Any other failure is said as it is.
        let (output, _server_out) = std::io::pipe().unwrap();
        let mut conn = StdioConn::from_pipes(output, Broken(ErrorKind::Other)).unwrap();
        conn.send(&note()).unwrap();
        let e = conn.recv(Duration::from_secs(30)).unwrap_err();
        assert_eq!(
            e,
            ClientError::Io("the message could not be written: the disk is on fire".to_owned())
        );
        assert_eq!(conn.send(&note()).unwrap_err(), e);
    }

    #[test]
    fn the_error_output_keeps_its_last_200_lines_and_an_exit_reports_them() {
        let (output, mut server_out) = std::io::pipe().unwrap();
        let (errors, mut server_err) = std::io::pipe().unwrap();
        let mut conn = StdioConn::start(output, std::io::sink(), Some(Box::new(errors))).unwrap();
        writeln!(
            server_out,
            r#"{{"jsonrpc":"2.0","method":"notifications/x"}}"#
        )
        .unwrap();
        for n in 1..=250 {
            writeln!(server_err, "warning {n}").unwrap();
        }
        // Error output alone is no failure: the message still arrives.
        let msg = conn.recv(Duration::from_secs(10)).unwrap();
        assert!(matches!(msg, Some(Incoming::Notification { .. })));
        assert_eq!(conn.recv(Duration::from_millis(30)).unwrap(), None);
        // The server stops: the error carries what it last said. (The
        // error output is read on another thread: wait until it has the
        // last line, so the test does not depend on timing.)
        writeln!(server_err, "fatal: no licence").unwrap();
        drop(server_err);
        let patience = Instant::now() + Duration::from_secs(30);
        while conn.output_tail().last().map(String::as_str) != Some("fatal: no licence") {
            assert!(Instant::now() < patience, "the error output was not read");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(server_out);
        let Err(ClientError::Exited(tail)) = conn.recv(Duration::from_secs(10)) else {
            panic!("the end of the output is an exit");
        };
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), TAIL_LINES);
        assert_eq!(lines[0], "warning 52", "the oldest lines are dropped");
        assert_eq!(lines[TAIL_LINES - 1], "fatal: no licence");
        assert_eq!(conn.output_tail().len(), TAIL_LINES);
    }

    #[test]
    fn other_text_on_the_output_is_noted_and_skipped() {
        let (output, mut server_out) = std::io::pipe().unwrap();
        let mut conn = StdioConn::from_pipes(output, std::io::sink()).unwrap();
        writeln!(server_out, "Starting server v2 ...").unwrap();
        writeln!(server_out).unwrap();
        writeln!(server_out, r#"{{"jsonrpc":"2.0","id":7,"result":{{}}}}"#).unwrap();
        let msg = conn.recv(Duration::from_secs(10)).unwrap();
        assert_eq!(
            msg,
            Some(Incoming::Response {
                id: json!(7),
                outcome: Ok(json!({})),
            })
        );
        assert_eq!(
            conn.output_tail(),
            ["(standard output, not an MCP message) Starting server v2 ..."]
        );
    }

    #[test]
    fn one_message_is_one_line() {
        let (mut client_in, client_out) = std::io::pipe().unwrap();
        let mut conn = StdioConn::from_pipes(std::io::empty(), client_out).unwrap();
        conn.send(&json!({"jsonrpc": "2.0", "method": "x", "params": {"text": "two\nlines"}}))
            .unwrap();
        conn.close();
        let mut written = String::new();
        client_in.read_to_string(&mut written).unwrap();
        assert_eq!(written.matches('\n').count(), 1, "{written:?}");
        assert!(written.ends_with('\n'));
        let back: Value = serde_json::from_str(written.trim_end()).unwrap();
        assert_eq!(back["params"]["text"], "two\nlines");
    }
}
