//! The one place in this crate that looks up a name or opens a socket.
//!
//! Every connection to a controller and every listener of the mock
//! controller starts here, so that the checks stand in front of all of
//! them and a test can prove that no other file reaches the network
//! (`only_net_rs_opens_sockets`). Two checks, in this order:
//!
//! 1. OpenStation's network guard ([`netguard::check`] with purpose
//!    [`netguard::Purpose::Controller`]): a controller is reached only while
//!    a connection the user asked for holds its permit
//!    ([`netguard::permit`]); refused, nothing is looked up or sent.
//! 2. The caller's own [`Gate`], when one is given (a rule of its own about
//!    which hosts it may reach).
//!
//! Robot Web Services answers over IPv4 only (Application manual - Robot
//! Web Services, 3HAC050973-001 rev M, index: "RobotWare doesn't support
//! IPv6"), so a name is used only through its IPv4 addresses.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::error::{RwsError, tidy};

/// The check in front of every socket: may OpenStation reach `host` on
/// `port`? It is asked before the name is looked up, so a refusal sends
/// nothing at all, not even a name query. `Err` carries the sentence shown
/// to the user ([`RwsError::Denied`]).
///
/// `host` is always the address as it was given (the name or the IPv4
/// address the user entered), also when a dropped connection is replaced
/// and the name is not looked up again: the gate never sees the address a
/// name resolved to in its place.
///
/// The application hands the gate in (see `TcpTransport::with_gate`); with
/// none, the network guard alone decides. For a listener the host is
/// `127.0.0.1`.
pub type Gate = Arc<dyn Fn(&str, u16) -> Result<(), String> + Send + Sync>;

/// How many of a name's addresses are tried before giving up.
const MAX_ADDRESSES: usize = 4;

/// The network guard, then the gate, about reaching `host` on `port`
/// (`listen`: a listener on this computer). Either refusal is
/// [`RwsError::Denied`] with its sentence.
fn check(gate: Option<&Gate>, host: &str, port: u16, listen: bool) -> Result<(), RwsError> {
    // The crate's own unit tests all talk to servers on this computer: they
    // hold one Controller permit for the whole test process. The refusal is
    // proved by `tests/net_denied.rs`, a process of its own.
    #[cfg(test)]
    tests::hold_test_permit();
    let reach = if listen {
        netguard::Reach::Listen { port }
    } else {
        netguard::Reach::Connect {
            host: host.to_string(),
            port,
        }
    };
    netguard::check(netguard::Purpose::Controller, reach).map_err(|d| RwsError::Denied {
        why: d.why.to_string(),
    })?;
    match gate {
        Some(gate) => gate(host, port).map_err(|why| RwsError::Denied { why }),
        None => Ok(()),
    }
}

fn refused(addr: &str, detail: impl Into<String>) -> RwsError {
    RwsError::Refused {
        addr: addr.to_string(),
        detail: detail.into(),
    }
}

/// A TCP connection to `host:port`, made within `timeout`.
///
/// The order is: the network guard and the gate, the name lookup, then the
/// IPv4 addresses one after another. A name with only IPv6 addresses is
/// [`RwsError::Ipv6Only`]. The lookup itself has no time limit of its own:
/// the standard library offers none. A connection that replaces an earlier
/// one goes through [`reconnect`].
pub(crate) fn connect(
    host: &str,
    port: u16,
    timeout: Duration,
    gate: Option<&Gate>,
) -> Result<TcpStream, RwsError> {
    check(gate, host, port, false)?;
    let addr = format!("{host}:{port}");
    if host.trim().is_empty() {
        return Err(refused(&addr, "no address was given"));
    }
    let found: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| {
            refused(
                &addr,
                format!("the name could not be looked up ({})", io_reason(&e)),
            )
        })?
        .collect();
    let usable: Vec<SocketAddrV4> = found
        .iter()
        .filter_map(|a| match a {
            SocketAddr::V4(v4) => Some(*v4),
            SocketAddr::V6(_) => None,
        })
        .collect();
    if usable.is_empty() {
        return Err(if found.is_empty() {
            refused(&addr, "the name has no address")
        } else {
            RwsError::Ipv6Only {
                host: host.to_string(),
            }
        });
    }
    try_addresses(addr, &usable, timeout)
}

/// A new connection for one that `host:port` had before, to the IPv4
/// address `reached` that the earlier connection got, made within
/// `timeout`.
///
/// The network guard and the gate are asked first, about `host` as it was
/// given, exactly as in [`connect`]; only the name lookup is left out, so a
/// session stays with the machine it began on.
pub(crate) fn reconnect(
    host: &str,
    port: u16,
    reached: Ipv4Addr,
    timeout: Duration,
    gate: Option<&Gate>,
) -> Result<TcpStream, RwsError> {
    check(gate, host, port, false)?;
    try_addresses(
        format!("{host}:{port}"),
        &[SocketAddrV4::new(reached, port)],
        timeout,
    )
}

/// The first of `targets` (at most [`MAX_ADDRESSES`]) that takes a
/// connection within `timeout`. `addr` is `host:port` for the message.
/// The callers have asked the network guard and the gate.
fn try_addresses(
    addr: String,
    targets: &[SocketAddrV4],
    timeout: Duration,
) -> Result<TcpStream, RwsError> {
    let timeout = timeout.max(Duration::from_millis(1));
    let started = Instant::now();
    let mut last = None;
    for target in targets.iter().take(MAX_ADDRESSES) {
        let left = timeout.saturating_sub(started.elapsed());
        if left.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&SocketAddr::V4(*target), left) {
            Ok(stream) => {
                // Requests are small and each waits for its answer: send
                // them at once. A refusal of the option changes speed only.
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(match last {
        Some(e) if !is_timeout(&e) => refused(&addr, io_reason(&e)),
        _ => RwsError::Timeout {
            addr,
            doing: "connecting",
            after: timeout,
        },
    })
}

/// A listener on the loopback address only (`127.0.0.1`), for the mock
/// controller; port 0 lets the system pick a free one. A refusal by the
/// network guard or the gate is an error of kind `PermissionDenied` with
/// its sentence.
pub(crate) fn listen_loopback(port: u16, gate: Option<&Gate>) -> io::Result<TcpListener> {
    let loopback = Ipv4Addr::LOCALHOST;
    check(gate, &loopback.to_string(), port, true)
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))?;
    TcpListener::bind(SocketAddrV4::new(loopback, port))
}

/// Whether a socket error means "it took too long". A read or write that
/// runs into its time limit reports `WouldBlock` on some systems and
/// `TimedOut` on others.
pub(crate) fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

/// A socket error as a short phrase for a message, without a full stop.
/// The common cases get plain words; anything else keeps the system's own
/// text, tidied.
pub(crate) fn io_reason(error: &io::Error) -> String {
    use io::ErrorKind as Kind;
    let plain = match error.kind() {
        Kind::ConnectionRefused => "the connection was refused",
        Kind::ConnectionReset | Kind::ConnectionAborted | Kind::BrokenPipe | Kind::NotConnected => {
            "the connection was closed by the other side"
        }
        Kind::HostUnreachable | Kind::NetworkUnreachable | Kind::NetworkDown => {
            "the network cannot reach that address"
        }
        Kind::AddrNotAvailable => "that address cannot be reached from this computer",
        Kind::TimedOut | Kind::WouldBlock => "it took too long",
        Kind::UnexpectedEof => "the connection closed early",
        Kind::PermissionDenied => "this computer did not allow the connection",
        _ => {
            let text = tidy(&error.to_string(), 200).unwrap_or_default();
            let text = text.trim_end_matches('.');
            return if text.is_empty() {
                "the system gave no reason".to_string()
            } else {
                text.to_string()
            };
        }
    };
    plain.to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    /// One Controller permit for the whole unit-test process (see
    /// [`check`]): taken once, never dropped.
    pub(super) fn hold_test_permit() {
        static HELD: OnceLock<Result<netguard::Permit, netguard::Denied>> = OnceLock::new();
        let held = HELD.get_or_init(|| netguard::permit(netguard::Purpose::Controller));
        assert!(held.is_ok(), "{held:?}");
    }

    /// The names that open a socket or look a name up.
    const SOCKET_NAMES: [&str; 4] = [
        "TcpStream::connect",
        "TcpListener::bind",
        "UdpSocket::bind",
        "ToSocketAddrs",
    ];

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// `file:line: name` for every socket name in `text`. Comments count
    /// too: the rule is that the names do not appear at all.
    fn socket_uses(file: &str, text: &str) -> Vec<String> {
        let mut uses = Vec::new();
        for (index, line) in text.lines().enumerate() {
            for name in SOCKET_NAMES {
                if line.contains(name) {
                    uses.push(format!("{file}:{}: {name}", index + 1));
                }
            }
        }
        uses
    }

    /// No file of this crate but `net.rs` names a call that opens a socket
    /// or looks a name up, so the gate cannot be walked around.
    #[test]
    fn only_net_rs_opens_sockets() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let this_file = src.join("net.rs");
        assert!(
            files.contains(&this_file),
            "the scan did not find net.rs under src"
        );
        assert!(files.len() >= 8, "the scan found only {files:?}");

        let mut outside = Vec::new();
        for file in &files {
            let text = std::fs::read_to_string(file).unwrap();
            let name = file.strip_prefix(&src).unwrap().display().to_string();
            let uses = socket_uses(&name, &text);
            if *file == this_file {
                // The scan can see what it looks for: this file has them.
                assert!(
                    uses.iter().any(|u| u.ends_with("TcpStream::connect")),
                    "the scan missed the connect call in net.rs"
                );
                assert!(uses.iter().any(|u| u.ends_with("TcpListener::bind")));
            } else {
                outside.extend(uses);
            }
        }
        assert!(
            outside.is_empty(),
            "sockets may be opened in net.rs only (through net::connect, net::reconnect \
             and net::listen_loopback), but these lines name one elsewhere: {outside:#?}"
        );
        // And the scan reports a use when there is one.
        assert_eq!(
            socket_uses("x.rs", "fn f() {\n    let s = UdpSocket::bind(a);\n}"),
            ["x.rs:2: UdpSocket::bind"]
        );
    }

    /// An address that is IPv6 only is refused with the message that says
    /// what to enter instead; nothing is connected.
    #[test]
    fn ipv6_only_refused() {
        let error = connect("::1", 80, Duration::from_secs(2), None).unwrap_err();
        assert_eq!(
            error,
            RwsError::Ipv6Only {
                host: "::1".to_string()
            }
        );
        assert_eq!(
            error.to_string(),
            "::1 has only IPv6 addresses, and Robot Web Services does not answer over IPv6. \
             Enter the controller's IPv4 address instead."
        );
    }

    /// A listener from `listen_loopback` is on 127.0.0.1, and `connect`
    /// reaches it.
    #[test]
    fn connect_reaches_a_loopback_listener() {
        let listener = listen_loopback(0, None).unwrap();
        let local = listener.local_addr().unwrap();
        assert_eq!(local.ip(), Ipv4Addr::LOCALHOST);
        let stream = connect("127.0.0.1", local.port(), Duration::from_secs(5), None).unwrap();
        assert_eq!(stream.peer_addr().unwrap(), local);
        let (accepted, from) = listener.accept().unwrap();
        assert_eq!(from, stream.local_addr().unwrap());
        drop(accepted);
    }

    /// A port nobody listens on: the message names the address, the port
    /// and the reason in plain words.
    #[test]
    fn closed_port_is_refused_with_a_reason() {
        // Take a free port, then give it back, so nothing listens there.
        let port = listen_loopback(0, None)
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let error = connect("127.0.0.1", port, Duration::from_secs(20), None).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "Nothing answers at 127.0.0.1:{port}: the connection was refused. Check the \
                 address and that Robot Web Services is reachable on port {port}."
            )
        );
    }

    /// The gate is asked first, with the host and port as given, and its
    /// refusal is the whole message: the name is never looked up.
    #[test]
    fn gate_is_asked_before_anything_is_reached() {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let gate: Gate = Arc::new(move |host: &str, port: u16| {
            count.fetch_add(1, Ordering::SeqCst);
            Err(format!("Not allowed to reach {host} on port {port}."))
        });
        // A lookup of this name would fail with another error (`.invalid`
        // never resolves, RFC 2606); the refusal comes before it.
        let error = connect(
            "controller.invalid",
            80,
            Duration::from_secs(2),
            Some(&gate),
        )
        .unwrap_err();
        assert_eq!(
            error,
            RwsError::Denied {
                why: "Not allowed to reach controller.invalid on port 80.".to_string()
            }
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1);

        let error = listen_loopback(0, Some(&gate)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            error.to_string(),
            "Not allowed to reach 127.0.0.1 on port 0."
        );
        assert_eq!(asked.load(Ordering::SeqCst), 2);

        // A gate that allows lets the connection through.
        let allow: Gate = Arc::new(|_: &str, _: u16| Ok(()));
        let listener = listen_loopback(0, Some(&allow)).unwrap();
        let port = listener.local_addr().unwrap().port();
        connect("127.0.0.1", port, Duration::from_secs(5), Some(&allow)).unwrap();
    }

    /// A reconnect asks the gate about the host as it was given, not about
    /// the address it goes to, and looks no name up.
    #[test]
    fn reconnect_asks_the_gate_about_the_given_host() {
        let listener = listen_loopback(0, None).unwrap();
        let local = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        // Allows the name only: the address it stands for is refused.
        let gate: Gate = Arc::new(move |host: &str, port: u16| {
            seen.lock().unwrap().push(format!("{host}:{port}"));
            if host == "controller.invalid" {
                Ok(())
            } else {
                Err(format!("Not allowed to reach {host}."))
            }
        });
        // `.invalid` never resolves (RFC 2606): a lookup would fail here.
        let stream = reconnect(
            "controller.invalid",
            local.port(),
            Ipv4Addr::LOCALHOST,
            Duration::from_secs(5),
            Some(&gate),
        )
        .unwrap();
        assert_eq!(stream.peer_addr().unwrap(), local);
        assert_eq!(
            *asked.lock().unwrap(),
            [format!("controller.invalid:{}", local.port())]
        );

        // A refusal stands before a reconnect too, and nothing arrives.
        listener.accept().unwrap();
        listener.set_nonblocking(true).unwrap();
        let error = reconnect(
            "127.0.0.1",
            local.port(),
            Ipv4Addr::LOCALHOST,
            Duration::from_secs(5),
            Some(&gate),
        )
        .unwrap_err();
        assert_eq!(
            error,
            RwsError::Denied {
                why: "Not allowed to reach 127.0.0.1.".to_string()
            }
        );
        assert_eq!(asked.lock().unwrap().len(), 2);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock,
            "connected past the gate"
        );

        // A failure names the host as it was given.
        drop(listener);
        let error = reconnect(
            "controller.invalid",
            local.port(),
            Ipv4Addr::LOCALHOST,
            Duration::from_secs(20),
            None,
        )
        .unwrap_err();
        assert_eq!(
            error,
            RwsError::Refused {
                addr: format!("controller.invalid:{}", local.port()),
                detail: "the connection was refused".to_string()
            }
        );
    }

    #[test]
    fn empty_address_is_refused_before_a_lookup() {
        let error = connect("  ", 80, Duration::from_secs(1), None).unwrap_err();
        assert!(
            matches!(&error, RwsError::Refused { detail, .. } if detail == "no address was given"),
            "{error:?}"
        );
    }

    #[test]
    fn socket_errors_read_as_plain_words() {
        for (kind, want) in [
            (
                io::ErrorKind::ConnectionRefused,
                "the connection was refused",
            ),
            (
                io::ErrorKind::ConnectionReset,
                "the connection was closed by the other side",
            ),
            (io::ErrorKind::TimedOut, "it took too long"),
            (io::ErrorKind::UnexpectedEof, "the connection closed early"),
        ] {
            assert_eq!(io_reason(&io::Error::from(kind)), want);
        }
        // Another error keeps the system's words, on one line, without the
        // full stop the message adds itself.
        let other = io::Error::other("no route\r\nto host.");
        assert_eq!(io_reason(&other), "no route to host");
        assert!(is_timeout(&io::Error::from(io::ErrorKind::WouldBlock)));
        assert!(!is_timeout(&io::Error::from(
            io::ErrorKind::ConnectionReset
        )));
    }
}
