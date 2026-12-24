//! What a provider says about its models: each provider's models endpoint
//! (M8 stage 2, package M8-2a10), read page by page into
//! [`ReportedModel`]s.
//!
//! The endpoints and their fields, as each provider documents them (the M8
//! stage 2 brief, fact 19):
//!
//! - Anthropic: `GET /v1/models` with `limit` (at most 1000) and `after_id`
//!   for the next page; each entry's `id`, `max_input_tokens` (the context
//!   window), `max_tokens` (the most output tokens), `capabilities.effort`
//!   (`low` … `max`, each `{"supported": true|false}`) and
//!   `capabilities.image_input` (`{"supported": …}`, the leaf shape of the
//!   Models API reference in the claude-api skill bundled with Claude Code
//!   2.1.347, `shared/models.md`); `has_more` and `last_id` say whether and
//!   where to go on.
//! - OpenAI (Responses and Chat Completions, and the servers that speak
//!   them): `GET {base}/models`, each entry's `id` only (OpenAI reports no
//!   context window), one page.
//! - Gemini: `GET {base}/models`, each entry's `name`, `inputTokenLimit`
//!   and `outputTokenLimit`.
//!
//! Claude on Amazon Bedrock or Google Cloud and Bedrock's Converse have no
//! models endpoint OpenStation reads ([`models_request`] says so).

use super::{Kind, Provider};
use crate::chat::Effort;
use crate::http::HttpRequest;
use serde_json::{Value, json};

/// A model as its provider's models endpoint describes it. (Not
/// `ModelInfo`: that is a row of the price table, [`crate::usage`].)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReportedModel {
    /// Its id, as a request names it.
    pub id: String,
    /// Its context window in tokens, when the provider says.
    pub context: Option<u64>,
    /// The most output tokens of one turn, when the provider says.
    pub max_output: Option<u32>,
    /// The effort levels it takes (`low` … `max`, in that order); empty
    /// when the provider does not say.
    pub effort: Vec<String>,
    /// It reads pictures, when the provider says.
    pub images: Option<bool>,
}

impl ReportedModel {
    /// As JSON: `{"id", "context", "max_output", "effort", "images"}`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "context": self.context,
            "max_output": self.max_output,
            "effort": self.effort,
            "images": self.images,
        })
    }

    /// A model saved with [`ReportedModel::to_json`]; `None` without an id.
    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        let id = v.get("id")?.as_str()?.trim();
        if id.is_empty() {
            return None;
        }
        Some(Self {
            id: id.to_owned(),
            context: v.get("context").and_then(Value::as_u64),
            max_output: v
                .get("max_output")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok()),
            effort: v
                .get("effort")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .filter(|e| Effort::from_id(e).is_some())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            images: v.get("images").and_then(Value::as_bool),
        })
    }

    /// The effort levels it takes, as [`Effort`]s (those this version
    /// knows), in order.
    #[must_use]
    pub fn efforts(&self) -> Vec<Effort> {
        self.effort
            .iter()
            .filter_map(|e| Effort::from_id(e))
            .collect()
    }
}

/// The most models Anthropic's endpoint gives on one page (its `limit`).
pub const ANTHROPIC_PAGE: u32 = 1000;

/// How long a page of a models list may keep the transport waiting: one
/// minute (the list is short, and no model thinks before it comes).
// ASSUMPTION: an OpenStation choice, not a provider's figure.
pub const MODELS_TIMEOUT_MS: u32 = 60_000;

/// The request for one page of `p`'s models list (without sign-in
/// headers): `after` is the place the previous page named (Anthropic's
/// `last_id`, Gemini's `nextPageToken`), `None` for the first page. The
/// provider's own headers go with it, as with a turn (a gateway may need
/// them).
///
/// # Errors
/// The provider's route has no models endpoint OpenStation reads (Claude on
/// Amazon Bedrock or Google Cloud, Bedrock's Converse): the sentence says
/// to type the model's id.
pub fn models_request(p: &Provider, after: Option<&str>) -> Result<HttpRequest, String> {
    let base = p.base_url.trim_end_matches('/');
    let after = after.map(str::trim).filter(|a| !a.is_empty());
    let none = || {
        format!(
            "{} has no list of models that OpenStation can read (Claude on Amazon Bedrock or \
             Google Cloud, Bedrock's Converse); type the model's id (ai.model model=…)",
            p.id
        )
    };
    let (url, anthropic) = match p.kind {
        Kind::Anthropic => {
            if super::anthropic::Surface::of(p) != super::anthropic::Surface::Direct {
                return Err(none());
            }
            let limit = ANTHROPIC_PAGE.to_string();
            let mut q = vec![("limit", limit.as_str())];
            if let Some(a) = after {
                q.push(("after_id", a));
            }
            (
                format!("{base}/v1/models?{}", crate::http::form_urlencode(&q)),
                true,
            )
        }
        Kind::OpenAiResponses | Kind::OpenAiChat => (format!("{base}/models"), false),
        // ASSUMPTION: A13 of the M8 stage 2 brief: Gemini's paging
        // (`pageToken` asked, `nextPageToken` answered) was not shown on
        // the reference page read; the token is followed only when an
        // answer holds one [UNVERIFIED].
        Kind::Gemini => match after {
            Some(a) => (
                format!(
                    "{base}/models?{}",
                    crate::http::form_urlencode(&[("pageToken", a)])
                ),
                false,
            ),
            None => (format!("{base}/models"), false),
        },
        Kind::BedrockConverse => return Err(none()),
    };
    let mut r = HttpRequest {
        method: "GET".to_owned(),
        url,
        headers: Vec::new(),
        body: Vec::new(),
        purpose: netguard::Purpose::AiProvider,
        timeout_ms: Some(MODELS_TIMEOUT_MS),
    };
    if anthropic {
        r = r.header("anthropic-version", super::anthropic::VERSION);
    }
    for (k, v) in &p.headers {
        r = r.header(k, v);
    }
    Ok(r)
}

/// `v[a][b]…` is `true`.
fn flag(v: &Value, path: &[&str]) -> Option<bool> {
    let mut cur = v;
    for k in path {
        cur = cur.get(*k)?;
    }
    cur.as_bool()
}

/// One page of a models list in the provider's answer: the models, and
/// where the next page starts (`None`: this was the last).
///
/// # Errors
/// The answer is not JSON, or holds no list of models.
pub fn parse_models(
    kind: Kind,
    body: &[u8],
) -> Result<(Vec<ReportedModel>, Option<String>), String> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| "the provider's list of models is not JSON".to_owned())?;
    let no_list = || "the provider's answer holds no list of models".to_owned();
    fn text<'v>(e: &'v Value, k: &str) -> Option<&'v str> {
        e.get(k).and_then(Value::as_str).map(str::trim)
    }
    match kind {
        Kind::Anthropic => {
            let data = v
                .get("data")
                .and_then(Value::as_array)
                .ok_or_else(no_list)?;
            let models = data
                .iter()
                .filter_map(|e| {
                    let id = text(e, "id").filter(|i| !i.is_empty())?;
                    let caps = e.get("capabilities");
                    Some(ReportedModel {
                        id: id.to_owned(),
                        context: e.get("max_input_tokens").and_then(Value::as_u64),
                        max_output: e
                            .get("max_tokens")
                            .and_then(Value::as_u64)
                            .and_then(|n| u32::try_from(n).ok()),
                        effort: caps
                            .map(|c| {
                                Effort::ALL
                                    .iter()
                                    .filter(|l| {
                                        flag(c, &["effort", l.id(), "supported"]) == Some(true)
                                    })
                                    .map(|l| l.id().to_owned())
                                    .collect()
                            })
                            .unwrap_or_default(),
                        images: caps.and_then(|c| flag(c, &["image_input", "supported"])),
                    })
                })
                .collect();
            let next = if v.get("has_more").and_then(Value::as_bool) == Some(true) {
                text(&v, "last_id")
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
            } else {
                None
            };
            Ok((models, next))
        }
        // A compatible server may answer with the bare list.
        Kind::OpenAiResponses | Kind::OpenAiChat | Kind::BedrockConverse => {
            let data = v
                .get("data")
                .and_then(Value::as_array)
                .or_else(|| v.as_array())
                .ok_or_else(no_list)?;
            let models = data
                .iter()
                .filter_map(|e| {
                    let id = text(e, "id").filter(|i| !i.is_empty())?;
                    Some(ReportedModel {
                        id: id.to_owned(),
                        ..ReportedModel::default()
                    })
                })
                .collect();
            Ok((models, None))
        }
        Kind::Gemini => {
            let data = v
                .get("models")
                .and_then(Value::as_array)
                .ok_or_else(no_list)?;
            let models = data
                .iter()
                .filter_map(|e| {
                    let name = text(e, "name")?;
                    // ASSUMPTION: an entry's `name` is `models/<id>` (the
                    // form a request's address takes after `models/`); the
                    // prefix is taken off when it is there.
                    let id = name.strip_prefix("models/").unwrap_or(name).trim();
                    if id.is_empty() {
                        return None;
                    }
                    Some(ReportedModel {
                        id: id.to_owned(),
                        context: e.get("inputTokenLimit").and_then(Value::as_u64),
                        max_output: e
                            .get("outputTokenLimit")
                            .and_then(Value::as_u64)
                            .and_then(|n| u32::try_from(n).ok()),
                        effort: Vec::new(),
                        images: None,
                    })
                })
                .collect();
            let next = text(&v, "nextPageToken")
                .filter(|t| !t.is_empty())
                .map(str::to_owned);
            Ok((models, next))
        }
    }
}

/// The most pages one reading of a models list follows (a server that
/// always names a next page cannot keep it going).
pub const MAX_PAGES: usize = 20;

/// How much of one page is read: 8 MiB (a router that lists hundreds of
/// models with long descriptions writes more than a sign-in answer's
/// 1 MiB).
const PAGE_LIMIT: usize = 8 << 20;

impl crate::Client<'_> {
    /// `p`'s models list, every page (at most [`MAX_PAGES`]), each id once,
    /// in the provider's order. Signed in as a turn is (one sign-in again
    /// when a cached credential is refused); nothing is retried otherwise.
    ///
    /// # Errors
    /// See [`crate::TurnError`]: no sign-in ([`crate::TurnError::SignIn`]);
    /// a route without a models list, or no answer
    /// ([`crate::TurnError::Network`], with [`models_request`]'s sentence
    /// for the route); the provider refused (its status and words); it
    /// could not be reached ([`crate::TurnError::Offline`]); its answer
    /// could not be read ([`crate::TurnError::Stream`]).
    pub fn models(
        &self,
        p: &Provider,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<ReportedModel>, crate::TurnError> {
        self.models_of(p, cancel)
            .map_err(crate::client::scrub_error)
    }

    fn models_of(
        &self,
        p: &Provider,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<ReportedModel>, crate::TurnError> {
        use crate::TurnError;
        use crate::http::HttpError;
        use std::sync::atomic::Ordering;
        let mut out: Vec<ReportedModel> = Vec::new();
        let mut after: Option<String> = None;
        let mut signed_in_again = false;
        let mut pages = 0;
        while pages < MAX_PAGES {
            let mut http = models_request(p, after.as_deref()).map_err(TurnError::Network)?;
            crate::auth::apply(p, &mut http, &self.auth_ctx(cancel)).map_err(|e| {
                if cancel.load(Ordering::Relaxed) {
                    TurnError::Cancelled
                } else {
                    TurnError::SignIn(e.to_string())
                }
            })?;
            let mut body = Vec::new();
            let mut too_long = false;
            let sent = self.transport.send(
                &http,
                &mut |chunk| {
                    if body.len() + chunk.len() > PAGE_LIMIT {
                        too_long = true;
                        return false;
                    }
                    body.extend_from_slice(chunk);
                    true
                },
                cancel,
            );
            if cancel.load(Ordering::Relaxed) {
                return Err(TurnError::Cancelled);
            }
            if too_long {
                return Err(TurnError::Network(format!(
                    "the list of models from {} is longer than 8 MiB and was not read",
                    crate::http::error_host(&http.url)
                )));
            }
            let head = match sent {
                Ok(h) => h,
                Err(HttpError::Cancelled) => return Err(TurnError::Cancelled),
                Err(HttpError::Unreachable { host, why }) => {
                    return Err(TurnError::Offline { host, why });
                }
                Err(e) => return Err(TurnError::Network(e.to_string())),
            };
            if head.status == 200 {
                let (models, next) = parse_models(p.kind, &body).map_err(TurnError::Stream)?;
                for m in models {
                    if !out.iter().any(|o| o.id == m.id) {
                        out.push(m);
                    }
                }
                pages += 1;
                // A next page that is the one just read would never end.
                match next {
                    Some(n) if after.as_deref() != Some(n.as_str()) => after = Some(n),
                    _ => return Ok(out),
                }
                continue;
            }
            if crate::http::is_redirect(head.status) {
                return Err(TurnError::Status {
                    code: head.status,
                    message: crate::client::redirect_words(&http.url, head.header("location")),
                });
            }
            let refused = head.status == 401
                || (head.status == 403 && matches!(p.auth, super::Auth::AwsSigV4 { .. }));
            if refused && crate::auth::forget(p, &self.auth_ctx(cancel)) && !signed_in_again {
                signed_in_again = true;
                continue;
            }
            return Err(TurnError::Status {
                code: head.status,
                message: super::error_message(&body),
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn provider(kind: Kind, base: &str) -> Provider {
        let mut p = super::super::presets()
            .into_iter()
            .map(|x| x.provider)
            .find(|x| x.kind == kind)
            .unwrap();
        p.base_url = base.to_owned();
        p
    }

    // The bodies below are built from the documented response shapes (the
    // M8 stage 2 brief, fact 19, and the Models API reference of the
    // bundled claude-api skill); they are not captured answers.

    #[test]
    fn anthropic_models_page_parses_context_and_effort() {
        let body = json!({
            "data": [
                {"type": "model", "id": "claude-opus-5-5", "display_name": "Claude Opus 5.5",
                 "created_at": "2026-01-01T00:00:00Z",
                 "max_input_tokens": 1_000_000, "max_tokens": 128_000,
                 "capabilities": {
                    "image_input": {"supported": true},
                    "effort": {"supported": true, "low": {"supported": true},
                        "medium": {"supported": true}, "high": {"supported": true},
                        "xhigh": {"supported": true}, "max": {"supported": true}}}},
                {"type": "model", "id": "claude-haiku-4-5", "max_input_tokens": 200_000,
                 "max_tokens": 64_000,
                 "capabilities": {"image_input": {"supported": false},
                    "effort": {"supported": false, "low": {"supported": false},
                        "medium": {"supported": false}, "high": {"supported": false},
                        "xhigh": {"supported": false}, "max": {"supported": false}}}},
                {"type": "model", "id": "claude-older"}
            ],
            "has_more": true, "first_id": "claude-opus-5-5", "last_id": "claude-older"
        });
        let (models, next) = parse_models(Kind::Anthropic, body.to_string().as_bytes()).unwrap();
        assert_eq!(next.as_deref(), Some("claude-older"));
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "claude-opus-5-5");
        assert_eq!(models[0].context, Some(1_000_000));
        assert_eq!(models[0].max_output, Some(128_000));
        assert_eq!(models[0].effort, ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(models[0].efforts(), Effort::ALL.to_vec());
        assert_eq!(models[0].images, Some(true));
        assert_eq!(models[1].context, Some(200_000));
        assert!(models[1].effort.is_empty());
        assert_eq!(models[1].images, Some(false));
        // Nothing said: nothing known.
        assert_eq!(
            models[2],
            ReportedModel {
                id: "claude-older".into(),
                ..ReportedModel::default()
            }
        );
        // The last page.
        let last = json!({"data": [], "has_more": false, "last_id": null});
        let (m, next) = parse_models(Kind::Anthropic, last.to_string().as_bytes()).unwrap();
        assert!(m.is_empty() && next.is_none());
    }

    #[test]
    fn openai_models_have_no_context() {
        let body = json!({"object": "list", "data": [
            {"id": "gpt-6.2-sol", "object": "model", "created": 1_700_000_000, "owned_by": "openai"},
            {"id": "local-model", "object": "model", "created": 1, "owned_by": "me"},
            {"object": "model"}
        ]});
        for kind in [Kind::OpenAiResponses, Kind::OpenAiChat] {
            let (models, next) = parse_models(kind, body.to_string().as_bytes()).unwrap();
            assert!(next.is_none());
            let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
            assert_eq!(ids, ["gpt-6.2-sol", "local-model"]);
            assert!(models.iter().all(|m| m.context.is_none()
                && m.max_output.is_none()
                && m.effort.is_empty()
                && m.images.is_none()));
        }
        // Not a list, not JSON: said in words.
        assert_eq!(
            parse_models(Kind::OpenAiChat, b"{\"error\":1}").unwrap_err(),
            "the provider's answer holds no list of models"
        );
        assert_eq!(
            parse_models(Kind::OpenAiChat, b"<html>").unwrap_err(),
            "the provider's list of models is not JSON"
        );
    }

    #[test]
    fn gemini_models_parse_token_limits() {
        let body = json!({"models": [
            {"name": "models/gemini-helium", "displayName": "Gemini",
             "inputTokenLimit": 1_048_576, "outputTokenLimit": 65_536, "thinking": true},
            {"name": "models/other"}
        ], "nextPageToken": "page-2"});
        let (models, next) = parse_models(Kind::Gemini, body.to_string().as_bytes()).unwrap();
        assert_eq!(next.as_deref(), Some("page-2"));
        assert_eq!(models[0].id, "gemini-helium");
        assert_eq!(models[0].context, Some(1_048_576));
        assert_eq!(models[0].max_output, Some(65_536));
        assert_eq!(models[1].id, "other");
        assert_eq!(models[1].context, None);
        let (_, next) =
            parse_models(Kind::Gemini, json!({"models": []}).to_string().as_bytes()).unwrap();
        assert!(next.is_none());
    }

    #[test]
    fn each_provider_asks_its_own_endpoint() {
        let a = provider(Kind::Anthropic, "https://api.anthropic.com/");
        let r = models_request(&a, None).unwrap();
        assert_eq!(r.method, "GET");
        assert!(r.body.is_empty());
        assert_eq!(r.url, "https://api.anthropic.com/v1/models?limit=1000");
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k == "anthropic-version" && v == super::super::anthropic::VERSION)
        );
        assert_eq!(r.timeout_ms, Some(MODELS_TIMEOUT_MS));
        let r = models_request(&a, Some("claude x")).unwrap();
        assert_eq!(
            r.url,
            "https://api.anthropic.com/v1/models?limit=1000&after_id=claude+x"
        );
        let o = provider(Kind::OpenAiResponses, "https://api.openai.com/v1");
        let r = models_request(&o, None).unwrap();
        assert_eq!(r.url, "https://api.openai.com/v1/models");
        assert!(r.headers.is_empty());
        let c = provider(Kind::OpenAiChat, "http://localhost:11434/v1/");
        assert_eq!(
            models_request(&c, None).unwrap().url,
            "http://localhost:11434/v1/models"
        );
        let g = provider(
            Kind::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
        );
        assert_eq!(
            models_request(&g, None).unwrap().url,
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        assert_eq!(
            models_request(&g, Some("p2")).unwrap().url,
            "https://generativelanguage.googleapis.com/v1beta/models?pageToken=p2"
        );
        // A gateway's own headers go too.
        let mut gw = c.clone();
        gw.headers.push(("x-team".into(), "robots".into()));
        assert!(
            models_request(&gw, None)
                .unwrap()
                .headers
                .contains(&("x-team".into(), "robots".into()))
        );
        // The cloud routes have none.
        for p in super::super::presets().into_iter().map(|x| x.provider) {
            let cloud = p.kind == Kind::BedrockConverse
                || (p.kind == Kind::Anthropic && p.route != super::super::Route::Standard);
            let r = models_request(&p, None);
            assert_eq!(r.is_err(), cloud, "{}", p.id);
            if let Err(e) = r {
                assert!(e.contains("type the model's id"), "{e}");
            }
        }
    }

    /// Answers in turn, recording each request.
    struct Pages {
        answers: std::sync::Mutex<Vec<(u16, String)>>,
        seen: std::sync::Mutex<Vec<HttpRequest>>,
    }

    impl crate::http::Transport for Pages {
        fn send(
            &self,
            req: &HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &std::sync::atomic::AtomicBool,
        ) -> Result<crate::http::HttpHead, crate::http::HttpError> {
            self.seen.lock().unwrap().push(req.clone());
            let (status, body) = self.answers.lock().unwrap().remove(0);
            sink(body.as_bytes());
            Ok(crate::http::HttpHead {
                status,
                headers: Vec::new(),
            })
        }
    }

    fn read(
        p: &Provider,
        answers: Vec<(u16, String)>,
    ) -> (
        Result<Vec<ReportedModel>, crate::TurnError>,
        Vec<HttpRequest>,
    ) {
        let t = Pages {
            answers: std::sync::Mutex::new(answers),
            seen: std::sync::Mutex::new(Vec::new()),
        };
        let store = crate::secrets::MemoryStore::default();
        crate::secrets::SecretStore::set(&store, &crate::secrets::key_name(&p.id), "sk-test")
            .unwrap();
        let helpers = crate::secrets::Helpers::default();
        let env = crate::auth::MapEnv::default();
        let client = crate::Client {
            transport: &t,
            secrets: &store,
            helpers: &helpers,
            env: &env,
        };
        let r = client.models(p, &std::sync::atomic::AtomicBool::new(false));
        let seen = t.seen.lock().unwrap().clone();
        (r, seen)
    }

    #[test]
    fn the_client_follows_the_pages_signed_in() {
        let p = provider(Kind::Anthropic, "http://127.0.0.1:9");
        let page = |ids: &[&str], more: bool| {
            json!({"data": ids.iter().map(|i| json!({"id": i})).collect::<Vec<_>>(),
                "has_more": more, "last_id": ids.last()})
            .to_string()
        };
        let (r, seen) = read(
            &p,
            vec![
                (200, page(&["a", "b"], true)),
                // "b" again on the next page is kept once.
                (200, page(&["b", "c"], false)),
            ],
        );
        let ids: Vec<String> = r.unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert_eq!(seen.len(), 2);
        assert!(seen[1].url.ends_with("after_id=b"), "{}", seen[1].url);
        assert!(
            seen.iter().all(|r| r
                .headers
                .iter()
                .any(|(k, v)| k == "x-api-key" && v == "sk-test")),
            "every page signed in"
        );
        // A server that names the same next page again ends there.
        let (r, seen) = read(
            &p,
            vec![(200, page(&["a"], true)), (200, page(&["a"], true))],
        );
        assert_eq!(r.unwrap().len(), 1);
        assert_eq!(seen.len(), 2);
        // A refusal: its status and words, no list.
        let (r, _) = read(
            &p,
            vec![(
                404,
                json!({"type": "error", "error": {"type": "not_found_error", "message": "no such page"}})
                    .to_string(),
            )],
        );
        assert_eq!(
            r.unwrap_err(),
            crate::TurnError::Status {
                code: 404,
                message: "no such page".into()
            }
        );
        // An answer that is no list.
        let (r, _) = read(&p, vec![(200, "[]".into())]);
        assert!(matches!(r, Err(crate::TurnError::Stream(_))));
        // A cloud route asks nothing.
        let cloud = super::super::presets()
            .into_iter()
            .map(|x| x.provider)
            .find(|x| x.kind == Kind::BedrockConverse)
            .unwrap();
        let (r, seen) = read(&cloud, Vec::new());
        assert!(matches!(r, Err(crate::TurnError::Network(_))));
        assert!(seen.is_empty());
    }

    #[test]
    fn reported_models_round_trip() {
        let m = ReportedModel {
            id: "m".into(),
            context: Some(5),
            max_output: Some(7),
            effort: vec!["low".into(), "max".into()],
            images: Some(true),
        };
        assert_eq!(ReportedModel::from_json(&m.to_json()).unwrap(), m);
        assert!(ReportedModel::from_json(&json!({"id": " "})).is_none());
        // A level this version does not know is left out.
        let odd =
            ReportedModel::from_json(&json!({"id": "x", "effort": ["low", "ultra"]})).unwrap();
        assert_eq!(odd.effort, ["low"]);
    }
}
