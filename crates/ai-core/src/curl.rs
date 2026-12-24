//! HTTPS through the system's own `curl` program: the transport of macOS
//! and Linux (decision D8), compiled and tested on every system (Windows
//! ships `curl.exe` too, so the same code runs against a local server there).
//!
//! Like WinHTTP on Windows, it is the system's own client: its proxies (from
//! the environment: `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`), its certificate
//! store, its TLS. OpenStation adds no TLS library.
//!
//! - The command line is always exactly `curl -q -K -` ([`Curl::argv`]):
//!   `-q` keeps the user's `.curlrc` out, and `-K -` makes curl read every
//!   option from standard input, one per line. Nothing else ever goes on the
//!   command line, which other users of the computer can read; the address
//!   (Gemini's `key=`), the headers (keys, tokens) and the body go through
//!   standard input only (`config_text`).
//! - A body is written into the configuration when that is safe
//!   (`body_inline`); otherwise into a private temporary file that is
//!   removed when the request ends, however it ends.
//! - The answer's head and body come on curl's standard output (`include`);
//!   the head is read by `codec::http1` (`HeadParser`) and the body goes to
//!   the caller's sink as it arrives.
//! - No redirect is followed: the configuration has no `location` option
//!   and `-q` keeps a `.curlrc` that could add one out, so a 3xx answer is
//!   handed back as it came, as WinHTTP hands it back
//!   ([`crate::http::send_following`] follows one hop by hop through the
//!   network guard; docs/decisions.md, package M8-3c5).
//! - Stop is looked at every 100 ms, also while the server is silent; Stop,
//!   a sink that wants no more, and every error end curl (killed and waited
//!   for: no curl is left running after a request).
//! - curl's exit codes for an unreachable server become the same [`Reach`]
//!   errors WinHTTP gives (`reach_of`); any other failure is curl's own
//!   error line, with every registered secret scrubbed from it.
//! - A time-out ([`HttpRequest::timeout_ms`]) is curl's `speed-time`: a
//!   transfer slower than one byte a second that long is ended. curl
//!   measures the speed over its last few seconds, so it ends a few seconds
//!   later than asked (seen on Windows: about 8 s for 1 s while waiting for
//!   the head, about 3 s for 1 s inside a silent stream).
//!
//! The full story: docs/decisions.md, package REL-c2.

use crate::http::{
    DEFAULT_TIMEOUT_MS, HttpError, HttpHead, HttpRequest, Reach, Transport, Url, error_host,
};
use crate::secrets::Redactor;
use codec::http1::{self, Rules};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// The largest body written into curl's configuration (1 MiB); a larger
/// one goes through a private temporary file.
// ASSUMPTION: curl documents a 10 MB limit for one configuration line only
// since 8.2.0, and no limit for older versions; 1 MiB stays well inside
// whatever an older curl allows (docs/decisions.md, package REL-c2).
pub const INLINE_LIMIT: usize = 1 << 20;

/// How long curl may take to connect, in seconds (WinHTTP is given 30 s to
/// resolve, connect and send, `winhttp.rs`).
const CONNECT_TIMEOUT_S: u32 = 30;

/// How often Stop is looked at while curl runs.
const POLL: Duration = Duration::from_millis(100);

/// How often an ended curl is looked at, once its output has closed.
const EXIT_POLL: Duration = Duration::from_millis(10);

/// How much of curl's error output is kept (its error is one line).
const STDERR_KEEP: usize = 8 * 1024;

/// The longest head of an answer that is read (as `codec::http1`'s default
/// limits).
const HEAD_LIMIT: usize = 64 * 1024;

/// How long `curl --version` may take.
// ASSUMPTION: OpenStation's choice; it prints at once, and a curl that has
// not answered in 10 s is treated as missing.
const VERSION_LIMIT: Duration = Duration::from_secs(10);

/// What curl calls itself as a client.
const USER_AGENT: &str = concat!("OpenStation/", env!("CARGO_PKG_VERSION"));

/// The error when there is no curl to start.
pub const NOT_FOUND: &str =
    "curl was not found: install curl to reach AI providers (on Ubuntu: sudo apt install curl)";

/// The transport through the system's `curl` program.
#[derive(Debug)]
pub struct Curl {
    program: PathBuf,
    version: OnceLock<Option<String>>,
}

impl Curl {
    /// The system's curl: `%SystemRoot%\System32\curl.exe` on Windows,
    /// `/usr/bin/curl` on macOS, `curl` through `PATH` elsewhere (the
    /// distributions differ). Starts nothing.
    #[must_use]
    pub fn system() -> Self {
        Self::with_program(default_program(
            std::env::consts::OS,
            std::env::var_os("SystemRoot"),
        ))
    }

    /// A curl at `program` (tests; a curl of the user's choosing).
    #[must_use]
    pub fn with_program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            version: OnceLock::new(),
        }
    }

    /// The program this transport starts.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The first line of `curl -q --version` (`curl 8.23.0 (Windows)
    /// libcurl/8.23.0 ...`), asked once per transport; `None` when curl
    /// cannot start or does not answer. Opens no connection; the network
    /// guard records it as a program started on this computer.
    pub fn version(&self) -> Option<String> {
        self.version.get_or_init(|| self.probe_version()).clone()
    }

    /// There is a curl to start.
    pub fn available(&self) -> bool {
        self.version().is_some()
    }

    /// The whole command line after the program's name, always: `-q` (no
    /// `.curlrc`), `-K -` (every option from standard input).
    #[must_use]
    pub fn argv() -> [&'static str; 3] {
        ["-q", "-K", "-"]
    }

    /// Start curl with `args` and all three of its streams piped: the one
    /// place this transport starts a program. The caller has asked the
    /// network guard.
    fn start(&self, args: &[&str]) -> io::Result<Proc> {
        let child = Command::new(&self.program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        #[cfg(test)]
        tests::note_started(child.id());
        Ok(Proc {
            child,
            reaped: false,
        })
    }

    /// Run `curl -q --version`, bounded by [`VERSION_LIMIT`].
    fn probe_version(&self) -> Option<String> {
        netguard::check(
            netguard::Purpose::Spawn,
            netguard::Reach::Spawn {
                program: self.program.display().to_string(),
            },
        )
        .ok()?;
        let mut proc = self.start(&["-q", "--version"]).ok()?;
        drop(proc.child.stdin.take());
        let (tx, rx) = mpsc::channel();
        spawn_named("openstation-curl-out", pump(proc.child.stdout.take()?, tx)).ok()?;
        let errors = spawn_named(
            "openstation-curl-err",
            keep_start(proc.child.stderr.take()?),
        )
        .ok()?;
        let deadline = Instant::now() + VERSION_LIMIT;
        let mut out = Vec::new();
        loop {
            let left = deadline.checked_duration_since(Instant::now())?;
            match rx.recv_timeout(left.min(POLL)) {
                Ok(chunk) => out.extend_from_slice(&chunk),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        let status = loop {
            if let Some(status) = proc.try_wait().ok()? {
                break status;
            }
            deadline.checked_duration_since(Instant::now())?;
            std::thread::sleep(EXIT_POLL);
        };
        let _ = errors.join();
        if !status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out);
        let first = text.lines().next()?.trim();
        (!first.is_empty()).then(|| first.to_owned())
    }

    /// Why curl could not start, for the user.
    fn start_error(e: &io::Error) -> HttpError {
        if e.kind() == io::ErrorKind::NotFound {
            HttpError::Unsupported(NOT_FOUND.to_owned())
        } else {
            HttpError::Io(format!("curl could not start: {e}"))
        }
    }
}

/// The program [`Curl::system`] starts on the system `os` (as
/// `std::env::consts::OS` names it), given `%SystemRoot%` on Windows.
fn default_program(os: &str, system_root: Option<OsString>) -> PathBuf {
    match os {
        "windows" => match system_root {
            Some(root) if !root.is_empty() => PathBuf::from(root).join("System32").join("curl.exe"),
            // ASSUMPTION: without %SystemRoot% (never seen on a working
            // Windows) the name alone is tried, through PATH.
            _ => PathBuf::from("curl.exe"),
        },
        "macos" => PathBuf::from("/usr/bin/curl"),
        _ => PathBuf::from("curl"),
    }
}

/// A running curl. Dropped before it was seen to end, it is killed and
/// waited for: Stop, a sink that wants no more, an error and a panic all
/// leave no curl running.
struct Proc {
    child: Child,
    reaped: bool,
}

impl Proc {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.reaped = true;
        }
        Ok(status)
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if !self.reaped {
            // Already ended, or cannot be killed: the wait still reaps it.
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Start `work` on a thread of its own.
fn spawn_named<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<std::thread::JoinHandle<T>> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
}

/// Read `stream` to its end in chunks of up to 64 KiB, each sent on `tx`
/// as it arrives; the channel closes when the stream does.
fn pump(mut stream: impl Read + Send + 'static, tx: Sender<Vec<u8>>) -> impl FnOnce() + Send {
    move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }
}

/// Read `stream` to its end and keep its first [`STDERR_KEEP`] bytes (the
/// rest is read and dropped, so curl never waits on a full pipe).
fn keep_start(mut stream: impl Read + Send + 'static) -> impl FnOnce() -> Vec<u8> + Send {
    move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let room = STDERR_KEEP.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        kept
    }
}

/// A private temporary file holding a body, removed when dropped (after
/// curl has ended, on every path out of [`Curl::send`]).
struct BodyFile {
    path: PathBuf,
}

impl BodyFile {
    /// Write `body` into a new file in the system's temporary folder,
    /// created for this request alone (it must not exist yet) and, on Unix,
    /// readable and writable by this user only from the start.
    fn create(body: &[u8]) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir();
        let mut last = None;
        // A name left by an earlier run with the same process id is skipped.
        for _ in 0..16 {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("openstation-curl-{}-{n}.body", std::process::id()));
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(mut file) => {
                    // From here on the file is removed however this ends.
                    let me = Self { path };
                    #[cfg(test)]
                    tests::note_body_file(&me.path);
                    file.write_all(body)?;
                    file.flush()?;
                    return Ok(me);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| io::Error::other("no free name")))
    }
}

impl Drop for BodyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Where a body comes from in curl's configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodySource<'a> {
    /// No body.
    None,
    /// Written into the configuration ([`body_inline`] accepted it).
    Inline(&'a str),
    /// Read by curl from this file.
    File(&'a Path),
}

/// The body as text for curl's configuration, when it can go there: valid
/// UTF-8, no NUL byte, not starting with `@` (curl would read the rest as a
/// file name: "If you start the data with the letter @, the rest should be
/// a filename"), and at most [`INLINE_LIMIT`] bytes. Otherwise `None`: the
/// body goes through a private temporary file.
pub(crate) fn body_inline(body: &[u8]) -> Option<&str> {
    if body.len() > INLINE_LIMIT || body.first() == Some(&b'@') || body.contains(&0) {
        return None;
    }
    std::str::from_utf8(body).ok()
}

/// A value for curl's configuration: in double quotes, with `\` and `"`
/// escaped and tab, line feed, carriage return and vertical tab written as
/// `\t`, `\n`, `\r` and `\v` (the escapes curl's manual lists for a quoted
/// value: "\\, \", \t, \n, \r and \v").
pub(crate) fn quote(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{b}' => out.push_str("\\v"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What makes `text` unfit for one line of curl's configuration as a URL,
/// a method or a header: a line break (a header could be smuggled in after
/// it; curl passes a header on "verbatim") or a NUL byte.
fn line_fault(text: &str) -> Option<&'static str> {
    if text.contains(['\r', '\n']) {
        Some("a line break")
    } else if text.contains('\0') {
        Some("a NUL character")
    } else {
        None
    }
}

/// Refuse a request whose address, method or headers hold a line break or
/// a NUL byte, before anything starts.
fn refuse_line_faults(req: &HttpRequest) -> Result<(), HttpError> {
    if let Some(fault) = line_fault(&req.url) {
        return Err(HttpError::Io(format!("the address holds {fault}")));
    }
    if let Some(fault) = line_fault(&req.method) {
        return Err(HttpError::Io(format!("the method holds {fault}")));
    }
    for (name, value) in &req.headers {
        if let Some(fault) = line_fault(name).or_else(|| line_fault(value)) {
            return Err(HttpError::Io(format!("a header holds {fault}")));
        }
    }
    Ok(())
}

/// curl's `speed-time` for `req`, in seconds: its time-out
/// ([`HttpRequest::timeout_ms`], else [`DEFAULT_TIMEOUT_MS`]; 0 is "not
/// set"), rounded up to whole seconds. With `speed-limit = 1` a transfer
/// that stays below one byte a second that long is ended (exit code 28).
fn speed_time(req: &HttpRequest) -> u32 {
    req.timeout_ms
        .filter(|&ms| ms > 0)
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .div_ceil(1000)
}

/// One request header as curl's `header` option takes it. A header with an
/// empty value is written `Name;`: `Name:` alone would remove the header.
// ASSUMPTION: curl's manual, option -H: "If you send the custom header with
// no-value then its header must be terminated with a semicolon, such as -H
// "X-Custom-Header;" to send "X-Custom-Header:"." (not quoted in the brief;
// docs/decisions.md, package REL-c2).
fn header_option(name: &str, value: &str) -> String {
    if value.trim().is_empty() {
        format!("{name};")
    } else {
        format!("{name}: {value}")
    }
}

/// One line of the configuration: `name` alone, or `name = "<value>"`.
fn push_option(out: &mut String, name: &str, value: Option<&str>) {
    out.push_str(name);
    if let Some(v) = value {
        out.push_str(" = ");
        out.push_str(&quote(v));
    }
    out.push('\n');
}

/// The configuration curl reads from standard input for `req` (one option
/// per line, every value quoted): the address, the method, quiet but with
/// its error shown, no output buffering, the head in the same stream as the
/// body (`include`), no URL globbing (`globoff`: `{}[]` are letters, as
/// for WinHTTP), HTTP and HTTPS only, the time-outs, the client's name,
/// no proxy for this computer, no `Expect: 100-continue` round trip, the
/// request's headers and its body.
///
/// # Errors
/// The address, the method or a header holds a line break or a NUL byte;
/// the body file's path is not text.
pub(crate) fn config_text(
    req: &HttpRequest,
    url: &Url,
    body: BodySource<'_>,
) -> Result<String, HttpError> {
    refuse_line_faults(req)?;
    let inline_len = match body {
        BodySource::Inline(text) => text.len() + text.len() / 8,
        _ => 0,
    };
    let mut c = String::with_capacity(512 + inline_len);
    push_option(&mut c, "url", Some(&req.url));
    if !req.method.is_empty() {
        push_option(&mut c, "request", Some(&req.method));
    }
    for flag in [
        "silent",
        "show-error",
        "no-buffer",
        "include",
        "suppress-connect-headers",
        // curl's manual, option -g/--globoff: "you can specify URLs that
        // contain the letters {}[] without having curl itself interpret
        // them" (`curl --help all`: "Disable URL globbing with {} and []").
        // Without it `?filter[a]=1` ends with exit code 3 (bad range), seen in
        // tests/http_local.rs.
        "globoff",
    ] {
        push_option(&mut c, flag, None);
    }
    push_option(&mut c, "proto", Some("=http,https"));
    push_option(
        &mut c,
        "connect-timeout",
        Some(&CONNECT_TIMEOUT_S.to_string()),
    );
    push_option(&mut c, "speed-limit", Some("1"));
    push_option(&mut c, "speed-time", Some(&speed_time(req).to_string()));
    push_option(&mut c, "user-agent", Some(USER_AGENT));
    if url.is_local() {
        // WinHTTP skips the proxy for this computer too.
        push_option(&mut c, "noproxy", Some("*"));
    }
    push_option(&mut c, "header", Some("Expect:"));
    for (name, value) in &req.headers {
        push_option(&mut c, "header", Some(&header_option(name, value)));
    }
    match body {
        BodySource::None | BodySource::Inline("") => {}
        BodySource::Inline(text) => push_option(&mut c, "data-binary", Some(text)),
        BodySource::File(path) => {
            let path = path.to_str().ok_or_else(|| {
                HttpError::Io("the temporary folder's path is not text curl can read".to_owned())
            })?;
            push_option(&mut c, "data-binary", Some(&format!("@{path}")));
        }
    }
    Ok(c)
}

/// Why the head of an answer could not be read.
#[derive(Debug)]
pub(crate) enum HeadError {
    /// Longer than [`HEAD_LIMIT`].
    TooLong,
    /// `codec::http1` refused a line of it.
    Unreadable(http1::Error),
    /// The first line is not `HTTP/<version> <code>`.
    NoStatus,
}

impl HeadError {
    /// The error for the caller.
    fn for_host(&self, host: &str) -> HttpError {
        HttpError::Io(match self {
            Self::TooLong => format!(
                "the head of the answer from {host} is longer than {} KiB",
                HEAD_LIMIT / 1024
            ),
            Self::Unreadable(e) => {
                format!("the head of the answer from {host} cannot be read ({e})")
            }
            Self::NoStatus => format!("the answer from {host} has no HTTP status line"),
        })
    }
}

/// Reads the heads at the start of curl's output: blocks of an
/// informational answer (1xx) are dropped, the final head is returned with
/// the body bytes that came behind it in the same pieces.
///
/// The head's lines are found and read by `codec::http1` with its strict
/// rules; the status line is read here, because curl prints an HTTP/2
/// answer's as `HTTP/2 200`, which is no HTTP/1.x status line.
// ASSUMPTION: brief A-X4 (curl's `HTTP/2 200` and `HTTP/3 200` form), not
// read in curl's manual and no HTTP/2 answer through curl has run here; any
// `HTTP/<version> <code>` is accepted, so the exact form does not matter.
#[derive(Debug, Default)]
pub(crate) struct HeadParser {
    buf: Vec<u8>,
}

impl HeadParser {
    /// Take the next piece of output. `Ok(Some((head, body)))` once the
    /// final head is complete; `Ok(None)` while more is needed.
    ///
    /// # Errors
    /// The head is too long or cannot be read.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Result<Option<(HttpHead, Vec<u8>)>, HeadError> {
        self.buf.extend_from_slice(chunk);
        while let Some(end) = http1::head_end(&self.buf, Rules::Strict) {
            if end > HEAD_LIMIT {
                return Err(HeadError::TooLong);
            }
            let head = http1::parse_head(&self.buf[..end], Rules::Strict)
                .map_err(HeadError::Unreadable)?;
            let status = status_of(&head.start).ok_or(HeadError::NoStatus)?;
            if (100..200).contains(&status) {
                self.buf.drain(..end);
                continue;
            }
            let body = self.buf.split_off(end);
            self.buf.clear();
            return Ok(Some((
                HttpHead {
                    status,
                    headers: head.headers,
                },
                body,
            )));
        }
        if self.buf.len() > HEAD_LIMIT {
            return Err(HeadError::TooLong);
        }
        Ok(None)
    }
}

/// The status code of a status line `HTTP/<version> <code>[ <reason>]`:
/// any version (curl prints `HTTP/1.1`, `HTTP/2`, `HTTP/3`), three digits,
/// 100 to 599.
fn status_of(line: &str) -> Option<u16> {
    let rest = line.strip_prefix("HTTP/")?;
    let (version, rest) = rest.split_once(' ')?;
    if version.is_empty() {
        return None;
    }
    let code = rest.get(..3)?;
    let after = rest.get(3..)?;
    if !code.bytes().all(|b| b.is_ascii_digit()) || !(after.is_empty() || after.starts_with(' ')) {
        return None;
    }
    let status: u16 = code.parse().ok()?;
    (100..600).contains(&status).then_some(status)
}

/// The [`Reach`] a curl exit code means, for the codes that say a server
/// could not be reached; `None` for every other code. The codes and their
/// meanings are curl's manual, EXIT CODES: 6 "Could not resolve host", 7
/// "Failed to connect to host", 28 "Operation timeout", 60 "Peer
/// certificate cannot be authenticated with known CA certificates". 35
/// ("SSL connect error") is not always a certificate and stays curl's own
/// line; no documented code means a reset connection.
pub(crate) fn reach_of(exit: i32) -> Option<Reach> {
    match exit {
        6 => Some(Reach::NoName),
        7 => Some(Reach::NoConnection),
        28 => Some(Reach::TimedOut),
        60 => Some(Reach::Certificate),
        _ => None,
    }
}

/// The version number in the first line of `curl --version` (`8.23.0`).
fn version_number(first_line: &str) -> Option<&str> {
    first_line.strip_prefix("curl ")?.split_whitespace().next()
}

/// The error for a curl that ended with `code` (not 0): [`HttpError::Unreachable`]
/// for `host` when the code says so, else curl's error line (`curl: (52)
/// Empty reply from server` gives `(52) Empty reply from server`) with every
/// registered secret scrubbed. Exit code 2 ("Failed to initialize", which an
/// option this curl does not know gives) names curl's `version`.
pub(crate) fn exit_error(code: i32, stderr: &[u8], host: &str, version: Option<&str>) -> HttpError {
    if let Some(why) = reach_of(code) {
        return HttpError::Unreachable {
            host: host.to_owned(),
            why,
        };
    }
    let text = String::from_utf8_lossy(stderr);
    let lines = || text.lines().map(str::trim);
    let line = lines()
        .find(|l| l.starts_with("curl: "))
        .or_else(|| lines().find(|l| !l.is_empty()));
    let mut message = match line {
        Some(l) => l.strip_prefix("curl: ").unwrap_or(l).to_owned(),
        None => format!("curl ended with exit code {code}"),
    };
    if code == 2 {
        message.push_str(&format!(
            " (curl {}; it may be too old for an option OpenStation uses)",
            version.unwrap_or("of an unknown version")
        ));
    }
    HttpError::Io(Redactor::scrub(&message).into_owned())
}

impl Transport for Curl {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        let url = Url::parse(&req.url)?;
        refuse_line_faults(req)?;
        // The network guard, before anything is written or started:
        // refused, no curl starts and no file is made.
        netguard::check(req.purpose, crate::http::reach(&url))?;
        // The host an error names: never the path or the query.
        let host = error_host(&req.url);
        // Declared before the process, so it is removed after curl ended.
        let body_file;
        let body = if req.body.is_empty() {
            BodySource::None
        } else if let Some(text) = body_inline(&req.body) {
            BodySource::Inline(text)
        } else {
            body_file = BodyFile::create(&req.body).map_err(|e| {
                HttpError::Io(format!(
                    "the request's body could not be written for curl: {e}"
                ))
            })?;
            BodySource::File(&body_file.path)
        };
        let config = config_text(req, &url, body)?;
        let mut proc = self
            .start(&Self::argv())
            .map_err(|e| Self::start_error(&e))?;
        let thread_failed = |e: io::Error| {
            HttpError::Io(format!(
                "OpenStation could not start a thread to follow curl: {e}"
            ))
        };
        // The readers first: curl may write to its error output while it
        // reads the configuration, and a full pipe would hold both sides.
        let (tx, rx) = mpsc::channel();
        let (Some(stdin), Some(stdout), Some(stderr)) = (
            proc.child.stdin.take(),
            proc.child.stdout.take(),
            proc.child.stderr.take(),
        ) else {
            return Err(HttpError::Io(
                "curl's streams could not be opened".to_owned(),
            ));
        };
        spawn_named("openstation-curl-out", pump(stdout, tx)).map_err(thread_failed)?;
        let errors =
            spawn_named("openstation-curl-err", keep_start(stderr)).map_err(thread_failed)?;
        // Then the configuration, on a thread of its own so that Stop is
        // still answered; curl starts the request when it ends. A failed
        // write means curl stopped early: its exit code and error line say
        // why.
        spawn_named("openstation-curl-in", move || {
            let mut stdin = stdin;
            let _ = stdin.write_all(config.as_bytes());
            let _ = stdin.flush();
        })
        .map_err(thread_failed)?;
        let head = read_answer(&rx, sink, cancel, &host)?;
        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(HttpError::Cancelled);
            }
            match proc.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => std::thread::sleep(EXIT_POLL),
                Err(e) => return Err(HttpError::Io(format!("curl could not be watched: {e}"))),
            }
        };
        let stderr = errors.join().unwrap_or_default();
        match status.code() {
            Some(0) => head.ok_or_else(|| HttpError::Io(format!("no answer from {host}"))),
            Some(code) => {
                let version = if code == 2 { self.version() } else { None };
                Err(exit_error(
                    code,
                    &stderr,
                    &host,
                    version.as_deref().and_then(version_number),
                ))
            }
            None => Err(HttpError::Io(format!(
                "curl was stopped from outside before it finished with {host}"
            ))),
        }
    }
}

/// Follow curl's output to its end: the head through [`HeadParser`], the
/// body to `sink` as it comes. Stop and a sink that wants no more end it
/// with [`HttpError::Cancelled`] (the caller's [`Proc`] then ends curl).
/// `Ok(None)` when the output ended before a whole head.
fn read_answer(
    rx: &Receiver<Vec<u8>>,
    sink: &mut dyn FnMut(&[u8]) -> bool,
    cancel: &AtomicBool,
    host: &str,
) -> Result<Option<HttpHead>, HttpError> {
    let mut parser = HeadParser::default();
    let mut head: Option<HttpHead> = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(HttpError::Cancelled);
        }
        let chunk = match rx.recv_timeout(POLL) {
            Ok(chunk) => chunk,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Ok(head),
        };
        let body = if head.is_some() {
            chunk
        } else {
            match parser.feed(&chunk).map_err(|e| e.for_host(host))? {
                Some((h, rest)) => {
                    head = Some(h);
                    rest
                }
                None => continue,
            }
        };
        if !body.is_empty() && !sink(&body) {
            return Err(HttpError::Cancelled);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;

    thread_local! {
        /// The process ids of the curls this test thread started.
        static STARTED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
        /// The body files this test thread made.
        static BODY_FILES: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn note_started(pid: u32) {
        STARTED.with(|s| s.borrow_mut().push(pid));
    }

    pub(super) fn note_body_file(path: &Path) {
        BODY_FILES.with(|s| s.borrow_mut().push(path.to_owned()));
    }

    fn take_started() -> Vec<u32> {
        STARTED.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }

    fn take_body_files() -> Vec<PathBuf> {
        BODY_FILES.with(|s| std::mem::take(&mut *s.borrow_mut()))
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

    /// The system's curl, for the tests that run it. Windows ships curl.exe,
    /// so there it must be found; elsewhere a missing curl skips the test.
    #[allow(clippy::print_stderr)]
    fn real_curl() -> Option<Curl> {
        crate::assistant_on();
        let curl = Curl::system();
        if curl.available() {
            return Some(curl);
        }
        if cfg!(windows) {
            panic!(
                "Windows 10/11 ship curl.exe; it was not found at {}",
                curl.program().display()
            );
        }
        eprintln!(
            "curl was not found at {}: this test is skipped",
            curl.program().display()
        );
        None
    }

    fn post(url: &str, body: &[u8]) -> HttpRequest {
        HttpRequest {
            method: "POST".to_owned(),
            url: url.to_owned(),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: body.to_vec(),
            ..HttpRequest::default()
        }
    }

    /// What a test server does after it has read one request.
    #[derive(Clone, Copy)]
    enum Reply {
        /// Answer 200 with this body and close.
        Body(&'static str),
        /// Send a 200 head (and this much of a body), then stay silent until
        /// the client goes away (or 20 s pass).
        Silent(&'static str),
    }

    /// Serve one request on a port of this computer; the thread returns the
    /// request's body (empty when no client came within 20 s).
    fn serve(reply: Reply) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            // The client may never come: a curl stopped before it connected
            // (a slow start on a busy computer) left a test waiting here for
            // ever, and its join with it. Wait at most as long as a read.
            l.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let s = loop {
                match l.accept() {
                    Ok((s, _)) => break s,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return Vec::new(),
                }
            };
            // An accepted socket may inherit the listener's non-blocking mode.
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line.to_ascii_lowercase().starts_with("content-length:") {
                    len = line[15..].trim().parse().unwrap();
                }
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let mut body = vec![0u8; len];
            r.read_exact(&mut body).unwrap();
            let mut w = s;
            match reply {
                Reply::Body(text) => {
                    let _ = write!(
                        w,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                        text.len()
                    );
                    // No more writing, then wait for the client to close:
                    // closing at once can reset the connection.
                    let _ = w.flush();
                    let _ = w.shutdown(std::net::Shutdown::Write);
                    let mut buf = [0u8; 256];
                    while matches!(r.read(&mut buf), Ok(n) if n > 0) {}
                }
                Reply::Silent(start) => {
                    let _ = write!(
                        w,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n{start}"
                    );
                    let _ = w.flush();
                    // Until the client closes the connection.
                    let mut buf = [0u8; 256];
                    while matches!(r.read(&mut buf), Ok(n) if n > 0) {}
                }
            }
            body
        });
        (port, h)
    }

    #[test]
    fn config_quotes_escapes_and_refuses_line_breaks() {
        assert_eq!(quote(r"a\b"), r#""a\\b""#);
        assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote("a\tb\u{b}c"), r#""a\tb\vc""#);
        assert_eq!(quote("a\r\nb"), r#""a\r\nb""#);
        assert_eq!(quote("Gr\u{f6}\u{df}e"), "\"Gr\u{f6}\u{df}e\"");
        assert_eq!(quote(""), "\"\"");
        let url = Url::parse("https://api.example.com/v1").unwrap();
        // A line break or a NUL in a header (name or value), the address or
        // the method is refused.
        for (name, value) in [
            ("x-api-key", "k\r\nX-Evil: 1"),
            ("x-api-key", "k\nX-Evil: 1"),
            ("x-api-key", "k\rX-Evil: 1"),
            ("X-Evil\r\nx", "1"),
            ("x-api-key", "k\0"),
        ] {
            let req = post("https://api.example.com/v1", b"{}").header(name, value);
            let e = config_text(&req, &url, BodySource::None).unwrap_err();
            assert!(
                matches!(&e, HttpError::Io(t) if t.starts_with("a header holds a ")),
                "{e:?}"
            );
        }
        let req = post("https://api.example.com/v1\r\nheader = \"X: 1\"", b"{}");
        assert_eq!(
            config_text(&req, &url, BodySource::None).unwrap_err(),
            HttpError::Io("the address holds a line break".to_owned())
        );
        let req = HttpRequest {
            method: "POST\nheader = x".to_owned(),
            ..post("https://api.example.com/v1", b"{}")
        };
        assert_eq!(
            config_text(&req, &url, BodySource::None).unwrap_err(),
            HttpError::Io("the method holds a line break".to_owned())
        );
        // Escapes inside a header and the body stay inside their line.
        let req = post("https://api.example.com/v1", b"").header("X-Q", r#"a"b\c	d"#);
        let text = config_text(&req, &url, BodySource::Inline("{\"a\":\"x\\ty\"}\u{b}")).unwrap();
        assert!(
            text.contains("header = \"X-Q: a\\\"b\\\\c\\td\"\n"),
            "{text}"
        );
        assert!(
            text.contains("data-binary = \"{\\\"a\\\":\\\"x\\\\ty\\\"}\\v\"\n"),
            "{text}"
        );
        // One option per line: every line of the text is one option.
        for line in text.lines() {
            assert!(
                line.chars().next().is_some_and(|c| c.is_ascii_lowercase()),
                "{line:?}"
            );
        }
    }

    #[test]
    fn config_has_no_secret_outside_stdin() {
        assert_eq!(Curl::argv(), ["-q", "-K", "-"]);
        let req = post(
            "https://generativelanguage.googleapis.com/v1beta/models/m:streamGenerateContent?alt=sse&key=SECRET-IN-QUERY",
            b"{\"q\":1}",
        )
        .header("x-api-key", "SECRET-IN-HEADER");
        let url = Url::parse(&req.url).unwrap();
        let text = config_text(&req, &url, BodySource::Inline("{\"q\":1}")).unwrap();
        assert!(text.contains("key=SECRET-IN-QUERY\"\n"), "{text}");
        assert!(
            text.contains("header = \"x-api-key: SECRET-IN-HEADER\"\n"),
            "{text}"
        );
        // The command line is fixed: nothing of the request can reach it.
        assert!(Curl::argv().iter().all(|arg| !arg.contains("SECRET")));
    }

    #[test]
    fn config_uses_include_not_dump_header() {
        let req = post("https://api.example.com/v1", b"{}");
        let url = Url::parse(&req.url).unwrap();
        let text = config_text(&req, &url, BodySource::Inline("{}")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "url = \"https://api.example.com/v1\"",
                "request = \"POST\"",
                "silent",
                "show-error",
                "no-buffer",
                "include",
                "suppress-connect-headers",
                "globoff",
                "proto = \"=http,https\"",
                "connect-timeout = \"30\"",
                "speed-limit = \"1\"",
                "speed-time = \"300\"",
                &format!("user-agent = \"{USER_AGENT}\""),
                "header = \"Expect:\"",
                "header = \"Content-Type: application/json\"",
                "data-binary = \"{}\"",
            ]
        );
        assert!(!text.contains("dump-header"));
        // No redirect is followed (`location`, `location-trusted`): the
        // whole list is above, and a 3xx must come back as it came.
        assert!(!lines.iter().any(|l| l.starts_with("location")), "{text}");
        // No body, no data line; an empty header value keeps its header.
        let req = HttpRequest {
            method: "GET".to_owned(),
            url: "https://api.example.com/v1/models".to_owned(),
            ..HttpRequest::default()
        }
        .header("anthropic-beta", "");
        let text = config_text(&req, &url, BodySource::None).unwrap();
        assert!(!text.contains("data-binary"), "{text}");
        assert!(text.contains("header = \"anthropic-beta;\"\n"), "{text}");
        assert!(
            config_text(&req, &url, BodySource::Inline(""))
                .unwrap()
                .lines()
                .all(|l| !l.starts_with("data-binary"))
        );
        // A body file: "@" and its path, quoted.
        let path = Path::new("dir with space").join("b\"ody");
        let text = config_text(&req, &url, BodySource::File(&path)).unwrap();
        let want = quote(&format!("@{}", path.display()));
        assert!(text.contains(&format!("data-binary = {want}\n")), "{text}");
    }

    #[test]
    fn config_local_skips_proxy() {
        for (address, local) in [
            ("http://127.0.0.1:11434/v1/chat/completions", true),
            ("http://localhost:8080/x", true),
            ("http://[::1]:8080/x", true),
            ("https://api.example.com/v1", false),
            ("https://10.0.0.5/v1", false),
        ] {
            let req = post(address, b"");
            let url = Url::parse(address).unwrap();
            let text = config_text(&req, &url, BodySource::None).unwrap();
            assert_eq!(text.contains("noproxy = \"*\"\n"), local, "{address}");
        }
    }

    #[test]
    fn config_speed_time_follows_timeout() {
        let url = Url::parse("https://api.example.com/v1").unwrap();
        let speed = |t: Option<u32>| {
            let req = HttpRequest {
                timeout_ms: t,
                ..post("https://api.example.com/v1", b"")
            };
            config_text(&req, &url, BodySource::None)
                .unwrap()
                .lines()
                .find_map(|l| l.strip_prefix("speed-time = ").map(str::to_owned))
                .unwrap()
        };
        assert_eq!(speed(Some(600_000)), "\"600\"");
        assert_eq!(speed(None), "\"300\"");
        assert_eq!(speed(Some(0)), "\"300\"");
        // Rounded up: never shorter than asked.
        assert_eq!(speed(Some(1_500)), "\"2\"");
        assert_eq!(speed(Some(1)), "\"1\"");
        assert_eq!(speed(Some(u32::MAX)), "\"4294968\"");
    }

    #[test]
    fn inline_body_rules() {
        let json = "{\"text\":\"Gr\u{f6}\u{df}e, \u{b0} \u{2713}\"}";
        assert_eq!(body_inline(json.as_bytes()), Some(json));
        assert_eq!(body_inline(b"@/etc/passwd"), None);
        assert_eq!(body_inline(b"{\"a\":\"\0\"}"), None);
        assert_eq!(body_inline(b"{\"a\":\"\xff\"}"), None);
        let at_limit = "a".repeat(INLINE_LIMIT);
        assert_eq!(body_inline(at_limit.as_bytes()), Some(at_limit.as_str()));
        let over = "a".repeat(INLINE_LIMIT + 1);
        assert_eq!(body_inline(over.as_bytes()), None);
        // An "@" inside is harmless; only the first character counts.
        assert_eq!(body_inline(b"{\"@\":1}"), Some("{\"@\":1}"));
    }

    /// A body file is made for this request alone, readable by this user
    /// only from the start on Unix, and removed when dropped.
    #[test]
    fn a_body_file_is_private_and_removed() {
        let f = BodyFile::create(b"payload").unwrap();
        let path = f.path.clone();
        assert_eq!(std::fs::read(&path).unwrap(), b"payload");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        }
        let g = BodyFile::create(b"other").unwrap();
        assert_ne!(g.path, path);
        drop(f);
        assert!(!path.exists());
        drop(g);
        assert_eq!(take_body_files().len(), 2);
    }

    /// Over 1 MiB the body goes through a file, which is gone after the
    /// request: after an answer, after an error and after Stop.
    #[test]
    fn big_bodies_go_to_a_private_file() {
        let Some(curl) = real_curl() else { return };
        let big = format!("{{\"text\":\"{}\"}}", "x".repeat(INLINE_LIMIT + 10));
        assert_eq!(body_inline(big.as_bytes()), None);
        take_body_files();
        // An answer.
        let (port, h) = serve(Reply::Body("ok"));
        let req = post(&format!("http://127.0.0.1:{port}/v1"), big.as_bytes());
        let mut got = Vec::new();
        let head = curl
            .send(
                &req,
                &mut |c| {
                    got.extend_from_slice(c);
                    true
                },
                &AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!((head.status, got.as_slice()), (200, &b"ok"[..]));
        assert_eq!(h.join().unwrap(), big.as_bytes());
        let files = take_body_files();
        assert_eq!(files.len(), 1);
        assert!(!files[0].exists(), "{}", files[0].display());
        // An error: nothing listens on port 1.
        let req = post("http://127.0.0.1:1/v1", big.as_bytes());
        let e = curl
            .send(&req, &mut |_| true, &AtomicBool::new(false))
            .unwrap_err();
        assert!(matches!(e, HttpError::Unreachable { .. }), "{e:?}");
        let files = take_body_files();
        assert_eq!(files.len(), 1);
        assert!(!files[0].exists());
        // Stop while the server is silent.
        let (port, h) = serve(Reply::Silent(""));
        let req = post(&format!("http://127.0.0.1:{port}/v1"), big.as_bytes());
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = Arc::clone(&stop);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            s2.store(true, Ordering::Relaxed);
        });
        let e = curl.send(&req, &mut |_| true, &stop).unwrap_err();
        assert_eq!(e, HttpError::Cancelled);
        t.join().unwrap();
        let files = take_body_files();
        assert_eq!(files.len(), 1);
        assert!(!files[0].exists());
        assert_eq!(h.join().unwrap().len(), big.len());
    }

    /// No curl is left running: after Stop while the server is silent,
    /// after a sink that wants no more, after an error and after an answer.
    #[test]
    fn no_curl_is_left_running() {
        let Some(curl) = real_curl() else { return };
        take_started();
        let check_gone = |what: &str| {
            let pids = take_started();
            assert_eq!(pids.len(), 1, "{what}: {pids:?}");
            assert!(!alive(pids[0]), "{what}: curl {} still runs", pids[0]);
        };
        // Stop.
        let (port, h) = serve(Reply::Silent(""));
        let req = post(&format!("http://127.0.0.1:{port}/s"), b"{}");
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = Arc::clone(&stop);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            s2.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert_eq!(
            curl.send(&req, &mut |_| true, &stop).unwrap_err(),
            HttpError::Cancelled
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        t.join().unwrap();
        check_gone("stop");
        let _ = h.join();
        // A sink that wants no more after the first piece.
        let (port, h) = serve(Reply::Silent("data: a\n\n"));
        let req = post(&format!("http://127.0.0.1:{port}/s"), b"{}");
        let mut pieces = 0;
        let e = curl
            .send(
                &req,
                &mut |_| {
                    pieces += 1;
                    false
                },
                &AtomicBool::new(false),
            )
            .unwrap_err();
        assert_eq!((e, pieces), (HttpError::Cancelled, 1));
        check_gone("sink");
        let _ = h.join();
        // An error, and an answer.
        let req = post("http://127.0.0.1:1/x", b"{}");
        assert!(
            curl.send(&req, &mut |_| true, &AtomicBool::new(false))
                .is_err()
        );
        check_gone("error");
        let (port, h) = serve(Reply::Body("fine"));
        let req = post(&format!("http://127.0.0.1:{port}/x"), b"{}");
        assert_eq!(
            curl.send(&req, &mut |_| true, &AtomicBool::new(false))
                .unwrap()
                .status,
            200
        );
        check_gone("answer");
        let _ = h.join();
    }

    #[test]
    fn head_parser_skips_1xx_and_reads_http2_and_http11() {
        let mut p = HeadParser::default();
        let out = p
            .feed(
                b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 200 \r\ncontent-type: text/event-stream\r\n\
                  x-request-id: r-1\r\n\r\ndata: one\n\n",
            )
            .unwrap()
            .unwrap();
        assert_eq!(out.0.status, 200);
        assert_eq!(out.0.header("Content-Type"), Some("text/event-stream"));
        assert_eq!(out.0.header("x-request-id"), Some("r-1"));
        assert_eq!(out.1, b"data: one\n\n");
        // HTTP/1.1 with a reason, the body in a later piece; two 1xx first.
        let mut p = HeadParser::default();
        assert!(
            p.feed(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\n")
                .unwrap()
                .is_none()
        );
        let (head, body) = p
            .feed(b"HTTP/1.1 429 Too Many Requests\r\nretry-after: 7\r\n\r\n")
            .unwrap()
            .unwrap();
        assert_eq!((head.status, head.header("Retry-After")), (429, Some("7")));
        assert!(body.is_empty());
        // HTTP/3 and HTTP/1.0 too; anything else is no status line.
        for (line, want) in [
            ("HTTP/3 204", Some(204)),
            ("HTTP/1.0 404 Not Found", Some(404)),
            ("HTTP/2 99", None),
            ("HTTP/2 600", None),
            ("HTTP/ 200", None),
            ("HTTP/2  200", None),
            ("HTTP/2 20x", None),
            ("HTTP/2 2000", None),
            ("SSH-2.0-x", None),
            ("", None),
        ] {
            assert_eq!(status_of(line), want, "{line:?}");
        }
        assert!(matches!(
            HeadParser::default().feed(b"SSH-2.0-OpenSSH\r\n\r\n"),
            Err(HeadError::NoStatus)
        ));
        // A head line codec's strict rules refuse.
        assert!(matches!(
            HeadParser::default().feed(b"HTTP/1.1 200 OK\r\nno colon\r\n\r\n"),
            Err(HeadError::Unreadable(_))
        ));
        // A head that never ends is cut off.
        let mut p = HeadParser::default();
        let long = format!("HTTP/1.1 200 OK\r\nX: {}", "y".repeat(HEAD_LIMIT));
        assert!(matches!(p.feed(long.as_bytes()), Err(HeadError::TooLong)));
        assert_eq!(
            HeadError::NoStatus.for_host("api.example.com"),
            HttpError::Io("the answer from api.example.com has no HTTP status line".to_owned())
        );
    }

    #[test]
    fn head_parser_waits_for_split_crlf() {
        let wire: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 200\r\na: 1\r\n\r\nBODY";
        for cut in 0..wire.len() {
            let mut p = HeadParser::default();
            let (head, body) = match p.feed(&wire[..cut]).unwrap() {
                // The whole head was in the first piece: the rest is body.
                Some((head, mut body)) => {
                    body.extend_from_slice(&wire[cut..]);
                    (head, body)
                }
                None => p.feed(&wire[cut..]).unwrap().unwrap(),
            };
            assert_eq!((head.status, head.header("a")), (200, Some("1")), "{cut}");
            assert_eq!(body, b"BODY", "cut at {cut}");
        }
        // One byte at a time.
        let mut p = HeadParser::default();
        let mut done = None;
        for b in wire {
            if let Some(d) = p.feed(std::slice::from_ref(b)).unwrap() {
                done = Some(d);
                break;
            }
        }
        let (head, body) = done.unwrap();
        assert_eq!(head.status, 200);
        assert!(body.is_empty());
    }

    #[test]
    fn curl_exit_codes_map_to_reach() {
        for (code, want) in [
            (6, Reach::NoName),
            (7, Reach::NoConnection),
            (28, Reach::TimedOut),
            (60, Reach::Certificate),
        ] {
            assert_eq!(reach_of(code), Some(want), "{code}");
            assert_eq!(
                exit_error(code, b"curl: (x) words", "api.example.com", None),
                HttpError::Unreachable {
                    host: "api.example.com".to_owned(),
                    why: want
                }
            );
        }
        for code in [0, 1, 2, 3, 5, 18, 22, 23, 35, 52, 56] {
            assert_eq!(reach_of(code), None, "{code}");
        }
    }

    #[test]
    fn curl_error_line_becomes_io_error() {
        assert_eq!(
            exit_error(
                52,
                b"curl: (52) Empty reply from server\n",
                "api.example.com",
                None
            ),
            HttpError::Io("(52) Empty reply from server".to_owned())
        );
        // A registered secret in the line is scrubbed.
        let secret = "sk-curl-line-planted-1234567";
        Redactor::register(secret);
        let line = format!("warning: x\ncurl: (35) schannel: failed for {secret}\n");
        let e = exit_error(35, line.as_bytes(), "api.example.com", None);
        assert_eq!(
            e,
            HttpError::Io(format!("(35) schannel: failed for {}", Redactor::MASK))
        );
        // Exit 2 names the version.
        let e = exit_error(
            2,
            b"curl: <stdin>:5 config file option 'no-buffer' is unknown\n",
            "x",
            version_number("curl 7.29.0 (x86_64-redhat-linux-gnu) libcurl/7.29.0"),
        );
        assert_eq!(
            e,
            HttpError::Io(
                "<stdin>:5 config file option 'no-buffer' is unknown (curl 7.29.0; it may be \
                 too old for an option OpenStation uses)"
                    .to_owned()
            )
        );
        assert_eq!(
            exit_error(2, b"", "x", None),
            HttpError::Io(
                "curl ended with exit code 2 (curl of an unknown version; it may be too old \
                 for an option OpenStation uses)"
                    .to_owned()
            )
        );
        // No "curl:" line: the first line that says something.
        assert_eq!(
            exit_error(3, b"\n  odd output \n", "x", None),
            HttpError::Io("odd output".to_owned())
        );
        assert_eq!(version_number("curl 8.23.0 (Windows)"), Some("8.23.0"));
        assert_eq!(version_number("wget 1.0"), None);
    }

    #[test]
    fn missing_curl_is_unsupported() {
        crate::assistant_on();
        let curl = Curl::with_program("openstation-no-such-curl");
        assert_eq!(curl.version(), None);
        assert!(!curl.available());
        let req = post("http://127.0.0.1:1/v1", b"{}");
        let e = curl
            .send(&req, &mut |_| true, &AtomicBool::new(false))
            .unwrap_err();
        assert_eq!(e, HttpError::Unsupported(NOT_FOUND.to_owned()));
        // A big body's file is still removed.
        take_body_files();
        let big = vec![b'a'; INLINE_LIMIT + 1];
        let req = post("http://127.0.0.1:1/v1", &big);
        assert!(matches!(
            curl.send(&req, &mut |_| true, &AtomicBool::new(false)),
            Err(HttpError::Unsupported(_))
        ));
        let files = take_body_files();
        assert_eq!(files.len(), 1);
        assert!(!files[0].exists());
    }

    #[test]
    fn the_program_is_the_systems_own() {
        let root = OsString::from("C:\\Windows");
        assert_eq!(
            default_program("windows", Some(root.clone())),
            PathBuf::from(&root).join("System32").join("curl.exe")
        );
        assert_eq!(default_program("windows", None), PathBuf::from("curl.exe"));
        assert_eq!(
            default_program("windows", Some(OsString::new())),
            PathBuf::from("curl.exe")
        );
        assert_eq!(
            default_program("macos", None),
            PathBuf::from("/usr/bin/curl")
        );
        assert_eq!(default_program("linux", None), PathBuf::from("curl"));
        assert_eq!(default_program("freebsd", None), PathBuf::from("curl"));
    }

    #[test]
    fn version_is_the_first_line_and_asked_once() {
        if real_curl().is_none() {
            return;
        }
        // A transport of its own, not yet asked.
        let curl = Curl::system();
        take_started();
        let v = curl.version().unwrap();
        assert!(v.starts_with("curl "), "{v}");
        assert!(!v.contains('\n'));
        assert!(version_number(&v).is_some(), "{v}");
        assert_eq!(curl.version().as_deref(), Some(v.as_str()));
        assert!(curl.available());
        // One program started for the three questions, and it has ended.
        let pids = take_started();
        assert_eq!(pids.len(), 1, "{pids:?}");
        assert!(!alive(pids[0]));
    }
}
