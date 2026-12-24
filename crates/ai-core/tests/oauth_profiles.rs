//! The sign-in profiles (package M8-3a5) against the mock sign-in server on
//! this computer: Sign in with ChatGPT (dynamic registration, the host id,
//! the issued client id, the signed identity token, plan use, the model
//! list, its renewal and its request shape), OpenRouter's sign-in that ends
//! with a key, and Microsoft Entra ID (endpoints under the tenant, the
//! path-less localhost redirect, the renewal's scope, the shared tenants'
//! issuer). The plain transport stands in for HTTPS and the browser
//! stand-in for the browser: no internet, no real browser, no credential
//! store. Every token and host id here is made up for these tests.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::auth::{self, AuthCtx, MapEnv, SignInError};
use ai_core::chat::{ChatRequest, Message, Part, Role, ToolSpec};
use ai_core::oauth::mock::{
    MOCK_INTRUDER, MOCK_MODEL, MockAuth, MockBrowser, MockConfig, MockFail, OTHER_CLIENT_ID,
    PlainHttp, Seen,
};
use ai_core::oauth::{
    BrowserOpts, Ctx, DeviceOpts, Earlier, Endpoints, LoopHost, OAuth, OAuthError, Pages, Profile,
    Record, SignedIn, Step, profiles, refresh, sign_in_browser, sign_in_browser_with,
    sign_in_device, store,
};
use ai_core::providers::{self, Provider, openai_responses};
use ai_core::secrets::{Helpers, MemoryStore, SecretStore, key_name};
use ai_core::{Auth, sse};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The client id the mock issues to a first ChatGPT sign-in.
const ISSUED: &str = "app_mock_issued_k6";

/// A host id made up for these tests.
const HOST: &str = "urn:uuid:3f2c9a10-7b5e-4d21-9c3a-0e8d5f6a1b27";

/// A tenant id made up for these tests.
const TENANT: &str = "6a1d2c3b-4e5f-4a7b-8c9d-0e1f2a3b4c5d";

/// An app registration id made up for these tests.
const ENTRA_APP: &str = "0b1c2d3e-4f5a-4b6c-8d7e-9f0a1b2c3d4e";

fn start_mock(config: MockConfig) -> MockAuth {
    netguard::allow(|p| p.assistant = true);
    MockAuth::start(config).unwrap()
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

/// A mock that registers ChatGPT clients: it accepts the first-time client
/// id, hands out [`ISSUED`] and names itself in its answers (`iss`), as
/// OpenAI's settings say it does.
fn chatgpt_mock(fail: Option<MockFail>) -> MockAuth {
    start_mock(MockConfig {
        client_id: profiles::CHATGPT_FIRST_CLIENT.to_owned(),
        issued_client_id: Some(ISSUED.to_owned()),
        iss_param: true,
        fail,
        ..MockConfig::default()
    })
}

/// Sign in with ChatGPT as the preset has it, with its endpoints at the
/// mock (and any free port, so tests running side by side never wait on
/// one another for 1455).
fn chatgpt_at(mock: &MockAuth) -> OAuth {
    let mut o = OAuth::chatgpt();
    o.endpoints = Endpoints::Fixed {
        authorize: format!("{}/authorize", mock.base),
        token: format!("{}/token", mock.base),
        device: None,
        revoke: Some(format!("{}/revoke", mock.base)),
        issuer: Some(mock.issuer()),
        jwks: Some(mock.jwks_uri()),
        iss_param: true,
    };
    o.redirect.preferred_port = 0;
    o
}

/// What one browser sign-in did.
struct Run {
    result: Result<SignedIn, OAuthError>,
    steps: Vec<Step>,
}

fn browser_sign_in(o: &OAuth, earlier: &Earlier) -> Run {
    let browser = MockBrowser::new();
    let cancel = AtomicBool::new(false);
    let cx = Ctx {
        transport: &PlainHttp,
        now: unix_now(),
        cancel: &cancel,
    };
    let pages = pages();
    let opts = BrowserOpts {
        opener: &browser,
        pages: &pages,
        deadline: Duration::from_secs(10),
    };
    let mut steps = Vec::new();
    let result = sign_in_browser_with(&cx, o, &opts, earlier, &mut |s| steps.push(s));
    browser.wait_idle();
    Run { result, steps }
}

fn first_sign_in(o: &OAuth) -> Run {
    browser_sign_in(
        o,
        &Earlier {
            record: None,
            host_id: Some(HOST),
        },
    )
}

fn record(run: &Run) -> Record {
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

fn opened(run: &Run) -> (String, String) {
    run.steps
        .iter()
        .find_map(|s| match s {
            Step::BrowserOpened {
                url, url_redacted, ..
            } => Some((url.clone(), url_redacted.clone())),
            _ => None,
        })
        .unwrap()
}

#[test]
fn chatgpt_first_registration_sends_dynamic_client_host_and_name() {
    let mock = start_mock(MockConfig {
        client_id: profiles::CHATGPT_FIRST_CLIENT.to_owned(),
        issued_client_id: Some(ISSUED.to_owned()),
        iss_param: true,
        scope_in_response: true,
        ..MockConfig::default()
    });
    let o = chatgpt_at(&mock);
    let run = first_sign_in(&o);
    let rec = record(&run);

    // The browser: the first-time client id, the app's name, the host id,
    // the guide's scopes and resource, PKCE with S256, a nonce, and the
    // callback on 127.0.0.1 at /auth/callback.
    let authorize = requests_to(&mock, "/authorize");
    assert_eq!(authorize.len(), 1);
    let a = &authorize[0];
    assert_eq!(a.param("client_id"), Some("dynamic_agent_client"));
    assert_eq!(a.param("agent_name_hint"), Some("OpenStation"));
    assert_eq!(a.param("ext_agent_host_id"), Some(HOST));
    assert_eq!(a.param("id_token_hint"), None);
    assert_eq!(
        a.param("scope"),
        Some("openid profile email offline_access resource.invoke chatgpt.tokens.use.direct")
    );
    assert_eq!(a.param("resource"), Some("https://api.openai.com/v1"));
    assert_eq!(a.param("response_type"), Some("code"));
    assert_eq!(a.param("code_challenge_method"), Some("S256"));
    assert!(a.param("nonce").is_some_and(|n| !n.is_empty()));
    let redirect = a.param("redirect_uri").unwrap();
    assert!(redirect.starts_with("http://127.0.0.1:"), "{redirect}");
    assert!(redirect.ends_with("/auth/callback"), "{redirect}");

    // The exchange: the issued client id, not the first-time one, the
    // same redirect address and resource, no client secret.
    let token = requests_to(&mock, "/token");
    assert_eq!(token.len(), 1);
    let t = &token[0];
    assert_eq!(t.param("client_id"), Some(ISSUED));
    assert_eq!(t.param("redirect_uri"), Some(redirect));
    assert_eq!(t.param("resource"), Some("https://api.openai.com/v1"));
    assert_eq!(t.param("client_secret"), None);

    // The identity token's signature was checked against the keys.
    assert_eq!(requests_to(&mock, "/jwks.json").len(), 1);

    // The record keeps the issued client id, the account and plan use.
    assert_eq!(rec.client_id.as_deref(), Some(ISSUED));
    assert_eq!(rec.account.as_deref(), Some("test@example.invalid"));
    assert_eq!(rec.plan_usage, Some(true));
    assert!(
        rec.tokens
            .as_ref()
            .unwrap()
            .scope
            .as_ref()
            .unwrap()
            .iter()
            .any(|s| s == "chatgpt.tokens.use.direct")
    );

    // Without a host id there is no sign-in, and nothing is sent.
    let before = mock.requests().len();
    let run = browser_sign_in(&o, &Earlier::default());
    assert!(
        matches!(&run.result, Err(OAuthError::Local(why)) if why.contains("host id")),
        "{:?}",
        run.result
    );
    let bad_host = browser_sign_in(
        &o,
        &Earlier {
            record: None,
            host_id: Some("my-computer"),
        },
    );
    assert!(matches!(bad_host.result, Err(OAuthError::Local(_))));
    assert_eq!(mock.requests().len(), before);
}

#[test]
fn chatgpt_reauth_uses_issued_client_same_host_no_name_and_hint_redacted() {
    let mock = chatgpt_mock(None);
    let o = chatgpt_at(&mock);
    let first = record(&first_sign_in(&o));
    let hint = first.tokens.as_ref().unwrap().id_token.clone().unwrap();

    let run = browser_sign_in(
        &o,
        &Earlier {
            record: Some(&first),
            host_id: Some(HOST),
        },
    );
    let again = record(&run);
    let authorize = requests_to(&mock, "/authorize");
    assert_eq!(authorize.len(), 2);
    let a = &authorize[1];
    assert_eq!(a.param("client_id"), Some(ISSUED));
    assert_eq!(a.param("agent_name_hint"), None);
    assert_eq!(a.param("ext_agent_host_id"), Some(HOST));
    assert_eq!(a.param("id_token_hint"), Some(hint.as_str()));
    assert_eq!(again.client_id.as_deref(), Some(ISSUED));

    // The hint is in the address the user may copy, never in the one for a
    // log.
    let (url, redacted) = opened(&run);
    assert!(url.contains(&hint[..20]));
    assert!(!redacted.contains(&hint[..20]), "{redacted}");

    // After a sign-out (no tokens kept, the client id kept): the issued
    // client id, and no hint.
    let signed_out = Record {
        tokens: None,
        client_id: first.client_id.clone(),
        ..Record::default()
    };
    record(&browser_sign_in(
        &o,
        &Earlier {
            record: Some(&signed_out),
            host_id: Some(HOST),
        },
    ));
    let a = &requests_to(&mock, "/authorize")[2];
    assert_eq!(a.param("client_id"), Some(ISSUED));
    assert_eq!(a.param("id_token_hint"), None);
    assert_eq!(a.param("agent_name_hint"), None);
}

#[test]
fn chatgpt_missing_issued_client_is_incomplete() {
    let mock = chatgpt_mock(Some(MockFail::DropClientId));
    let run = first_sign_in(&chatgpt_at(&mock));
    match &run.result {
        Err(e @ OAuthError::Server { description, .. }) => {
            assert!(
                description
                    .as_deref()
                    .is_some_and(|d| d.contains("registration is incomplete")),
                "{e}"
            );
        }
        other => panic!("expected an incomplete registration, got {other:?}"),
    }
    // The code was never exchanged.
    assert!(requests_to(&mock, "/token").is_empty());
}

#[test]
fn chatgpt_different_client_refused() {
    // A first sign-in at a well-behaved server.
    let good = chatgpt_mock(None);
    let first = record(&first_sign_in(&chatgpt_at(&good)));
    // A later one whose answer names another client id.
    let mock = chatgpt_mock(Some(MockFail::OtherClientId));
    let run = browser_sign_in(
        &chatgpt_at(&mock),
        &Earlier {
            record: Some(&first),
            host_id: Some(HOST),
        },
    );
    match &run.result {
        Err(OAuthError::Server { description, .. }) => assert!(
            description
                .as_deref()
                .is_some_and(|d| d.contains("another client id")),
            "{description:?}"
        ),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(
        requests_to(&mock, "/authorize")[0].param("client_id"),
        Some(ISSUED)
    );
    assert!(requests_to(&mock, "/token").is_empty());
    // The other client id never reached a record.
    assert_ne!(first.client_id.as_deref(), Some(OTHER_CLIENT_ID));
}

#[test]
fn chatgpt_reauth_without_client_param_accepted() {
    let good = chatgpt_mock(None);
    let first = record(&first_sign_in(&chatgpt_at(&good)));
    let mock = chatgpt_mock(Some(MockFail::DropClientId));
    let rec = record(&browser_sign_in(
        &chatgpt_at(&mock),
        &Earlier {
            record: Some(&first),
            host_id: Some(HOST),
        },
    ));
    assert_eq!(rec.client_id.as_deref(), Some(ISSUED));
    assert_eq!(
        requests_to(&mock, "/token")[0].param("client_id"),
        Some(ISSUED)
    );
}

#[test]
fn chatgpt_bad_id_token_signature_refused() {
    let mock = chatgpt_mock(Some(MockFail::BadSignature));
    let run = first_sign_in(&chatgpt_at(&mock));
    match &run.result {
        Err(OAuthError::IdToken(why)) => assert!(why.contains("signature"), "{why}"),
        other => panic!("expected a refused identity token, got {other:?}"),
    }
    // The changed account never got through.
    assert!(!format!("{:?}", run.result).contains(MOCK_INTRUDER));
    // An unsigned token is refused too: ChatGPT's tokens have to be signed.
    let unsigned = start_mock(MockConfig {
        client_id: profiles::CHATGPT_FIRST_CLIENT.to_owned(),
        issued_client_id: Some(ISSUED.to_owned()),
        iss_param: true,
        sign_id_token: false,
        ..MockConfig::default()
    });
    let run = first_sign_in(&chatgpt_at(&unsigned));
    assert!(
        matches!(&run.result, Err(OAuthError::IdToken(why)) if why.contains("alg none")),
        "{:?}",
        run.result
    );
}

/// A provider of the ChatGPT preset whose chats go to the mock.
fn chatgpt_provider(mock: &MockAuth, id: &str) -> Provider {
    let mut p = providers::presets()
        .into_iter()
        .find(|x| x.provider.id == "chatgpt")
        .unwrap()
        .provider;
    p.id = id.to_owned();
    p.base_url = format!("{}/v1", mock.base);
    p.auth = Auth::OAuth(Box::new(chatgpt_at(mock)));
    p
}

/// What the sign-in step does with a request of `p` at `now`.
fn apply(p: &Provider, s: &dyn SecretStore, now: u64) -> Result<String, SignInError> {
    let helpers = Helpers::default();
    let env = MapEnv::empty();
    let cancel = AtomicBool::new(false);
    let cx = AuthCtx {
        secrets: s,
        helpers: &helpers,
        transport: &PlainHttp,
        env: &env,
        now,
        cancel: &cancel,
    };
    let mut req = ai_core::http::HttpRequest::post_json(
        format!("{}/responses", p.base_url),
        &serde_json::json!({}),
    );
    auth::apply(p, &mut req, &cx)?;
    Ok(req
        .headers
        .iter()
        .find(|(k, _)| k == "Authorization")
        .map(|(_, v)| v.clone())
        .unwrap())
}

#[test]
fn chatgpt_without_plan_scope_blocks_turns_with_message() {
    let mock = chatgpt_mock(Some(MockFail::NoPlanScope));
    let rec = record(&first_sign_in(&chatgpt_at(&mock)));
    assert_eq!(rec.plan_usage, Some(false));
    // The sign-in is kept, but no chat goes out with it.
    let s = MemoryStore::default();
    store::save(&s, "chatgpt-noplan-k6", &rec).unwrap();
    let p = chatgpt_provider(&mock, "chatgpt-noplan-k6");
    match apply(&p, &s, rec.tokens.as_ref().unwrap().saved_at + 10) {
        Err(SignInError::Missing(text)) => {
            assert!(
                text.starts_with(
                    "ChatGPT plan use is not allowed for the sign-in to chatgpt-noplan-k6"
                ),
                "{text}"
            );
            assert!(text.contains("use an API key"), "{text}");
        }
        other => panic!("expected the plan refusal, got {other:?}"),
    }
    assert!(store::load(&s, "chatgpt-noplan-k6").unwrap().is_some());

    // With plan use allowed, the same record gives the bearer token.
    let allowed = Record {
        plan_usage: Some(true),
        ..rec.clone()
    };
    let s = MemoryStore::default();
    store::save(&s, "chatgpt-plan-k6", &allowed).unwrap();
    let p = chatgpt_provider(&mock, "chatgpt-plan-k6");
    let header = apply(&p, &s, rec.tokens.as_ref().unwrap().saved_at + 10).unwrap();
    assert_eq!(
        header,
        format!("Bearer {}", rec.tokens.as_ref().unwrap().access_token)
    );
}

#[test]
fn chatgpt_absent_scope_counts_as_requested() {
    // The mock leaves `scope` out of its answer (the default): what was
    // asked was granted, the plan scope among it.
    let mock = chatgpt_mock(None);
    let rec = record(&first_sign_in(&chatgpt_at(&mock)));
    assert_eq!(rec.tokens.as_ref().unwrap().scope, None);
    assert_eq!(rec.plan_usage, Some(true));
    // Asked without the plan scope and answered without `scope`: no plan.
    let mut o = chatgpt_at(&mock);
    o.scopes.retain(|s| s != profiles::CHATGPT_PLAN_SCOPE);
    let rec = record(&first_sign_in(&o));
    assert_eq!(rec.plan_usage, Some(false));
}

#[test]
fn chatgpt_refresh_sends_resource_no_scope() {
    let mock = chatgpt_mock(None);
    let o = chatgpt_at(&mock);
    let rec = record(&first_sign_in(&o));
    let cancel = AtomicBool::new(false);
    let cx = Ctx {
        transport: &PlainHttp,
        now: unix_now(),
        cancel: &cancel,
    };
    let renewed = refresh(&cx, &o, &rec).unwrap();
    assert_ne!(
        renewed.access_token,
        rec.tokens.as_ref().unwrap().access_token
    );
    let renewal: Vec<Seen> = requests_to(&mock, "/token")
        .into_iter()
        .filter(|s| s.param("grant_type") == Some("refresh_token"))
        .collect();
    assert_eq!(renewal.len(), 1);
    let r = &renewal[0];
    assert_eq!(r.param("client_id"), Some(ISSUED));
    assert_eq!(r.param("resource"), Some("https://api.openai.com/v1"));
    assert_eq!(r.param("scope"), None);
    assert_eq!(
        r.param("refresh_token"),
        rec.tokens.as_ref().unwrap().refresh_token.as_deref()
    );
}

// The request shape of a ChatGPT plan: requests are built only, nothing is
// sent.

fn preset(id: &str) -> Provider {
    providers::presets()
        .into_iter()
        .find(|x| x.provider.id == id)
        .unwrap()
        .provider
}

fn tool(name: &str, deferred: bool) -> ToolSpec {
    ToolSpec {
        name: name.to_owned(),
        description: format!("The {name} tool."),
        schema: json!({"type": "object"}),
        deferred,
    }
}

fn body(p: &Provider, msgs: &[Message], tools: &[ToolSpec]) -> Value {
    let r = providers::request(
        p,
        &ChatRequest {
            model: &p.model,
            system: "You program robot stations.",
            messages: msgs,
            tools,
            max_output: 4096,
            effort: Some(ai_core::Effort::Medium),
        },
    );
    serde_json::from_slice(&r.body).unwrap()
}

/// A question, a call of `find` without a native replay, and its result.
fn history() -> Vec<Message> {
    vec![
        Message::user("Where is the table?"),
        Message {
            role: Role::Assistant,
            parts: vec![Part::ToolCall {
                id: "call_1".into(),
                name: "find".into(),
                input: json!({"text": "table"}),
            }],
            native: None,
        },
        Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "call_1".into(),
                name: "find".into(),
                parts: vec![Part::Text("fixture Table".into())],
                is_error: false,
            }],
            native: None,
        },
    ]
}

#[test]
fn chatgpt_request_omits_every_listed_field() {
    let chatgpt = preset("chatgpt");
    assert!(openai_responses::plan_shape(&chatgpt));
    let b = body(&chatgpt, &history(), &[tool("find", false)]);
    let o = b.as_object().unwrap();
    for field in [
        "background",
        "conversation",
        "max_output_tokens",
        "max_tool_calls",
        "metadata",
        "moderation",
        "multi_agent",
        "prompt",
        "prompt_cache_retention",
        "safety_identifier",
        "temperature",
        "top_logprobs",
        "top_p",
        "truncation",
        "user",
        "previous_response_id",
    ] {
        assert!(!o.contains_key(field), "{field} was sent");
    }
    assert_eq!(openai_responses::CHATGPT_OMITTED.len(), 16);
    // What the guide asks for stays.
    assert_eq!(b["store"], false);
    assert_eq!(b["stream"], true);
    assert_eq!(b["instructions"], "You program robot stations.");
    assert_eq!(b["model"], "gpt-6.1-sol");
    // No system item: the system prompt goes as `instructions`.
    assert!(
        !b["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["role"] == "system")
    );
    // The OpenAI key preset still sends its output limit: the check above
    // can fail.
    let openai = preset("openai");
    assert!(!openai_responses::plan_shape(&openai));
    assert!(
        body(&openai, &history(), &[tool("find", false)])
            .get("max_output_tokens")
            .is_some()
    );
}

#[test]
fn chatgpt_tools_in_one_namespace() {
    let tools = [tool("find", false), tool("view", false)];
    let b = body(&preset("chatgpt"), &history(), &tools);
    let list = b["tools"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    let ns = &list[0];
    assert_eq!(ns["type"], "namespace");
    assert_eq!(ns["name"], "openstation");
    assert_eq!(ns["description"], "OpenStation station tools");
    let inner: Vec<(&str, &str)> = ns["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["type"].as_str().unwrap(), t["name"].as_str().unwrap()))
        .collect();
    assert_eq!(inner, [("function", "find"), ("function", "view")]);
    assert_eq!(ns["tools"][0]["parameters"]["type"], "object");
    assert_eq!(b["tool_choice"], "auto");
    assert_eq!(b["parallel_tool_calls"], true);
    // The key preset: the plain function tools, no namespace.
    let b = body(&preset("openai"), &history(), &tools);
    assert_eq!(b["tools"][0]["type"], "function");
    assert_eq!(b["tools"].as_array().unwrap().len(), 2);
}

#[test]
fn chatgpt_history_function_call_carries_namespace() {
    let chatgpt = preset("chatgpt");
    let b = body(&chatgpt, &history(), &[tool("find", false)]);
    let call = b["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call")
        .unwrap()
        .clone();
    assert_eq!(call["namespace"], "openstation");
    assert_eq!(call["name"], "find");
    assert_eq!(call["call_id"], "call_1");
    // The key preset sends no namespace.
    let b = body(&preset("openai"), &history(), &[tool("find", false)]);
    let call = b["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call")
        .unwrap()
        .clone();
    assert!(call.get("namespace").is_none());

    // A streamed call that names its namespace: dispatched by its name,
    // and replayed as it came (its namespace kept, none added twice).
    let stream = "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_2\",\"namespace\":\"openstation\",\"name\":\"view\",\"arguments\":\"{}\"}}\n\n\
data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"type\":\"function_call\",\"id\":\"fc_2\",\"call_id\":\"call_3\",\"name\":\"find\",\"arguments\":\"{}\"}}\n\n\
data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":2}}}\n\n";
    let mut parser = sse::Parser::new();
    let mut decoder = providers::decoder(&chatgpt);
    let mut events = Vec::new();
    for e in parser.feed(stream.as_bytes()) {
        decoder.on_event(&e, &mut events).unwrap();
    }
    let turn = decoder.finish().unwrap();
    let names: Vec<&str> = turn.message.tool_calls().map(|(_, n, _)| n).collect();
    assert_eq!(names, ["view", "find"]);
    let b = body(&chatgpt, &[Message::user("Look."), turn.message], &[]);
    let calls: Vec<&Value> = b["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "function_call")
        .collect();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|c| c["namespace"] == "openstation"));
}

#[test]
fn chatgpt_never_sends_tool_search() {
    // Three tools, one deferred, and a tool search's result in the
    // history: the deferred tool is left out, the found one is named in
    // words, and no tool of OpenAI's own (`tool_search`) is declared.
    let tools = [
        tool("find", false),
        tool("align", true),
        tool("view", false),
    ];
    let msgs = vec![
        Message::user("Put the paths onto the table."),
        Message {
            role: Role::Assistant,
            parts: vec![Part::ToolCall {
                id: "call_s".into(),
                name: "tool_search".into(),
                input: json!({"query": "put paths onto a frame"}),
            }],
            native: None,
        },
        Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "call_s".into(),
                name: "tool_search".into(),
                parts: vec![Part::ToolRefs(vec!["align".into()])],
                is_error: false,
            }],
            native: None,
        },
    ];
    let b = body(&preset("chatgpt"), &msgs, &tools);
    // Every declared entry is the namespace or a function in it.
    let list = b["tools"].as_array().unwrap();
    assert!(list.iter().all(|t| t["type"] == "namespace"), "{list:?}");
    let inner = list[0]["tools"].as_array().unwrap();
    assert!(inner.iter().all(|t| t["type"] == "function"), "{inner:?}");
    let names: Vec<&str> = inner.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["find", "view"]);
    let text = b.to_string();
    assert!(!text.contains("\"type\":\"tool_search\""), "{text}");
    assert!(!text.contains("defer_loading"));
    assert!(!text.contains("tool_reference"));
    // The search result reached the model as words.
    let result = b["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call_output")
        .unwrap();
    assert_eq!(result["output"][0]["text"], "Tools found: align.");
}

#[test]
fn chatgpt_model_picked_from_models_list() {
    let mock = chatgpt_mock(None);
    let rec = record(&first_sign_in(&chatgpt_at(&mock)));
    let access = rec.tokens.as_ref().unwrap().access_token.clone();
    let cancel = AtomicBool::new(false);
    let base = format!("{}/v1", mock.base);
    let models = profiles::models(&PlainHttp, &base, &access, &cancel).unwrap();
    // Only the listed model, with its display name.
    assert_eq!(
        models,
        [profiles::Model {
            slug: MOCK_MODEL.to_owned(),
            display_name: "Mock".to_owned()
        }]
    );
    // The request carried the bearer token.
    let seen = requests_to(&mock, "/v1/models");
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0]
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && *v == format!("Bearer {access}"))
    );
    // The preset's placeholder model is not offered: the first listed one
    // is picked; a model on the list stays.
    let preset_model = preset("chatgpt").model;
    assert_eq!(
        profiles::pick_model(&preset_model, &models).map(|m| m.slug.as_str()),
        Some(MOCK_MODEL)
    );
    assert_eq!(profiles::pick_model(MOCK_MODEL, &models), None);
    // A token the server does not take: an error, no list.
    let refused = profiles::models(&PlainHttp, &base, "mock-at-made-up-k6", &cancel);
    assert!(
        matches!(refused, Err(OAuthError::Server { status: 401, .. })),
        "{refused:?}"
    );
}

/// OpenRouter's sign-in, its addresses at the mock.
fn openrouter_at(mock: &MockAuth) -> OAuth {
    let mut o = OAuth::openrouter();
    o.endpoints = Endpoints::Fixed {
        authorize: format!("{}/auth", mock.base),
        token: format!("{}/api/v1/auth/keys", mock.base),
        device: None,
        revoke: None,
        issuer: None,
        jwks: None,
        iss_param: false,
    };
    o
}

#[test]
fn openrouter_exchange_keeps_key_as_stored_key() {
    let mock = start_mock(MockConfig::default());
    let o = openrouter_at(&mock);
    let run = browser_sign_in(&o, &Earlier::default());
    let key = match &run.result {
        Ok(SignedIn::Key(key)) => key.clone(),
        other => panic!("expected a key, got {other:?}"),
    };
    assert!(key.starts_with("mock-or-key-"), "{key}");

    // The browser: OpenRouter's parameters, and none of plain OAuth's.
    let auth = requests_to(&mock, "/auth");
    assert_eq!(auth.len(), 1);
    let a = &auth[0];
    let callback = a.param("callback_url").unwrap();
    assert!(callback.starts_with("http://localhost:"), "{callback}");
    assert!(callback.ends_with("/callback"), "{callback}");
    assert_eq!(a.param("code_challenge_method"), Some("S256"));
    assert_eq!(a.param("code_challenge").unwrap().len(), 43);
    assert_eq!(a.param("key_label"), Some("OpenStation"));
    assert!(a.param("state").is_some_and(|s| !s.is_empty()));
    for absent in ["client_id", "redirect_uri", "response_type", "scope"] {
        assert_eq!(a.param(absent), None, "{absent}");
    }
    // The exchange: JSON with the code, the verifier and the method.
    let keys = requests_to(&mock, "/api/v1/auth/keys");
    assert_eq!(keys.len(), 1);
    let k = &keys[0];
    assert!(k.param("code").unwrap().starts_with("mock-or-code-"));
    assert_eq!(k.param("code_verifier").unwrap().len(), 43);
    assert_eq!(k.param("code_challenge_method"), Some("S256"));
    assert!(
        k.headers
            .iter()
            .any(|(n, v)| n.eq_ignore_ascii_case("Content-Type")
                && v.starts_with("application/json"))
    );

    // Kept like a pasted key under the provider's id, the sign-in step puts
    // it on a chat as a bearer token, and the mock's chat takes it.
    let s = MemoryStore::default();
    let id = "openrouter-signin-k6";
    s.set(&key_name(id), &key).unwrap();
    let mut p = preset("openrouter-signin");
    p.id = id.to_owned();
    p.base_url = format!("{}/v1", mock.base);
    p.auth = Auth::OAuth(Box::new(o.clone()));
    assert_eq!(apply(&p, &s, unix_now()).unwrap(), format!("Bearer {key}"));
    // No key kept: not signed in, with how to sign in.
    let empty = MemoryStore::default();
    assert!(matches!(
        apply(&p, &empty, unix_now()),
        Err(SignInError::Missing(text)) if text.contains("ai.provider.signin id=openrouter-signin-k6")
    ));

    // A code the exchange refuses (OpenRouter: "403 Invalid code or
    // code_verifier"): sign in again.
    let refusing = start_mock(MockConfig {
        fail: Some(MockFail::InvalidGrantExchange),
        ..MockConfig::default()
    });
    let run = browser_sign_in(&openrouter_at(&refusing), &Earlier::default());
    assert_eq!(
        run.result,
        Err(OAuthError::InvalidGrant(
            "Invalid code or code_verifier".to_owned()
        ))
    );
}

/// Microsoft Entra ID for `tenant`, its endpoints at the mock (the
/// redirect, scopes and issuer rule as the profile has them).
fn entra_at(mock: &MockAuth, tenant: &str) -> OAuth {
    let mut o = OAuth::entra(tenant, ENTRA_APP);
    let Endpoints::Fixed { issuer, .. } = &o.endpoints else {
        panic!("Entra's endpoints are fixed")
    };
    let issuer = issuer.clone();
    o.endpoints = Endpoints::Fixed {
        authorize: format!("{}/authorize", mock.base),
        token: format!("{}/token", mock.base),
        device: Some(format!("{}/device", mock.base)),
        revoke: None,
        issuer,
        jwks: None,
        iss_param: false,
    };
    o
}

fn entra_mock(config: MockConfig) -> MockAuth {
    start_mock(MockConfig {
        client_id: ENTRA_APP.to_owned(),
        ..config
    })
}

#[test]
fn entra_endpoints_from_tenant_and_pathless_localhost_redirect() {
    // The endpoints under the tenant, Foundry's scope, a code sign-in, no
    // revocation, no keys; the issuer only for a tenant given by its id.
    let o = OAuth::entra(TENANT, ENTRA_APP);
    assert_eq!(
        o.profile,
        Profile::Entra {
            tenant: TENANT.to_owned()
        }
    );
    assert_eq!(o.client_id, ENTRA_APP);
    let base = format!("https://login.microsoftonline.com/{TENANT}");
    assert_eq!(
        o.endpoints,
        Endpoints::Fixed {
            authorize: format!("{base}/oauth2/v2.0/authorize"),
            token: format!("{base}/oauth2/v2.0/token"),
            device: Some(format!("{base}/oauth2/v2.0/devicecode")),
            revoke: None,
            issuer: Some(format!("{base}/v2.0")),
            jwks: None,
            iss_param: false,
        }
    );
    assert_eq!(
        o.scopes,
        [
            "https://ai.azure.com/.default",
            "offline_access",
            "openid",
            "profile"
        ]
    );
    assert_eq!(o.redirect.host, LoopHost::Localhost);
    assert_eq!(o.redirect.path, "");
    assert_eq!(o.redirect.preferred_port, 0);
    assert!(o.device);
    assert_eq!(o.resource, None);
    let org = OAuth::entra("organizations", ENTRA_APP);
    assert!(matches!(
        &org.endpoints,
        Endpoints::Fixed { authorize, issuer: None, .. }
            if authorize == "https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize"
    ));

    // In the browser: sent back to http://localhost:<port> with no path,
    // answered at `/`; the exchange carries no scope.
    let mock = entra_mock(MockConfig::default());
    let o = entra_at(&mock, "organizations");
    let rec = record(&browser_sign_in(&o, &Earlier::default()));
    assert_eq!(rec.account.as_deref(), Some("test@example.invalid"));
    let a = &requests_to(&mock, "/authorize")[0];
    let redirect = a.param("redirect_uri").unwrap();
    let port = redirect.strip_prefix("http://localhost:").unwrap();
    assert!(port.parse::<u16>().is_ok(), "{redirect}");
    assert_eq!(a.param("client_id"), Some(ENTRA_APP));
    assert_eq!(a.param("ext_agent_host_id"), None);
    let t = &requests_to(&mock, "/token")[0];
    assert_eq!(t.param("redirect_uri"), Some(redirect));
    assert_eq!(t.param("scope"), None);
    // The old entry point signs Entra in the same way.
    let browser = MockBrowser::new();
    let cancel = AtomicBool::new(false);
    let pages = pages();
    let plain = sign_in_browser(
        &Ctx {
            transport: &PlainHttp,
            now: unix_now(),
            cancel: &cancel,
        },
        &o,
        &BrowserOpts {
            opener: &browser,
            pages: &pages,
            deadline: Duration::from_secs(10),
        },
        &mut |_| {},
    );
    browser.wait_idle();
    assert!(matches!(plain, Ok(SignedIn::Tokens(_))), "{plain:?}");
}

#[test]
fn entra_refresh_sends_original_scope() {
    let mock = entra_mock(MockConfig::default());
    let o = entra_at(&mock, "organizations");
    let cancel = AtomicBool::new(false);
    let cx = Ctx {
        transport: &PlainHttp,
        now: unix_now(),
        cancel: &cancel,
    };
    let rec = match sign_in_device(&cx, &o, &DeviceOpts::default(), &mut |_| {}).unwrap() {
        SignedIn::Tokens(rec) => *rec,
        other => panic!("expected tokens, got {other:?}"),
    };
    // The code sign-in asked for the profile's scopes.
    assert_eq!(
        requests_to(&mock, "/device")[0].param("scope"),
        Some("https://ai.azure.com/.default offline_access openid profile")
    );
    refresh(&cx, &o, &rec).unwrap();
    let renewal: Vec<Seen> = requests_to(&mock, "/token")
        .into_iter()
        .filter(|s| s.param("grant_type") == Some("refresh_token"))
        .collect();
    assert_eq!(renewal.len(), 1);
    assert_eq!(
        renewal[0].param("scope"),
        Some("https://ai.azure.com/.default offline_access openid profile")
    );
    assert_eq!(renewal[0].param("client_id"), Some(ENTRA_APP));
    assert_eq!(renewal[0].param("resource"), None);
}

fn device_sign_in(o: &OAuth) -> Result<SignedIn, OAuthError> {
    let cancel = AtomicBool::new(false);
    let cx = Ctx {
        transport: &PlainHttp,
        now: unix_now(),
        cancel: &cancel,
    };
    sign_in_device(&cx, o, &DeviceOpts::default(), &mut |_| {})
}

#[test]
fn entra_organizations_skips_issuer_equality() {
    // The mock's tokens name the mock as their issuer, not Microsoft.
    let mock = entra_mock(MockConfig::default());
    for tenant in ["organizations", "common", "consumers"] {
        let r = device_sign_in(&entra_at(&mock, tenant));
        assert!(matches!(r, Ok(SignedIn::Tokens(_))), "{tenant}: {r:?}");
    }
    // A tenant given by its id: the issuer is compared, and the mock's is
    // not Microsoft's for that tenant.
    let r = device_sign_in(&entra_at(&mock, TENANT));
    match r {
        Err(OAuthError::IdToken(why)) => {
            assert!(why.ends_with("(iss)"), "{why}");
            assert!(why.contains(TENANT), "{why}");
        }
        other => panic!("expected the issuer refused, got {other:?}"),
    }
}

#[test]
fn entra_id_token_signature_not_required() {
    // Unsigned identity tokens: Entra signs in (the token came straight
    // from the token endpoint), and no key is asked for.
    let mock = entra_mock(MockConfig {
        sign_id_token: false,
        ..MockConfig::default()
    });
    let rec = match device_sign_in(&entra_at(&mock, "organizations")).unwrap() {
        SignedIn::Tokens(rec) => *rec,
        other => panic!("expected tokens, got {other:?}"),
    };
    assert_eq!(rec.account.as_deref(), Some("test@example.invalid"));
    assert!(requests_to(&mock, "/jwks.json").is_empty());
    assert_eq!(rec.client_id, None);
    assert_eq!(rec.plan_usage, None);
    // The same server's tokens are refused for Sign in with ChatGPT, whose
    // guide asks for the signature check.
    let chatgpt = start_mock(MockConfig {
        client_id: profiles::CHATGPT_FIRST_CLIENT.to_owned(),
        issued_client_id: Some(ISSUED.to_owned()),
        iss_param: true,
        sign_id_token: false,
        ..MockConfig::default()
    });
    assert!(matches!(
        first_sign_in(&chatgpt_at(&chatgpt)).result,
        Err(OAuthError::IdToken(_))
    ));
}
