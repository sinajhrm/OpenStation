//! How Robot Web Services is spelled: the address of a controller, and the
//! paths and headers of one RobotWare generation.
//!
//! RobotWare 6 writes an action as a query (`POST
//! /rw/rapid/execution?action=start`); RobotWare 7 writes it as a path and
//! adds versioned headers. Every path a request goes to is made here, each
//! from the page of the manual that documents it, so that the typed client
//! never spells a path itself and a second generation is a second arm of
//! each function.
//!
//! Only RobotWare 6 is written so far ([`Dialect::Rw6`]), from the manual
//! "Application manual - Robot Web Services", 3HAC050973-001 rev M
//! (released with RobotWare 6.16). The facts and their pages are listed in
//! `docs/plan/m6-rws.md`.

use std::fmt;

use crate::error::{NotAllowed, RwsError, tidy};
use crate::form;

/// The port Robot Web Services answers on unless the address names
/// another: "The VC (and RC) default socket port is 80, but can be changed
/// to any number" (3HAC050973-001 rev M, index, "Virtual Controller").
pub const DEFAULT_HTTP_PORT: u16 = 80;

/// The port of an `https://` address that names none: the usual HTTPS
/// port. RobotWare 7 "exposes RESTful APIs that leverage the HTTPS
/// protocol", and its server addresses are written without a port
/// (`https://192.168.125.1`; 3HAC073675-001 rev L, Introduction).
pub const DEFAULT_HTTPS_PORT: u16 = 443;

fn not_sent(why: String) -> RwsError {
    RwsError::NotAllowed {
        reason: NotAllowed::NotSent(format!("Not sent: {why}")),
    }
}

/// Text a person typed, safe to show back in a message.
fn shown(text: &str) -> String {
    tidy(text, 80).unwrap_or_default()
}

// ---- The address -------------------------------------------------------------

/// The scheme an address was written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// `http://`: RobotWare 6.
    Http,
    /// `https://`: RobotWare 7 (OmniCore).
    Https,
}

impl Scheme {
    /// The scheme's word, `http` or `https`, as
    /// [`crate::Transport::scheme`] gives it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
}

/// A controller's address as a person enters it: `192.168.125.1`,
/// `robot.local:8080`, `http://192.168.125.1` or `https://192.168.125.1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// The scheme, when the address was written with one.
    pub scheme: Option<Scheme>,
    /// The host: a name or an IPv4 address.
    pub host: String,
    /// The port: the one written, else 80, or 443 after `https://`.
    pub port: u16,
}

impl Address {
    /// Reads an address. Nothing is looked up or connected.
    ///
    /// # Errors
    ///
    /// [`RwsError::Ipv6Only`] for an IPv6 address (RobotWare does not
    /// answer over IPv6), and a "Not sent:" refusal for anything that is
    /// not a host with an optional scheme and port: a path, a user name, a
    /// space, a port that is not a number from 1 to 65535.
    pub fn parse(text: &str) -> Result<Self, RwsError> {
        let wrong = || {
            not_sent(format!(
                "\"{}\" is not a controller address. Enter the controller's name or IPv4 \
                 address, with the port if it is not 80: 192.168.125.1 or robot.local:8080.",
                shown(text)
            ))
        };
        let trimmed = text.trim();
        let (scheme, rest) = match trimmed.split_once("://") {
            Some((word, rest)) if word.eq_ignore_ascii_case("http") => (Some(Scheme::Http), rest),
            Some((word, rest)) if word.eq_ignore_ascii_case("https") => (Some(Scheme::Https), rest),
            Some(_) => return Err(wrong()),
            None => (None, trimmed),
        };
        // One slash after the host is how a browser shows an address.
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.starts_with('[') || rest.matches(':').count() > 1 {
            // "RobotWare doesn't support IPv6" (rev M, index, discovery
            // notes).
            return Err(RwsError::Ipv6Only { host: shown(rest) });
        }
        let (host, port) = match rest.split_once(':') {
            Some((host, port)) => {
                let digits =
                    !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit());
                let port = port.parse::<u16>().ok().filter(|p| digits && *p != 0);
                (host, Some(port.ok_or_else(wrong)?))
            }
            None => (rest, None),
        };
        let plain = !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
        if !plain {
            return Err(wrong());
        }
        let default = match scheme {
            Some(Scheme::Https) => DEFAULT_HTTPS_PORT,
            Some(Scheme::Http) | None => DEFAULT_HTTP_PORT,
        };
        Ok(Self {
            scheme,
            host: host.to_string(),
            port: port.unwrap_or(default),
        })
    }

    /// The address as `host:port`, the form every message uses.
    #[must_use]
    pub fn host_port(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}

// ---- Mastership domains --------------------------------------------------------

/// What mastership is asked for. RobotWare 6 has three domains, written in
/// lower case in a path: "cfg ... motion ... rapid" (3HAC050973-001 rev M,
/// page `msh_resources_page`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    /// `cfg`: the configuration.
    Cfg,
    /// `motion`.
    Motion,
    /// `rapid`: the program.
    Rapid,
}

impl Domain {
    /// The domain's word in a path.
    #[must_use]
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Cfg => "cfg",
            Self::Motion => "motion",
            Self::Rapid => "rapid",
        }
    }
}

impl fmt::Display for Domain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_wire())
    }
}

// ---- The dialect ---------------------------------------------------------------

/// The Robot Web Services generation a controller speaks.
///
/// RobotWare 7 (OmniCore) is not written yet; it comes as a second variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Dialect {
    /// RobotWare 6 (IRC5): plain HTTP, digest sign-in, actions as queries.
    Rw6,
}

impl fmt::Display for Dialect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rw6 => f.write_str("RobotWare 6"),
        }
    }
}

impl Dialect {
    /// The dialect of a controller that reports `rwversion` at
    /// `/rw/system` (the manual's example is "6.05.0047"): the number
    /// before the first dot decides. `None` for a generation OpenStation
    /// does not speak, and for text that does not start with a number.
    #[must_use]
    pub fn for_rwversion(rwversion: &str) -> Option<Self> {
        let major = rwversion.trim().split('.').next().unwrap_or("");
        match major {
            "6" => Some(Self::Rw6),
            _ => None,
        }
    }

    /// The dialect an address's scheme stands for, before the controller
    /// has said its version: `http` is RobotWare 6. `https` is RobotWare 7,
    /// which is not written yet, so it has no dialect here.
    #[must_use]
    pub fn for_scheme(scheme: &str) -> Option<Self> {
        scheme.eq_ignore_ascii_case("http").then_some(Self::Rw6)
    }

    /// The content type of form data: "application/x-www-form-urlencoded
    /// For "form data"" (rev M, index).
    pub(crate) fn form_type(self) -> &'static str {
        match self {
            Self::Rw6 => "application/x-www-form-urlencoded",
        }
    }

    /// The `Accept` header of a request; RobotWare 6 needs none ("The
    /// default is always XML", rev M, index).
    pub(crate) fn accept(self) -> Option<&'static str> {
        match self {
            Self::Rw6 => None,
        }
    }

    /// The content type of an uploaded file.
    // ASSUMPTION: `text/plain` for RobotWare 6. The manual's upload sample
    // (`curl ... -d -X PUT`, page `fs_file_upload_page`) is malformed and
    // names no content type; RobotWare 7 documents `text/plain;v=2.0`
    // (docs/plan/m6-rws.md, R5). An OpenStation choice until the live
    // controller checklist.
    pub(crate) fn upload_type(self) -> &'static str {
        match self {
            Self::Rw6 => "text/plain",
        }
    }

    /// The WebSocket subprotocol of a subscription: "the Websocket
    /// subprotocol should be configured as robapi2_subscription" (rev M,
    /// index, "Subscriptions").
    #[must_use]
    pub fn ws_protocol(self) -> &'static str {
        match self {
            Self::Rw6 => "robapi2_subscription",
        }
    }

    /// The mastership domain that loading a module needs: "Rapid
    /// Mastership Required" (page `rapid_task_loadmod_page`).
    #[must_use]
    pub fn program_domain(self) -> Domain {
        match self {
            Self::Rw6 => Domain::Rapid,
        }
    }

    /// `GET /ctrl/identity` (page `ctrl_identity_get_page`).
    pub(crate) fn identity(self) -> String {
        "/ctrl/identity".to_string()
    }

    /// `GET /rw/system` (page `rwsystem_get_system`).
    pub(crate) fn system(self) -> String {
        "/rw/system".to_string()
    }

    /// `GET /rw/retcode?code={error-code}` (index, "Error handling").
    pub(crate) fn retcode(self, code: i64) -> String {
        format!("/rw/retcode?code={code}")
    }

    /// `GET /rw/panel/ctrlstate` (page `panel_ctrlstate_get_page`).
    pub(crate) fn ctrlstate(self) -> String {
        "/rw/panel/ctrlstate".to_string()
    }

    /// `POST /rw/panel/ctrlstate?action=setctrlstate` (page
    /// `panel_ctrlstate_set_page`).
    pub(crate) fn ctrlstate_set(self) -> String {
        "/rw/panel/ctrlstate?action=setctrlstate".to_string()
    }

    /// `GET /rw/panel/opmode` (page `panel_opmode_get_page`). The page
    /// documents no way to set it.
    pub(crate) fn opmode(self) -> String {
        "/rw/panel/opmode".to_string()
    }

    /// `GET /rw/panel/speedratio` (page `panel_speedratio_get_page`).
    pub(crate) fn speedratio(self) -> String {
        "/rw/panel/speedratio".to_string()
    }

    /// `POST /rw/panel/speedratio?action=setspeedratio` (page
    /// `panel_speedratio_set_page`).
    pub(crate) fn speedratio_set(self) -> String {
        "/rw/panel/speedratio?action=setspeedratio".to_string()
    }

    /// `GET /rw/rapid/execution` (page `rapid_execution_get_page`).
    pub(crate) fn execution(self) -> String {
        "/rw/rapid/execution".to_string()
    }

    /// `POST /rw/rapid/execution?action=start` (page
    /// `rapid_execution_start_page`).
    pub(crate) fn exec_start(self) -> String {
        "/rw/rapid/execution?action=start".to_string()
    }

    /// `POST /rw/rapid/execution?action=stop` (page
    /// `rapid_execution_stop_page`).
    pub(crate) fn exec_stop(self) -> String {
        "/rw/rapid/execution?action=stop".to_string()
    }

    /// `POST /rw/rapid/execution?action=resetpp` (page
    /// `rapid_execution_resetpp_page`).
    pub(crate) fn exec_resetpp(self) -> String {
        "/rw/rapid/execution?action=resetpp".to_string()
    }

    /// `GET /rw/rapid/tasks` (page `rapid_tasks_get_page`).
    pub(crate) fn tasks(self) -> String {
        "/rw/rapid/tasks".to_string()
    }

    /// `GET /rw/rapid/modules?task={task}` (page `rapid_modules_get_page`).
    pub(crate) fn modules(self, task: &str) -> String {
        format!("/rw/rapid/modules?task={}", form::encode_component(task))
    }

    /// `POST /rw/rapid/tasks/{task}?action=loadmod` (page
    /// `rapid_task_loadmod_page`).
    pub(crate) fn loadmod(self, task: &str) -> String {
        format!(
            "{}?action=loadmod",
            form::path(&["rw", "rapid", "tasks", task])
        )
    }

    /// `POST /rw/rapid/tasks/{task}?action=unloadmod` (page
    /// `rapid_task_unloadmod_page`).
    pub(crate) fn unloadmod(self, task: &str) -> String {
        format!(
            "{}?action=unloadmod",
            form::path(&["rw", "rapid", "tasks", task])
        )
    }

    /// `GET /rw/rapid/tasks/{task}/pcp` (page `rapid_task_pcp_get_page`).
    pub(crate) fn pcp(self, task: &str) -> String {
        form::path(&["rw", "rapid", "tasks", task, "pcp"])
    }

    /// `POST /rw/rapid/tasks/{task}/pcp?action=set-pp-routine` (page
    /// `rapid_task_pcp_set_to_routine`).
    pub(crate) fn pp_routine(self, task: &str) -> String {
        format!("{}?action=set-pp-routine", self.pcp(task))
    }

    /// `PUT /fileservice/$home/{file}`: the home folder is written `$home`
    /// in a file path (page `fs_file_upload_page`: `"http://localhost/
    /// fileservice/$home/test.txt"`).
    pub(crate) fn file(self, file: &str) -> String {
        form::path(&["fileservice", "$home", file])
    }

    /// The `modulepath` of a file in the home folder: written `$HOME`
    /// there (page `rapid_task_loadmod_page`: `-d
    /// "modulepath=$HOME/mymod.mod"`).
    // ASSUMPTION: `$home` in a file path and `$HOME` in a module path name
    // the same folder. Each is spelled as its own page spells it
    // (docs/plan/m6-rws.md, R5); that the two agree on a controller is for
    // the live controller checklist.
    pub(crate) fn module_path(self, file: &str) -> String {
        format!("$HOME/{file}")
    }

    /// `POST /rw/mastership/{domain}?action=request` (page
    /// `msh_domain_request_page`).
    pub(crate) fn mastership_request(self, domain: Domain) -> String {
        format!("/rw/mastership/{}?action=request", domain.as_wire())
    }

    /// `POST /rw/mastership/{domain}?action=release` (page
    /// `msh_domain_release_page`).
    pub(crate) fn mastership_release(self, domain: Domain) -> String {
        format!("/rw/mastership/{}?action=release", domain.as_wire())
    }

    /// `POST /users` (page `users_registration_page`).
    pub(crate) fn users(self) -> String {
        "/users".to_string()
    }

    /// `POST /users/rmmp` and `GET /users/rmmp` (pages
    /// `user_rmmp_grant_request_page`, `user_rmmp_resource_page`).
    pub(crate) fn rmmp(self) -> String {
        "/users/rmmp".to_string()
    }

    /// `GET /users/rmmp/poll` (page `user_rmmp_poll_page`).
    pub(crate) fn rmmp_poll(self) -> String {
        "/users/rmmp/poll".to_string()
    }

    /// `POST /users/rmmp?action=cancel` (page `user_rmmp_cance_page`).
    pub(crate) fn rmmp_cancel(self) -> String {
        "/users/rmmp?action=cancel".to_string()
    }

    /// `GET /rw/iosystem/signals`, with `start` and `limit` for one page
    /// of the list (index, "Representation": `signals?start=200&limit=200`).
    pub(crate) fn signals(self, page: Option<(usize, usize)>) -> String {
        match page {
            Some((start, limit)) => format!("/rw/iosystem/signals?start={start}&limit={limit}"),
            None => "/rw/iosystem/signals".to_string(),
        }
    }

    /// `GET /rw/iosystem/signals/{network}/{unit}/{signal}` (page
    /// `ios_signal_get_page`).
    pub(crate) fn signal(self, network: &str, unit: &str, name: &str) -> String {
        form::path(&["rw", "iosystem", "signals", network, unit, name])
    }

    /// `POST /rw/iosystem/signals/{network}/{device}/{signal}?action=set`
    /// (page `ios_signal_value_page`).
    pub(crate) fn signal_set(self, network: &str, unit: &str, name: &str) -> String {
        format!("{}?action=set", self.signal(network, unit, name))
    }

    /// `GET /rw/elog/{domain-number}` with `lang=` and `elogseqnum=` (page
    /// `elog_domain_get_page`).
    pub(crate) fn elog(self, domain: u32, since: Option<u64>, lang: Option<&str>) -> String {
        let mut query: Vec<String> = Vec::new();
        if let Some(lang) = lang {
            query.push(format!("lang={}", form::encode_component(lang)));
        }
        if let Some(since) = since {
            query.push(format!("elogseqnum={since}"));
        }
        if query.is_empty() {
            format!("/rw/elog/{domain}")
        } else {
            format!("/rw/elog/{domain}?{}", query.join("&"))
        }
    }

    /// `GET /rw/motionsystem/mechunits/{mechunit}/jointtarget` (page
    /// `ms_mechunit_jointtarget_page`).
    pub(crate) fn jointtarget(self, mechunit: &str) -> String {
        form::path(&["rw", "motionsystem", "mechunits", mechunit, "jointtarget"])
    }

    /// `GET /rw/motionsystem/mechunits/{mechunit}/baseframe` (page
    /// `ms_mechunit_baseframe_page`).
    pub(crate) fn baseframe(self, mechunit: &str) -> String {
        form::path(&["rw", "motionsystem", "mechunits", mechunit, "baseframe"])
    }

    /// `POST /subscription` (page `rapid_execution_subscribe_page`).
    pub(crate) fn subscription(self) -> String {
        "/subscription".to_string()
    }

    /// `DELETE /subscription/{group-id}` (page `subsrv_group_unsub_page`;
    /// its URL line misspells the word, both of its samples write
    /// `/subscription/1`).
    pub(crate) fn subscription_group(self, group: &str) -> String {
        form::path(&["subscription", group])
    }

    /// `GET /logout` (page `root_resource_logout_page`).
    pub(crate) fn logout(self) -> String {
        "/logout".to_string()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn address(scheme: Option<Scheme>, host: &str, port: u16) -> Address {
        Address {
            scheme,
            host: host.to_string(),
            port,
        }
    }

    /// The forms a person enters, and the port each stands for.
    #[test]
    fn address_forms_are_read() {
        let cases = [
            ("192.168.125.1", address(None, "192.168.125.1", 80)),
            ("robot.local:8080", address(None, "robot.local", 8080)),
            (
                "  http://192.168.125.1/ ",
                address(Some(Scheme::Http), "192.168.125.1", 80),
            ),
            (
                "HTTP://Robot_1:80",
                address(Some(Scheme::Http), "Robot_1", 80),
            ),
            (
                "https://192.168.125.1",
                address(Some(Scheme::Https), "192.168.125.1", 443),
            ),
            (
                "https://omnicore-7:8443",
                address(Some(Scheme::Https), "omnicore-7", 8443),
            ),
            ("127.0.0.1:65535", address(None, "127.0.0.1", 65535)),
        ];
        for (text, want) in cases {
            assert_eq!(Address::parse(text).unwrap(), want, "{text:?}");
        }
        let read = Address::parse("robot.local:8080").unwrap();
        assert_eq!(read.host_port(), "robot.local:8080");
        assert_eq!(read.to_string(), "robot.local:8080");
        assert_eq!(Scheme::Http.as_str(), "http");
        assert_eq!(Scheme::Https.as_str(), "https");
    }

    /// What is not an address is refused with what to enter, and an IPv6
    /// address with the reason RobotWare gives.
    #[test]
    fn address_refuses_what_is_not_a_host() {
        for bad in [
            "",
            "   ",
            "ftp://robot",
            "http://",
            "robot/rw/system",
            "http://robot/rw",
            "user@robot",
            "ro bot",
            "robot:",
            "robot:0",
            "robot:65536",
            "robot:80a",
            "robot:123456",
            "robot\r\nHost: other",
            "caf\u{e9}.local",
        ] {
            let error = Address::parse(bad).unwrap_err();
            let text = error.to_string();
            assert!(
                text.starts_with("Not sent: \"") && text.contains("is not a controller address."),
                "{bad:?}: {text}"
            );
            assert!(!text.contains('\n'), "{bad:?}: {text:?}");
        }
        assert_eq!(
            Address::parse("ro bot").unwrap_err().to_string(),
            "Not sent: \"ro bot\" is not a controller address. Enter the controller's name or \
             IPv4 address, with the port if it is not 80: 192.168.125.1 or robot.local:8080."
        );
        for v6 in ["[::1]:80", "::1", "http://[fe80::1]", "fe80::1:80"] {
            assert!(
                matches!(Address::parse(v6), Err(RwsError::Ipv6Only { .. })),
                "{v6:?}"
            );
        }
        assert_eq!(
            Address::parse("[::1]:80").unwrap_err().to_string(),
            "[::1]:80 has only IPv6 addresses, and Robot Web Services does not answer over \
             IPv6. Enter the controller's IPv4 address instead."
        );
    }

    /// The version decides the dialect; so does the scheme before any
    /// version is known.
    #[test]
    fn dialect_from_version_and_scheme() {
        // The manual's example value, and the mock's.
        assert_eq!(Dialect::for_rwversion("6.05.0047"), Some(Dialect::Rw6));
        assert_eq!(Dialect::for_rwversion(" 6.10.0100 "), Some(Dialect::Rw6));
        assert_eq!(Dialect::for_rwversion("6"), Some(Dialect::Rw6));
        for other in ["7.10.0", "5.61", "60.1", "", "v6.1", "RobotWare 6"] {
            assert_eq!(Dialect::for_rwversion(other), None, "{other:?}");
        }
        assert_eq!(Dialect::for_scheme("http"), Some(Dialect::Rw6));
        assert_eq!(Dialect::for_scheme("HTTP"), Some(Dialect::Rw6));
        assert_eq!(Dialect::for_scheme("https"), None);
        assert_eq!(Dialect::Rw6.to_string(), "RobotWare 6");
    }

    /// Every RobotWare 6 path, letter for letter as its page of the manual
    /// writes it (3HAC050973-001 rev M; the pages are named at each
    /// function).
    #[test]
    fn rw6_paths_are_the_manuals() {
        let d = Dialect::Rw6;
        let cases = [
            (d.identity(), "/ctrl/identity"),
            (d.system(), "/rw/system"),
            (d.retcode(-1_073_445_879), "/rw/retcode?code=-1073445879"),
            (d.ctrlstate(), "/rw/panel/ctrlstate"),
            (d.ctrlstate_set(), "/rw/panel/ctrlstate?action=setctrlstate"),
            (d.opmode(), "/rw/panel/opmode"),
            (d.speedratio(), "/rw/panel/speedratio"),
            (
                d.speedratio_set(),
                "/rw/panel/speedratio?action=setspeedratio",
            ),
            (d.execution(), "/rw/rapid/execution"),
            (d.exec_start(), "/rw/rapid/execution?action=start"),
            (d.exec_stop(), "/rw/rapid/execution?action=stop"),
            (d.exec_resetpp(), "/rw/rapid/execution?action=resetpp"),
            (d.tasks(), "/rw/rapid/tasks"),
            (d.modules("T_ROB1"), "/rw/rapid/modules?task=T_ROB1"),
            (d.loadmod("T_ROB1"), "/rw/rapid/tasks/T_ROB1?action=loadmod"),
            (
                d.unloadmod("T_ROB1"),
                "/rw/rapid/tasks/T_ROB1?action=unloadmod",
            ),
            (d.pcp("T_ROB1"), "/rw/rapid/tasks/T_ROB1/pcp"),
            (
                d.pp_routine("T_ROB1"),
                "/rw/rapid/tasks/T_ROB1/pcp?action=set-pp-routine",
            ),
            (d.file("test.txt"), "/fileservice/$home/test.txt"),
            (d.module_path("mymod.mod"), "$HOME/mymod.mod"),
            (
                d.mastership_request(Domain::Cfg),
                "/rw/mastership/cfg?action=request",
            ),
            (
                d.mastership_release(Domain::Cfg),
                "/rw/mastership/cfg?action=release",
            ),
            (
                d.mastership_request(Domain::Rapid),
                "/rw/mastership/rapid?action=request",
            ),
            (
                d.mastership_release(Domain::Motion),
                "/rw/mastership/motion?action=release",
            ),
            (d.users(), "/users"),
            (d.rmmp(), "/users/rmmp"),
            (d.rmmp_poll(), "/users/rmmp/poll"),
            (d.rmmp_cancel(), "/users/rmmp?action=cancel"),
            (d.signals(None), "/rw/iosystem/signals"),
            (
                d.signals(Some((200, 200))),
                "/rw/iosystem/signals?start=200&limit=200",
            ),
            (
                d.signal("Local", "DRV_1", "DRV1K1"),
                "/rw/iosystem/signals/Local/DRV_1/DRV1K1",
            ),
            (
                d.signal_set("Local", "DRV_1", "DRV1K1"),
                "/rw/iosystem/signals/Local/DRV_1/DRV1K1?action=set",
            ),
            (d.elog(0, None, None), "/rw/elog/0"),
            (
                d.elog(1, Some(5), Some("en")),
                "/rw/elog/1?lang=en&elogseqnum=5",
            ),
            (d.elog(0, Some(7), None), "/rw/elog/0?elogseqnum=7"),
            (
                d.jointtarget("ROB_1"),
                "/rw/motionsystem/mechunits/ROB_1/jointtarget",
            ),
            (
                d.baseframe("ROB_1"),
                "/rw/motionsystem/mechunits/ROB_1/baseframe",
            ),
            (d.subscription(), "/subscription"),
            (d.subscription_group("1"), "/subscription/1"),
            (d.logout(), "/logout"),
        ];
        for (got, want) in cases {
            assert_eq!(got, want);
        }
        assert_eq!(d.form_type(), "application/x-www-form-urlencoded");
        assert_eq!(d.accept(), None);
        assert_eq!(d.upload_type(), "text/plain");
        assert_eq!(d.ws_protocol(), "robapi2_subscription");
        assert_eq!(d.program_domain(), Domain::Rapid);
        for (domain, word) in [
            (Domain::Cfg, "cfg"),
            (Domain::Motion, "motion"),
            (Domain::Rapid, "rapid"),
        ] {
            assert_eq!(domain.as_wire(), word);
            assert_eq!(domain.to_string(), word);
        }
    }

    /// A name cannot reach beyond its own place in a path: a slash, a
    /// query or a dot segment in it is escaped. (The client refuses such
    /// names before it gets here; this is the second line.)
    #[test]
    fn names_stay_inside_their_segment() {
        let d = Dialect::Rw6;
        assert_eq!(
            d.loadmod("T/../x?y"),
            "/rw/rapid/tasks/T%2F..%2Fx%3Fy?action=loadmod"
        );
        assert_eq!(d.file(".."), "/fileservice/$home/%2E%2E");
        assert_eq!(d.modules("a&b=c"), "/rw/rapid/modules?task=a%26b%3Dc");
        assert_eq!(
            d.signal("N", "U", "do1;state"),
            "/rw/iosystem/signals/N/U/do1%3Bstate"
        );
        assert_eq!(d.subscription_group("1/2"), "/subscription/1%2F2");
        assert_eq!(d.elog(0, None, Some("e n")), "/rw/elog/0?lang=e%20n");
    }
}
