//! Providers: which wire format, where, which model, and how to sign in.
//!
//! Four wire formats cover every provider (ADR-013): Anthropic Messages,
//! OpenAI Responses, OpenAI Chat Completions (also what Ollama, LM Studio,
//! llama.cpp, vLLM, OpenRouter, LiteLLM, Mistral, xAI, DeepSeek and Groq
//! speak) and Google Gemini. Each turns a [`ChatRequest`] into an HTTP
//! request and the streamed answer back into [`Event`]s and a [`Turn`].
//! A fifth, Amazon Bedrock's Converse ([`bedrock`]), reaches every model on
//! Bedrock; Claude on Bedrock and on Google Cloud takes the Anthropic body
//! on another [`Route`].

pub mod anthropic;
pub mod bedrock;
pub mod gemini;
pub mod openai_chat;
pub mod openai_responses;
// A provider's models endpoint (M8-2a10).
pub mod models;
pub use models::{ReportedModel, models_request, parse_models};

use crate::chat::{ChatRequest, Effort, Event, Turn};
use crate::http::HttpRequest;
use crate::sse;
use serde_json::{Value, json};

/// A wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Anthropic Messages (`/v1/messages`).
    Anthropic,
    /// OpenAI Responses (`/v1/responses`).
    OpenAiResponses,
    /// OpenAI Chat Completions (`/v1/chat/completions`) and compatible
    /// servers.
    OpenAiChat,
    /// Google Gemini (`:streamGenerateContent`).
    Gemini,
    /// Amazon Bedrock Converse (`/model/{id}/converse-stream`), answered
    /// in the AWS binary event stream; every model on Bedrock.
    BedrockConverse,
}

impl Kind {
    /// Every format.
    pub const ALL: [Self; 5] = [
        Self::Anthropic,
        Self::OpenAiResponses,
        Self::OpenAiChat,
        Self::Gemini,
        Self::BedrockConverse,
    ];

    /// Its name in settings.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAiResponses => "openai-responses",
            Self::OpenAiChat => "openai-chat",
            Self::Gemini => "gemini",
            Self::BedrockConverse => "bedrock-converse",
        }
    }

    /// The format a name means.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// How a wire format reaches its model. Only the Anthropic format has more
/// than one way (the body Anthropic documents for each cloud, see
/// [`anthropic::Surface`]); every other format takes its own path whatever
/// the route says. The route is stored with the provider, never guessed
/// from the address: a company gateway or a private endpoint has a host
/// name of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Route {
    /// The format's own path on the base address (also Claude in Microsoft
    /// Foundry, Azure OpenAI and Gemini on Google Cloud).
    #[default]
    Standard,
    /// Claude on Amazon Bedrock: the Anthropic body to
    /// `{base}/model/{id}/invoke-with-response-stream`, answered in the AWS
    /// binary event stream.
    BedrockInvoke,
    /// Claude on Google Cloud (Google managed): the Anthropic body to
    /// `{base}/models/{id}:streamRawPredict`, answered in Server-Sent
    /// Events.
    VertexRawPredict,
}

impl Route {
    /// Every route.
    pub const ALL: [Self; 3] = [Self::Standard, Self::BedrockInvoke, Self::VertexRawPredict];

    /// Its name in settings.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::BedrockInvoke => "bedrock-invoke",
            Self::VertexRawPredict => "vertex",
        }
    }

    /// The route a name means.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|r| r.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// The prefixes of an Amazon Bedrock inference profile id: "a prefix, a
/// period, and the base model ID" (Anthropic's Bedrock page; `global.`,
/// `us.`, `eu.`, `jp.`, `au.` in its model table, `apac.` and `us-gov.` as
/// the brief lists them).
const REGION_PREFIXES: [&str; 7] = ["global.", "us.", "eu.", "jp.", "au.", "apac.", "us-gov."];

/// The model a cloud's model id names, as Anthropic's own API spells it, so
/// that the thinking fields, the server-side fallback list and the price
/// table can be read for it. Lower case, with these taken off in this
/// order: an ARN up to its last `/` (`arn:aws:bedrock:…:inference-profile/`
/// or `…:foundation-model/`), one inference-profile region prefix
/// (`global.`, `us.`, …), `anthropic.`, a trailing `-v1:0` or `-v1`, and a
/// Google Cloud version `@yyyymmdd`. A date written with a hyphen stays.
///
/// `global.anthropic.claude-opus-5-5` and `claude-opus-5-5@20260101` are
/// `claude-opus-5-5`; `us.anthropic.claude-haiku-4-5-20251001-v1:0` is
/// `claude-haiku-4-5-20251001`. A name that is none of these comes back
/// lower-cased only (a Foundry deployment's own name tells nothing).
#[must_use]
pub fn base_model(id: &str) -> String {
    let mut m = id.trim().to_ascii_lowercase();
    if m.starts_with("arn:")
        && let Some(i) = m.rfind('/')
    {
        m = m[i + 1..].to_owned();
    }
    if let Some(rest) = REGION_PREFIXES.iter().find_map(|p| m.strip_prefix(p)) {
        m = rest.to_owned();
    }
    if let Some(rest) = m.strip_prefix("anthropic.") {
        m = rest.to_owned();
    }
    for suffix in ["-v1:0", "-v1"] {
        if let Some(rest) = m.strip_suffix(suffix) {
            m = rest.to_owned();
            break;
        }
    }
    if let Some((name, date)) = m.split_once('@')
        && date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
    {
        m = name.to_owned();
    }
    m
}

/// A path segment made from a model id, as an AWS or Google URI label is
/// sent: every byte outside RFC 3986's unreserved characters (`A`-`Z`,
/// `a`-`z`, `0`-`9`, `-`, `.`, `_`, `~`) as `%XX` in upper-case hex (Smithy
/// HTTP bindings: "Characters not defined as unreserved by RFC 3986 section
/// 2.3 MUST be percent-encoded"). `…-v1:0` goes as `…-v1%3A0`, an ARN's `/`
/// as `%2F`. Every model id in a Bedrock or Google address goes through
/// here: the request is signed as it is written, and a raw character that
/// the HTTP library escaped after the signature would break it.
#[must_use]
pub(crate) fn label(s: &str) -> String {
    crate::auth::sigv4::uri_encode(s.as_bytes(), false)
}

/// Where a key goes in a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyPlace {
    /// `x-api-key: <key>` (Anthropic).
    XApiKey,
    /// `Authorization: Bearer <key>` (OpenAI and most others; tokens).
    Bearer,
    /// `x-goog-api-key: <key>` (Gemini).
    GoogApiKey,
    /// A header of this name (`api-key` for Azure).
    Header(String),
}

impl KeyPlace {
    fn id(&self) -> String {
        match self {
            Self::XApiKey => "x-api-key".to_owned(),
            Self::Bearer => "bearer".to_owned(),
            Self::GoogApiKey => "x-goog-api-key".to_owned(),
            Self::Header(h) => format!("header:{h}"),
        }
    }

    fn from_id(s: &str) -> Self {
        match s {
            "x-api-key" => Self::XApiKey,
            "x-goog-api-key" => Self::GoogApiKey,
            s => s
                .strip_prefix("header:")
                .map_or(Self::Bearer, |h| Self::Header(h.to_owned())),
        }
    }

    /// The header for a key or token.
    #[must_use]
    pub fn header(&self, key: &str) -> (String, String) {
        match self {
            Self::XApiKey => ("x-api-key".to_owned(), key.to_owned()),
            Self::Bearer => ("Authorization".to_owned(), format!("Bearer {key}")),
            Self::GoogApiKey => ("x-goog-api-key".to_owned(), key.to_owned()),
            Self::Header(h) => (h.clone(), key.to_owned()),
        }
    }
}

/// How a provider is signed in to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Auth {
    /// No sign-in (servers on this computer or in the plant).
    None,
    /// A key kept in the OS credential store under the provider's id.
    StoredKey(KeyPlace),
    /// A key in an environment variable.
    EnvKey(KeyPlace, String),
    /// A command whose output is a token (company single sign-on,
    /// `ant auth print-credentials --access-token`, `gcloud …`), kept for
    /// `ttl_s` seconds.
    Helper {
        /// The command line.
        command: String,
        /// Where the token goes.
        place: KeyPlace,
        /// How long a token is reused (s).
        ttl_s: u64,
    },
    /// Requests signed with AWS Signature Version 4 (Amazon Bedrock and
    /// the other AWS routes).
    AwsSigV4 {
        /// Where the access keys come from.
        source: AwsSource,
        /// The AWS region of the endpoint (`us-east-1`); no default (AWS:
        /// "You must specify this value explicitly").
        region: String,
        /// The service name signed for (`bedrock`).
        service: String,
    },
    /// A token from the Azure CLI (`az account get-access-token`) for a
    /// Microsoft Entra resource, sent as `Authorization: Bearer` (Azure
    /// OpenAI, Claude in Microsoft Foundry); see [`crate::auth::azure`].
    AzureCli {
        /// The resource the token is for (`https://ai.azure.com`).
        resource: String,
    },
    /// Google's Application Default Credentials: the `authorized_user` file
    /// `gcloud auth application-default login` writes, whose refresh token
    /// is exchanged for an access token sent as `Authorization: Bearer`
    /// (Claude and Gemini on Google Cloud); see [`crate::auth::google`].
    GoogleAdc {
        /// The credentials file; `None`: where Google's libraries look
        /// (`GOOGLE_APPLICATION_CREDENTIALS`, else the gcloud folder).
        file: Option<String>,
    },
    /// A sign-in with OAuth 2.0 in the browser or with a code
    /// ([`crate::oauth`]): its tokens are kept in the OS credential store
    /// and renewed before they run out; OpenRouter's sign-in ends with a
    /// key kept like [`Auth::StoredKey`]. Boxed: its settings are several
    /// times the size of the other kinds'.
    OAuth(Box<crate::oauth::OAuth>),
}

/// Where AWS access keys come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AwsSource {
    /// The environment variables, then the profile named by `AWS_PROFILE`
    /// (or `default`).
    Default,
    /// The environment variables `AWS_ACCESS_KEY_ID`,
    /// `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`.
    Env,
    /// A profile of the AWS `config` and `credentials` files.
    Profile(String),
    /// The AWS CLI (`aws configure export-credentials`) for this profile:
    /// roles, `aws login` and whatever else the CLI resolves.
    Cli(String),
    /// A key pair kept in the OS credential store under the provider's id.
    Stored,
    /// A source this version does not know (written by a later version, or
    /// missing), kept as written so saving the settings again does not lose
    /// it. Nothing is signed with it: no other source stands in for it, so
    /// a request is never billed to keys the user did not choose.
    Unknown(String),
}

impl AwsSource {
    /// Its name in settings: `default`, `env`, `profile:<name>`,
    /// `aws-cli:<name>`, `stored` (an unknown source: the text it was read
    /// from).
    #[must_use]
    pub fn id(&self) -> String {
        match self {
            Self::Default => "default".to_owned(),
            Self::Env => "env".to_owned(),
            Self::Profile(p) => format!("profile:{p}"),
            Self::Cli(p) => format!("aws-cli:{p}"),
            Self::Stored => "stored".to_owned(),
            Self::Unknown(text) => text.clone(),
        }
    }

    /// The source a name means (`None` for a name it is not, or a profile
    /// without a name; [`Auth`] read from settings keeps such a name as
    /// [`AwsSource::Unknown`]).
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        let id = id.trim();
        let named = |rest: &str| {
            let rest = rest.trim();
            (!rest.is_empty()).then(|| rest.to_owned())
        };
        if let Some(p) = id.strip_prefix("profile:") {
            return named(p).map(Self::Profile);
        }
        if let Some(p) = id.strip_prefix("aws-cli:") {
            return named(p).map(Self::Cli);
        }
        match id {
            "default" => Some(Self::Default),
            "env" => Some(Self::Env),
            "stored" => Some(Self::Stored),
            _ => None,
        }
    }
}

impl Auth {
    fn to_json(&self) -> Value {
        match self {
            Self::None => json!({"type": "none"}),
            Self::StoredKey(p) => json!({"type": "stored", "place": p.id()}),
            Self::EnvKey(p, v) => json!({"type": "env", "place": p.id(), "var": v}),
            Self::Helper {
                command,
                place,
                ttl_s,
            } => json!({"type": "helper", "place": place.id(), "command": command, "ttl_s": ttl_s}),
            Self::AwsSigV4 {
                source,
                region,
                service,
            } => {
                json!({"type": "aws", "source": source.id(), "region": region, "service": service})
            }
            Self::AzureCli { resource } => json!({"type": "azure-cli", "resource": resource}),
            Self::GoogleAdc { file } => json!({"type": "adc", "file": file}),
            Self::OAuth(o) => oauth_to_json(o),
        }
    }

    fn from_json(v: &Value) -> Self {
        let place = KeyPlace::from_id(v.get("place").and_then(Value::as_str).unwrap_or("bearer"));
        let text = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match v.get("type").and_then(Value::as_str).unwrap_or("none") {
            // A source OpenStation does not know (written by a later
            // version, or missing) stays unknown and signs nothing, as an
            // unknown `type` reads back as `None`: falling back to the
            // default chain could sign with other keys of the environment.
            "aws" => Self::AwsSigV4 {
                source: {
                    let s = text("source");
                    AwsSource::from_id(&s).unwrap_or(AwsSource::Unknown(s))
                },
                region: text("region"),
                service: text("service"),
            },
            "azure-cli" => Self::AzureCli {
                resource: text("resource"),
            },
            // No file (or an empty one): where Google's libraries look.
            "adc" => Self::GoogleAdc {
                file: Some(text("file").trim().to_owned()).filter(|f| !f.is_empty()),
            },
            // A sign-in this version cannot read whole (an unknown profile,
            // no endpoints) signs nothing, like an unknown `type`.
            "oauth" => oauth_from_json(v).map_or(Self::None, |o| Self::OAuth(Box::new(o))),
            "stored" => Self::StoredKey(place),
            "env" => Self::EnvKey(
                place,
                v.get("var")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            "helper" => Self::Helper {
                command: v
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                place,
                ttl_s: v.get("ttl_s").and_then(Value::as_u64).unwrap_or(300),
            },
            _ => Self::None,
        }
    }
}

/// An OAuth sign-in as JSON (no secret: the tokens live in the OS store):
/// `{"type": "oauth", "profile": "oidc" | "entra" | "chatgpt" |
/// "openrouter-key", "tenant" (Entra only), "client_id", "scopes",
/// "resource", "endpoints": {"discover": issuer} | {"authorize", "token",
/// "device", "revoke", "issuer", "jwks", "iss_param"}, "redirect": {"host":
/// "127.0.0.1" | "localhost", "path", "port"}, "place", "device"}`.
fn oauth_to_json(o: &crate::oauth::OAuth) -> Value {
    use crate::oauth::{Endpoints, Profile};
    let (profile, tenant) = match &o.profile {
        Profile::Oidc => ("oidc", None),
        Profile::Entra { tenant } => ("entra", Some(tenant)),
        Profile::ChatGpt => ("chatgpt", None),
        Profile::OpenRouterKey => ("openrouter-key", None),
    };
    let endpoints = match &o.endpoints {
        Endpoints::Discover { issuer } => json!({"discover": issuer}),
        Endpoints::Fixed {
            authorize,
            token,
            device,
            revoke,
            issuer,
            jwks,
            iss_param,
        } => json!({
            "authorize": authorize,
            "token": token,
            "device": device,
            "revoke": revoke,
            "issuer": issuer,
            "jwks": jwks,
            "iss_param": iss_param,
        }),
    };
    let mut v = json!({
        "type": "oauth",
        "profile": profile,
        "client_id": o.client_id,
        "scopes": o.scopes,
        "resource": o.resource,
        "endpoints": endpoints,
        "redirect": {
            "host": o.redirect.host.name(),
            "path": o.redirect.path,
            "port": o.redirect.preferred_port,
        },
        "place": o.place.id(),
        "device": o.device,
    });
    if let Some(tenant) = tenant {
        v["tenant"] = json!(tenant);
    }
    v
}

/// An OAuth sign-in written by [`oauth_to_json`]; `None` when it cannot be
/// read whole (an unknown profile or host, no endpoints).
fn oauth_from_json(v: &Value) -> Option<crate::oauth::OAuth> {
    use crate::oauth::{Endpoints, LoopHost, OAuth, Profile, Redirect};
    let text = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
    let profile = match v.get("profile")?.as_str()? {
        "oidc" => Profile::Oidc,
        "entra" => Profile::Entra {
            tenant: text(v, "tenant").filter(|t| !t.trim().is_empty())?,
        },
        "chatgpt" => Profile::ChatGpt,
        "openrouter-key" => Profile::OpenRouterKey,
        _ => return None,
    };
    let e = v.get("endpoints")?;
    let endpoints = match text(e, "discover") {
        Some(issuer) => Endpoints::Discover { issuer },
        None => Endpoints::Fixed {
            authorize: text(e, "authorize")?,
            token: text(e, "token")?,
            device: text(e, "device"),
            revoke: text(e, "revoke"),
            issuer: text(e, "issuer"),
            jwks: text(e, "jwks"),
            iss_param: e.get("iss_param").and_then(Value::as_bool).unwrap_or(false),
        },
    };
    let r = v.get("redirect")?;
    let host = match r.get("host")?.as_str()? {
        "127.0.0.1" => LoopHost::Ip4,
        "localhost" => LoopHost::Localhost,
        _ => return None,
    };
    let redirect = Redirect {
        host,
        path: text(r, "path").unwrap_or_default(),
        preferred_port: u16::try_from(r.get("port").and_then(Value::as_u64).unwrap_or(0)).ok()?,
    };
    Some(OAuth {
        profile,
        client_id: text(v, "client_id").unwrap_or_default(),
        scopes: v
            .get("scopes")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        resource: text(v, "resource"),
        endpoints,
        redirect,
        place: KeyPlace::from_id(v.get("place").and_then(Value::as_str).unwrap_or("bearer")),
        device: v.get("device").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// Most fallback models a provider keeps (the rest of a longer list in a
/// settings file is not read).
pub const MAX_FALLBACKS: usize = 3;

/// A model to try when a provider cannot answer (overloaded, rate limited,
/// out of credit, unreachable, no such model, or the model declined): the
/// client-side fallback chain of [`crate::Client::turn_chain`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackTarget {
    /// Another provider the user set up, by its id; `None`: the same
    /// provider.
    pub provider: Option<String>,
    /// The model to ask.
    pub model: String,
}

impl FallbackTarget {
    /// As JSON: `{"provider": "openai", "model": "gpt-6.2-sol"}`, or
    /// `{"model": "…"}` for the same provider.
    #[must_use]
    pub fn to_json(&self) -> Value {
        match &self.provider {
            Some(p) => json!({"provider": p, "model": self.model}),
            None => json!({"model": self.model}),
        }
    }

    /// A target saved with [`FallbackTarget::to_json`]; `None` without a
    /// model. An empty provider means the same provider.
    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        let model = v.get("model")?.as_str()?.trim();
        if model.is_empty() {
            return None;
        }
        Some(Self {
            provider: v
                .get("provider")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned),
            model: model.to_owned(),
        })
    }
}

/// A provider the user set up.
#[derive(Debug, Clone, PartialEq)]
pub struct Provider {
    /// The user's name for it (`anthropic`, `ollama`, `company-gateway`).
    pub id: String,
    /// Its wire format.
    pub kind: Kind,
    /// Its address (`https://api.anthropic.com`, `http://localhost:11434/v1`).
    pub base_url: String,
    /// The model used.
    pub model: String,
    /// How it is signed in to.
    pub auth: Auth,
    /// More headers (gateways).
    pub headers: Vec<(String, String)>,
    /// How hard to think (models that take it).
    pub effort: Option<Effort>,
    /// Most output tokens per turn.
    pub max_output: u32,
    /// The context window when known better than the catalog (tokens).
    pub context_window: Option<u64>,
    /// Send the small tool set (one tool for every command), for models
    /// with little context.
    pub compact_tools: bool,
    /// The models tried, in order, when this one cannot answer (at most
    /// [`MAX_FALLBACKS`]; empty: none).
    pub fallbacks: Vec<FallbackTarget>,
    /// How the wire format reaches the model (the Anthropic format on
    /// Amazon Bedrock or Google Cloud; [`Route::Standard`] otherwise).
    pub route: Route,
    /// How long, in seconds, an answer may keep a turn waiting (for its
    /// head, and between two pieces of the stream); `None`: the default,
    /// [`DEFAULT_TIMEOUT_S`], or [`LOCAL_TIMEOUT_S`] for a provider on this
    /// computer ([`timeout_ms`]).
    pub timeout_s: Option<u32>,
}

/// How long a provider's answer may keep a turn waiting when the provider
/// sets no time-out: 5 minutes (a model may think that long before it
/// writes).
pub const DEFAULT_TIMEOUT_S: u32 = 300;

/// The same for a provider on this computer, whose model may run slowly on
/// its processor: 10 minutes.
pub const LOCAL_TIMEOUT_S: u32 = 600;

/// The time-out of a turn's request to `p`, in milliseconds: its own
/// `timeout_s`, else [`LOCAL_TIMEOUT_S`] for a provider on this computer
/// and [`DEFAULT_TIMEOUT_S`] for every other. Zero is read as not set.
#[must_use]
pub fn timeout_ms(p: &Provider) -> u32 {
    let s = p.timeout_s.filter(|&s| s > 0).unwrap_or(if p.is_local() {
        LOCAL_TIMEOUT_S
    } else {
        DEFAULT_TIMEOUT_S
    });
    s.saturating_mul(1000)
}

impl Provider {
    /// The provider runs on this computer or in the plant (nothing leaves
    /// the network): its address is local.
    #[must_use]
    pub fn is_local(&self) -> bool {
        crate::http::Url::parse(&self.base_url).is_ok_and(|u| u.is_local())
    }

    /// As JSON (no secrets: keys live in the OS store). `route` is written
    /// only when it is not [`Route::Standard`], and `timeout_s` only when
    /// set, so the settings of every other provider read as before.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "id": self.id,
            "kind": self.kind.id(),
            "base_url": self.base_url,
            "model": self.model,
            "auth": self.auth.to_json(),
            "headers": self.headers.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
            "effort": self.effort.map(Effort::id),
            "max_output": self.max_output,
            "context_window": self.context_window,
            "compact_tools": self.compact_tools,
            "fallbacks": self.fallbacks.iter().map(FallbackTarget::to_json).collect::<Vec<_>>(),
        });
        if self.route != Route::Standard {
            v["route"] = json!(self.route.id());
        }
        if let Some(s) = self.timeout_s {
            v["timeout_s"] = json!(s);
        }
        v
    }

    /// A provider saved with [`Provider::to_json`]. A missing `timeout_s`
    /// (files written before time-outs existed), zero, or one that is not a
    /// whole number of seconds is none. A missing `route` is
    /// [`Route::Standard`] (files written before routes existed); a route
    /// this version does not know makes the provider unreadable, as an
    /// unknown `kind` does: sending its body down another route would only
    /// fail at the provider.
    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let route = match v.get("route") {
            None | Some(Value::Null) => Route::Standard,
            Some(r) => Route::from_id(r.as_str()?)?,
        };
        Some(Self {
            id: s("id")?,
            kind: Kind::from_id(&s("kind")?)?,
            base_url: s("base_url")?,
            model: s("model")?,
            auth: v.get("auth").map_or(Auth::None, Auth::from_json),
            headers: v
                .get("headers")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|h| {
                            Some((
                                h.get(0)?.as_str()?.to_owned(),
                                h.get(1)?.as_str()?.to_owned(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            effort: s("effort").and_then(|e| Effort::from_id(&e)),
            max_output: v
                .get("max_output")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(16_000),
            context_window: v.get("context_window").and_then(Value::as_u64),
            compact_tools: v
                .get("compact_tools")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            // Files written before fallbacks existed have none.
            fallbacks: v
                .get("fallbacks")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(FallbackTarget::from_json)
                        .take(MAX_FALLBACKS)
                        .collect()
                })
                .unwrap_or_default(),
            route,
            timeout_s: v
                .get("timeout_s")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n > 0),
        })
    }
}

/// A ready-made provider to start from (the user adds the key).
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    /// Its name in menus.
    pub title: &'static str,
    /// The provider it makes.
    pub provider: Provider,
    /// What the user must do (where the key comes from).
    pub note: &'static str,
}

fn preset(
    title: &'static str,
    id: &str,
    kind: Kind,
    base_url: &str,
    model: &str,
    auth: Auth,
    note: &'static str,
) -> Preset {
    Preset {
        title,
        provider: Provider {
            id: id.to_owned(),
            kind,
            base_url: base_url.to_owned(),
            model: model.to_owned(),
            auth,
            headers: Vec::new(),
            effort: None,
            max_output: 32_000,
            context_window: None,
            compact_tools: false,
            fallbacks: Vec::new(),
            route: Route::Standard,
            timeout_s: None,
        },
        note,
    }
}

/// A preset whose provider takes `route`.
fn on_route(route: Route, mut p: Preset) -> Preset {
    p.provider.route = route;
    p
}

/// AWS Signature Version 4 for Amazon Bedrock (signing name `bedrock`, the
/// `signingName` of botocore's `bedrock-runtime` service description) with
/// the keys of the environment or the default profile.
fn aws_default(region: &str) -> Auth {
    Auth::AwsSigV4 {
        source: AwsSource::Default,
        region: region.to_owned(),
        service: "bedrock".to_owned(),
    }
}

/// The ready-made providers. Addresses and model names are each
/// provider's documented ones (decisions.md, M8 stage 2); the local
/// servers use their documented default ports.
#[must_use]
pub fn presets() -> Vec<Preset> {
    let mut v = vec![
        preset(
            "Anthropic (Claude), API key",
            "anthropic",
            Kind::Anthropic,
            "https://api.anthropic.com",
            "claude-opus-5-5",
            Auth::StoredKey(KeyPlace::XApiKey),
            "A key from the Claude Console (console.anthropic.com).",
        ),
        preset(
            "Anthropic (Claude), Console sign-in with ant",
            "anthropic-console",
            Kind::Anthropic,
            "https://api.anthropic.com",
            "claude-opus-5-5",
            Auth::Helper {
                command: "ant auth print-credentials --access-token".to_owned(),
                place: KeyPlace::Bearer,
                ttl_s: 300,
            },
            "Sign in once with `ant auth login` (Anthropic's CLI); OpenStation asks it for a token.",
        ),
        preset(
            "OpenAI, API key",
            "openai",
            Kind::OpenAiResponses,
            "https://api.openai.com/v1",
            "gpt-6.2-sol",
            Auth::StoredKey(KeyPlace::Bearer),
            "A key from platform.openai.com.",
        ),
        preset(
            "Google Gemini, API key",
            "gemini",
            Kind::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-helium",
            Auth::StoredKey(KeyPlace::GoogApiKey),
            "A key from Google AI Studio (aistudio.google.com).",
        ),
        preset(
            "Ollama (this computer)",
            "ollama",
            Kind::OpenAiChat,
            "http://localhost:11434/v1",
            "qwen3",
            Auth::None,
            "Ollama running here; nothing leaves this computer. Pull a model with tools first.",
        ),
        preset(
            "LM Studio (this computer)",
            "lmstudio",
            Kind::OpenAiChat,
            "http://localhost:1234/v1",
            "local-model",
            Auth::None,
            "LM Studio's server running here; nothing leaves this computer.",
        ),
        preset(
            "OpenRouter",
            "openrouter",
            Kind::OpenAiChat,
            "https://openrouter.ai/api/v1",
            "openrouter/auto",
            Auth::StoredKey(KeyPlace::Bearer),
            "A key from openrouter.ai; one key for many models (set the model to one from its list).",
        ),
        preset(
            "Any OpenAI-compatible server",
            "custom",
            Kind::OpenAiChat,
            "https://example.invalid/v1",
            "model",
            Auth::StoredKey(KeyPlace::Bearer),
            "A company gateway (LiteLLM, Portkey), vLLM, llama.cpp, Mistral, xAI, DeepSeek, Groq: its address, model and key.",
        ),
        // Company clouds (decisions.md, M8 stage 3). The addresses hold an
        // example resource name, `my-resource`, which the user replaces
        // (`auth::azure::openai_base_url` and `foundry_base_url` build them).
        preset(
            "Azure OpenAI (Microsoft Foundry)",
            "azure-openai",
            Kind::OpenAiResponses,
            "https://my-resource.openai.azure.com/openai/v1",
            "my-deployment",
            Auth::StoredKey(KeyPlace::Header("api-key".to_owned())),
            "Your resource's name in the address in place of my-resource, and a deployment's name as the model; a key of the resource, or the Azure CLI's sign-in (az login).",
        ),
        preset(
            "Claude in Microsoft Foundry",
            "foundry-claude",
            Kind::Anthropic,
            "https://my-resource.services.ai.azure.com/anthropic",
            "claude-opus-5-5",
            Auth::StoredKey(KeyPlace::XApiKey),
            "Your resource's name in the address in place of my-resource, and the Claude deployment's name as the model; a key of the resource, or the Azure CLI's sign-in (az login).",
        ),
        // Amazon Bedrock (decisions.md, M8 stage 3, package M8-3b-4). The
        // addresses and the sign-in hold an example region, `us-east-1`,
        // which the user replaces (`bedrock::runtime_base_url` builds the
        // address). The model ids are the ones Anthropic's and AWS's pages
        // show; the user may type any other.
        on_route(
            Route::BedrockInvoke,
            preset(
                "Claude on Amazon Bedrock (AWS sign-in)",
                "bedrock-claude",
                Kind::Anthropic,
                "https://bedrock-runtime.us-east-1.amazonaws.com",
                "global.anthropic.claude-opus-5-5",
                aws_default("us-east-1"),
                "Your AWS region in place of us-east-1, in the address and in the sign-in; the AWS keys come from the environment or the AWS profile (AWS_PROFILE, else default). Pass the inference profile id as the model (global.anthropic..., us.anthropic...).",
            ),
        ),
        on_route(
            Route::BedrockInvoke,
            preset(
                "Claude on Amazon Bedrock, API key",
                "bedrock-claude-key",
                Kind::Anthropic,
                "https://bedrock-runtime.us-east-1.amazonaws.com",
                "global.anthropic.claude-opus-5-5",
                Auth::StoredKey(KeyPlace::Bearer),
                "Your AWS region in the address in place of us-east-1, and an Amazon Bedrock API key (or the sign-in env:AWS_BEARER_TOKEN_BEDROCK for the key in that variable).",
            ),
        ),
        preset(
            "Amazon Bedrock, any model (Converse)",
            "bedrock-converse",
            Kind::BedrockConverse,
            "https://bedrock-runtime.us-east-1.amazonaws.com",
            "us.anthropic.claude-sonnet-4-6",
            aws_default("us-east-1"),
            "Your AWS region in place of us-east-1, in the address and in the sign-in, and any Bedrock model id or inference profile; the AWS keys come from the environment or the AWS profile (AWS_PROFILE, else default).",
        ),
        // Google Cloud (decisions.md, M8 stage 3, package M8-3b-6). The
        // addresses hold an example project, `my-project`, at the global
        // location, which the user replaces (`auth::google::vertex_claude_base_url`
        // and `vertex_gemini_base_url` build them). The sign-in is Google's
        // Application Default Credentials.
        on_route(
            Route::VertexRawPredict,
            preset(
                "Claude on Google Cloud (Vertex AI)",
                "vertex-claude",
                Kind::Anthropic,
                "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/publishers/anthropic",
                "claude-opus-5-5",
                Auth::GoogleAdc { file: None },
                "Your Google Cloud project in the address in place of my-project (and your location in place of global, if you use another); sign in once with `gcloud auth application-default login`. Regional locations serve Claude Sonnet 4.6 and earlier only.",
            ),
        ),
        // ASSUMPTION: the model id of the Gemini API preset; Google's Vertex
        // pages read for the brief name no Gemini model id, so the user may
        // have to type the one their project lists (docs/decisions.md,
        // package M8-3b-6).
        // ASSUMPTION: A-c13 and A-c15 of the M8 stage 3 brief
        // (docs/plan/m8-s3-clouds.md), both [UNVERIFIED]: Vertex honours
        // `?alt=sse` on `:streamGenerateContent` (else the stream is a JSON
        // array, which `gemini.rs` does not read), and Vertex takes the Gemini
        // API's `parametersJsonSchema` on function declarations and its
        // `thinkingLevel` values. The brief asks for a check of Vertex's
        // FunctionDeclaration and ThinkingConfig reference pages before this
        // preset ships to users; it has not been done.
        preset(
            "Gemini on Google Cloud (Vertex AI)",
            "vertex-gemini",
            Kind::Gemini,
            "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global/publishers/google",
            "gemini-helium",
            Auth::GoogleAdc { file: None },
            "Your Google Cloud project in the address in place of my-project (and your location in place of global, if you use another), and a Gemini model your project offers; sign in once with `gcloud auth application-default login`.",
        ),
    ];
    v.extend(sign_in_presets());
    for p in &mut v {
        if p.provider.is_local() {
            p.provider.compact_tools = true;
        }
    }
    v
}

/// The ready-made providers that sign in with OAuth in the browser
/// (decisions.md, package M8-3a5): Sign in with ChatGPT (the address and
/// the example model of OpenAI's guide for open-source apps, which also
/// names the button "Continue with ChatGPT") and OpenRouter's sign-in that
/// ends with a key. Microsoft Entra ID and other OpenID Connect servers are
/// sign-in kinds for any provider, not presets: their address is the
/// user's own resource or gateway.
fn sign_in_presets() -> Vec<Preset> {
    use crate::oauth::OAuth;
    vec![
        // ASSUMPTION: OpenStation counts as an "open-source and locally
        // hosted" app for Sign in with ChatGPT, and the user's plan is one
        // the guide names (Plus, Pro); [UNVERIFIED] until a real sign-in
        // (docs/decisions.md, package M8-3a5).
        preset(
            "ChatGPT plan (Sign in with ChatGPT)",
            "chatgpt",
            Kind::OpenAiResponses,
            crate::oauth::profiles::CHATGPT_RESOURCE,
            "gpt-6.1-sol",
            Auth::OAuth(Box::new(OAuth::chatgpt())),
            "Your ChatGPT Plus or Pro plan, no key: Continue with ChatGPT in Preferences, AI providers (or ai.provider.signin id=chatgpt), then pick a model from the list it gives. Not yet tried with a real account.",
        ),
        preset(
            "OpenRouter, sign in",
            "openrouter-signin",
            Kind::OpenAiChat,
            "https://openrouter.ai/api/v1",
            "openrouter/auto",
            Auth::OAuth(Box::new(OAuth::openrouter())),
            "Sign in at openrouter.ai in the browser: OpenRouter gives OpenStation a key, kept like a pasted one (no credit limit and no expiry unless you set them there).",
        ),
    ]
}

/// Why a stream could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireError {
    /// What the provider said.
    pub message: String,
    /// Trying again may work (overloaded, a server error mid-stream).
    pub retryable: bool,
}

impl WireError {
    fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
}

/// A turn being read from a stream.
pub trait Decoder: Send {
    /// One event of the stream.
    ///
    /// # Errors
    /// The provider sent an error in the stream.
    fn on_event(&mut self, ev: &sse::Event, out: &mut Vec<Event>) -> Result<(), WireError>;
    /// The stream ended: the turn.
    ///
    /// # Errors
    /// The stream ended without a turn.
    fn finish(self: Box<Self>) -> Result<Turn, WireError>;
}

/// The HTTP request for a turn (without sign-in headers), with the
/// provider's time-out ([`timeout_ms`]).
#[must_use]
pub fn request(p: &Provider, req: &ChatRequest<'_>) -> HttpRequest {
    let mut r = match p.kind {
        Kind::Anthropic => anthropic::request(p, req),
        Kind::OpenAiResponses => openai_responses::request(p, req),
        Kind::OpenAiChat => openai_chat::request(p, req),
        Kind::Gemini => gemini::request(p, req),
        Kind::BedrockConverse => bedrock::request(p, req),
    };
    r.timeout_ms = Some(timeout_ms(p));
    // InvokeModel reads betas from the body, not from a header (Anthropic's
    // Bedrock page): `anthropic::request` has put them there.
    let betas_in_body = anthropic::Surface::of(p) == anthropic::Surface::BedrockInvoke;
    for (k, v) in &p.headers {
        if betas_in_body && k.trim().eq_ignore_ascii_case("anthropic-beta") {
            continue;
        }
        r = r.header(k, v);
    }
    r
}

/// A decoder for a turn of this provider.
#[must_use]
pub fn decoder(p: &Provider) -> Box<dyn Decoder> {
    match p.kind {
        Kind::Anthropic => match anthropic::Surface::of(p) {
            anthropic::Surface::BedrockInvoke => Box::new(bedrock::InvokeStream::new(&p.model)),
            anthropic::Surface::Direct | anthropic::Surface::VertexRaw => {
                Box::new(anthropic::Stream::new(&p.model))
            }
        },
        Kind::OpenAiResponses => Box::new(openai_responses::Stream::new(&p.model)),
        Kind::OpenAiChat => Box::new(openai_chat::Stream::new(&p.model)),
        Kind::Gemini => Box::new(gemini::Stream::new(&p.model)),
        Kind::BedrockConverse => Box::new(bedrock::ConverseStream::new(&p.model)),
    }
}

/// How this provider frames its streamed answers: Amazon Bedrock's routes
/// (Converse, and Claude through InvokeModel) answer in the AWS binary
/// event stream ("For streaming, the content type in the response is
/// always set to `application/vnd.amazon.eventstream`", AWS's
/// InvokeModelWithResponseStream reference); every other format and route
/// streams Server-Sent Events.
#[must_use]
pub fn framing(p: &Provider) -> crate::client::Framing {
    match p.kind {
        Kind::BedrockConverse => crate::client::Framing::EventStream,
        Kind::Anthropic if anthropic::Surface::of(p) == anthropic::Surface::BedrockInvoke => {
            crate::client::Framing::EventStream
        }
        Kind::Anthropic | Kind::OpenAiResponses | Kind::OpenAiChat | Kind::Gemini => {
            crate::client::Framing::Sse
        }
    }
}

/// The provider's error message in an error body (JSON or text).
#[must_use]
pub fn error_message(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    if let Ok(v) = serde_json::from_str::<Value>(&text) {
        for path in [
            &["error", "message"][..],
            &["message"][..],
            &["error"][..],
            &["detail"][..],
        ] {
            let mut cur = &v;
            let mut found = true;
            for k in path {
                match cur.get(*k) {
                    Some(n) => cur = n,
                    None => {
                        found = false;
                        break;
                    }
                }
            }
            if found && let Some(s) = cur.as_str() {
                return s.to_owned();
            }
        }
        if let Some(arr) = v.as_array()
            && let Some(m) = arr
                .first()
                .and_then(|e| e.get("error"))
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
        {
            return m.to_owned();
        }
    }
    let t = text.trim();
    if t.len() > 400 {
        format!(
            "{}…",
            &t[..t.char_indices().nth(400).map_or(t.len(), |(i, _)| i)]
        )
    } else {
        t.to_owned()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn providers_round_trip_and_presets_are_sane() {
        for p in presets() {
            assert_eq!(
                Provider::from_json(&p.provider.to_json()).unwrap(),
                p.provider
            );
            assert!(
                crate::http::Url::parse(&p.provider.base_url).is_ok(),
                "{}",
                p.title
            );
        }
        assert!(
            presets()
                .iter()
                .any(|p| p.provider.is_local() && p.provider.compact_tools)
        );
        assert_eq!(
            error_message(br#"{"type":"error","error":{"type":"x","message":"bad key"}}"#),
            "bad key"
        );
        assert_eq!(
            error_message(br#"[{"error":{"code":429,"message":"quota"}}]"#),
            "quota"
        );
        assert_eq!(error_message(b"plain text"), "plain text");
        assert_eq!(
            KeyPlace::Bearer.header("k"),
            ("Authorization".into(), "Bearer k".into())
        );
    }

    /// A turn's request for `p`, as the client builds it.
    fn turn_request(p: &Provider) -> HttpRequest {
        request(
            p,
            &ChatRequest {
                model: &p.model,
                system: "",
                messages: &[crate::chat::Message::user("q")],
                tools: &[],
                max_output: 1,
                effort: None,
            },
        )
    }

    #[test]
    fn timeout_reaches_the_request() {
        let by_id = |id: &str| {
            presets()
                .into_iter()
                .find(|x| x.provider.id == id)
                .unwrap()
                .provider
        };
        // No time-out of its own: 5 minutes for a provider elsewhere, 10
        // for one on this computer, on every wire format and route.
        for preset in presets() {
            let p = preset.provider;
            let want = if p.is_local() { 600_000 } else { 300_000 };
            assert_eq!(turn_request(&p).timeout_ms, Some(want), "{}", p.id);
        }
        assert_eq!(turn_request(&by_id("anthropic")).timeout_ms, Some(300_000));
        assert_eq!(turn_request(&by_id("ollama")).timeout_ms, Some(600_000));
        // Its own: that many seconds, local or not.
        let mut p = by_id("anthropic");
        p.timeout_s = Some(45);
        assert_eq!(turn_request(&p).timeout_ms, Some(45_000));
        let mut p = by_id("lmstudio");
        p.timeout_s = Some(1_200);
        assert_eq!(turn_request(&p).timeout_ms, Some(1_200_000));
        // Zero is not set; a huge one stops at the longest wait a u32 of
        // milliseconds holds.
        p.timeout_s = Some(0);
        assert_eq!(timeout_ms(&p), 600_000);
        p.timeout_s = Some(u32::MAX);
        assert_eq!(timeout_ms(&p), u32::MAX);
        // A request built by hand (a sign-in) keeps the transport's default.
        assert_eq!(HttpRequest::default().timeout_ms, None);
    }

    #[test]
    fn old_settings_load_without_a_timeout() {
        let p = presets().remove(0).provider;
        // Not set: not written, so a file reads as before.
        let v = p.to_json();
        assert!(v.get("timeout_s").is_none(), "{v}");
        assert_eq!(Provider::from_json(&v).unwrap().timeout_s, None);
        // Set: written and read back.
        let mut timed = p.clone();
        timed.timeout_s = Some(90);
        let v = timed.to_json();
        assert_eq!(v["timeout_s"], 90);
        assert_eq!(Provider::from_json(&v).unwrap(), timed);
        // A file written before time-outs existed (the shape of an older
        // ai.json entry): it loads, with none.
        let old = json!({"id": "anthropic", "kind": "anthropic",
            "base_url": "https://api.anthropic.com", "model": "claude-opus-5-5",
            "auth": {"kind": "key", "place": "x-api-key"}, "headers": [],
            "effort": null, "max_output": 32000, "context_window": null,
            "compact_tools": false});
        let read = Provider::from_json(&old).unwrap();
        assert_eq!(read.timeout_s, None);
        assert_eq!(timeout_ms(&read), 300_000);
        // Zero, a negative number, a fraction or text: none.
        for bad in [json!(0), json!(-5), json!(2.5), json!("60"), json!(null)] {
            let mut v = old.clone();
            v["timeout_s"] = bad.clone();
            assert_eq!(Provider::from_json(&v).unwrap().timeout_s, None, "{bad}");
        }
    }

    #[test]
    fn presets_round_trip_and_urls_parse() {
        use crate::oauth::{Endpoints, LoopHost, Profile, profiles};
        let all = presets();
        let by_id = |id: &str| {
            all.iter()
                .find(|x| x.provider.id == id)
                .unwrap_or_else(|| panic!("no preset {id}"))
                .provider
                .clone()
        };
        // Every preset, the sign-in ones too: through JSON and text and
        // back, with an address that parses.
        for p in &all {
            let text = p.provider.to_json().to_string();
            let back: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(
                Provider::from_json(&back).unwrap(),
                p.provider,
                "{}",
                p.title
            );
            assert!(
                crate::http::Url::parse(&p.provider.base_url).is_ok(),
                "{}",
                p.title
            );
            // Every sign-in endpoint is an https:// address that parses.
            if let Auth::OAuth(o) = &p.provider.auth
                && let Endpoints::Fixed {
                    authorize,
                    token,
                    device,
                    revoke,
                    issuer,
                    jwks,
                    ..
                } = &o.endpoints
            {
                for url in [
                    Some(authorize),
                    Some(token),
                    device.as_ref(),
                    revoke.as_ref(),
                ]
                .into_iter()
                .chain([issuer.as_ref(), jwks.as_ref()])
                .flatten()
                {
                    let u = crate::http::Url::parse(url).unwrap();
                    assert!(u.secure, "{url}");
                }
            }
        }
        // Sign in with ChatGPT: the OpenAI Responses address, the guide's
        // endpoints, scopes, resource and callback.
        let c = by_id("chatgpt");
        assert_eq!(c.kind, Kind::OpenAiResponses);
        assert_eq!(c.base_url, "https://api.openai.com/v1");
        assert_eq!(c.model, "gpt-6.1-sol");
        let Auth::OAuth(o) = &c.auth else {
            panic!("chatgpt signs in with OAuth")
        };
        assert_eq!(o.profile, Profile::ChatGpt);
        assert_eq!(o.client_id, "dynamic_agent_client");
        assert_eq!(
            o.scopes,
            [
                "openid",
                "profile",
                "email",
                "offline_access",
                "resource.invoke",
                "chatgpt.tokens.use.direct"
            ]
        );
        assert_eq!(o.resource.as_deref(), Some("https://api.openai.com/v1"));
        assert_eq!(
            o.endpoints,
            Endpoints::Fixed {
                authorize: "https://auth.openai.com/api/accounts/authorize".to_owned(),
                token: "https://auth.openai.com/api/accounts/oauth/token".to_owned(),
                device: None,
                revoke: Some("https://auth.openai.com/api/accounts/oauth/revoke".to_owned()),
                issuer: Some("https://auth.openai.com".to_owned()),
                jwks: Some("https://auth.openai.com/.well-known/jwks.json".to_owned()),
                iss_param: true,
            }
        );
        assert_eq!(o.redirect.host, LoopHost::Ip4);
        assert_eq!(o.redirect.path, "/auth/callback");
        assert_eq!(o.redirect.preferred_port, 1455);
        assert!(!o.device);
        assert_eq!(**o, crate::oauth::OAuth::chatgpt());
        // OpenRouter's sign-in: Chat Completions, a key at the end.
        let r = by_id("openrouter-signin");
        assert_eq!(r.kind, Kind::OpenAiChat);
        assert_eq!(r.base_url, "https://openrouter.ai/api/v1");
        let Auth::OAuth(o) = &r.auth else {
            panic!("openrouter-signin signs in with OAuth")
        };
        assert_eq!(o.profile, Profile::OpenRouterKey);
        assert_eq!(o.redirect.host, LoopHost::Localhost);
        assert_eq!(o.redirect.path, "/callback");
        assert!(matches!(
            &o.endpoints,
            Endpoints::Fixed { authorize, token, .. }
                if authorize == profiles::OPENROUTER_AUTHORIZE && token == profiles::OPENROUTER_KEYS
        ));
        // The pasted-key OpenRouter preset is still the one `openrouter`
        // names, and it still comes first.
        assert_eq!(by_id("openrouter").auth, Auth::StoredKey(KeyPlace::Bearer));
        let first = all
            .iter()
            .position(|x| x.provider.id.starts_with("openrouter"))
            .unwrap();
        assert_eq!(all[first].provider.id, "openrouter");
    }

    #[test]
    fn provider_fallbacks_round_trip_and_old_files_load() {
        let mut p = presets().remove(0).provider;
        p.fallbacks = vec![
            FallbackTarget {
                provider: None,
                model: "claude-sonnet-5-6".to_owned(),
            },
            FallbackTarget {
                provider: Some("openai".to_owned()),
                model: "gpt-6.2-sol".to_owned(),
            },
        ];
        let v = p.to_json();
        assert_eq!(
            v["fallbacks"],
            json!([{"model": "claude-sonnet-5-6"}, {"provider": "openai", "model": "gpt-6.2-sol"}])
        );
        assert_eq!(Provider::from_json(&v).unwrap(), p);
        // A file written before fallbacks existed: none.
        let mut old = v.clone();
        old.as_object_mut().unwrap().remove("fallbacks");
        let read = Provider::from_json(&old).unwrap();
        assert!(read.fallbacks.is_empty());
        assert_eq!(read.model, p.model);
        // The brief's saved form, entries without a model left out, an
        // empty provider is the same provider, at most three are read.
        let v = json!({"id": "a", "kind": "anthropic", "base_url": "https://x", "model": "m",
        "fallbacks": [
            {"provider": "openai", "model": "gpt-6.2-sol"},
            {"provider": "openai"},
            {"model": "  "},
            {"provider": "", "model": "m2"},
            {"model": "m3"},
            {"model": "m4"},
        ]});
        let read = Provider::from_json(&v).unwrap();
        assert_eq!(
            read.fallbacks,
            vec![
                FallbackTarget {
                    provider: Some("openai".into()),
                    model: "gpt-6.2-sol".into()
                },
                FallbackTarget {
                    provider: None,
                    model: "m2".into()
                },
                FallbackTarget {
                    provider: None,
                    model: "m3".into()
                },
            ]
        );
        assert_eq!(read.fallbacks.len(), MAX_FALLBACKS);
        // Not a list: none.
        let v = json!({"id": "a", "kind": "anthropic", "base_url": "https://x", "model": "m",
            "fallbacks": "default"});
        assert!(Provider::from_json(&v).unwrap().fallbacks.is_empty());
    }

    #[test]
    fn oauth_auth_json_round_trips() {
        use crate::oauth::{Endpoints, LoopHost, OAuth, Profile, Redirect};
        let fixed = Endpoints::Fixed {
            authorize: "https://login.example/t1/authorize".to_owned(),
            token: "https://login.example/t1/token".to_owned(),
            device: Some("https://login.example/t1/devicecode".to_owned()),
            revoke: None,
            issuer: Some("https://login.example/t1/v2.0".to_owned()),
            jwks: Some("https://login.example/keys".to_owned()),
            iss_param: true,
        };
        let base = OAuth {
            profile: Profile::Oidc,
            client_id: "station-app".to_owned(),
            scopes: vec!["openid".to_owned(), "offline_access".to_owned()],
            resource: Some("https://api.example/v1".to_owned()),
            endpoints: Endpoints::Discover {
                issuer: "https://sso.example/realm".to_owned(),
            },
            redirect: Redirect {
                host: LoopHost::Ip4,
                path: "/callback".to_owned(),
                preferred_port: 1455,
            },
            place: KeyPlace::Bearer,
            device: false,
        };
        let mut p = presets().remove(0).provider;
        for o in [
            base.clone(),
            OAuth {
                profile: Profile::Entra {
                    tenant: "organizations".to_owned(),
                },
                endpoints: fixed.clone(),
                redirect: Redirect {
                    host: LoopHost::Localhost,
                    path: String::new(),
                    preferred_port: 0,
                },
                resource: None,
                device: true,
                ..base.clone()
            },
            OAuth {
                profile: Profile::ChatGpt,
                place: KeyPlace::Header("x-token".to_owned()),
                ..base.clone()
            },
            OAuth {
                profile: Profile::OpenRouterKey,
                client_id: String::new(),
                scopes: Vec::new(),
                endpoints: fixed.clone(),
                ..base.clone()
            },
        ] {
            p.auth = Auth::OAuth(Box::new(o));
            let v = p.to_json();
            assert_eq!(v["auth"]["type"], "oauth");
            assert_eq!(Provider::from_json(&v).unwrap(), p, "{v}");
            // Through text, as the settings file holds it.
            let text = v.to_string();
            let again: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(Provider::from_json(&again).unwrap().auth, p.auth);
        }
        // The form as written, field by field.
        p.auth = Auth::OAuth(Box::new(base.clone()));
        assert_eq!(
            p.to_json()["auth"],
            json!({"type": "oauth", "profile": "oidc", "client_id": "station-app",
                "scopes": ["openid", "offline_access"], "resource": "https://api.example/v1",
                "endpoints": {"discover": "https://sso.example/realm"},
                "redirect": {"host": "127.0.0.1", "path": "/callback", "port": 1455},
                "place": "bearer", "device": false})
        );
        // What cannot be read whole signs nothing.
        let mut v = p.to_json();
        for (field, bad) in [
            ("profile", json!("someday")),
            ("endpoints", json!({"authorize": "https://x/a"})),
            (
                "redirect",
                json!({"host": "[::1]", "path": "/cb", "port": 0}),
            ),
            (
                "redirect",
                json!({"host": "127.0.0.1", "path": "/cb", "port": 70000}),
            ),
        ] {
            let mut broken = v.clone();
            broken["auth"][field] = bad;
            assert_eq!(
                Provider::from_json(&broken).unwrap().auth,
                Auth::None,
                "{field}"
            );
        }
        // Entra without a tenant: the same.
        v["auth"]["profile"] = json!("entra");
        assert_eq!(Provider::from_json(&v).unwrap().auth, Auth::None);
        v["auth"]["tenant"] = json!("common");
        assert!(matches!(
            Provider::from_json(&v).unwrap().auth,
            Auth::OAuth(ref o) if o.profile == Profile::Entra { tenant: "common".to_owned() }
        ));
    }

    #[test]
    fn base_model_strips_prefixes() {
        for (id, base) in [
            ("global.anthropic.claude-opus-5-5", "claude-opus-5-5"),
            ("us.anthropic.claude-sonnet-4-6", "claude-sonnet-4-6"),
            ("eu.anthropic.claude-opus-5-5", "claude-opus-5-5"),
            ("jp.anthropic.claude-opus-5-5", "claude-opus-5-5"),
            ("au.anthropic.claude-opus-5-5", "claude-opus-5-5"),
            ("apac.anthropic.claude-opus-5-5", "claude-opus-5-5"),
            ("us-gov.anthropic.claude-opus-5-5", "claude-opus-5-5"),
            ("anthropic.claude-opus-5-6", "claude-opus-5-6"),
            ("anthropic.claude-opus-4-6-v1", "claude-opus-4-6"),
            (
                "us.anthropic.claude-haiku-4-5-20251001-v1:0",
                "claude-haiku-4-5-20251001",
            ),
            (
                "arn:aws:bedrock:us-east-1:111122223333:inference-profile/us.anthropic.claude-opus-5-6",
                "claude-opus-5-6",
            ),
            (
                "arn:aws:bedrock:us-east-1::foundation-model/anthropic.claude-haiku-4-5-20251001-v1:0",
                "claude-haiku-4-5-20251001",
            ),
            ("claude-haiku-4-5@20251001", "claude-haiku-4-5"),
            // The hyphen-dated form, Anthropic's own ids and anything else
            // stay as they are (lower case).
            ("claude-haiku-4-5-20251001", "claude-haiku-4-5-20251001"),
            ("Claude-Opus-5-5", "claude-opus-5-5"),
            ("my-deployment", "my-deployment"),
            ("us.amazon.nova-pro-v1:0", "amazon.nova-pro"),
            ("openrouter/auto", "openrouter/auto"),
            ("model@latest", "model@latest"),
        ] {
            assert_eq!(base_model(id), base, "{id}");
        }
    }

    #[test]
    fn model_ids_with_colons_and_arns_are_labelled() {
        assert_eq!(
            label("anthropic.claude-haiku-4-5-20251001-v1:0"),
            "anthropic.claude-haiku-4-5-20251001-v1%3A0"
        );
        assert_eq!(
            label(
                "arn:aws:bedrock:us-east-1:111122223333:inference-profile/us.anthropic.claude-opus-5-6"
            ),
            "arn%3Aaws%3Abedrock%3Aus-east-1%3A111122223333%3Ainference-profile%2Fus.anthropic.claude-opus-5-6"
        );
        assert_eq!(label("a b~c_d.e-f"), "a%20b~c_d.e-f");
        assert_eq!(
            label("claude-haiku-4-5@20251001"),
            "claude-haiku-4-5%4020251001"
        );
        // Every byte of a non-ASCII character, in upper-case hex.
        assert_eq!(label("\u{1234}"), "%E1%88%B4");
        // In the address a Converse request goes to.
        let mut p = presets()
            .into_iter()
            .find(|x| x.provider.id == "bedrock-converse")
            .unwrap()
            .provider;
        p.model = "us.anthropic.claude-haiku-4-5-20251001-v1:0".into();
        let r = request(
            &p,
            &ChatRequest {
                model: &p.model,
                system: "",
                messages: &[],
                tools: &[],
                max_output: 1,
                effort: None,
            },
        );
        assert!(
            r.url
                .ends_with("/model/us.anthropic.claude-haiku-4-5-20251001-v1%3A0/converse-stream"),
            "{}",
            r.url
        );
        assert!(crate::http::Url::parse(&r.url).is_ok());
    }

    #[test]
    fn routes_round_trip_and_pick_the_framing_and_decoder() {
        use crate::client::Framing;
        let all = presets();
        let by_id = |id: &str| {
            all.iter()
                .find(|x| x.provider.id == id)
                .unwrap()
                .provider
                .clone()
        };
        // The new presets come after the ten that were there, in order,
        // and Google Cloud's after Amazon Bedrock's.
        let ids: Vec<&str> = all.iter().map(|x| x.provider.id.as_str()).collect();
        assert_eq!(
            ids[10..13],
            ["bedrock-claude", "bedrock-claude-key", "bedrock-converse"]
        );
        assert_eq!(ids[13..15], ["vertex-claude", "vertex-gemini"]);
        // The sign-in presets come last (package M8-3a5).
        assert_eq!(ids[15..], ["chatgpt", "openrouter-signin"]);
        assert_eq!(ids[0], "anthropic");
        let invoke = by_id("bedrock-claude");
        let key = by_id("bedrock-claude-key");
        let converse = by_id("bedrock-converse");
        assert_eq!(invoke.route, Route::BedrockInvoke);
        assert_eq!(key.route, Route::BedrockInvoke);
        assert_eq!(key.auth, Auth::StoredKey(KeyPlace::Bearer));
        assert_eq!(converse.route, Route::Standard);
        assert_eq!(framing(&invoke), Framing::EventStream);
        assert_eq!(framing(&converse), Framing::EventStream);
        assert_eq!(framing(&by_id("anthropic")), Framing::Sse);
        assert_eq!(framing(&by_id("foundry-claude")), Framing::Sse);
        // A route on another format changes nothing.
        let mut chat = by_id("openrouter");
        chat.route = Route::BedrockInvoke;
        assert_eq!(framing(&chat), Framing::Sse);
        assert_eq!(anthropic::Surface::of(&chat), anthropic::Surface::Direct);
        // Saved: the route only when it is not the standard one.
        let v = invoke.to_json();
        assert_eq!(v["route"], "bedrock-invoke");
        assert_eq!(Provider::from_json(&v).unwrap(), invoke);
        assert!(converse.to_json().get("route").is_none());
        assert_eq!(converse.to_json()["kind"], "bedrock-converse");
        assert_eq!(Provider::from_json(&converse.to_json()).unwrap(), converse);
        let mut vertex = by_id("anthropic");
        vertex.route = Route::VertexRawPredict;
        assert_eq!(vertex.to_json()["route"], "vertex");
        assert_eq!(Provider::from_json(&vertex.to_json()).unwrap(), vertex);
        // Files written before routes existed: standard. A route this
        // version does not know: unreadable, like an unknown kind.
        let mut old = invoke.to_json();
        old.as_object_mut().unwrap().remove("route");
        assert_eq!(Provider::from_json(&old).unwrap().route, Route::Standard);
        let mut later = invoke.to_json();
        later["route"] = json!("someday");
        assert!(Provider::from_json(&later).is_none());
        later["route"] = json!(3);
        assert!(Provider::from_json(&later).is_none());
        assert_eq!(
            Kind::from_id("Bedrock-Converse"),
            Some(Kind::BedrockConverse)
        );
        assert_eq!(Route::from_id(" Vertex "), Some(Route::VertexRawPredict));
        for r in Route::ALL {
            assert_eq!(Route::from_id(r.id()), Some(r));
        }
        for k in Kind::ALL {
            assert_eq!(Kind::from_id(k.id()), Some(k));
        }
    }

    #[test]
    fn aws_sign_in_round_trips_in_settings() {
        let mut p = presets().remove(0).provider;
        for source in [
            AwsSource::Default,
            AwsSource::Env,
            AwsSource::Profile("dev".to_owned()),
            AwsSource::Cli("ops".to_owned()),
            AwsSource::Stored,
        ] {
            p.auth = Auth::AwsSigV4 {
                source: source.clone(),
                region: "us-east-1".to_owned(),
                service: "bedrock".to_owned(),
            };
            let v = p.to_json();
            assert_eq!(v["auth"]["type"], "aws");
            assert_eq!(v["auth"]["source"], source.id());
            assert_eq!(Provider::from_json(&v).unwrap(), p);
            assert_eq!(AwsSource::from_id(&source.id()), Some(source));
        }
        assert_eq!(
            Provider::from_json(&p.to_json()).unwrap().auth,
            Auth::AwsSigV4 {
                source: AwsSource::Stored,
                region: "us-east-1".to_owned(),
                service: "bedrock".to_owned()
            }
        );
        assert_eq!(p.to_json()["auth"]["source"], "stored");
        assert_eq!(AwsSource::from_id("profile:"), None);
        assert_eq!(
            AwsSource::from_id("profile:  dev "),
            Some(AwsSource::Profile("dev".into()))
        );
        assert_eq!(AwsSource::from_id("magic"), None);
        // An unknown source reads back as unknown (never the default
        // chain), and is written back as it was.
        let v = json!({"id": "x", "kind": "anthropic", "base_url": "https://x", "model": "m",
            "auth": {"type": "aws", "source": "sso:corp", "region": "eu-west-1", "service": "bedrock"}});
        let read = Provider::from_json(&v).unwrap();
        assert!(matches!(
            &read.auth,
            Auth::AwsSigV4 { source: AwsSource::Unknown(s), region, .. }
                if s == "sso:corp" && region == "eu-west-1"
        ));
        assert_eq!(read.to_json()["auth"]["source"], "sso:corp");
        assert_eq!(Provider::from_json(&read.to_json()).unwrap(), read);
        // A missing source is unknown too.
        let v = json!({"id": "x", "kind": "anthropic", "base_url": "https://x", "model": "m",
            "auth": {"type": "aws", "region": "eu-west-1", "service": "bedrock"}});
        assert!(matches!(
            Provider::from_json(&v).unwrap().auth,
            Auth::AwsSigV4 { source: AwsSource::Unknown(ref s), .. } if s.is_empty()
        ));
    }
}
