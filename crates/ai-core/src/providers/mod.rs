//! Providers: which wire format, where, which model, and how to sign in.
//!
//! Four wire formats cover every provider (ADR-013): Anthropic Messages,
//! OpenAI Responses, OpenAI Chat Completions (also what Ollama, LM Studio,
//! llama.cpp, vLLM, OpenRouter, LiteLLM, Mistral, xAI, DeepSeek and Groq
//! speak) and Google Gemini. Each turns a [`ChatRequest`] into an HTTP
//! request and the streamed answer back into [`Event`]s and a [`Turn`].

pub mod anthropic;
pub mod gemini;
pub mod openai_chat;
pub mod openai_responses;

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
}

impl Kind {
    /// Every format.
    pub const ALL: [Self; 4] = [
        Self::Anthropic,
        Self::OpenAiResponses,
        Self::OpenAiChat,
        Self::Gemini,
    ];

    /// Its name in settings.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAiResponses => "openai-responses",
            Self::OpenAiChat => "openai-chat",
            Self::Gemini => "gemini",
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
}

impl Provider {
    /// The provider runs on this computer or in the plant (nothing leaves
    /// the network): its address is local.
    #[must_use]
    pub fn is_local(&self) -> bool {
        crate::http::Url::parse(&self.base_url).is_ok_and(|u| u.is_local())
    }

    /// As JSON (no secrets: keys live in the OS store).
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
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
        })
    }

    /// A provider saved with [`Provider::to_json`].
    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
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
        },
        note,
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
    ];
    for p in &mut v {
        if p.provider.is_local() {
            p.provider.compact_tools = true;
        }
    }
    v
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

/// The HTTP request for a turn (without sign-in headers).
#[must_use]
pub fn request(p: &Provider, req: &ChatRequest<'_>) -> HttpRequest {
    let mut r = match p.kind {
        Kind::Anthropic => anthropic::request(p, req),
        Kind::OpenAiResponses => openai_responses::request(p, req),
        Kind::OpenAiChat => openai_chat::request(p, req),
        Kind::Gemini => gemini::request(p, req),
    };
    for (k, v) in &p.headers {
        r = r.header(k, v);
    }
    r
}

/// A decoder for a turn of this provider.
#[must_use]
pub fn decoder(p: &Provider) -> Box<dyn Decoder> {
    match p.kind {
        Kind::Anthropic => Box::new(anthropic::Stream::new(&p.model)),
        Kind::OpenAiResponses => Box::new(openai_responses::Stream::new(&p.model)),
        Kind::OpenAiChat => Box::new(openai_chat::Stream::new(&p.model)),
        Kind::Gemini => Box::new(gemini::Stream::new(&p.model)),
    }
}

/// How this provider frames its streamed answers. Every wire format so far
/// streams Server-Sent Events. Amazon Bedrock's routes, when they come,
/// answer in the AWS binary event stream and choose
/// [`crate::client::Framing::EventStream`] here (docs/decisions.md,
/// package M8-3b-3).
#[must_use]
pub fn framing(p: &Provider) -> crate::client::Framing {
    match p.kind {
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
#[allow(clippy::unwrap_used)]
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
