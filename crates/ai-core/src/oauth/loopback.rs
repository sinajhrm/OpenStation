//! The address on this computer the browser comes back to after a sign-in
//! (RFC 8252 §7.3, "Loopback Interface Redirection").
//!
//! - RFC 8252 §7.3: "The authorization server MUST allow any port to be
//!   specified at the time of the request for loopback IP redirect URIs",
//!   so a taken port is no problem: another one is used.
//! - §8.3: "Clients should listen on the loopback network interface only":
//!   only `127.0.0.1` (and `[::1]` for an address written `localhost`) is
//!   listened on.
//! - §8.9: the client must "reject any incoming authorization responses
//!   without a state value that matches"; an answer with another `state` is
//!   answered and ignored, and the wait goes on.
//! - RFC 9207 §2.4: when the answer has an `iss` parameter it is compared
//!   "using simple string comparison" with the expected issuer, and a server
//!   that says it sends `iss` must send it.
//!
//! The pages the browser shows are given by the caller ([`Pages`]): this
//! crate holds no interface text.

use super::{OAuthError, http1, one_line};
use crate::http;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub use super::LoopHost;

/// How long a sign-in waits for the browser by default (5 minutes).
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(300);

/// How often the listener looks for a connection and for Stop.
const POLL: Duration = Duration::from_millis(50);

/// How long one connection may take to send its request head.
const CONNECTION_PATIENCE: Duration = Duration::from_secs(5);

/// The longest request head read from the browser.
const HEAD_LIMIT: usize = 16 * 1024;

/// The most connections kept open at once while their heads arrive
/// (browsers open spare connections that send nothing).
const MOST_CONNECTIONS: usize = 16;

/// The texts of the three pages the browser can be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pages {
    /// The sign-in came back: the browser can be closed.
    pub ok: String,
    /// The sign-in came back with an error, or was refused here.
    pub failed: String,
    /// The answer belongs to no sign-in that is running.
    pub not_ours: String,
}

/// What an answer from the browser has to carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expect {
    /// This sign-in's `state` value.
    pub state: String,
    /// The issuer an `iss` parameter has to name, when it is known.
    pub issuer: Option<String>,
    /// The server says it sends `iss` (RFC 9207), so an answer without it
    /// is refused.
    pub iss_required: bool,
}

/// A listener on a loopback address, waiting for one sign-in's answer.
#[derive(Debug)]
pub struct Loopback {
    listeners: Vec<TcpListener>,
    host: LoopHost,
    port: u16,
    path: String,
}

/// Listen on `addr`: the one place a sign-in opens a port. The network
/// guard is asked first (a sign-in: allowed only while the assistant is
/// on); its refusal is an error of kind `PermissionDenied` with its
/// sentence.
fn listen(addr: SocketAddr) -> std::io::Result<TcpListener> {
    netguard::check(
        netguard::Purpose::SignIn,
        netguard::Reach::Listen { port: addr.port() },
    )
    .map_err(|d| std::io::Error::new(std::io::ErrorKind::PermissionDenied, d.why))?;
    TcpListener::bind(addr)
}

impl Loopback {
    /// Listen for the browser's answer.
    ///
    /// The preferred port is tried first when it is not 0; when it is taken
    /// (or 0) the system picks a free one. With [`LoopHost::Localhost`],
    /// `[::1]` is listened on as well, on the same port, when that works (a
    /// browser may resolve `localhost` to either); a failure there is
    /// ignored. `path` is the redirect address's path; empty means none (the
    /// answer then arrives at `/`).
    ///
    /// # Errors
    /// [`OAuthError::Local`] when no port on `127.0.0.1` could be opened.
    pub fn bind(host: LoopHost, preferred_port: u16, path: &str) -> Result<Self, OAuthError> {
        let v4 = |port: u16| SocketAddr::from(([127, 0, 0, 1], port));
        let first = if preferred_port == 0 {
            listen(v4(0))
        } else {
            listen(v4(preferred_port)).or_else(|_| listen(v4(0)))
        };
        let main = first.map_err(|e| {
            OAuthError::Local(format!(
                "no port on 127.0.0.1 could be opened for the browser's answer ({})",
                one_line(&e.to_string(), 120)
            ))
        })?;
        let port = main
            .local_addr()
            .map_err(|e| OAuthError::Local(format!("the listening port is unknown ({e})")))?
            .port();
        let mut listeners = vec![main];
        if host == LoopHost::Localhost
            && let Ok(v6) = listen(SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port)))
        {
            listeners.push(v6);
        }
        for l in &listeners {
            l.set_nonblocking(true).map_err(|e| {
                OAuthError::Local(format!("the listening port cannot be polled ({e})"))
            })?;
        }
        Ok(Self {
            listeners,
            host,
            port,
            path: path.to_owned(),
        })
    }

    /// The port listened on.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// How many addresses are listened on (2 when `[::1]` worked too).
    #[must_use]
    pub fn addresses(&self) -> usize {
        self.listeners.len()
    }

    /// The redirect address to send: `http://127.0.0.1:<port><path>` or
    /// `http://localhost:<port><path>`. The same text has to be sent with
    /// the code later, byte for byte.
    #[must_use]
    pub fn redirect_uri(&self) -> String {
        format!("http://{}:{}{}", self.host.name(), self.port, self.path)
    }

    /// Wait until the browser brings this sign-in's answer, `deadline`
    /// passes or `cancel` is set. Returns the answer's parameters (`code`,
    /// `state` and whatever else came).
    ///
    /// # Errors
    /// - [`OAuthError::Cancelled`] when `cancel` was set;
    /// - [`OAuthError::StateMismatch`] at the deadline when an answer with
    ///   another `state` came, [`OAuthError::TimedOut`] when none did;
    /// - [`OAuthError::IssuerMismatch`] (RFC 9207);
    /// - [`OAuthError::Denied`] for `access_denied` and
    ///   `authorization_declined`, [`OAuthError::Server`] (status 0) for any
    ///   other error the sign-in page sent back.
    pub fn wait(
        &self,
        expect: &Expect,
        pages: &Pages,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Vec<(String, String)>, OAuthError> {
        self.wait_with(expect, pages, deadline, cancel, &mut |_| {})
    }

    /// [`Loopback::wait`], telling `tick` the whole seconds left each time
    /// that number changes.
    ///
    /// # Errors
    /// As [`Loopback::wait`].
    pub fn wait_with(
        &self,
        expect: &Expect,
        pages: &Pages,
        deadline: Instant,
        cancel: &AtomicBool,
        tick: &mut dyn FnMut(u64),
    ) -> Result<Vec<(String, String)>, OAuthError> {
        let mut open: Vec<Pending> = Vec::new();
        let mut foreign = false;
        let mut last_left = None;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(OAuthError::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(if foreign {
                    OAuthError::StateMismatch
                } else {
                    OAuthError::TimedOut
                });
            }
            let left = deadline.duration_since(now).as_secs();
            if last_left != Some(left) {
                last_left = Some(left);
                tick(left);
            }
            let mut busy = false;
            for l in &self.listeners {
                while let Ok((stream, _)) = l.accept() {
                    busy = true;
                    if stream.set_nonblocking(true).is_ok() {
                        if open.len() >= MOST_CONNECTIONS {
                            open.remove(0);
                        }
                        open.push(Pending {
                            stream,
                            buf: Vec::new(),
                            since: Instant::now(),
                        });
                    }
                }
            }
            let mut i = 0;
            while i < open.len() {
                match open[i].poll() {
                    Poll::Waiting => i += 1,
                    Poll::Drop => {
                        open.remove(i);
                    }
                    Poll::Head(target) => {
                        busy = true;
                        let p = open.remove(i);
                        match self.judge(&target, expect) {
                            Verdict::Answer(status) => p.answer(status, &pages.not_ours),
                            Verdict::Foreign => {
                                foreign = true;
                                p.answer(400, &pages.not_ours);
                            }
                            Verdict::Done(params) => {
                                p.answer(200, &pages.ok);
                                return Ok(params);
                            }
                            Verdict::Fail(e) => {
                                p.answer(400, &pages.failed);
                                return Err(e);
                            }
                        }
                    }
                }
            }
            if !busy {
                std::thread::sleep(POLL);
            }
        }
    }

    /// What a request for `target` (path and query) means for this
    /// sign-in.
    fn judge(&self, target: &RequestTarget, expect: &Expect) -> Verdict {
        let RequestTarget::Get(target) = target else {
            return Verdict::Answer(405);
        };
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let want = if self.path.is_empty() {
            "/"
        } else {
            &self.path
        };
        if path != want {
            return Verdict::Answer(404);
        }
        let params = http::parse_query(query);
        let get = |name: &str| {
            params
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        if get("state") != Some(expect.state.as_str()) {
            return Verdict::Foreign;
        }
        match (get("iss"), &expect.issuer) {
            (Some(iss), Some(issuer)) if iss != issuer => {
                return Verdict::Fail(OAuthError::IssuerMismatch);
            }
            (None, _) if expect.iss_required => return Verdict::Fail(OAuthError::IssuerMismatch),
            _ => {}
        }
        if let Some(error) = get("error") {
            let description = get("error_description")
                .map(|d| one_line(d, super::DESCRIPTION_MAX))
                .filter(|d| !d.is_empty());
            return Verdict::Fail(match error {
                "access_denied" | "authorization_declined" => {
                    OAuthError::Denied(description.unwrap_or_default())
                }
                // RFC 9207 §2.4: without a checked issuer the client "MUST
                // NOT assume that the error originates from the intended
                // authorization server", so the words are given as the
                // page's.
                other => OAuthError::Server {
                    status: 0,
                    error: Some(one_line(other, 80)).filter(|e| !e.is_empty()),
                    description: Some(match description {
                        Some(d) => format!("as the sign-in page reported it: {d}"),
                        None => "as the sign-in page reported it".to_owned(),
                    }),
                },
            });
        }
        if get("code").is_some_and(|c| !c.is_empty()) {
            return Verdict::Done(params);
        }
        Verdict::Fail(OAuthError::Server {
            status: 0,
            error: None,
            description: Some("the browser's answer held neither a code nor an error".to_owned()),
        })
    }
}

/// What a request asked for.
enum RequestTarget {
    /// A `GET` of this path and query.
    Get(String),
    /// Any other method.
    Other,
}

/// What to do with one request.
enum Verdict {
    /// Not a sign-in's answer (another path, another method): this status
    /// with the not-ours page, and keep waiting.
    Answer(u16),
    /// Another sign-in's answer: the not-ours page, keep waiting.
    Foreign,
    /// This sign-in's code.
    Done(Vec<(String, String)>),
    /// This sign-in's answer, and it failed.
    Fail(OAuthError),
}

/// A connection whose request head is arriving.
struct Pending {
    stream: TcpStream,
    buf: Vec<u8>,
    since: Instant,
}

/// What a look at a connection found.
enum Poll {
    /// Nothing complete yet.
    Waiting,
    /// Closed, too slow or too long: forget it.
    Drop,
    /// A request head arrived.
    Head(RequestTarget),
}

impl Pending {
    /// Read what has arrived, without waiting.
    fn poll(&mut self) -> Poll {
        let mut chunk = [0u8; 4096];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => return Poll::Drop,
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    if let Some(end) = http1::head_end(&self.buf) {
                        let Some(head) = http1::parse_head(&self.buf[..end]) else {
                            return Poll::Drop;
                        };
                        return match head.request_line() {
                            Some(("GET", target)) => {
                                Poll::Head(RequestTarget::Get(target.to_owned()))
                            }
                            Some(_) => Poll::Head(RequestTarget::Other),
                            None => Poll::Drop,
                        };
                    }
                    if self.buf.len() > HEAD_LIMIT {
                        return Poll::Drop;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    return if self.since.elapsed() > CONNECTION_PATIENCE {
                        Poll::Drop
                    } else {
                        Poll::Waiting
                    };
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Poll::Drop,
            }
        }
    }

    /// Send a page with `status` and close. A browser that went away is no
    /// error of the sign-in.
    fn answer(self, status: u16, text: &str) {
        let mut stream = self.stream;
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_write_timeout(Some(CONNECTION_PATIENCE));
        let body = http1::page(text);
        let bytes = http1::response(
            status,
            &[
                ("Content-Type", "text/html; charset=utf-8"),
                ("Cache-Control", "no-store"),
            ],
            body.as_bytes(),
        );
        let _ = stream.write_all(&bytes);
        let _ = stream.flush();
        let _ = stream.shutdown(std::net::Shutdown::Write);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::Arc;

    fn pages() -> Pages {
        Pages {
            ok: "Signed in.".to_owned(),
            failed: "Sign-in failed.".to_owned(),
            not_ours: "Not this sign-in.".to_owned(),
        }
    }

    fn expect() -> Expect {
        Expect {
            state: "st-1".to_owned(),
            issuer: Some("https://issuer.example".to_owned()),
            iss_required: false,
        }
    }

    /// Send one GET of `target` to the listener and give back the status
    /// line and the body.
    fn get(port: u16, target: &str) -> std::thread::JoinHandle<String> {
        let target = target.to_owned();
        std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        })
    }

    fn run(l: &Loopback, e: &Expect) -> Result<Vec<(String, String)>, OAuthError> {
        l.wait(
            e,
            &pages(),
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn redirect_addresses_name_the_host_port_and_path() {
        crate::assistant_on();
        let l = Loopback::bind(LoopHost::Ip4, 0, "/callback").unwrap();
        assert_ne!(l.port(), 0);
        assert_eq!(
            l.redirect_uri(),
            format!("http://127.0.0.1:{}/callback", l.port())
        );
        assert_eq!(l.addresses(), 1);
        let l = Loopback::bind(LoopHost::Localhost, 0, "").unwrap();
        assert_eq!(l.redirect_uri(), format!("http://localhost:{}", l.port()));
        // Where this computer can listen on `[::1]` at all, `localhost` is
        // listened on there too, and an answer sent to `[::1]` arrives.
        if TcpListener::bind("[::1]:0").is_ok() {
            assert_eq!(l.addresses(), 2);
            let port = l.port();
            let h = std::thread::spawn(move || {
                let mut s = TcpStream::connect(("::1", port)).unwrap();
                write!(
                    s,
                    "GET /?code=c6&state=st-1 HTTP/1.1\r\nHost: [::1]\r\n\r\n"
                )
                .unwrap();
                let mut out = String::new();
                s.read_to_string(&mut out).unwrap();
                out
            });
            let params = run(&l, &expect()).unwrap();
            assert!(params.contains(&("code".to_owned(), "c6".to_owned())));
            assert!(h.join().unwrap().starts_with("HTTP/1.1 200 OK\r\n"));
        } else {
            assert_eq!(l.addresses(), 1);
        }
    }

    #[test]
    fn a_code_with_the_right_state_is_returned_and_others_are_answered() {
        crate::assistant_on();
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        let port = l.port();
        let other_path = get(port, "/favicon.ico");
        let posted = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "POST /cb HTTP/1.1\r\nContent-Length: 0\r\n\r\n").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        });
        let foreign = get(port, "/cb?code=x&state=someone-else");
        // The three above are answered first, then the real answer.
        std::thread::sleep(Duration::from_millis(300));
        let real = get(
            port,
            "/cb?code=c%2F1&state=st-1&iss=https%3A%2F%2Fissuer.example",
        );
        let params = run(&l, &expect()).unwrap();
        assert!(params.contains(&("code".to_owned(), "c/1".to_owned())));
        let page = real.join().unwrap();
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains("Cache-Control: no-store"), "{page}");
        assert!(page.contains("<p>Signed in.</p>"), "{page}");
        assert!(other_path.join().unwrap().starts_with("HTTP/1.1 404"));
        assert!(posted.join().unwrap().starts_with("HTTP/1.1 405"));
        let page = foreign.join().unwrap();
        assert!(page.starts_with("HTTP/1.1 400"), "{page}");
        assert!(page.contains("Not this sign-in."), "{page}");
    }

    #[test]
    fn issuer_rules_of_rfc9207() {
        crate::assistant_on();
        // A wrong `iss` fails, also when it is not required.
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        let h = get(
            l.port(),
            "/cb?code=c&state=st-1&iss=https%3A%2F%2Fevil.example",
        );
        assert_eq!(run(&l, &expect()), Err(OAuthError::IssuerMismatch));
        assert!(h.join().unwrap().contains("Sign-in failed."));
        // A missing `iss` fails only when the server says it sends one.
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        let h = get(l.port(), "/cb?code=c&state=st-1");
        let required = Expect {
            iss_required: true,
            ..expect()
        };
        assert_eq!(run(&l, &required), Err(OAuthError::IssuerMismatch));
        h.join().unwrap();
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        let h = get(l.port(), "/cb?code=c&state=st-1");
        assert!(run(&l, &expect()).is_ok());
        h.join().unwrap();
    }

    #[test]
    fn errors_from_the_sign_in_page_are_reported() {
        crate::assistant_on();
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        let h = get(
            l.port(),
            "/cb?error=access_denied&error_description=User+said+no&state=st-1",
        );
        assert_eq!(
            run(&l, &expect()),
            Err(OAuthError::Denied("User said no".to_owned()))
        );
        h.join().unwrap();
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        let h = get(l.port(), "/cb?error=invalid_scope&state=st-1");
        let e = run(&l, &expect()).unwrap_err();
        assert_eq!(
            e,
            OAuthError::Server {
                status: 0,
                error: Some("invalid_scope".to_owned()),
                description: Some("as the sign-in page reported it".to_owned()),
            }
        );
        h.join().unwrap();
        // The right state with neither a code nor an error.
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        let h = get(l.port(), "/cb?state=st-1");
        assert!(matches!(
            run(&l, &expect()),
            Err(OAuthError::Server { status: 0, .. })
        ));
        h.join().unwrap();
    }

    #[test]
    fn a_silent_connection_does_not_hold_up_the_answer_or_stop() {
        crate::assistant_on();
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        // A browser's spare connection that never sends anything.
        let _silent = TcpStream::connect(("127.0.0.1", l.port())).unwrap();
        let h = get(l.port(), "/cb?code=c&state=st-1");
        let started = Instant::now();
        assert!(run(&l, &expect()).is_ok());
        assert!(started.elapsed() < Duration::from_secs(2));
        h.join().unwrap();
        // Stop while a silent connection is open.
        let cancel = Arc::new(AtomicBool::new(false));
        let c = Arc::clone(&cancel);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        let r = l.wait(
            &expect(),
            &pages(),
            Instant::now() + Duration::from_secs(10),
            &cancel,
        );
        assert_eq!(r, Err(OAuthError::Cancelled));
        assert!(started.elapsed() < Duration::from_millis(400));
    }

    #[test]
    fn the_deadline_gives_timed_out_and_ticks_count_down() {
        crate::assistant_on();
        let l = Loopback::bind(LoopHost::Ip4, 0, "/cb").unwrap();
        let mut ticks = Vec::new();
        let r = l.wait_with(
            &expect(),
            &pages(),
            Instant::now() + Duration::from_millis(1200),
            &AtomicBool::new(false),
            &mut |left| ticks.push(left),
        );
        assert_eq!(r, Err(OAuthError::TimedOut));
        assert_eq!(ticks, [1, 0]);
    }
}
