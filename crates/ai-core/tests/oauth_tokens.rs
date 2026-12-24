//! OAuth tokens in use: kept in the credential store, renewed before they
//! run out inside the sign-in step, renewed once when several chats or
//! several OpenStation programs need them at the same moment, renewed once
//! more after a refusal, and the sign-out. Against the mock sign-in server
//! on this computer, with the store in memory: no internet, no real
//! credential store. Every token lifetime is compared with a fixed time
//! handed to the sign-in step, never with this computer's clock; where the
//! chat client reads the clock itself, the tokens are made to last for
//! centuries, so the clock cannot decide anything.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::auth::{self, AuthCtx, MapEnv, SignInError};
use ai_core::http::{HttpRequest, Transport, Unavailable};
use ai_core::oauth::mock::{MOCK_ANSWER, MockAuth, MockConfig, MockFail, PlainHttp, Seen};
use ai_core::oauth::{
    Ctx, DeviceOpts, Endpoints, LoopHost, OAuth, OAuthError, Profile, Record, Redirect, SignedIn,
    SignedOut, cache, sign_in_device, store,
};
use ai_core::secrets::{Helpers, MemoryStore, SecretStore, key_name};
use ai_core::{Auth, ChatRequest, Client, Event, KeyPlace, Kind, Message, Provider, TurnError};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Barrier, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// The time every sign-in in these tests happens (unix seconds; any fixed
/// value would do).
const NOW: u64 = 1_900_000_000;

/// The provider id of most tests.
const ID: &str = "work";

/// A token lifetime that outlasts any clock this test can meet (about 317
/// years), for the tests whose chat client reads the clock itself.
const CENTURIES: u64 = 10_000_000_000;

/// Start the mock sign-in server. Sign-ins and chats are allowed in this
/// test process (for the network guard, "Use the assistant" is on), so
/// every test that talks to the mock starts it through here first; nothing
/// goes beyond this computer.
fn start_mock(config: MockConfig) -> Result<MockAuth, String> {
    netguard::allow(|p| p.assistant = true);
    MockAuth::start(config)
}

/// A provider of the mock: its endpoints given one by one, a code sign-in,
/// no `openid` (so no identity token, and no clock in its checks).
fn oauth(mock: &MockAuth) -> OAuth {
    OAuth {
        profile: Profile::Oidc,
        client_id: "openstation-test".to_owned(),
        scopes: vec!["offline_access".to_owned()],
        resource: None,
        endpoints: Endpoints::Fixed {
            authorize: format!("{}/authorize", mock.base),
            token: format!("{}/token", mock.base),
            device: Some(format!("{}/device", mock.base)),
            revoke: Some(format!("{}/revoke", mock.base)),
            issuer: Some(mock.issuer()),
            jwks: None,
            iss_param: false,
        },
        redirect: Redirect {
            host: LoopHost::Ip4,
            path: "/callback".to_owned(),
            preferred_port: 0,
        },
        place: KeyPlace::Bearer,
        device: true,
    }
}

/// A sign-in with a code at `now`, through the mock.
fn sign_in(o: &OAuth, now: u64) -> Record {
    let cancel = AtomicBool::new(false);
    let cx = Ctx {
        transport: &PlainHttp,
        now,
        cancel: &cancel,
    };
    match sign_in_device(&cx, o, &DeviceOpts::default(), &mut |_| {}) {
        Ok(SignedIn::Tokens(rec)) => *rec,
        other => panic!("expected tokens, got {other:?}"),
    }
}

/// A store holding a fresh sign-in of `ID` made at `now`, and the record.
fn signed_in(o: &OAuth, now: u64) -> (MemoryStore, Record) {
    let s = MemoryStore::default();
    let rec = sign_in(o, now);
    store::save(&s, ID, &rec).unwrap();
    (s, rec)
}

/// A chat provider at the mock (Chat Completions), signed in with `o`.
fn provider(mock: &MockAuth, o: OAuth) -> Provider {
    let mut p = ai_core::providers::presets()
        .into_iter()
        .find(|p| p.provider.kind == Kind::OpenAiChat)
        .unwrap()
        .provider;
    p.id = ID.to_owned();
    p.base_url = format!("{}/v1", mock.base);
    p.model = "mock-model".to_owned();
    p.auth = Auth::OAuth(Box::new(o));
    p
}

/// What the sign-in step puts on a request at `now`: the bearer token.
fn bearer_at(
    p: &Provider,
    s: &dyn SecretStore,
    helpers: &Helpers,
    t: &dyn Transport,
    now: u64,
    cancel: &AtomicBool,
) -> Result<String, SignInError> {
    let env = MapEnv::empty();
    let cx = AuthCtx {
        secrets: s,
        helpers,
        transport: t,
        env: &env,
        now,
        cancel,
    };
    let mut req = HttpRequest::post_json(
        "http://127.0.0.1:1/v1/chat/completions",
        &serde_json::json!({}),
    );
    auth::apply(p, &mut req, &cx)?;
    let value = req
        .headers
        .iter()
        .find(|(k, _)| k == "Authorization")
        .map(|(_, v)| v.clone())
        .unwrap();
    Ok(value.strip_prefix("Bearer ").unwrap().to_owned())
}

fn bearer(
    p: &Provider,
    s: &dyn SecretStore,
    helpers: &Helpers,
    now: u64,
) -> Result<String, SignInError> {
    bearer_at(p, s, helpers, &PlainHttp, now, &AtomicBool::new(false))
}

fn kept_tokens(s: &dyn SecretStore) -> Option<ai_core::oauth::TokenSet> {
    store::load(s, ID).unwrap().and_then(|r| r.tokens)
}

fn renewals(mock: &MockAuth) -> Vec<Seen> {
    mock.requests()
        .into_iter()
        .filter(|s| s.path == "/token" && s.param("grant_type") == Some("refresh_token"))
        .collect()
}

/// A folder of its own under the system's temporary folder, removed at
/// the end.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("openstation-oauth-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn files(&self) -> Vec<String> {
        std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn refresh_before_expiry_inside_apply() {
    let mock = start_mock(MockConfig {
        access_ttl: 3600,
        ..MockConfig::default()
    })
    .unwrap();
    let o = oauth(&mock);
    let (s, rec) = signed_in(&o, NOW);
    let first = rec.tokens.as_ref().unwrap();
    assert_eq!(first.expires_at, Some(NOW + 3600));
    let p = provider(&mock, o);
    let helpers = Helpers::default();

    // Early in its life: the kept token, nothing renewed.
    assert_eq!(
        bearer(&p, &s, &helpers, NOW + 10).unwrap(),
        first.access_token
    );
    assert_eq!(mock.refresh_count(), 0);
    // Five minutes before the end (an hour's margin is 300 s): still not.
    assert_eq!(
        bearer(&p, &s, &helpers, NOW + 3600 - 301).unwrap(),
        first.access_token
    );
    assert_eq!(mock.refresh_count(), 0);
    // 30 s before the end: renewed once, and the new token is used.
    let renewed = bearer(&p, &s, &helpers, NOW + 3600 - 30).unwrap();
    assert_ne!(renewed, first.access_token);
    assert!(renewed.starts_with("mock-at-"));
    assert_eq!(mock.refresh_count(), 1);
    // The next turn at the same moment uses it without renewing again.
    assert_eq!(bearer(&p, &s, &helpers, NOW + 3600 - 30).unwrap(), renewed);
    assert_eq!(mock.refresh_count(), 1);
    // It is kept, with its own lifetime from the moment of the renewal.
    let kept = kept_tokens(&s).unwrap();
    assert_eq!(kept.access_token, renewed);
    assert_eq!(kept.saved_at, NOW + 3600 - 30);
    assert_eq!(kept.expires_at, Some(NOW + 3600 - 30 + 3600));
    // What the renewal sent (RFC 6749 §6): the grant, the refresh token and
    // the client id; no scope (a generic server keeps the grant's), no
    // client secret.
    let r = &renewals(&mock)[0];
    assert_eq!(r.param("refresh_token"), first.refresh_token.as_deref());
    assert_eq!(r.param("client_id"), Some("openstation-test"));
    assert_eq!(r.param("scope"), None);
    assert_eq!(r.param("client_secret"), None);
    // The sign-in step itself sends no chat request.
    assert!(!mock.requests().iter().any(|s| s.path.starts_with("/v1/")));
}

#[test]
fn rotated_refresh_token_replaces_old() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = oauth(&mock);
    let (s, rec) = signed_in(&o, NOW);
    let p = provider(&mock, o.clone());
    let helpers = Helpers::default();
    bearer(&p, &s, &helpers, NOW + 3600).unwrap();
    let kept = kept_tokens(&s).unwrap();
    let old = rec.tokens.as_ref().unwrap().refresh_token.clone().unwrap();
    let new = kept.refresh_token.clone().unwrap();
    assert_ne!(new, old, "the answer's refresh token replaced the old one");
    // The old one is refused from now on; the kept one works.
    let cancel = AtomicBool::new(false);
    let cx = Ctx {
        transport: &PlainHttp,
        now: NOW + 3600,
        cancel: &cancel,
    };
    assert!(matches!(
        ai_core::oauth::refresh(&cx, &o, &rec),
        Err(OAuthError::InvalidGrant(_))
    ));
    let again = ai_core::oauth::refresh(&cx, &o, &store::load(&s, ID).unwrap().unwrap()).unwrap();
    assert_ne!(again.refresh_token.as_deref(), Some(new.as_str()));

    // A server that keeps its refresh tokens sends none back: the kept one
    // stays.
    let mock = start_mock(MockConfig {
        rotate_refresh: false,
        ..MockConfig::default()
    })
    .unwrap();
    let o = oauth(&mock);
    let (s, rec) = signed_in(&o, NOW);
    let p = provider(&mock, o);
    let helpers = Helpers::default();
    let renewed = bearer(&p, &s, &helpers, NOW + 3600).unwrap();
    assert_ne!(renewed, rec.tokens.as_ref().unwrap().access_token);
    assert_eq!(
        kept_tokens(&s).unwrap().refresh_token,
        rec.tokens.as_ref().unwrap().refresh_token
    );
    assert_eq!(mock.refresh_count(), 1);
}

#[test]
fn reused_refresh_token_ends_sign_in() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = oauth(&mock);
    let mut rec = sign_in(&o, NOW);
    rec.client_id = Some("openstation-test".to_owned());
    rec.account = Some("test@example.invalid".to_owned());
    // Two stores hold the same sign-in; the first renews it, so its
    // refresh token is spent when the second tries.
    let (a, b) = (MemoryStore::default(), MemoryStore::default());
    store::save(&a, ID, &rec).unwrap();
    store::save(&b, ID, &rec).unwrap();
    let p = provider(&mock, o);
    bearer(&p, &a, &Helpers::default(), NOW + 3600).unwrap();
    let helpers = Helpers::default();
    let e = bearer(&p, &b, &helpers, NOW + 3600).unwrap_err();
    assert_eq!(
        e,
        SignInError::Expired {
            what: format!("The sign-in to {ID} has ended and could not be renewed"),
            fix: format!(
                "Sign in again (Preferences, AI providers, Sign in, or ai.provider.signin id={ID})"
            ),
        }
    );
    assert_eq!(mock.refresh_count(), 2);
    // The ended sign-in's tokens are gone; the client id and the account
    // stay.
    let kept = store::load(&b, ID).unwrap().unwrap();
    assert_eq!(kept.tokens, None);
    assert_eq!(kept.client_id.as_deref(), Some("openstation-test"));
    assert_eq!(kept.account.as_deref(), Some("test@example.invalid"));
    // The next turn says how to sign in, and asks the server nothing.
    let e = bearer(&p, &b, &helpers, NOW + 3600).unwrap_err();
    assert!(
        matches!(&e, SignInError::Missing(m) if m.contains("ai.provider.signin id=work")),
        "{e}"
    );
    assert_eq!(mock.refresh_count(), 2);
}

#[test]
fn not_signed_in_says_how_to_sign_in() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let p = provider(&mock, oauth(&mock));
    let e = bearer(&p, &MemoryStore::default(), &Helpers::default(), NOW).unwrap_err();
    assert_eq!(
        e,
        SignInError::Missing(
            "not signed in to work: Preferences, AI providers, Sign in (or ai.provider.signin \
             id=work)"
                .to_owned()
        )
    );
    assert!(mock.requests().is_empty());
}

#[test]
fn renewal_failure_uses_a_token_still_valid() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = oauth(&mock);
    let (s, rec) = signed_in(&o, NOW);
    let p = provider(&mock, o);
    let helpers = Helpers::default();
    let idle = AtomicBool::new(false);
    let first = rec.tokens.unwrap().access_token;
    // Due, but the server cannot be reached: the token has 30 s left and
    // is used.
    assert_eq!(
        bearer_at(&p, &s, &helpers, &Unavailable, NOW + 3600 - 30, &idle).unwrap(),
        first
    );
    // Run out: the renewal's failure is the answer.
    let e = bearer_at(&p, &s, &helpers, &Unavailable, NOW + 3600, &idle).unwrap_err();
    assert!(
        matches!(&e, SignInError::Failed(m) if m.starts_with("The sign-in server could not be reached")),
        "{e}"
    );
    // Refused by the provider: a failed renewal is the answer even with
    // time left.
    assert!(auth::forget(
        &p,
        &AuthCtx {
            secrets: &s,
            helpers: &helpers,
            transport: &Unavailable,
            env: &MapEnv::empty(),
            now: NOW + 10,
            cancel: &idle,
        }
    ));
    assert!(bearer_at(&p, &s, &helpers, &Unavailable, NOW + 10, &idle).is_err());
    // Once the server answers, the refused token is renewed.
    let renewed = bearer(&p, &s, &helpers, NOW + 10).unwrap();
    assert_ne!(renewed, first);
    assert_eq!(mock.refresh_count(), 1);
}

#[test]
fn concurrent_turns_refresh_once() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = oauth(&mock);
    let (s, _) = signed_in(&o, NOW);
    let p = provider(&mock, o);
    let helpers = Helpers::default();
    // Four chats of one window, all at a moment the token is due.
    let barrier = Barrier::new(4);
    let tokens = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                barrier.wait();
                let t = bearer(&p, &s, &helpers, NOW + 3600 - 10).unwrap();
                tokens.lock().unwrap().push(t);
            });
        }
    });
    let tokens = tokens.into_inner().unwrap();
    assert_eq!(tokens.len(), 4);
    assert!(tokens.iter().all(|t| *t == tokens[0]), "{tokens:?}");
    assert_eq!(mock.refresh_count(), 1);
    assert_eq!(kept_tokens(&s).unwrap().access_token, tokens[0]);
}

/// Two sign-in caches (two programs) over one store, both holding the same
/// sign-in when it falls due at the same moment: the tokens each got, and
/// each one's error.
fn two_programs(lock_dir: Option<&TempFolder>) -> (MockAuth, Vec<Result<String, SignInError>>) {
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = oauth(&mock);
    let (s, rec) = signed_in(&o, NOW);
    let p = provider(&mock, o);
    let programs = [Helpers::default(), Helpers::default()];
    for h in &programs {
        if let Some(dir) = lock_dir {
            assert!(h.oauth.set_lock_dir(dir.0.clone()));
        }
        // Each has read the sign-in already.
        assert_eq!(
            bearer(&p, &s, h, NOW + 10).unwrap(),
            rec.tokens.as_ref().unwrap().access_token
        );
    }
    let barrier = Barrier::new(2);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for h in &programs {
            let (barrier, results, p, s) = (&barrier, &results, &p, &s);
            scope.spawn(move || {
                barrier.wait();
                let r = bearer(p, s, h, NOW + 3600 - 10);
                results.lock().unwrap().push(r);
            });
        }
    });
    (mock, results.into_inner().unwrap())
}

#[test]
fn two_caches_one_lock_dir_refresh_once() {
    let dir = TempFolder::new("two-programs");
    let (mock, results) = two_programs(Some(&dir));
    // One renewal; the other program took its result from the store.
    assert_eq!(mock.refresh_count(), 1);
    let tokens: Vec<String> = results.into_iter().map(Result::unwrap).collect();
    assert_eq!(tokens[0], tokens[1]);
    // The lock file is gone again.
    assert!(dir.files().is_empty(), "{:?}", dir.files());

    // Without the lock folder the second program renews with the spent
    // refresh token, and the rotating server ends the sign-in: what the
    // lock is for.
    let (mock, results) = two_programs(None);
    assert_eq!(mock.refresh_count(), 2);
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .any(|r| matches!(r, Err(SignInError::Expired { .. })))
    );
}

#[test]
fn stale_lock_file_is_taken_over() {
    let dir = TempFolder::new("stale-lock");
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = oauth(&mock);
    let (s, _) = signed_in(&o, NOW);
    let p = provider(&mock, o);
    let path = cache::lock_path(&dir.0, ID);
    // A lock file left by a program that ended an hour ago.
    let file = std::fs::File::create(&path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    drop(file);
    let helpers = Helpers::default();
    helpers.oauth.set_lock_dir(dir.0.clone());
    let started = Instant::now();
    bearer(&p, &s, &helpers, NOW + 3600).unwrap();
    assert!(
        started.elapsed() < cache::LOCK_WAIT,
        "{:?}",
        started.elapsed()
    );
    assert_eq!(mock.refresh_count(), 1);
    assert!(dir.files().is_empty(), "{:?}", dir.files());

    // A fresh lock file is another program's: the renewal waits for it,
    // and Stop ends the wait.
    std::fs::write(&path, "1").unwrap();
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let r = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            cancel.store(true, Ordering::Relaxed);
        });
        bearer_at(&p, &s, &helpers, &PlainHttp, NOW + 2 * 3600, &cancel)
    });
    let took = started.elapsed();
    assert_eq!(
        r.unwrap_err(),
        SignInError::Failed(OAuthError::Cancelled.to_string())
    );
    assert!(
        took >= Duration::from_millis(150) && took < Duration::from_secs(3),
        "{took:?}"
    );
    assert_eq!(mock.refresh_count(), 1, "nothing renewed while it was held");
    assert!(path.exists(), "another program's lock stays");
}

/// One chat turn of `p` at the mock: the result, the events and the chat
/// requests the mock received.
fn chat(
    mock: &MockAuth,
    p: &Provider,
    s: &dyn SecretStore,
    helpers: &Helpers,
) -> (Result<String, TurnError>, Vec<Event>, Vec<Seen>) {
    let env = MapEnv::empty();
    let client = Client {
        transport: &PlainHttp,
        secrets: s,
        helpers,
        env: &env,
    };
    let msgs = [Message::user("hi")];
    let mut events = Vec::new();
    let r = client.turn(
        p,
        &ChatRequest {
            model: &p.model,
            system: "",
            messages: &msgs,
            tools: &[],
            max_output: 100,
            effort: None,
        },
        &AtomicBool::new(false),
        &mut |e| events.push(e),
    );
    let sent = mock
        .requests()
        .into_iter()
        .filter(|s| s.path == "/v1/chat/completions")
        .collect();
    (r.map(|t| t.message.text()), events, sent)
}

fn bearer_of(seen: &Seen) -> String {
    seen.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Authorization"))
        .map(|(_, v)| v.trim_start_matches("Bearer ").to_owned())
        .unwrap_or_default()
}

#[test]
fn unauthorized_forces_one_refresh_then_retries() {
    let mock = start_mock(MockConfig {
        access_ttl: CENTURIES,
        ..MockConfig::default()
    })
    .unwrap();
    let o = oauth(&mock);
    let (s, rec) = signed_in(&o, NOW);
    let p = provider(&mock, o);
    let helpers = Helpers::default();
    // A turn with the kept token.
    let (r, _, sent) = chat(&mock, &p, &s, &helpers);
    assert_eq!(r.unwrap(), MOCK_ANSWER);
    assert_eq!(sent.len(), 1);
    let first = rec.tokens.unwrap().access_token;
    assert_eq!(bearer_of(&sent[0]), first);
    // The server stops taking it long before its end: refused, renewed
    // once, and the turn sent once more with the new token.
    mock.refuse_access_tokens();
    let (r, events, sent) = chat(&mock, &p, &s, &helpers);
    assert_eq!(r.unwrap(), MOCK_ANSWER);
    assert_eq!(sent.len(), 3);
    assert_eq!(bearer_of(&sent[1]), first);
    let renewed = bearer_of(&sent[2]);
    assert_ne!(renewed, first);
    assert_eq!(mock.refresh_count(), 1);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Notice(n) if n.contains("(HTTP 401); signing in again"))),
        "{events:?}"
    );
    assert_eq!(kept_tokens(&s).unwrap().access_token, renewed);
    // The next turn uses it with no renewal.
    let (r, _, sent) = chat(&mock, &p, &s, &helpers);
    assert_eq!(r.unwrap(), MOCK_ANSWER);
    assert_eq!(bearer_of(&sent[3]), renewed);
    assert_eq!(mock.refresh_count(), 1);
}

#[test]
fn second_401_is_reported() {
    let mock = start_mock(MockConfig {
        access_ttl: CENTURIES,
        fail: Some(MockFail::ApiRefuses),
        ..MockConfig::default()
    })
    .unwrap();
    let o = oauth(&mock);
    let (s, _) = signed_in(&o, NOW);
    let p = provider(&mock, o);
    let (r, _, sent) = chat(&mock, &p, &s, &Helpers::default());
    // Sent twice (the second time after one renewal), then the refusal
    // stands: no loop.
    assert_eq!(sent.len(), 2);
    assert_eq!(mock.refresh_count(), 1);
    assert_eq!(
        r.unwrap_err(),
        TurnError::Status {
            code: 401,
            message: "The access token is not valid".to_owned()
        }
    );
}

#[test]
fn openrouter_key_is_not_retried_after_401() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = OAuth {
        profile: Profile::OpenRouterKey,
        client_id: String::new(),
        scopes: Vec::new(),
        ..oauth(&mock)
    };
    let p = provider(&mock, o);
    let s = MemoryStore::default();
    // No key yet: how to sign in, nothing sent.
    let (r, _, sent) = chat(&mock, &p, &s, &Helpers::default());
    assert!(
        matches!(&r, Err(TurnError::SignIn(m)) if m.contains("ai.provider.signin id=work")),
        "{r:?}"
    );
    assert!(sent.is_empty());
    // The key OpenRouter's sign-in gave, kept like any key: sent once, and
    // a refusal is not tried again (asking again gives the same key).
    s.set(&key_name(ID), "sk-or-from-sign-in").unwrap();
    let (r, events, sent) = chat(&mock, &p, &s, &Helpers::default());
    assert!(
        matches!(r, Err(TurnError::Status { code: 401, .. })),
        "{r:?}"
    );
    assert_eq!(sent.len(), 1);
    assert_eq!(bearer_of(&sent[0]), "sk-or-from-sign-in");
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(mock.refresh_count(), 0);
}

fn sign_out(
    o: &OAuth,
    s: &dyn SecretStore,
    helpers: &Helpers,
    t: &dyn Transport,
) -> Result<SignedOut, OAuthError> {
    let cancel = AtomicBool::new(false);
    let cx = Ctx {
        transport: t,
        now: NOW + 60,
        cancel: &cancel,
    };
    helpers.oauth.sign_out(ID, o, s, &cx)
}

#[test]
fn signout_revokes_and_clears_keeps_client_id() {
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = oauth(&mock);
    let mut rec = sign_in(&o, NOW);
    rec.client_id = Some("openstation-test".to_owned());
    rec.account = Some("test@example.invalid".to_owned());
    let s = MemoryStore::default();
    store::save(&s, ID, &rec).unwrap();
    let p = provider(&mock, o.clone());
    let helpers = Helpers::default();
    bearer(&p, &s, &helpers, NOW + 10).unwrap();

    assert_eq!(
        sign_out(&o, &s, &helpers, &PlainHttp).unwrap(),
        SignedOut::Revoked
    );
    // RFC 7009 §2.1: the refresh token, its hint and the client id.
    let revoked: Vec<Seen> = mock
        .requests()
        .into_iter()
        .filter(|r| r.path == "/revoke")
        .collect();
    assert_eq!(revoked.len(), 1);
    let refresh = rec.tokens.as_ref().unwrap().refresh_token.clone().unwrap();
    assert_eq!(revoked[0].param("token"), Some(refresh.as_str()));
    assert_eq!(revoked[0].param("token_type_hint"), Some("refresh_token"));
    assert_eq!(revoked[0].param("client_id"), Some("openstation-test"));
    // The tokens and the account are gone here; the client id stays.
    let kept = store::load(&s, ID).unwrap().unwrap();
    assert_eq!(
        kept,
        Record {
            client_id: Some("openstation-test".to_owned()),
            ..Record::default()
        }
    );
    // The server refuses the refresh token now.
    let cancel = AtomicBool::new(false);
    let cx = Ctx {
        transport: &PlainHttp,
        now: NOW + 60,
        cancel: &cancel,
    };
    assert!(matches!(
        ai_core::oauth::refresh(&cx, &oauth(&mock), &rec),
        Err(OAuthError::InvalidGrant(_))
    ));
    // The next turn of this window says how to sign in again.
    assert!(matches!(
        bearer(&p, &s, &helpers, NOW + 70),
        Err(SignInError::Missing(_))
    ));
    // Signing out again: nobody was signed in, nothing is sent.
    assert_eq!(
        sign_out(&o, &s, &helpers, &PlainHttp).unwrap(),
        SignedOut::WasNotSignedIn
    );
    assert_eq!(
        mock.requests()
            .iter()
            .filter(|r| r.path == "/revoke")
            .count(),
        1
    );
    // A server without a revocation endpoint: the tokens go here only.
    let no_revoke = OAuth {
        endpoints: Endpoints::Fixed {
            authorize: format!("{}/authorize", mock.base),
            token: format!("{}/token", mock.base),
            device: Some(format!("{}/device", mock.base)),
            revoke: None,
            issuer: None,
            jwks: None,
            iss_param: false,
        },
        ..oauth(&mock)
    };
    store::save(&s, ID, &sign_in(&no_revoke, NOW)).unwrap();
    assert_eq!(
        sign_out(&no_revoke, &s, &helpers, &PlainHttp).unwrap(),
        SignedOut::LocalOnly
    );
    assert_eq!(kept_tokens(&s), None);
    // Its endpoint read from the server's settings (`revocation_endpoint`).
    let discovered = OAuth {
        endpoints: Endpoints::Discover {
            issuer: mock.issuer(),
        },
        ..oauth(&mock)
    };
    store::save(&s, ID, &sign_in(&discovered, NOW)).unwrap();
    assert_eq!(
        sign_out(&discovered, &s, &helpers, &PlainHttp).unwrap(),
        SignedOut::Revoked
    );
    assert_eq!(
        mock.requests()
            .iter()
            .filter(|r| r.path == "/revoke")
            .count(),
        2
    );
}

#[test]
fn revoke_failure_still_clears_with_notice() {
    let mock = start_mock(MockConfig {
        fail: Some(MockFail::RevokeFails),
        ..MockConfig::default()
    })
    .unwrap();
    let o = oauth(&mock);
    let (s, _) = signed_in(&o, NOW);
    let helpers = Helpers::default();
    let out = sign_out(&o, &s, &helpers, &PlainHttp).unwrap();
    assert!(
        matches!(
            &out,
            SignedOut::NotConfirmed(OAuthError::Server { status: 503, .. })
        ),
        "{out:?}"
    );
    assert_eq!(kept_tokens(&s), None, "the tokens are gone here anyway");
    let notice = out.notice(ID, &o).unwrap();
    assert!(
        notice.starts_with(
            "The sign-in to work was removed from this computer, but the sign-in server did not \
             confirm that it ended it (The sign-in server answered with an error (HTTP 503"
        ),
        "{notice}"
    );
    assert!(notice.ends_with("you can end it in the account settings of the sign-in server."));
    // No network at all: the same, with the network's sentence.
    let (s, _) = signed_in(&o, NOW);
    let out = sign_out(&o, &s, &helpers, &Unavailable).unwrap();
    assert!(
        matches!(&out, SignedOut::NotConfirmed(OAuthError::Network(_))),
        "{out:?}"
    );
    assert_eq!(kept_tokens(&s), None);
    // Sign in with ChatGPT names its own settings page.
    let chatgpt = OAuth {
        profile: Profile::ChatGpt,
        ..o.clone()
    };
    assert!(
        out.notice(ID, &chatgpt)
            .unwrap()
            .ends_with("you can disconnect the app in ChatGPT settings.")
    );
    // A confirmed sign-out has no notice.
    assert_eq!(SignedOut::Revoked.notice(ID, &o), None);
    assert_eq!(SignedOut::LocalOnly.notice(ID, &o), None);
}

/// A store in memory that, at its first write after [`Self::arm`], tells
/// another thread to act and waits for it (at most half a second) before it
/// writes; and whose writes can be made to fail.
struct PausingStore {
    inner: MemoryStore,
    armed: AtomicBool,
    fail_writes: AtomicBool,
    started: Mutex<std::sync::mpsc::Sender<()>>,
    finished: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl PausingStore {
    /// The store, the receiver told when a write starts and the sender
    /// that says the other thread is done.
    fn new() -> (
        Self,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let s = Self {
            inner: MemoryStore::default(),
            armed: AtomicBool::new(false),
            fail_writes: AtomicBool::new(false),
            started: Mutex::new(started_tx),
            finished: Mutex::new(finished_rx),
        };
        (s, started_rx, finished_tx)
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn before_write(&self) -> Result<(), String> {
        if self.armed.swap(false, Ordering::SeqCst) {
            let _ = self.started.lock().unwrap().send(());
            let _ = self
                .finished
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_millis(500));
        }
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err("the test store refuses writes".to_owned());
        }
        Ok(())
    }
}

impl SecretStore for PausingStore {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        self.inner.get(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.before_write()?;
        self.inner.set(name, value)
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        self.before_write()?;
        self.inner.delete(name)
    }
}

#[test]
fn signout_is_kept_before_another_chat_can_read_the_old_tokens() {
    // A server without a revocation endpoint: the sign-out is local only.
    let mock = start_mock(MockConfig::default()).unwrap();
    let o = OAuth {
        endpoints: Endpoints::Fixed {
            authorize: format!("{}/authorize", mock.base),
            token: format!("{}/token", mock.base),
            device: Some(format!("{}/device", mock.base)),
            revoke: None,
            issuer: None,
            jwks: None,
            iss_param: false,
        },
        ..oauth(&mock)
    };
    let (s, started, finished) = PausingStore::new();
    let rec = sign_in(&o, NOW);
    store::save(&s, ID, &rec).unwrap();
    let p = provider(&mock, o.clone());
    let helpers = Helpers::default();
    assert_eq!(
        bearer(&p, &s, &helpers, NOW + 10).unwrap(),
        rec.tokens.as_ref().unwrap().access_token
    );

    // Another chat of this window asks for the token while the sign-out
    // writes the store: it finds nobody signed in, never the old token.
    s.arm();
    let (out, other) = std::thread::scope(|scope| {
        let (p, s, helpers) = (&p, &s, &helpers);
        let other = scope.spawn(move || {
            started.recv().unwrap();
            let r = bearer(p, s, helpers, NOW + 70);
            let _ = finished.send(());
            r
        });
        let out = sign_out(&o, s, helpers, &PlainHttp);
        (out, other.join().unwrap())
    });
    assert_eq!(out.unwrap(), SignedOut::LocalOnly);
    assert!(matches!(other, Err(SignInError::Missing(_))), "{other:?}");
    assert_eq!(kept_tokens(&s), None);
    // And it stays so: nothing was written back.
    assert!(matches!(
        bearer(&p, &s, &helpers, NOW + 80),
        Err(SignInError::Missing(_))
    ));

    // A store that cannot be written: the sign-out fails, and this program
    // and the store agree that the sign-in is still there.
    let rec = sign_in(&o, NOW);
    store::save(&s, ID, &rec).unwrap();
    let helpers = Helpers::default();
    let first = rec.tokens.as_ref().unwrap().access_token.clone();
    assert_eq!(bearer(&p, &s, &helpers, NOW + 10).unwrap(), first);
    s.fail_writes.store(true, Ordering::SeqCst);
    assert!(matches!(
        sign_out(&o, &s, &helpers, &PlainHttp),
        Err(OAuthError::Store(_))
    ));
    assert_eq!(kept_tokens(&s).unwrap().access_token, first);
    assert_eq!(bearer(&p, &s, &helpers, NOW + 80).unwrap(), first);
    assert_eq!(mock.refresh_count(), 0);
}
