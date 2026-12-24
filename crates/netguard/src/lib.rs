//! The network guard: the one place that decides whether OpenStation may
//! open a connection, listen on a port or start a program, and the record
//! of every such attempt.
//!
//! The rule it keeps (ADR-013): the network is used only when the user has
//! switched the assistant on, and a controller only while the user is
//! connected to it. Every place in OpenStation that opens a socket, a
//! listener, an HTTP request or a child process calls [`check`] with its
//! [`Purpose`] immediately before the system call, and returns the
//! [`Denied`] sentence as its error when the answer is no. A test reads the
//! sources and fails when a new site is not guarded (`network_sites.rs` in
//! the app's tests).
//!
//! What allows a purpose:
//!
//! | Purpose | Allowed when |
//! |---|---|
//! | [`Purpose::AiProvider`], [`Purpose::SignIn`], [`Purpose::TokenHelper`], [`Purpose::McpClient`] | [`Policy::assistant`] ("Use the assistant") |
//! | [`Purpose::LocalApi`] | [`Policy::local_api`] or [`Policy::mcp`] |
//! | [`Purpose::McpHttp`] | [`Policy::mcp`] |
//! | [`Purpose::McpBridge`] | [`Policy::mcp_process`] |
//! | [`Purpose::Controller`], [`Purpose::ExtDebug`], [`Purpose::SourceUpdate`] | a live [`Permit`] of that purpose |
//! | [`Purpose::PythonSetup`] | [`Policy::extensions`] and a live [`Permit`] |
//! | [`Purpose::Spawn`] | always (recorded) |
//!
//! A [`Permit`] is the record of one explicit action of the user (connect
//! to a controller, Install, Debug, Update). [`permit`] gives the session
//! form, which allows its purpose until it is dropped; [`permit_once`] the
//! one-shot form, which the next [`check`] of its purpose spends. Neither is
//! given for a purpose a switch governs: a permit never turns the assistant
//! on.
//!
//! The state is one per process. [`set_policy`] replaces the switches the
//! settings give; [`allow`] adds switches that stay on for the life of the
//! process whatever the settings say later (`--serve`, `--api`, `--mcp`, and
//! tests that need a site allowed). Nothing turns off what [`allow`] turned
//! on.
//!
//! The full story: docs/decisions.md, package M8-3c1.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Why OpenStation wants to reach the network or start a program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// A request to an AI provider through an HTTP transport of `ai-core`.
    #[default]
    AiProvider,
    /// A sign-in: OAuth and cloud token requests, the sign-in listener on
    /// this computer, opening the browser at the sign-in page, the mock
    /// sign-in server.
    SignIn,
    /// A credential command that may go online (`auth=helper:`,
    /// `credential_process`, the AWS and Azure command-line tools).
    TokenHelper,
    /// An MCP server the assistant uses (HTTP calls, stdio server
    /// processes).
    McpClient,
    /// The local API's listener.
    LocalApi,
    /// The MCP listener for AI applications, when it runs without the
    /// local API.
    McpHttp,
    /// `--mcp`: the bridge from an AI application to the open window.
    McpBridge,
    /// Robot Web Services to a controller (or the mock controller).
    Controller,
    /// Downloading and installing Python and extension libraries.
    PythonSetup,
    /// An extension started with a debugger listening on this computer.
    ExtDebug,
    /// Fetching OpenStation's sources or crates (source mode's Update).
    SourceUpdate,
    /// A program on this computer that opens no connection itself.
    Spawn,
}

impl Purpose {
    /// Every purpose, in the order of the table above.
    pub const ALL: [Self; 12] = [
        Self::AiProvider,
        Self::SignIn,
        Self::TokenHelper,
        Self::McpClient,
        Self::LocalApi,
        Self::McpHttp,
        Self::McpBridge,
        Self::Controller,
        Self::PythonSetup,
        Self::ExtDebug,
        Self::SourceUpdate,
        Self::Spawn,
    ];

    /// The word for reports (`net.report`, the report file).
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::AiProvider => "ai-provider",
            Self::SignIn => "sign-in",
            Self::TokenHelper => "token-helper",
            Self::McpClient => "mcp-client",
            Self::LocalApi => "local-api",
            Self::McpHttp => "mcp-http",
            Self::McpBridge => "mcp-bridge",
            Self::Controller => "controller",
            Self::PythonSetup => "python-setup",
            Self::ExtDebug => "ext-debug",
            Self::SourceUpdate => "source-update",
            Self::Spawn => "spawn",
        }
    }

    /// Only a [`Permit`] (an action of the user) allows it.
    #[must_use]
    pub fn needs_permit(self) -> bool {
        matches!(
            self,
            Self::Controller | Self::PythonSetup | Self::ExtDebug | Self::SourceUpdate
        )
    }

    /// The sentence a refusal shows: what is off and where it is switched.
    #[must_use]
    pub fn refusal(self) -> &'static str {
        match self {
            Self::AiProvider | Self::SignIn | Self::TokenHelper | Self::McpClient => ASSISTANT_OFF,
            Self::LocalApi => "The local API is off (Preferences, Automation).",
            Self::McpHttp => "MCP for AI applications is off (Preferences, AI applications).",
            Self::McpBridge => {
                "Only the MCP server an AI application starts (openstation --mcp) connects to the window."
            }
            Self::Controller => {
                "OpenStation connects to a controller only while you are connected to it: connect first."
            }
            Self::PythonSetup => {
                "Python is set up only by Install or Update, with the Developer switch on (Preferences, Developer)."
            }
            Self::ExtDebug => "An extension's debugger starts only from its Debug action.",
            Self::SourceUpdate => "Updates are fetched only by Update, after your OK.",
            // Never refused; the sentence is for completeness.
            Self::Spawn => "Starting that program was refused.",
        }
    }
}

/// The sentence of every purpose the assistant switch governs.
pub const ASSISTANT_OFF: &str = "The assistant is off (Preferences, AI, Use the assistant).";

/// What a permit refusal says: the purpose has a switch, not a permit.
const SWITCHED_NOT_PERMITTED: &str =
    "That is allowed by its switch in Preferences, not one action at a time.";

/// What a site is about to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Connect to `host` (a name or an address, as given) on `port`.
    Connect {
        /// The host as given.
        host: String,
        /// The port.
        port: u16,
    },
    /// Listen on `port` of this computer (0: a free one).
    Listen {
        /// The port.
        port: u16,
    },
    /// Start `program` (its name as given, never its arguments).
    Spawn {
        /// The program.
        program: String,
    },
}

impl std::fmt::Display for Reach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect { host, port } if host.contains(':') => {
                write!(f, "connect [{host}]:{port}")
            }
            Self::Connect { host, port } => write!(f, "connect {host}:{port}"),
            Self::Listen { port } => write!(f, "listen {port}"),
            Self::Spawn { program } => write!(f, "spawn {program}"),
        }
    }
}

/// The switches that allow purposes. Everything is off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// "Use the assistant": providers, sign-ins, credential commands and
    /// the assistant's MCP servers.
    pub assistant: bool,
    /// AI applications may connect over MCP (the listener).
    pub mcp: bool,
    /// The local API (the listener).
    pub local_api: bool,
    /// This process is the MCP server an AI application started (`--mcp`).
    pub mcp_process: bool,
    /// The Developer switch: extensions and their Python.
    pub extensions: bool,
}

impl Policy {
    /// Every switch on in either.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        Self {
            assistant: self.assistant || other.assistant,
            mcp: self.mcp || other.mcp,
            local_api: self.local_api || other.local_api,
            mcp_process: self.mcp_process || other.mcp_process,
            extensions: self.extensions || other.extensions,
        }
    }
}

/// One call of [`check`].
#[derive(Clone, Debug)]
pub struct Attempt {
    /// Why.
    pub purpose: Purpose,
    /// What.
    pub reach: Reach,
    /// The answer.
    pub allowed: bool,
    /// When.
    pub at: SystemTime,
}

impl Attempt {
    /// One line for people: `allowed  local-api  listen 47815  12:03:04 UTC`.
    #[must_use]
    pub fn row(&self) -> String {
        format!(
            "{}  {}  {}  {}",
            if self.allowed { "allowed" } else { "denied" },
            self.purpose.id(),
            self.reach,
            clock(self.at)
        )
    }
}

/// A refusal: the purpose, and the sentence to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Denied {
    /// What was refused.
    pub purpose: Purpose,
    /// Why, as a whole sentence for the user.
    pub why: &'static str,
}

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.why)
    }
}

impl std::error::Error for Denied {}

/// The approval of one action of the user. While it lives, its purpose is
/// allowed (the session form), or allowed for one [`check`] (the one-shot
/// form); dropping it ends the approval.
#[derive(Debug)]
pub struct Permit {
    id: u64,
    purpose: Purpose,
}

impl Permit {
    /// The purpose it allows.
    #[must_use]
    pub fn purpose(&self) -> Purpose {
        self.purpose
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        state().release(self.id);
    }
}

/// How many attempts are kept (the oldest are dropped first).
pub const KEPT: usize = 512;

/// A permit as held in the state.
#[derive(Clone, Copy, Debug)]
struct Held {
    id: u64,
    purpose: Purpose,
    once: bool,
}

/// Everything the guard knows. The functions of this crate work on one
/// value per process; the tests work on values of their own.
#[derive(Debug, Default)]
struct State {
    /// What the settings say ([`set_policy`]).
    policy: Policy,
    /// What [`allow`] turned on: never turned off.
    sticky: Policy,
    permits: Vec<Held>,
    next_id: u64,
    attempts: VecDeque<Attempt>,
}

impl State {
    fn effective(&self) -> Policy {
        self.policy.or(self.sticky)
    }

    fn set_policy(&mut self, p: Policy) {
        self.policy = p;
    }

    fn allow(&mut self, f: impl FnOnce(&mut Policy)) {
        let mut add = Policy::default();
        f(&mut add);
        self.sticky = self.sticky.or(add);
    }

    fn take_permit(&mut self, purpose: Purpose, once: bool) -> Result<u64, Denied> {
        if !purpose.needs_permit() {
            return Err(Denied {
                purpose,
                why: SWITCHED_NOT_PERMITTED,
            });
        }
        self.next_id += 1;
        let id = self.next_id;
        self.permits.push(Held { id, purpose, once });
        Ok(id)
    }

    fn release(&mut self, id: u64) {
        self.permits.retain(|h| h.id != id);
    }

    fn holds(&self, purpose: Purpose) -> bool {
        self.permits.iter().any(|h| h.purpose == purpose)
    }

    fn check(&mut self, purpose: Purpose, reach: Reach, at: SystemTime) -> Result<(), Denied> {
        let p = self.effective();
        let allowed = match purpose {
            Purpose::AiProvider | Purpose::SignIn | Purpose::TokenHelper | Purpose::McpClient => {
                p.assistant
            }
            Purpose::LocalApi => p.local_api || p.mcp,
            Purpose::McpHttp => p.mcp,
            Purpose::McpBridge => p.mcp_process,
            Purpose::Controller | Purpose::ExtDebug | Purpose::SourceUpdate => self.holds(purpose),
            Purpose::PythonSetup => p.extensions && self.holds(purpose),
            Purpose::Spawn => true,
        };
        // A one-shot permit is spent by the first check of its purpose,
        // allowed or not.
        if let Some(i) = self
            .permits
            .iter()
            .position(|h| h.once && h.purpose == purpose)
        {
            self.permits.remove(i);
        }
        self.attempts.push_back(Attempt {
            purpose,
            reach,
            allowed,
            at,
        });
        while self.attempts.len() > KEPT {
            self.attempts.pop_front();
        }
        if allowed {
            Ok(())
        } else {
            Err(Denied {
                purpose,
                why: purpose.refusal(),
            })
        }
    }
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        // A panic while the lock was held cannot leave the state half
        // changed in a way that matters: every change is one assignment.
        .unwrap_or_else(PoisonError::into_inner)
}

/// The switches the settings give (the window at start and on every change
/// of them; the headless entry points before their first command). What
/// [`allow`] turned on stays on.
pub fn set_policy(p: Policy) {
    state().set_policy(p);
}

/// Turn switches on for the rest of the process: `f` sets them on a policy
/// with everything off, and what it sets is added. Nothing is ever turned
/// off here (`--serve`, `--api`, `--mcp`, tests).
pub fn allow(f: impl FnOnce(&mut Policy)) {
    state().allow(f);
}

/// The switches in effect: the settings' and those [`allow`] added.
#[must_use]
pub fn policy() -> Policy {
    state().effective()
}

/// The session form of an approval: `purpose` is allowed until the permit
/// is dropped. Several permits of one purpose may live at once.
///
/// # Errors
/// [`Denied`] for a purpose a switch governs (see [`Purpose::needs_permit`]).
pub fn permit(purpose: Purpose) -> Result<Permit, Denied> {
    let id = state().take_permit(purpose, false)?;
    Ok(Permit { id, purpose })
}

/// The one-shot form: the next [`check`] of `purpose` is allowed (and
/// spends it); dropping it unspent ends it too.
///
/// # Errors
/// As [`permit`].
pub fn permit_once(purpose: Purpose) -> Result<Permit, Denied> {
    let id = state().take_permit(purpose, true)?;
    Ok(Permit { id, purpose })
}

/// May `reach` be done for `purpose`? Asked immediately before the system
/// call; every call is recorded ([`attempts`]).
///
/// # Errors
/// [`Denied`] with the sentence to show.
pub fn check(purpose: Purpose, reach: Reach) -> Result<(), Denied> {
    state().check(purpose, reach, SystemTime::now())
}

/// The attempts of this process, oldest first (the last [`KEPT`]).
#[must_use]
pub fn attempts() -> Vec<Attempt> {
    state().attempts.iter().cloned().collect()
}

/// The attempts as JSON, for `net.report` and the report file of tests:
/// `{"attempts":[{"allowed":false,"purpose":"ai-provider","kind":"connect",
/// "host":"127.0.0.1","port":9,"program":"","unix_ms":…}]}`.
#[must_use]
pub fn report_json() -> String {
    json_of(&attempts())
}

/// The JSON of a list of attempts.
fn json_of(list: &[Attempt]) -> String {
    let mut out = String::from("{\"attempts\":[");
    for (i, a) in list.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let (kind, host, port, program) = match &a.reach {
            Reach::Connect { host, port } => ("connect", host.as_str(), *port, ""),
            Reach::Listen { port } => ("listen", "", *port, ""),
            Reach::Spawn { program } => ("spawn", "", 0, program.as_str()),
        };
        let ms = a.at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
        out.push_str(&format!(
            "{{\"allowed\":{},\"purpose\":\"{}\",\"kind\":\"{kind}\",\"host\":{},\"port\":{port},\"program\":{},\"unix_ms\":{ms}}}",
            a.allowed,
            a.purpose.id(),
            json_str(host),
            json_str(program),
        ));
    }
    out.push_str("]}");
    out
}

/// A JSON string with its quotes (RFC 8259 section 7: `"`, `\` and the
/// control characters escaped).
fn json_str(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The time of day in UTC: `12:03:04 UTC`.
fn clock(at: SystemTime) -> String {
    let secs = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let day = secs % 86_400;
    format!(
        "{:02}:{:02}:{:02} UTC",
        day / 3600,
        (day % 3600) / 60,
        day % 60
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const T0: SystemTime = UNIX_EPOCH;

    fn connect() -> Reach {
        Reach::Connect {
            host: "api.example".to_owned(),
            port: 443,
        }
    }

    /// Which purposes `s` allows now (each asked once).
    fn allowed(s: &mut State) -> Vec<Purpose> {
        Purpose::ALL
            .into_iter()
            .filter(|p| s.check(*p, connect(), T0).is_ok())
            .collect()
    }

    #[test]
    fn default_policy_denies_everything() {
        let mut s = State::default();
        assert_eq!(s.effective(), Policy::default());
        // Only starting a program that opens no connection is allowed.
        assert_eq!(allowed(&mut s), [Purpose::Spawn]);
        let e = s.check(Purpose::AiProvider, connect(), T0).unwrap_err();
        assert_eq!(e.purpose, Purpose::AiProvider);
        assert_eq!(e.to_string(), ASSISTANT_OFF);
        assert_eq!(
            s.check(Purpose::LocalApi, Reach::Listen { port: 47815 }, T0)
                .unwrap_err()
                .why,
            "The local API is off (Preferences, Automation)."
        );
    }

    #[test]
    fn assistant_on_allows_providers_sign_in_helpers_and_mcp_client_only() {
        let mut s = State::default();
        s.set_policy(Policy {
            assistant: true,
            ..Policy::default()
        });
        assert_eq!(
            allowed(&mut s),
            [
                Purpose::AiProvider,
                Purpose::SignIn,
                Purpose::TokenHelper,
                Purpose::McpClient,
                Purpose::Spawn
            ]
        );
        // And off again when the settings say so.
        s.set_policy(Policy::default());
        assert_eq!(allowed(&mut s), [Purpose::Spawn]);
    }

    #[test]
    fn local_api_or_mcp_allows_listen() {
        let mut s = State::default();
        s.set_policy(Policy {
            local_api: true,
            ..Policy::default()
        });
        assert_eq!(allowed(&mut s), [Purpose::LocalApi, Purpose::Spawn]);
        // MCP alone opens the shared listener too, and its own.
        s.set_policy(Policy {
            mcp: true,
            ..Policy::default()
        });
        assert_eq!(
            allowed(&mut s),
            [Purpose::LocalApi, Purpose::McpHttp, Purpose::Spawn]
        );
        s.set_policy(Policy {
            mcp_process: true,
            ..Policy::default()
        });
        assert_eq!(allowed(&mut s), [Purpose::McpBridge, Purpose::Spawn]);
    }

    #[test]
    fn allow_never_clears_a_flag() {
        let mut s = State::default();
        s.allow(|p| p.local_api = true);
        // A closure that sets a flag off adds nothing and clears nothing.
        s.allow(|p| p.local_api = false);
        assert!(s.effective().local_api);
        // New settings do not turn off what allow turned on ...
        s.set_policy(Policy::default());
        assert!(s.effective().local_api);
        // ... and what the settings turned on is not made permanent by a
        // later allow of something else.
        s.set_policy(Policy {
            assistant: true,
            ..Policy::default()
        });
        s.allow(|p| p.mcp = true);
        s.set_policy(Policy::default());
        let p = s.effective();
        assert!(p.local_api && p.mcp && !p.assistant, "{p:?}");
    }

    #[test]
    fn a_permit_allows_its_purpose_only_while_held() {
        let mut s = State::default();
        assert!(s.check(Purpose::Controller, connect(), T0).is_err());
        let a = s.take_permit(Purpose::Controller, false).unwrap();
        let b = s.take_permit(Purpose::Controller, false).unwrap();
        assert_ne!(a, b);
        // A session permit is not spent by use, and allows nothing else.
        for _ in 0..3 {
            assert!(s.check(Purpose::Controller, connect(), T0).is_ok());
        }
        assert_eq!(allowed(&mut s), [Purpose::Controller, Purpose::Spawn]);
        // Allowed while at least one of two lives.
        s.release(a);
        assert!(s.check(Purpose::Controller, connect(), T0).is_ok());
        s.release(b);
        let e = s.check(Purpose::Controller, connect(), T0).unwrap_err();
        assert_eq!(e.why, Purpose::Controller.refusal());
    }

    #[test]
    fn a_one_shot_permit_is_spent_by_one_check() {
        let mut s = State::default();
        let _once = s.take_permit(Purpose::ExtDebug, true).unwrap();
        assert!(
            s.check(Purpose::ExtDebug, Reach::Listen { port: 5678 }, T0)
                .is_ok()
        );
        assert!(
            s.check(Purpose::ExtDebug, Reach::Listen { port: 5678 }, T0)
                .is_err()
        );
        // Spent by a refused check too: PythonSetup also needs the switch.
        let _once = s.take_permit(Purpose::PythonSetup, true).unwrap();
        assert!(s.check(Purpose::PythonSetup, connect(), T0).is_err());
        s.allow(|p| p.extensions = true);
        assert!(s.check(Purpose::PythonSetup, connect(), T0).is_err());
        // A check of another purpose does not spend it.
        let once = s.take_permit(Purpose::SourceUpdate, true).unwrap();
        assert!(s.check(Purpose::Controller, connect(), T0).is_err());
        assert!(s.check(Purpose::SourceUpdate, connect(), T0).is_ok());
        // Released unspent: gone as well (release of a spent one is fine).
        s.release(once);
        let unspent = s.take_permit(Purpose::SourceUpdate, true).unwrap();
        s.release(unspent);
        assert!(s.check(Purpose::SourceUpdate, connect(), T0).is_err());
    }

    #[test]
    fn permits_are_refused_for_switch_purposes() {
        let mut s = State::default();
        for p in Purpose::ALL {
            let r = s.take_permit(p, false);
            assert_eq!(r.is_ok(), p.needs_permit(), "{p:?}");
            if let Err(e) = r {
                assert_eq!(e.purpose, p);
                assert_eq!(e.why, SWITCHED_NOT_PERMITTED);
            }
            assert_eq!(s.take_permit(p, true).is_ok(), p.needs_permit(), "{p:?}");
        }
        assert_eq!(
            Purpose::ALL
                .into_iter()
                .filter(|p| p.needs_permit())
                .collect::<Vec<_>>(),
            [
                Purpose::Controller,
                Purpose::PythonSetup,
                Purpose::ExtDebug,
                Purpose::SourceUpdate
            ]
        );
        // A refused permit leaves the assistant off.
        assert!(s.check(Purpose::AiProvider, connect(), T0).is_err());
    }

    #[test]
    fn python_setup_needs_extensions_and_a_permit() {
        let mut s = State::default();
        let id = s.take_permit(Purpose::PythonSetup, false).unwrap();
        assert!(s.check(Purpose::PythonSetup, connect(), T0).is_err());
        s.set_policy(Policy {
            extensions: true,
            ..Policy::default()
        });
        assert!(s.check(Purpose::PythonSetup, connect(), T0).is_ok());
        s.release(id);
        assert!(s.check(Purpose::PythonSetup, connect(), T0).is_err());
    }

    #[test]
    fn spawn_is_allowed_and_recorded() {
        let mut s = State::default();
        let r = Reach::Spawn {
            program: "odr.exe".to_owned(),
        };
        assert!(s.check(Purpose::Spawn, r.clone(), T0).is_ok());
        assert_eq!(s.attempts.len(), 1);
        let a = &s.attempts[0];
        assert!(a.allowed);
        assert_eq!((a.purpose, &a.reach), (Purpose::Spawn, &r));
        assert_eq!(a.row(), "allowed  spawn  spawn odr.exe  00:00:00 UTC");
    }

    #[test]
    fn attempts_are_capped_and_ordered() {
        let mut s = State::default();
        let total = KEPT + 10;
        for port in 0..total {
            let port = u16::try_from(port).unwrap();
            let _ = s.check(Purpose::LocalApi, Reach::Listen { port }, T0);
        }
        assert_eq!(s.attempts.len(), KEPT);
        // The oldest went first; the rest are in the order they came.
        let ports: Vec<u16> = s
            .attempts
            .iter()
            .map(|a| match a.reach {
                Reach::Listen { port } => port,
                _ => u16::MAX,
            })
            .collect();
        let want: Vec<u16> = (10..total).map(|p| u16::try_from(p).unwrap()).collect();
        assert_eq!(ports, want);
        assert!(s.attempts.iter().all(|a| !a.allowed));
    }

    #[test]
    fn the_report_is_json_with_every_field() {
        let at = UNIX_EPOCH + std::time::Duration::from_millis(45_296_007);
        let list = [
            Attempt {
                purpose: Purpose::AiProvider,
                reach: Reach::Connect {
                    host: "::1".to_owned(),
                    port: 9,
                },
                allowed: false,
                at,
            },
            Attempt {
                purpose: Purpose::Spawn,
                reach: Reach::Spawn {
                    program: "C:\\tools\\\"odd\"\n".to_owned(),
                },
                allowed: true,
                at,
            },
        ];
        assert_eq!(
            json_of(&list),
            "{\"attempts\":[\
             {\"allowed\":false,\"purpose\":\"ai-provider\",\"kind\":\"connect\",\"host\":\"::1\",\"port\":9,\"program\":\"\",\"unix_ms\":45296007},\
             {\"allowed\":true,\"purpose\":\"spawn\",\"kind\":\"spawn\",\"host\":\"\",\"port\":0,\"program\":\"C:\\\\tools\\\\\\\"odd\\\"\\n\",\"unix_ms\":45296007}\
             ]}"
        );
        assert_eq!(json_of(&[]), "{\"attempts\":[]}");
        assert_eq!(
            list[0].row(),
            "denied  ai-provider  connect [::1]:9  12:34:56 UTC"
        );
        assert_eq!(json_str("\u{1}"), "\"\\u0001\"");
    }

    #[test]
    fn purposes_have_distinct_words_and_sentences() {
        let mut ids: Vec<&str> = Purpose::ALL.iter().map(|p| p.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), Purpose::ALL.len());
        for p in Purpose::ALL {
            assert!(p.refusal().ends_with('.'), "{p:?}");
        }
        assert_eq!(Purpose::default(), Purpose::AiProvider);
    }

    /// The process-wide functions: a permit of the global state allows its
    /// purpose until it is dropped. (The only test here that uses the
    /// global state, so no other test can change it meanwhile.)
    #[test]
    fn the_global_permit_ends_when_dropped() {
        let reach = || Reach::Connect {
            host: "192.0.2.1".to_owned(),
            port: 80,
        };
        assert!(check(Purpose::Controller, reach()).is_err());
        let p = permit(Purpose::Controller).unwrap();
        assert_eq!(p.purpose(), Purpose::Controller);
        assert!(check(Purpose::Controller, reach()).is_ok());
        drop(p);
        assert!(check(Purpose::Controller, reach()).is_err());
        let once = permit_once(Purpose::Controller).unwrap();
        assert!(check(Purpose::Controller, reach()).is_ok());
        assert!(check(Purpose::Controller, reach()).is_err());
        drop(once);
        assert!(permit(Purpose::AiProvider).is_err());
        allow(|p| p.mcp_process = true);
        set_policy(Policy::default());
        assert!(policy().mcp_process);
        let got: Vec<bool> = attempts().iter().map(|a| a.allowed).collect();
        assert_eq!(got, [false, true, false, true, false]);
        assert!(report_json().starts_with("{\"attempts\":[{\"allowed\":false"));
    }
}
