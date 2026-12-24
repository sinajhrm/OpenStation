//! Running inputs in child processes: a parent/child pool.
//!
//! An abort or a stack overflow ends the whole process and cannot be caught
//! in-process, and a thread stuck in an endless loop cannot be stopped. So a
//! fuzzer runs each input in a worker process (usually its own executable
//! started with `--worker`), and the parent kills and restarts a worker that
//! dies, reports a failure or takes too long.
//!
//! The caller builds the worker's [`Command`]; this module only adds the
//! pipes. It starts no program of its own choosing.
//!
//! # Framing
//!
//! Over the worker's standard input and output, all integers little-endian:
//!
//! - request: `u32` length, that many input bytes, one tag byte (which target
//!   or variant the input is for - its meaning is the caller's);
//! - answer: one byte, `0` clean, `1` novel (the input showed something new),
//!   or `2` followed by a `u32` length and that many bytes of UTF-8 failure
//!   record.
//!
//! [`serve`] is the worker's loop; [`Pool`] is the parent.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::guard::panic_message;

/// The longest request input or failure record the framing accepts (64 MiB);
/// anything longer is treated as a broken stream.
pub const MAX_FRAME: usize = 64 << 20;

/// How long a worker whose input was closed may take to end before it is
/// killed.
const GRACE: Duration = Duration::from_millis(500);

/// A worker's answer to one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The input ran and broke nothing.
    Clean,
    /// The input ran, broke nothing, and showed something new (the fuzzer
    /// keeps it in its corpus).
    Novel,
    /// The input broke an invariant or panicked; the record says how.
    Failure(String),
}

/// What became of one input sent to the pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The worker answered [`Answer::Clean`].
    Clean,
    /// The worker answered [`Answer::Novel`].
    Novel,
    /// The worker reported this failure record. The worker was then stopped;
    /// a fresh one starts for the next input.
    Failed(String),
    /// The worker ended (or closed its output) without answering: an abort,
    /// a stack overflow, an exit. The text describes how it ended.
    Died(String),
    /// The worker did not take its input and answer within the time-out
    /// (counted from the moment the input is handed to the pool, so a worker
    /// that never reads its input is a hang too) and was killed.
    Hang,
}

/// Write one request: `u32` length, the input, the tag.
pub fn write_request(w: &mut impl Write, input: &[u8], tag: u8) -> io::Result<()> {
    w.write_all(&frame_len(input.len())?.to_le_bytes())?;
    w.write_all(input)?;
    w.write_all(&[tag])
}

/// Read one request; `None` when the stream ends cleanly before a request.
pub fn read_request(r: &mut impl Read) -> io::Result<Option<(Vec<u8>, u8)>> {
    let mut len = [0_u8; 4];
    if !read_exact_or_eof(r, &mut len)? {
        return Ok(None);
    }
    let input = read_body(r, u32::from_le_bytes(len))?;
    let mut tag = [0_u8; 1];
    r.read_exact(&mut tag)?;
    Ok(Some((input, tag[0])))
}

/// Write one answer.
pub fn write_answer(w: &mut impl Write, answer: &Answer) -> io::Result<()> {
    match answer {
        Answer::Clean => w.write_all(&[0]),
        Answer::Novel => w.write_all(&[1]),
        Answer::Failure(record) => {
            w.write_all(&[2])?;
            w.write_all(&frame_len(record.len())?.to_le_bytes())?;
            w.write_all(record.as_bytes())
        }
    }
}

/// Read one answer; `None` when the stream ends cleanly before an answer.
pub fn read_answer(r: &mut impl Read) -> io::Result<Option<Answer>> {
    let mut code = [0_u8; 1];
    if !read_exact_or_eof(r, &mut code)? {
        return Ok(None);
    }
    match code[0] {
        0 => Ok(Some(Answer::Clean)),
        1 => Ok(Some(Answer::Novel)),
        2 => {
            let mut len = [0_u8; 4];
            r.read_exact(&mut len)?;
            let body = read_body(r, u32::from_le_bytes(len))?;
            Ok(Some(Answer::Failure(
                String::from_utf8_lossy(&body).into_owned(),
            )))
        }
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("the worker sent an unknown answer code {other} (expected 0, 1 or 2)"),
        )),
    }
}

/// The worker's loop: read requests from `input` until it ends, run `f` on
/// each, and write its answer to `output`.
///
/// `f(input, tag)` returns `Ok(false)` for clean, `Ok(true)` for novel, or
/// `Err(record)` for a failure. A panic in `f` is caught and answered as a
/// failure whose record starts with `panic: `; an abort or a stack overflow
/// ends the process, which the parent reports as [`Verdict::Died`].
pub fn serve(
    input: impl Read,
    output: impl Write,
    mut f: impl FnMut(&[u8], u8) -> Result<bool, String>,
) -> io::Result<()> {
    let mut input = BufReader::new(input);
    let mut output = BufWriter::new(output);
    while let Some((data, tag)) = read_request(&mut input)? {
        let answer = match catch_unwind(AssertUnwindSafe(|| f(&data, tag))) {
            Ok(Ok(false)) => Answer::Clean,
            Ok(Ok(true)) => Answer::Novel,
            Ok(Err(record)) => Answer::Failure(record),
            Err(payload) => Answer::Failure(format!("panic: {}", panic_message(payload.as_ref()))),
        };
        write_answer(&mut output, &answer)?;
        output.flush()?;
    }
    Ok(())
}

/// A pool of worker processes.
///
/// Inputs go to the workers one each; [`Pool::run_batch`] keeps all of them
/// busy at once. A worker that fails, dies or hangs is stopped and replaced
/// by a fresh one when its slot gets the next input. Dropping the pool closes
/// every worker's input, gives it a moment to end, then kills it, and always
/// waits for it: no worker outlives the pool.
pub struct Pool {
    make_worker: Box<dyn FnMut() -> Command>,
    slots: Vec<Option<Worker>>,
    timeout: Duration,
    starts: usize,
    next: usize,
}

struct Worker {
    child: Child,
    /// Framed requests for the writer thread; dropping it closes the
    /// worker's input once the writer is idle.
    requests: Option<Sender<Vec<u8>>>,
    answers: Receiver<Event>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
}

/// What the reader thread saw on a worker's output, or the writer thread on
/// its input.
enum Event {
    Answer(Answer),
    Closed,
    Broken(String),
    /// A request could not be written: the worker stopped reading its input.
    InputClosed(String),
}

impl Pool {
    /// A pool of `jobs` workers (at least one), each built by `make_worker`
    /// when first needed, each input allowed `timeout`.
    ///
    /// `make_worker` returns the command to start; the pool sets its standard
    /// input and output to pipes and leaves everything else (arguments,
    /// standard error, environment) as given.
    pub fn new(
        make_worker: impl FnMut() -> Command + 'static,
        jobs: usize,
        timeout: Duration,
    ) -> Self {
        let jobs = jobs.max(1);
        Self {
            make_worker: Box::new(make_worker),
            slots: (0..jobs).map(|_| None).collect(),
            timeout,
            starts: 0,
            next: 0,
        }
    }

    /// The number of workers.
    pub fn jobs(&self) -> usize {
        self.slots.len()
    }

    /// How many worker processes the pool has started so far (first starts
    /// and restarts).
    pub fn starts(&self) -> usize {
        self.starts
    }

    /// How many worker processes are running now.
    pub fn live_workers(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Run one input on the next worker and wait for its verdict.
    ///
    /// An error means the input is longer than [`MAX_FRAME`]
    /// ([`io::ErrorKind::InvalidInput`]; no worker is touched) or a worker
    /// could not be started at all (the program is missing, the system
    /// refused); what a running worker does is always a [`Verdict`].
    pub fn run(&mut self, input: &[u8], tag: u8) -> io::Result<Verdict> {
        let frame = encode_request(input, tag)?;
        let slot = self.next % self.slots.len();
        self.next = self.next.wrapping_add(1);
        let sent = self.send(slot, frame)?;
        Ok(self.receive(slot, sent))
    }

    /// Run several inputs, up to [`Pool::jobs`] at a time, one per worker;
    /// the verdicts come back in the order of `batch`.
    ///
    /// Errors as for [`Pool::run`]; every input is checked against
    /// [`MAX_FRAME`] before any is sent.
    pub fn run_batch<I: AsRef<[u8]>>(&mut self, batch: &[(I, u8)]) -> io::Result<Vec<Verdict>> {
        for (input, _) in batch {
            frame_len(input.as_ref().len())?;
        }
        let mut verdicts = Vec::with_capacity(batch.len());
        for group in batch.chunks(self.slots.len()) {
            let mut pending = Vec::with_capacity(group.len());
            for (slot, (input, tag)) in group.iter().enumerate() {
                let sent = encode_request(input.as_ref(), *tag).and_then(|f| self.send(slot, f));
                match sent {
                    Ok(sent) => pending.push(sent),
                    Err(e) => {
                        // Workers already holding a request would answer it
                        // later, against the wrong input: stop them.
                        for busy in self.slots.iter_mut().take(pending.len()) {
                            if let Some(worker) = busy.take() {
                                worker.kill();
                            }
                        }
                        return Err(e);
                    }
                }
            }
            for (slot, sent) in pending.into_iter().enumerate() {
                verdicts.push(self.receive(slot, sent));
            }
        }
        Ok(verdicts)
    }

    /// Stop every worker now (they are started again when needed).
    pub fn shutdown(&mut self) {
        for slot in &mut self.slots {
            if let Some(worker) = slot.take() {
                worker.finish(GRACE);
            }
        }
    }

    /// Hand a framed request to the worker of `slot`, starting one if needed.
    ///
    /// The worker's writer thread writes it, so a worker that does not read
    /// cannot block the pool; the deadline counts from now and so covers the
    /// write as well as the answer.
    fn send(&mut self, slot: usize, frame: Vec<u8>) -> io::Result<Sent> {
        if self.slots.get(slot).is_some_and(Option::is_none) {
            let worker = self.start_worker()?;
            if let Some(s) = self.slots.get_mut(slot) {
                *s = Some(worker);
            }
        }
        let Some(Some(worker)) = self.slots.get_mut(slot) else {
            return Err(io::Error::other("internal: no worker in the pool slot"));
        };
        let handed = worker
            .requests
            .as_ref()
            .is_some_and(|requests| requests.send(frame).is_ok());
        Ok(if handed {
            // A time-out too large to add to the clock means no deadline.
            Sent::Waiting(Instant::now().checked_add(self.timeout))
        } else {
            // The writer thread has stopped: an earlier write failed, so
            // the worker stopped reading and has ended or is ending.
            Sent::NotDelivered
        })
    }

    /// Wait for the answer of the worker of `slot`.
    fn receive(&mut self, slot: usize, sent: Sent) -> Verdict {
        let Some(worker) = self.slots.get_mut(slot).and_then(Option::take) else {
            return Verdict::Died("the worker was not running".to_owned());
        };
        let deadline = match sent {
            Sent::Waiting(deadline) => deadline,
            Sent::NotDelivered => {
                return Verdict::Died(format!(
                    "it stopped reading input; {}",
                    worker.finish(GRACE)
                ));
            }
        };
        let event = match deadline {
            Some(deadline) => worker
                .answers
                .recv_timeout(deadline.saturating_duration_since(Instant::now())),
            None => worker
                .answers
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
        };
        match event {
            Ok(Event::Answer(Answer::Clean)) => {
                self.put_back(slot, worker);
                Verdict::Clean
            }
            Ok(Event::Answer(Answer::Novel)) => {
                self.put_back(slot, worker);
                Verdict::Novel
            }
            Ok(Event::Answer(Answer::Failure(record))) => {
                worker.kill();
                Verdict::Failed(record)
            }
            Ok(Event::Closed) | Err(RecvTimeoutError::Disconnected) => {
                Verdict::Died(worker.finish(GRACE))
            }
            Ok(Event::Broken(why)) => Verdict::Died(format!("{why}; {}", worker.finish(GRACE))),
            Ok(Event::InputClosed(why)) => Verdict::Died(format!(
                "it stopped reading input ({why}); {}",
                worker.finish(GRACE)
            )),
            Err(RecvTimeoutError::Timeout) => {
                worker.kill();
                Verdict::Hang
            }
        }
    }

    fn put_back(&mut self, slot: usize, worker: Worker) {
        if let Some(s) = self.slots.get_mut(slot) {
            *s = Some(worker);
        }
    }

    fn start_worker(&mut self) -> io::Result<Worker> {
        let mut command = (self.make_worker)();
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let program = command.get_program().to_string_lossy().into_owned();
        let mut child = command.spawn().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot start the fuzz worker '{program}': {e}"),
            )
        })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other(format!(
                "the fuzz worker '{program}' started without its input and output pipes"
            )));
        };
        let (tx, answers) = mpsc::channel();
        let input_events = tx.clone();
        let reader = thread::Builder::new()
            .name("fuzzkit-pool-reader".into())
            .spawn(move || {
                let mut out = BufReader::new(stdout);
                loop {
                    let event = match read_answer(&mut out) {
                        Ok(Some(answer)) => Event::Answer(answer),
                        Ok(None) => Event::Closed,
                        Err(e) => Event::Broken(format!("its output could not be read: {e}")),
                    };
                    let last = !matches!(event, Event::Answer(_));
                    if tx.send(event).is_err() || last {
                        break;
                    }
                }
            });
        let reader = match reader {
            Ok(handle) => handle,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    e.kind(),
                    format!("cannot start a thread to read the fuzz worker '{program}': {e}"),
                ));
            }
        };
        let (requests, frames) = mpsc::channel::<Vec<u8>>();
        let writer = thread::Builder::new()
            .name("fuzzkit-pool-writer".into())
            .spawn(move || {
                let mut stdin = stdin;
                // Ends when the pool drops its sender (closing the worker's
                // input) or when a write fails.
                for frame in frames {
                    if let Err(e) = stdin.write_all(&frame).and_then(|()| stdin.flush()) {
                        let _ = input_events.send(Event::InputClosed(e.to_string()));
                        break;
                    }
                }
            });
        let writer = match writer {
            Ok(handle) => handle,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(io::Error::new(
                    e.kind(),
                    format!("cannot start a thread to write to the fuzz worker '{program}': {e}"),
                ));
            }
        };
        self.starts += 1;
        Ok(Worker {
            child,
            requests: Some(requests),
            answers,
            reader: Some(reader),
            writer: Some(writer),
        })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Whether a request reached its worker.
enum Sent {
    /// Handed to the writer; the answer is due by this instant (`None`: no
    /// deadline).
    Waiting(Option<Instant>),
    /// The worker's input was closed.
    NotDelivered,
}

impl Worker {
    /// Close the worker's input, give it `grace` to end, kill it if it has
    /// not, and wait for it. Returns how it ended.
    fn finish(mut self, grace: Duration) -> String {
        // An idle writer thread ends at once and closes the input; a writer
        // stuck on a worker that does not read ends when the worker does.
        drop(self.requests.take());
        let until = Instant::now() + grace;
        let status = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(5)),
                Ok(None) | Err(_) => break None,
            }
        };
        let ended = match status {
            Some(status) => format!("it ended with {status}"),
            None => {
                let _ = self.child.kill();
                match self.child.wait() {
                    Ok(status) => format!("it did not end by itself and was killed ({status})"),
                    Err(e) => format!("it did not end by itself; killing it failed: {e}"),
                }
            }
        };
        self.join_threads();
        ended
    }

    /// Kill the worker at once and wait for it.
    fn kill(mut self) {
        drop(self.requests.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.join_threads();
    }

    fn join_threads(&mut self) {
        // The process has ended, so its output and input are closed: the
        // reader thread sees the end of the output, and a write in progress
        // fails, so both threads have stopped or are stopping.
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// One request as the bytes [`write_request`] writes; an
/// [`io::ErrorKind::InvalidInput`] error when `input` is longer than
/// [`MAX_FRAME`].
fn encode_request(input: &[u8], tag: u8) -> io::Result<Vec<u8>> {
    // Checked before the buffer is allocated.
    frame_len(input.len())?;
    let mut frame = Vec::with_capacity(input.len().saturating_add(5));
    write_request(&mut frame, input, tag)?;
    Ok(frame)
}

fn frame_len(len: usize) -> io::Result<u32> {
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{len} bytes is longer than a frame may be ({MAX_FRAME} bytes)"),
        ));
    }
    u32::try_from(len).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn read_body(r: &mut impl Read, len: u32) -> io::Result<Vec<u8>> {
    let len = len as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a frame of {len} bytes is longer than allowed ({MAX_FRAME} bytes)"),
        ));
    }
    let mut body = vec![0_u8; len];
    r.read_exact(&mut body)?;
    Ok(body)
}

/// Fill `buf`; `Ok(false)` when the stream ends before its first byte, an
/// `UnexpectedEof` error when it ends part-way.
fn read_exact_or_eof(r: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(buf.get_mut(filled..).unwrap_or_default()) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the stream ended in the middle of a frame",
                ));
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::io::Cursor;

    #[test]
    fn framing_round_trips_in_memory() {
        let requests: Vec<(Vec<u8>, u8)> = vec![
            (Vec::new(), 0),
            (b"MODULE m\nENDMODULE\n".to_vec(), 2),
            ((0..=255).collect(), 255),
        ];
        let mut wire = Vec::new();
        for (input, tag) in &requests {
            write_request(&mut wire, input, *tag).unwrap();
        }
        // Length, bytes, tag: the first request is five bytes.
        assert_eq!(&wire[..5], &[0, 0, 0, 0, 0]);
        let mut r = Cursor::new(wire);
        for expected in &requests {
            assert_eq!(read_request(&mut r).unwrap().as_ref(), Some(expected));
        }
        assert_eq!(read_request(&mut r).unwrap(), None, "clean end");

        let answers = [
            Answer::Clean,
            Answer::Novel,
            Answer::Failure("I3: span out of bounds\nsecond line".to_owned()),
            Answer::Failure(String::new()),
        ];
        let mut wire = Vec::new();
        for a in &answers {
            write_answer(&mut wire, a).unwrap();
        }
        assert_eq!(&wire[..3], &[0, 1, 2]);
        let mut r = Cursor::new(wire);
        for expected in &answers {
            assert_eq!(read_answer(&mut r).unwrap().as_ref(), Some(expected));
        }
        assert_eq!(read_answer(&mut r).unwrap(), None);
    }

    #[test]
    fn broken_frames_are_errors() {
        // Ends inside the length.
        let err = read_request(&mut Cursor::new(vec![3, 0])).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        // Ends inside the input.
        let err = read_request(&mut Cursor::new(vec![3, 0, 0, 0, b'a'])).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        // Missing tag.
        let err = read_request(&mut Cursor::new(vec![1, 0, 0, 0, b'a'])).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        // Longer than allowed: refused before allocating.
        let err = read_request(&mut Cursor::new(vec![0xFF, 0xFF, 0xFF, 0xFF])).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        // Unknown answer code.
        let err = read_answer(&mut Cursor::new(vec![9])).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("unknown answer code 9"), "{err}");
    }

    #[test]
    fn serve_answers_each_request_in_memory() {
        let mut wire = Vec::new();
        for (input, tag) in [(&b"ok"[..], 0_u8), (b"new", 1), (b"bad", 7), (b"boom", 0)] {
            write_request(&mut wire, input, tag).unwrap();
        }
        let mut out = Vec::new();
        serve(Cursor::new(wire), &mut out, |input, tag| match input {
            b"ok" => Ok(false),
            b"new" => Ok(true),
            b"bad" => Err(format!("bad input with tag {tag}")),
            _ => panic!("planted panic"),
        })
        .unwrap();
        let mut r = Cursor::new(out);
        assert_eq!(read_answer(&mut r).unwrap(), Some(Answer::Clean));
        assert_eq!(read_answer(&mut r).unwrap(), Some(Answer::Novel));
        assert_eq!(
            read_answer(&mut r).unwrap(),
            Some(Answer::Failure("bad input with tag 7".to_owned()))
        );
        assert_eq!(
            read_answer(&mut r).unwrap(),
            Some(Answer::Failure("panic: planted panic".to_owned()))
        );
        assert_eq!(read_answer(&mut r).unwrap(), None);
    }
}
