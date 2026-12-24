//! The browser sign-in (authorization code with PKCE and a loopback
//! redirect) and the sign-in with a code (RFC 8628) against the mock
//! sign-in server on this computer: the plain transport stands in for
//! HTTPS and the browser stand-in for the browser. No internet, no real
//! browser, no credential store, and no test waits for whole seconds: the
//! mock asks for no wait between polls and the tests shorten the slow-down
//! step to milliseconds.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::KeyPlace;
use ai_core::http::{self, Transport};
use ai_core::oauth::discovery;
use ai_core::oauth::flow::DEVICE_GRANT;
use ai_core::oauth::jwt;
use ai_core::oauth::mock::{
    MOCK_INTRUDER, MOCK_KEY_ID, MOCK_USER_CODE, MockAuth, MockBrowser, MockConfig, MockFail,
    OTHER_CLIENT_ID, PlainHttp, Seen,
};
use ai_core::oauth::{
    BrowserOpts, Ctx, DeviceOpts, Endpoints, LoopHost, OAuth, OAuthError, Opener, Pages, Profile,
    Redirect, SignedIn, Step, SystemBrowser, device_wait, sign_in_browser, sign_in_device,
};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RESOURCE: &str = "https://api.example.invalid/v1";

/// Start the mock sign-in server. Sign-ins are allowed in this test process
/// (for the network guard, "Use the assistant" is on), so every test that
/// talks to the mock starts it through here first; nothing goes beyond this
/// computer.
fn start_mock(config: MockConfig) -> Result<MockAuth, String> {
    netguard::allow(|p| p.assistant = true);
    MockAuth::start(config)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn pages() -> Pages {
    Pages {
        ok: "Signed in to OpenStation.".to_owned(),
        failed: "The sign-in did not work.".to_owned(),
        not_ours: "This answer belongs to no running sign-in.".to_owned(),
    }
}

/// An OpenID Connect provider whose settings the mock publishes.
fn oidc(mock: &MockAuth) -> OAuth {
    OAuth {
        profile: Profile::Oidc,
        client_id: "openstation-test".to_owned(),
        scopes: vec!["openid".to_owned(), "offline_access".to_owned()],
        resource: Some(RESOURCE.to_owned()),
        endpoints: Endpoints::Discover {
            issuer: mock.issuer(),
        },
        redirect: Redirect {
            host: LoopHost::Ip4,
            path: "/callback".to_owned(),
            preferred_port: 0,
        },
        place: KeyPlace::Bearer,
        device: false,
    }
}

/// What one sign-in did.
struct Run {
    result: Result<SignedIn, OAuthError>,
    steps: Vec<Step>,
}

fn sign_in_with(
    t: &dyn Transport,
    o: &OAuth,
    browser: &dyn Opener,
    deadline: Duration,
    cancel: &AtomicBool,
) -> Run {
    let mut steps = Vec::new();
    let cx = Ctx {
        transport: t,
        now: unix_now(),
        cancel,
    };
    let pages = pages();
    let opts = BrowserOpts {
        opener: browser,
        pages: &pages,
        deadline,
    };
    let result = sign_in_browser(&cx, o, &opts, &mut |s| steps.push(s));
    Run { result, steps }
}

fn sign_in(o: &OAuth, browser: &MockBrowser) -> Run {
    let run = sign_in_with(
        &PlainHttp,
        o,
        browser,
        Duration::from_secs(10),
        &AtomicBool::new(false),
    );
    browser.wait_idle();
    run
}

fn record(run: &Run) -> ai_core::oauth::Record {
    match &run.result {
        Ok(SignedIn::Tokens(r)) => (**r).clone(),
        other => panic!("expected tokens, got {other:?}"),
    }
}

fn requests_to(mock: &MockAuth, path: &str) -> Vec<Seen> {
    mock.requests()
        .into_iter()
        .filter(|s| s.path == path)
        .collect()
}

#[test]
fn auth_code_pkce_round_trip() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let browser = MockBrowser::new();
    let o = oidc(&mock);
    let run = sign_in(&o, &browser);
    let rec = record(&run);

    // The tokens and what the identity token says about the account.
    let tokens = rec.tokens.as_ref().unwrap();
    assert!(tokens.access_token.starts_with("mock-at-"));
    assert!(
        tokens
            .refresh_token
            .as_deref()
            .unwrap()
            .starts_with("mock-rt-")
    );
    assert_eq!(tokens.expires_at, Some(tokens.saved_at + 3600));
    assert_eq!(rec.account.as_deref(), Some("test@example.invalid"));
    assert_eq!(rec.subject.as_deref(), Some("mock-user-1"));

    // What the browser was sent with.
    let authorize = requests_to(&mock, "/authorize");
    assert_eq!(authorize.len(), 1);
    let a = &authorize[0];
    assert_eq!(a.param("response_type"), Some("code"));
    assert_eq!(a.param("client_id"), Some("openstation-test"));
    assert_eq!(a.param("code_challenge_method"), Some("S256"));
    assert_eq!(a.param("code_challenge").unwrap().len(), 43);
    assert_eq!(a.param("scope"), Some("openid offline_access"));
    assert_eq!(a.param("resource"), Some(RESOURCE));
    assert_eq!(a.param("state").unwrap().len(), 22);
    assert_eq!(a.param("nonce").unwrap().len(), 22);
    let redirect = a.param("redirect_uri").unwrap();
    assert!(redirect.starts_with("http://127.0.0.1:"), "{redirect}");
    assert!(redirect.ends_with("/callback"), "{redirect}");
    assert!(a.param("code_verifier").is_none());

    // The exchange: the same redirect address byte for byte, the verifier,
    // the resource, and no client secret (the mock also refuses otherwise,
    // see the test below).
    let token = requests_to(&mock, "/token");
    assert_eq!(token.len(), 1);
    let t = &token[0];
    assert_eq!(t.param("grant_type"), Some("authorization_code"));
    assert_eq!(t.param("redirect_uri"), Some(redirect));
    assert_eq!(t.param("client_id"), Some("openstation-test"));
    assert_eq!(t.param("code_verifier").unwrap().len(), 43);
    assert_eq!(t.param("resource"), Some(RESOURCE));
    assert!(t.param("client_secret").is_none());
    assert!(t.param("code").unwrap().starts_with("mock-code-"));

    // The steps, in order: settings, browser, waiting, exchange.
    assert_eq!(run.steps.first(), Some(&Step::Discovering));
    assert_eq!(run.steps.last(), Some(&Step::Exchanging));
    let opened = run
        .steps
        .iter()
        .find_map(|s| match s {
            Step::BrowserOpened {
                url,
                url_redacted,
                failed,
            } => Some((url.clone(), url_redacted.clone(), failed.clone())),
            _ => None,
        })
        .unwrap();
    assert!(opened.0.starts_with(&format!("{}/authorize?", mock.base)));
    assert_eq!(opened.2, None);
    assert!(
        run.steps
            .iter()
            .any(|s| matches!(s, Step::Waiting { left_s } if *left_s <= 10))
    );

    // The browser ended on the page that says it worked.
    let visits = browser.visits();
    assert_eq!(visits.len(), 2, "{visits:?}");
    assert_eq!(visits[0].status, 302);
    assert_eq!(visits[1].status, 200);
    assert!(visits[1].url.starts_with(redirect));
    assert!(visits[1].body.contains("Signed in to OpenStation."));
}

/// A code from the mock's `/authorize`, asked for directly.
fn code_for(mock: &MockAuth, challenge: &str, redirect: &str) -> String {
    let query = http::form_urlencode(&[
        ("response_type", "code"),
        ("client_id", "openstation-test"),
        ("redirect_uri", redirect),
        ("state", "s"),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
    ]);
    let req = ai_core::oauth::request::get(&format!("{}/authorize?{query}", mock.base));
    let (head, _) = http::fetch(&PlainHttp, &req, &AtomicBool::new(false)).unwrap();
    assert_eq!(head.status, 302);
    let location = head.header("Location").unwrap();
    let query = location.split_once('?').unwrap().1;
    http::parse_query(query)
        .into_iter()
        .find(|(k, _)| k == "code")
        .unwrap()
        .1
}

#[test]
fn mock_refuses_a_wrong_verifier_redirect_or_a_client_secret() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let pkce = ai_core::oauth::Pkce::new().unwrap();
    let redirect = "http://127.0.0.1:4000/callback";
    let exchange = |code: &str, verifier: &str, redirect: &str, secret: Option<&str>| {
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("client_id", "openstation-test"),
            ("code_verifier", verifier),
        ];
        if let Some(secret) = secret {
            form.push(("client_secret", secret));
        }
        ai_core::oauth::token::token_request(
            &PlainHttp,
            &format!("{}/token", mock.base),
            &form,
            unix_now(),
            &AtomicBool::new(false),
        )
    };
    let other = ai_core::oauth::Pkce::new().unwrap();
    let code = code_for(&mock, &pkce.challenge, redirect);
    assert_eq!(
        exchange(&code, &other.verifier, redirect, None),
        Err(OAuthError::InvalidGrant(
            "code_verifier does not match".to_owned()
        ))
    );
    // A code is used once, even when its exchange failed.
    assert_eq!(
        exchange(&code, &pkce.verifier, redirect, None),
        Err(OAuthError::InvalidGrant(
            "The code was used before".to_owned()
        ))
    );
    let code = code_for(&mock, &pkce.challenge, redirect);
    assert_eq!(
        exchange(
            &code,
            &pkce.verifier,
            "http://127.0.0.1:4000/callback/",
            None
        ),
        Err(OAuthError::InvalidGrant(
            "redirect_uri does not match".to_owned()
        ))
    );
    let code = code_for(&mock, &pkce.challenge, redirect);
    assert_eq!(
        exchange(&code, &pkce.verifier, redirect, Some("s3cret")),
        Err(OAuthError::InvalidClient(
            "A native app sends no client secret".to_owned()
        ))
    );
    let code = code_for(&mock, &pkce.challenge, redirect);
    assert!(exchange(&code, &pkce.verifier, redirect, None).is_ok());
}

/// The mock's answer to `/authorize` for `client_id`: its status and the
/// parameters of its `Location`.
fn authorize_answer(
    mock: &MockAuth,
    client_id: &str,
    challenge: &str,
) -> (u16, Vec<(String, String)>) {
    let query = http::form_urlencode(&[
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", "http://127.0.0.1:4000/callback"),
        ("state", "s"),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
    ]);
    let req = ai_core::oauth::request::get(&format!("{}/authorize?{query}", mock.base));
    let (head, _) = http::fetch(&PlainHttp, &req, &AtomicBool::new(false)).unwrap();
    let params = head
        .header("Location")
        .and_then(|l| l.split_once('?'))
        .map(|(_, q)| http::parse_query(q))
        .unwrap_or_default();
    (head.status, params)
}

fn param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn mock_echoes_an_issued_client_id() {
    let pkce = ai_core::oauth::Pkce::new().unwrap();
    // No client id issued: the answer carries none.
    let mock = start_mock(MockConfig::default()).unwrap();
    let (status, back) = authorize_answer(&mock, "openstation-test", &pkce.challenge);
    assert_eq!(status, 302);
    assert!(param(&back, "code").is_some());
    assert_eq!(param(&back, "client_id"), None);
    drop(mock);

    // Issued: the answer carries it, and the code is exchanged with it.
    let issued = MockConfig {
        issued_client_id: Some("mock-issued-7".to_owned()),
        ..MockConfig::default()
    };
    let mock = start_mock(issued.clone()).unwrap();
    let (_, back) = authorize_answer(&mock, "openstation-test", &pkce.challenge);
    assert_eq!(param(&back, "client_id"), Some("mock-issued-7"));
    let exchange = |client_id: &str, code: &str| {
        ai_core::oauth::token::token_request(
            &PlainHttp,
            &format!("{}/token", mock.base),
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", "http://127.0.0.1:4000/callback"),
                ("client_id", client_id),
                ("code_verifier", &pkce.verifier),
            ],
            unix_now(),
            &AtomicBool::new(false),
        )
    };
    assert!(exchange("mock-issued-7", param(&back, "code").unwrap()).is_ok());
    // A later sign-in starts from the issued id; `/authorize` takes it.
    let (status, back) = authorize_answer(&mock, "mock-issued-7", &pkce.challenge);
    assert_eq!(status, 302);
    assert_eq!(param(&back, "client_id"), Some("mock-issued-7"));
    // Any other client id is refused at both.
    let (status, _) = authorize_answer(&mock, "someone-else", &pkce.challenge);
    assert_eq!(status, 400);
    let (_, back) = authorize_answer(&mock, "openstation-test", &pkce.challenge);
    assert_eq!(
        exchange(OTHER_CLIENT_ID, param(&back, "code").unwrap()),
        Err(OAuthError::InvalidGrant(
            "The code was issued to another client".to_owned()
        ))
    );
    drop(mock);

    // Misbehaving: left out, or another one.
    for (fail, want) in [
        (MockFail::DropClientId, None),
        (MockFail::OtherClientId, Some(OTHER_CLIENT_ID)),
    ] {
        let mock = start_mock(MockConfig {
            fail: Some(fail),
            ..issued.clone()
        })
        .unwrap();
        let (_, back) = authorize_answer(&mock, "openstation-test", &pkce.challenge);
        assert!(param(&back, "code").is_some(), "{fail:?}");
        assert_eq!(param(&back, "client_id"), want, "{fail:?}");
    }
    // A refusal carries no client id.
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::DenyConsent),
        ..issued
    })
    .unwrap();
    let (_, back) = authorize_answer(&mock, "openstation-test", &pkce.challenge);
    assert_eq!(param(&back, "error"), Some("access_denied"));
    assert_eq!(param(&back, "client_id"), None);
}

#[test]
fn a_huge_deadline_does_not_overflow() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let browser = MockBrowser::new();
    let run = sign_in_with(
        &PlainHttp,
        &oidc(&mock),
        &browser,
        Duration::MAX,
        &AtomicBool::new(false),
    );
    browser.wait_idle();
    assert!(record(&run).tokens.is_some());
}

#[test]
fn discovery_oidc_then_rfc8414_fallback() {
    let idle = AtomicBool::new(false);
    // The OpenID Connect address answers: it alone is asked.
    let mock = start_mock(MockConfig {
        issuer_path: "/realm".to_owned(),
        ..MockConfig::default()
    })
    .unwrap();
    let m = discovery::discover(&PlainHttp, &mock.issuer(), &idle).unwrap();
    assert_eq!(m.issuer, format!("{}/realm", mock.base));
    assert_eq!(m.token_endpoint, format!("{}/token", mock.base));
    let paths: Vec<String> = mock.requests().into_iter().map(|s| s.path).collect();
    assert_eq!(paths, ["/realm/.well-known/openid-configuration"]);

    // It answers 404: the RFC 8414 address, with the issuer's path after
    // the well-known part, is asked next; a whole sign-in works that way.
    let mock = start_mock(MockConfig {
        issuer_path: "/realm".to_owned(),
        oidc_discovery: false,
        ..MockConfig::default()
    })
    .unwrap();
    let m = discovery::discover(&PlainHttp, &mock.issuer(), &idle).unwrap();
    assert_eq!(m.authorization_endpoint, format!("{}/authorize", mock.base));
    let paths: Vec<String> = mock.requests().into_iter().map(|s| s.path).collect();
    assert_eq!(
        paths,
        [
            "/realm/.well-known/openid-configuration",
            "/.well-known/oauth-authorization-server/realm"
        ]
    );
    let browser = MockBrowser::new();
    let rec = record(&sign_in(&oidc(&mock), &browser));
    assert_eq!(rec.account.as_deref(), Some("test@example.invalid"));
}

#[test]
fn discovery_issuer_mismatch_refused() {
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::IssuerMismatch),
        ..MockConfig::default()
    })
    .unwrap();
    let browser = MockBrowser::new();
    let run = sign_in(&oidc(&mock), &browser);
    match run.result {
        Err(OAuthError::Discovery(why)) => {
            assert!(why.contains("someone-else"), "{why}");
            assert!(why.contains(&format!("not {}", mock.issuer())), "{why}");
        }
        other => panic!("expected a refused issuer, got {other:?}"),
    }
    // Stopped before the browser and the exchange.
    assert!(browser.visits().is_empty());
    assert!(requests_to(&mock, "/authorize").is_empty());
    assert!(requests_to(&mock, "/token").is_empty());
}

#[test]
fn no_s256_refused_absent_list_allowed() {
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::NoS256),
        ..MockConfig::default()
    })
    .unwrap();
    let browser = MockBrowser::new();
    let run = sign_in(&oidc(&mock), &browser);
    assert_eq!(
        run.result.unwrap_err(),
        OAuthError::Discovery("this server does not offer PKCE with S256".to_owned())
    );
    assert!(browser.visits().is_empty());

    // No list at all: S256 is sent anyway, and the sign-in works.
    let mock = start_mock(MockConfig {
        list_pkce_methods: false,
        ..MockConfig::default()
    })
    .unwrap();
    let rec = record(&sign_in(&oidc(&mock), &MockBrowser::new()));
    assert!(rec.tokens.is_some());
    assert_eq!(
        requests_to(&mock, "/authorize")[0].param("code_challenge_method"),
        Some("S256")
    );
}

#[test]
fn iss_param_checked_when_present_and_required_when_advertised() {
    for fail in [MockFail::WrongIss, MockFail::DropIss] {
        let mock = start_mock(MockConfig {
            iss_param: true,
            fail: Some(fail),
            ..MockConfig::default()
        })
        .unwrap();
        let browser = MockBrowser::new();
        let run = sign_in(&oidc(&mock), &browser);
        assert_eq!(
            run.result.unwrap_err(),
            OAuthError::IssuerMismatch,
            "{fail:?}"
        );
        assert!(requests_to(&mock, "/token").is_empty(), "{fail:?}");
        let last = browser.visits().pop().unwrap();
        assert_eq!(last.status, 400, "{fail:?}");
        assert!(last.body.contains("The sign-in did not work."), "{fail:?}");
    }
    // The server names itself correctly: accepted.
    let mock = start_mock(MockConfig {
        iss_param: true,
        ..MockConfig::default()
    })
    .unwrap();
    assert!(
        record(&sign_in(&oidc(&mock), &MockBrowser::new()))
            .tokens
            .is_some()
    );
    // A server that does not say it sends `iss`: no `iss`, accepted.
    let mock = start_mock(MockConfig {
        iss_param: false,
        ..MockConfig::default()
    })
    .unwrap();
    let browser = MockBrowser::new();
    assert!(record(&sign_in(&oidc(&mock), &browser)).tokens.is_some());
    assert!(!browser.visits()[1].url.contains("iss="));
}

#[test]
fn wrong_state_is_ignored_until_timeout() {
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::WrongState),
        ..MockConfig::default()
    })
    .unwrap();
    let browser = MockBrowser::new();
    let started = Instant::now();
    let run = sign_in_with(
        &PlainHttp,
        &oidc(&mock),
        &browser,
        Duration::from_millis(300),
        &AtomicBool::new(false),
    );
    browser.wait_idle();
    // Kept waiting until the deadline, then said why it did not work.
    assert_eq!(run.result.unwrap_err(), OAuthError::StateMismatch);
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(started.elapsed() < Duration::from_secs(3));
    let last = browser.visits().pop().unwrap();
    assert_eq!(last.status, 400);
    assert!(
        last.body
            .contains("This answer belongs to no running sign-in.")
    );
    assert!(requests_to(&mock, "/token").is_empty());
}

#[test]
fn access_denied_reports_denied() {
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::DenyConsent),
        ..MockConfig::default()
    })
    .unwrap();
    let browser = MockBrowser::new();
    let run = sign_in(&oidc(&mock), &browser);
    let e = run.result.unwrap_err();
    assert_eq!(e, OAuthError::Denied("The user declined".to_owned()));
    assert_eq!(
        e.to_string(),
        "The sign-in was refused on the sign-in page (The user declined)."
    );
    assert!(requests_to(&mock, "/token").is_empty());
    assert!(
        browser.visits()[1]
            .body
            .contains("The sign-in did not work.")
    );
}

#[test]
fn invalid_grant_on_exchange() {
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::InvalidGrantExchange),
        ..MockConfig::default()
    })
    .unwrap();
    let run = sign_in(&oidc(&mock), &MockBrowser::new());
    assert_eq!(
        run.result.unwrap_err(),
        OAuthError::InvalidGrant("The code is no longer valid".to_owned())
    );
    assert_eq!(requests_to(&mock, "/token").len(), 1);
    // A server that fails outright: its status, no body text kept.
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::Server500),
        ..MockConfig::default()
    })
    .unwrap();
    let run = sign_in(&oidc(&mock), &MockBrowser::new());
    assert!(matches!(
        run.result,
        Err(OAuthError::Server { status: 500, .. })
    ));
}

#[test]
fn cancel_stops_waiting_within_200ms() {
    // The sign-in page takes 5 s, so the sign-in is still waiting when
    // Stop comes.
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::SlowCallback(Duration::from_secs(5))),
        ..MockConfig::default()
    })
    .unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let set_at = Arc::new(Mutex::new(None));
    let (c, at) = (Arc::clone(&cancel), Arc::clone(&set_at));
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        *at.lock().unwrap() = Some(Instant::now());
        c.store(true, Ordering::Relaxed);
    });
    let run = sign_in_with(
        &PlainHttp,
        &oidc(&mock),
        &MockBrowser::new(),
        Duration::from_secs(60),
        &cancel,
    );
    let ended = Instant::now();
    stopper.join().unwrap();
    assert_eq!(run.result.unwrap_err(), OAuthError::Cancelled);
    let set = set_at.lock().unwrap().unwrap();
    let took = ended.duration_since(set);
    assert!(took < Duration::from_millis(200), "{took:?}");
    assert!(requests_to(&mock, "/token").is_empty());
}

#[test]
fn preferred_port_taken_falls_back() {
    let mock = start_mock(MockConfig::default()).unwrap();
    // Another program holds the preferred port.
    let holder = TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = holder.local_addr().unwrap().port();
    let mut o = oidc(&mock);
    o.redirect.preferred_port = taken;
    let rec = record(&sign_in(&o, &MockBrowser::new()));
    assert!(rec.tokens.is_some());
    let redirect = requests_to(&mock, "/authorize")[0]
        .param("redirect_uri")
        .unwrap()
        .to_owned();
    let port: u16 = redirect
        .trim_start_matches("http://127.0.0.1:")
        .trim_end_matches("/callback")
        .parse()
        .unwrap();
    assert_ne!(port, taken);
    drop(holder);

    // A free preferred port is the one used.
    let free = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mock = start_mock(MockConfig::default()).unwrap();
    let mut o = oidc(&mock);
    o.redirect.preferred_port = free;
    assert!(record(&sign_in(&o, &MockBrowser::new())).tokens.is_some());
    assert_eq!(
        requests_to(&mock, "/authorize")[0].param("redirect_uri"),
        Some(format!("http://127.0.0.1:{free}/callback").as_str())
    );
}

#[test]
fn favicon_request_gets_404_and_flow_continues() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let browser = MockBrowser::new().fetching_first("/favicon.ico");
    let rec = record(&sign_in(&oidc(&mock), &browser));
    assert!(rec.tokens.is_some());
    let visits = browser.visits();
    assert_eq!(visits.len(), 3, "{visits:?}");
    // The icon was asked for on the loopback address first, and refused.
    assert!(visits[1].url.ends_with("/favicon.ico"));
    assert!(visits[1].url.starts_with("http://127.0.0.1:"));
    assert_eq!(visits[1].status, 404);
    assert_eq!(visits[2].status, 200);
}

#[test]
fn empty_path_accepts_root() {
    // Endpoints given one by one, a `localhost` redirect without a path
    // (the form Microsoft Entra ID's desktop registrations use).
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = OAuth {
        endpoints: Endpoints::Fixed {
            authorize: format!("{}/authorize", mock.base),
            token: format!("{}/token", mock.base),
            device: None,
            revoke: None,
            issuer: Some(mock.issuer()),
            jwks: None,
            iss_param: false,
        },
        redirect: Redirect {
            host: LoopHost::Localhost,
            path: String::new(),
            preferred_port: 0,
        },
        ..oidc(&mock)
    };
    let browser = MockBrowser::new();
    let run = sign_in(&o, &browser);
    let rec = record(&run);
    assert_eq!(rec.account.as_deref(), Some("test@example.invalid"));
    // No settings were read.
    assert!(!run.steps.contains(&Step::Discovering));
    let redirect = requests_to(&mock, "/authorize")[0]
        .param("redirect_uri")
        .unwrap()
        .to_owned();
    assert!(redirect.starts_with("http://localhost:"), "{redirect}");
    assert!(
        !redirect.trim_start_matches("http://").contains('/'),
        "{redirect}"
    );
    assert_eq!(
        requests_to(&mock, "/token")[0].param("redirect_uri"),
        Some(redirect.as_str())
    );
    // The answer came to `/` with the code in the query.
    let last = browser.visits().pop().unwrap();
    assert!(
        last.url.starts_with(&format!("{redirect}?")),
        "{}",
        last.url
    );
    assert_eq!(last.status, 200);
}

#[test]
fn opener_refuses_non_http_urls() {
    for url in [
        "file:///C:/Windows/System32/calc.exe",
        "javascript:alert(1)",
        "http://example.com/authorize",
        "http://127.0.0.1@evil.example/",
        "calc.exe",
    ] {
        assert!(SystemBrowser.open(url).is_err(), "{url}");
        assert!(MockBrowser::new().open(url).is_err(), "{url}");
    }
    // A browser that does not open: the step carries the address to open
    // by hand, and the sign-in keeps waiting (here until its deadline).
    let mock = start_mock(MockConfig::default()).unwrap();
    let run = sign_in_with(
        &PlainHttp,
        &oidc(&mock),
        &MockBrowser::refusing(),
        Duration::from_millis(300),
        &AtomicBool::new(false),
    );
    assert_eq!(run.result.unwrap_err(), OAuthError::TimedOut);
    let (url, failed) = run
        .steps
        .iter()
        .find_map(|s| match s {
            Step::BrowserOpened { url, failed, .. } => Some((url.clone(), failed.clone())),
            _ => None,
        })
        .unwrap();
    assert!(url.starts_with(&format!("{}/authorize?", mock.base)));
    assert_eq!(
        failed.as_deref(),
        Some("the stand-in browser does not open")
    );
}

/// The same sign-in through the system's own transport (WinHTTP on
/// Windows, curl elsewhere) and, on Windows, through curl as well
/// (System32's curl.exe). Elsewhere a missing curl leaves nothing to test.
#[test]
fn auth_code_through_system_transport() {
    let mut transports: Vec<(&str, Box<dyn Transport>)> = vec![("system", http::system())];
    if cfg!(windows) {
        transports.push(("curl", Box::new(ai_core::curl::Curl::system())));
    } else if !ai_core::curl::Curl::system().available() {
        return;
    }
    for (name, transport) in transports {
        let mock = start_mock(MockConfig::default()).unwrap();
        let browser = MockBrowser::new();
        let run = sign_in_with(
            transport.as_ref(),
            &oidc(&mock),
            &browser,
            Duration::from_secs(10),
            &AtomicBool::new(false),
        );
        browser.wait_idle();
        let rec = record(&run);
        assert!(
            rec.tokens.unwrap().access_token.starts_with("mock-at-"),
            "{name}"
        );
        assert_eq!(
            rec.account.as_deref(),
            Some("test@example.invalid"),
            "{name}"
        );
        assert_eq!(requests_to(&mock, "/token").len(), 1, "{name}");
    }
}

// The sign-in with a code (RFC 8628).

/// A Microsoft Entra ID provider whose endpoints are the mock's, given one
/// by one, with the sign-in with a code offered.
fn entra_device(mock: &MockAuth) -> OAuth {
    OAuth {
        profile: Profile::Entra {
            tenant: "organizations".to_owned(),
        },
        endpoints: Endpoints::Fixed {
            authorize: format!("{}/authorize", mock.base),
            token: format!("{}/token", mock.base),
            device: Some(format!("{}/device", mock.base)),
            revoke: None,
            issuer: Some(mock.issuer()),
            jwks: None,
            iss_param: false,
        },
        redirect: Redirect {
            host: LoopHost::Localhost,
            path: String::new(),
            preferred_port: 0,
        },
        device: true,
        ..oidc(mock)
    }
}

/// Run a sign-in with a code.
fn device_run(o: &OAuth, opts: &DeviceOpts, cancel: &AtomicBool) -> Run {
    let mut steps = Vec::new();
    let cx = Ctx {
        transport: &PlainHttp,
        now: unix_now(),
        cancel,
    };
    let result = sign_in_device(&cx, o, opts, &mut |s| steps.push(s));
    Run { result, steps }
}

/// The device-code polls the mock received.
fn polls(mock: &MockAuth) -> Vec<Seen> {
    requests_to(mock, "/token")
        .into_iter()
        .filter(|s| s.param("grant_type") == Some(DEVICE_GRANT))
        .collect()
}

#[test]
fn device_pending_then_tokens() {
    let mock = start_mock(MockConfig {
        device_pending: 2,
        ..MockConfig::default()
    })
    .unwrap();
    // Settings read from the issuer: the device endpoint comes from them.
    let o = oidc(&mock);
    let run = device_run(&o, &DeviceOpts::default(), &AtomicBool::new(false));
    let rec = record(&run);
    let tokens = rec.tokens.as_ref().unwrap();
    assert!(tokens.access_token.starts_with("mock-at-"));
    assert!(tokens.refresh_token.is_some());
    assert_eq!(rec.account.as_deref(), Some("test@example.invalid"));
    assert_eq!(rec.subject.as_deref(), Some("mock-user-1"));

    // What was asked for: the client and the scope, no secret, no PKCE.
    let asked = requests_to(&mock, "/device");
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].form,
        [
            ("client_id".to_owned(), "openstation-test".to_owned()),
            ("scope".to_owned(), "openid offline_access".to_owned()),
        ]
    );
    // Two answers `authorization_pending`, then the tokens: three polls,
    // each with the grant type, the same device code and the client.
    let polled = polls(&mock);
    assert_eq!(polled.len(), 3);
    let code = polled[0].param("device_code").unwrap();
    assert!(code.starts_with("mock-dc-"));
    for p in &polled {
        assert_eq!(p.param("device_code"), Some(code));
        assert_eq!(p.param("client_id"), Some("openstation-test"));
        assert!(p.param("client_secret").is_none());
        assert_eq!(p.form.len(), 3, "{:?}", p.form);
    }
    // No browser and no code exchange.
    assert!(requests_to(&mock, "/authorize").is_empty());

    // The steps: settings, the code to show once, then the countdown.
    assert_eq!(run.steps.first(), Some(&Step::Discovering));
    let page = format!("{}/device-page", mock.base);
    let shown: Vec<&Step> = run
        .steps
        .iter()
        .filter(|s| matches!(s, Step::Device { .. }))
        .collect();
    assert_eq!(
        shown,
        [&Step::Device {
            user_code: MOCK_USER_CODE.to_owned(),
            verification_uri: page.clone(),
            complete: Some(format!("{page}?user_code={MOCK_USER_CODE}")),
            message: Some(format!(
                "To sign in, open {page} and enter the code {MOCK_USER_CODE}."
            )),
            expires_in: 900,
        }]
    );
    let device_at = run
        .steps
        .iter()
        .position(|s| matches!(s, Step::Device { .. }))
        .unwrap();
    assert!(
        run.steps[device_at + 1..]
            .iter()
            .all(|s| matches!(s, Step::Polling { left_s } if *left_s <= 900))
    );
    assert!(run.steps.len() > device_at + 1, "{:?}", run.steps);
}

#[test]
fn device_slow_down_adds_step() {
    // The gap between two polls the mock saw: at least the wait the flow
    // paused for before the later one (it pauses after the earlier answer).
    let gap = |at: &[Instant], later: usize| at[later].duration_since(at[later - 1]);
    let step = Duration::from_millis(60);

    // A wait to start from (the mock asks for interval 0, so the shortest
    // wait sets it): after `slow_down` every later wait is that wait plus
    // the step ("increased by 5 seconds for this and all subsequent
    // requests"), not the step alone.
    let start = Duration::from_millis(60);
    let mock = start_mock(MockConfig {
        device_pending: 3,
        device_slow_down_on: vec![1],
        ..MockConfig::default()
    })
    .unwrap();
    let opts = DeviceOpts {
        slow_down_step: step,
        min_interval: start,
    };
    let run = device_run(&entra_device(&mock), &opts, &AtomicBool::new(false));
    assert!(record(&run).tokens.is_some());
    // Poll 0 pending, 1 slow_down, 2 pending, 3 the tokens.
    let at: Vec<Instant> = polls(&mock).iter().map(|s| s.at).collect();
    assert_eq!(at.len(), 4);
    assert!(gap(&at, 1) >= start, "gap before poll 1: {:?}", gap(&at, 1));
    for later in [2, 3] {
        let g = gap(&at, later);
        assert!(g >= start + step, "gap before poll {later}: {g:?}");
    }

    // Two `slow_down` answers add up: from no wait to one step, then two.
    let mock = start_mock(MockConfig {
        device_pending: 3,
        device_slow_down_on: vec![0, 1],
        ..MockConfig::default()
    })
    .unwrap();
    let opts = DeviceOpts {
        slow_down_step: step,
        min_interval: Duration::ZERO,
    };
    let run = device_run(&entra_device(&mock), &opts, &AtomicBool::new(false));
    assert!(record(&run).tokens.is_some());
    // Poll 0 slow_down, 1 slow_down, 2 pending, 3 the tokens.
    let at: Vec<Instant> = polls(&mock).iter().map(|s| s.at).collect();
    assert_eq!(at.len(), 4);
    assert!(gap(&at, 1) >= step, "gap before poll 1: {:?}", gap(&at, 1));
    for later in [2, 3] {
        let g = gap(&at, later);
        assert!(g >= step * 2, "gap before poll {later}: {g:?}");
    }
}

#[test]
fn device_default_interval_is_5s_when_absent() {
    // RFC 8628 §3.2: "If no value is provided, clients MUST use 5 as the
    // default." Computed, not slept.
    let default = DeviceOpts::default();
    assert_eq!(device_wait(None, &default), Duration::from_secs(5));
    assert_eq!(device_wait(Some(9), &default), Duration::from_secs(9));
    // §3.5: `slow_down` adds 5 seconds.
    assert_eq!(default.slow_down_step, Duration::from_secs(5));
}

#[test]
fn device_expired() {
    // The server says the code ran out: stop at the first poll.
    let mock = start_mock(MockConfig {
        device_pending: 5,
        fail: Some(MockFail::DeviceExpired),
        ..MockConfig::default()
    })
    .unwrap();
    let run = device_run(
        &entra_device(&mock),
        &DeviceOpts::default(),
        &AtomicBool::new(false),
    );
    assert_eq!(run.result.unwrap_err(), OAuthError::Expired);
    assert_eq!(polls(&mock).len(), 1);

    // The code's lifetime is over before the first poll (`expires_in`
    // 0): expired, without a poll.
    let mock = start_mock(MockConfig {
        device_expires_in: 0,
        ..MockConfig::default()
    })
    .unwrap();
    let run = device_run(
        &entra_device(&mock),
        &DeviceOpts::default(),
        &AtomicBool::new(false),
    );
    let e = run.result.unwrap_err();
    assert_eq!(e, OAuthError::Expired);
    assert!(polls(&mock).is_empty());
    assert!(
        e.what_to_do("work", &entra_device(&mock))
            .contains("ai.provider.signin id=work")
    );
}

#[test]
fn device_denied_and_entra_declined() {
    // RFC 8628's `access_denied` on a generic server, Microsoft Entra ID's
    // `authorization_declined` on an Entra provider.
    for (fail, entra) in [
        (MockFail::DeviceDenied, false),
        (MockFail::DeviceDeclined, true),
    ] {
        let mock = start_mock(MockConfig {
            device_pending: 5,
            fail: Some(fail),
            ..MockConfig::default()
        })
        .unwrap();
        let provider = if entra {
            entra_device(&mock)
        } else {
            oidc(&mock)
        };
        let run = device_run(&provider, &DeviceOpts::default(), &AtomicBool::new(false));
        assert_eq!(
            run.result.unwrap_err(),
            OAuthError::Denied("The user declined".to_owned()),
            "{fail:?}"
        );
        assert_eq!(polls(&mock).len(), 1, "{fail:?}");
    }
}

#[test]
fn device_cancel() {
    // A long wait between polls: Stop ends it within one 50 ms step, and
    // no poll was sent.
    let mock = start_mock(MockConfig {
        device_pending: u32::MAX,
        ..MockConfig::default()
    })
    .unwrap();
    for (min_interval, polled) in [
        (Duration::from_secs(60), false),
        (Duration::from_millis(10), true),
    ] {
        let before = polls(&mock).len();
        let cancel = Arc::new(AtomicBool::new(false));
        let set_at = Arc::new(Mutex::new(None));
        let (c, at) = (Arc::clone(&cancel), Arc::clone(&set_at));
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            *at.lock().unwrap() = Some(Instant::now());
            c.store(true, Ordering::Relaxed);
        });
        let opts = DeviceOpts {
            min_interval,
            ..DeviceOpts::default()
        };
        let run = device_run(&entra_device(&mock), &opts, &cancel);
        let ended = Instant::now();
        stopper.join().unwrap();
        assert_eq!(run.result.unwrap_err(), OAuthError::Cancelled);
        let took = ended.duration_since(set_at.lock().unwrap().unwrap());
        assert!(
            took < Duration::from_millis(200),
            "{min_interval:?}: {took:?}"
        );
        // While polling every 10 ms the pending answers were followed by
        // more polls; with a minute's wait none was sent.
        let sent = polls(&mock).len() - before;
        assert_eq!(sent > 0, polled, "{min_interval:?}: {sent} polls");
        // The code was shown before the wait.
        assert!(run.steps.iter().any(|s| matches!(s, Step::Device { .. })));
    }
}

#[test]
fn device_unknown_error_stops() {
    // Microsoft Entra ID's `bad_verification_code`: any other code stops
    // polling (RFC 8628 §3.5), with the server's words.
    let mock = start_mock(MockConfig {
        device_pending: 5,
        fail: Some(MockFail::DeviceBadCode),
        ..MockConfig::default()
    })
    .unwrap();
    let run = device_run(
        &entra_device(&mock),
        &DeviceOpts::default(),
        &AtomicBool::new(false),
    );
    let e = run.result.unwrap_err();
    assert_eq!(
        e,
        OAuthError::Server {
            status: 400,
            error: Some("bad_verification_code".to_owned()),
            description: Some("The code is not known".to_owned()),
        }
    );
    assert_eq!(polls(&mock).len(), 1);
    // A token endpoint that fails outright stops too, after one poll.
    let mock = start_mock(MockConfig {
        device_pending: 5,
        fail: Some(MockFail::Server500),
        ..MockConfig::default()
    })
    .unwrap();
    let run = device_run(
        &entra_device(&mock),
        &DeviceOpts::default(),
        &AtomicBool::new(false),
    );
    assert!(matches!(
        run.result,
        Err(OAuthError::Server { status: 500, .. })
    ));
    assert_eq!(requests_to(&mock, "/token").len(), 1);
}

#[test]
fn device_answers_without_a_complete_address_and_refusals_of_the_client() {
    // Microsoft Entra ID sends no `verification_uri_complete`.
    let mock = start_mock(MockConfig {
        device_complete: false,
        ..MockConfig::default()
    })
    .unwrap();
    let run = device_run(
        &entra_device(&mock),
        &DeviceOpts::default(),
        &AtomicBool::new(false),
    );
    assert!(record(&run).tokens.is_some());
    assert!(
        run.steps
            .iter()
            .any(|s| matches!(s, Step::Device { complete: None, .. }))
    );
    // An application the server does not know is refused at the device
    // endpoint, before any code is shown.
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = OAuth {
        client_id: "unknown-app".to_owned(),
        ..entra_device(&mock)
    };
    let run = device_run(&o, &DeviceOpts::default(), &AtomicBool::new(false));
    assert_eq!(
        run.result.unwrap_err(),
        OAuthError::InvalidClient("Unknown client_id".to_owned())
    );
    assert!(!run.steps.iter().any(|s| matches!(s, Step::Device { .. })));
    assert!(polls(&mock).is_empty());
}

/// The identity token of a browser sign-in on `mock`.
fn id_token_from(mock: &MockAuth) -> String {
    let browser = MockBrowser::new();
    let rec = record(&sign_in(&oidc(mock), &browser));
    rec.tokens.unwrap().id_token.unwrap()
}

/// The header of a token, as JSON text.
fn header_of(id_token: &str) -> String {
    // Read the way a stranger would: straight from the shared `codec`
    // crate, whose base64url is pinned by RFC 4648's vectors in its own
    // tests, not through the sign-in code under test.
    let part = id_token.split('.').next().unwrap();
    let out = codec::base64::decode_url(part)
        .unwrap_or_else(|| panic!("the token's header is not base64url: {part}"));
    String::from_utf8(out).unwrap()
}

fn refused_token(result: Result<(), OAuthError>) -> String {
    match result {
        Err(OAuthError::IdToken(why)) => why,
        other => panic!("expected a refused token, got {other:?}"),
    }
}

#[test]
fn mock_signed_token_verifies() {
    let idle = AtomicBool::new(false);

    // The mock signs its identity tokens with RS256 and names its key; its
    // settings say where the keys are.
    let mock = start_mock(MockConfig::default()).unwrap();
    let id_token = id_token_from(&mock);
    let header: serde_json::Value = serde_json::from_str(&header_of(&id_token)).unwrap();
    assert_eq!(header["alg"], "RS256");
    assert_eq!(header["kid"], MOCK_KEY_ID);
    let settings = discovery::discover(&PlainHttp, &mock.issuer(), &idle).unwrap();
    assert_eq!(settings.jwks_uri, Some(mock.jwks_uri()));
    assert_eq!(mock.jwks_uri(), format!("{}/jwks.json", mock.base));

    // The signature checks against the keys the mock publishes, asked for
    // once, as JSON, with nothing of the token in the request.
    assert!(requests_to(&mock, "/jwks.json").is_empty());
    jwt::verify_signature(&PlainHttp, &mock.jwks_uri(), &id_token, &idle).unwrap();
    let asked = requests_to(&mock, "/jwks.json");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].method, "GET");
    assert!(asked[0].query.is_empty() && asked[0].form.is_empty());
    assert!(
        asked[0]
            .headers
            .iter()
            .any(|(k, v)| k == "Accept" && v == "application/json")
    );
    assert!(!asked[0].headers.iter().any(|(k, _)| k == "Authorization"));
    // The same check on the key set as text.
    let (head, keys) = http::fetch(
        &PlainHttp,
        &ai_core::oauth::request::get(&mock.jwks_uri()),
        &idle,
    )
    .unwrap();
    assert_eq!(head.status, 200);
    jwt::verify_rs256(&id_token, &keys).unwrap();
    let set: serde_json::Value = serde_json::from_slice(&keys).unwrap();
    assert_eq!(set["keys"].as_array().unwrap().len(), 1);
    assert_eq!(set["keys"][0]["kty"], "RSA");
    assert_eq!(set["keys"][0]["kid"], MOCK_KEY_ID);
    assert_eq!(set["keys"][0]["e"], "AQAB");
    // Only the public part is published.
    assert!(set["keys"][0].get("d").is_none());

    // A token changed after it was signed: the claims still pass their
    // checks (a provider that does not ask for the signature signs in as
    // the intruder), and the signature check is what refuses it. One
    // request: a signature that is not valid is not asked about twice.
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::BadSignature),
        ..MockConfig::default()
    })
    .unwrap();
    let browser = MockBrowser::new();
    let rec = record(&sign_in(&oidc(&mock), &browser));
    assert_eq!(rec.account.as_deref(), Some(MOCK_INTRUDER));
    let changed = rec.tokens.unwrap().id_token.unwrap();
    assert_eq!(
        refused_token(jwt::verify_signature(
            &PlainHttp,
            &mock.jwks_uri(),
            &changed,
            &idle
        )),
        format!("its signature is not valid for the server's key \"{MOCK_KEY_ID}\"")
    );
    assert_eq!(requests_to(&mock, "/jwks.json").len(), 1);
    // The good token of the first mock still passes here (the same key):
    // the refusal is the changed token's.
    jwt::verify_signature(&PlainHttp, &mock.jwks_uri(), &id_token, &idle).unwrap();

    // A mock told not to sign: the token says so, and is refused before
    // any key is asked for.
    let mock = start_mock(MockConfig {
        sign_id_token: false,
        ..MockConfig::default()
    })
    .unwrap();
    let unsigned = id_token_from(&mock);
    assert!(header_of(&unsigned).contains(r#""alg":"none""#));
    assert!(unsigned.ends_with('.'));
    assert_eq!(
        refused_token(jwt::verify_signature(
            &PlainHttp,
            &mock.jwks_uri(),
            &unsigned,
            &idle
        )),
        "it is not signed (alg none), and this provider's tokens have to be signed with RS256"
    );
    assert!(requests_to(&mock, "/jwks.json").is_empty());

    // Keys that are not there: said with the status and the host.
    assert_eq!(
        refused_token(jwt::verify_signature(
            &PlainHttp,
            &format!("{}/no-keys.json", mock.base),
            &id_token,
            &idle
        )),
        "the server's signing keys could not be read (HTTP 404 from 127.0.0.1)"
    );
}

#[test]
fn wrong_kid_refetches_once() {
    let idle = AtomicBool::new(false);
    let no_cache = |seen: &Seen| {
        seen.headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("Cache-Control") && v == "no-cache")
    };

    // The server changed its keys: the first answer still names the key
    // the old way. The keys are asked for once more, past the caches, and
    // the token passes.
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::StaleKeys),
        ..MockConfig::default()
    })
    .unwrap();
    let id_token = id_token_from(&mock);
    jwt::verify_signature(&PlainHttp, &mock.jwks_uri(), &id_token, &idle).unwrap();
    let asked = requests_to(&mock, "/jwks.json");
    assert_eq!(asked.len(), 2);
    assert!(!no_cache(&asked[0]));
    assert!(no_cache(&asked[1]));

    // A token that names a key the server never publishes (here: the token
    // of a server whose key has another name): asked twice, never a third
    // time, and the refusal names the key.
    let elsewhere = start_mock(MockConfig {
        key_id: "another-name".to_owned(),
        ..MockConfig::default()
    })
    .unwrap();
    assert_eq!(
        refused_token(jwt::verify_signature(
            &PlainHttp,
            &elsewhere.jwks_uri(),
            &id_token,
            &idle
        )),
        format!("the server's key set has no key named \"{MOCK_KEY_ID}\"")
    );
    let asked = requests_to(&elsewhere, "/jwks.json");
    assert_eq!(asked.len(), 2);
    assert!(!no_cache(&asked[0]));
    assert!(no_cache(&asked[1]));
    // That server's own token names its key and passes with one request
    // more.
    let own = id_token_from(&elsewhere);
    assert!(header_of(&own).contains(r#""kid":"another-name""#));
    jwt::verify_signature(&PlainHttp, &elsewhere.jwks_uri(), &own, &idle).unwrap();
    assert_eq!(requests_to(&elsewhere, "/jwks.json").len(), 3);

    // A key the keys do hold costs one request (the mock without the
    // stale first answer).
    let mock = start_mock(MockConfig::default()).unwrap();
    jwt::verify_signature(&PlainHttp, &mock.jwks_uri(), &id_token, &idle).unwrap();
    assert_eq!(requests_to(&mock, "/jwks.json").len(), 1);

    // Stopped by the user: nothing is asked.
    let stopped = AtomicBool::new(true);
    assert_eq!(
        jwt::verify_signature(&PlainHttp, &mock.jwks_uri(), &id_token, &stopped),
        Err(OAuthError::Cancelled)
    );
    assert_eq!(requests_to(&mock, "/jwks.json").len(), 1);
}
