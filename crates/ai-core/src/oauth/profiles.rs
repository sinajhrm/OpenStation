//! The four kinds of sign-in server and what each needs beyond plain OAuth
//! (package M8-3a5; the full story: docs/decisions.md, package M8-3a5).
//!
//! - Sign in with ChatGPT ([`OAuth::chatgpt`]): OpenAI's guide for
//!   open-source and locally hosted apps. Fixed endpoints at
//!   `auth.openai.com`, a loopback callback on `127.0.0.1` with the path
//!   `/auth/callback`, the scopes `openid profile email offline_access
//!   resource.invoke chatgpt.tokens.use.direct`, the `resource`
//!   `https://api.openai.com/v1`, a first sign-in that registers with
//!   `client_id=dynamic_agent_client`, a stable host id
//!   (`ext_agent_host_id`, [`host_id`]) and an identity token whose RS256
//!   signature is checked against OpenAI's published keys. The plan scope
//!   ([`CHATGPT_PLAN_SCOPE`]) decides whether a chat may use the plan
//!   ([`plan_usage`]); the model list ([`models`]) gives the models to
//!   offer.
//! - OpenRouter ([`OAuth::openrouter`]): PKCE that ends with an API key
//!   (`POST /api/v1/auth/keys`), not with tokens.
//! - Microsoft Entra ID ([`OAuth::entra`]): the organisation's tenant and
//!   app registration, a browser sign-in to `http://localhost` with no
//!   path, and a sign-in with a code.
//! - Any OpenID Connect issuer ([`OAuth::oidc`], [`OAuth::oidc_fixed`]).
//!
//! Every address and parameter name here is the one the brief of the M8
//! stage 3 sign-in flows quotes from each provider's page; what no page
//! said is marked `ASSUMPTION` where it is used.

use super::token::TokenSet;
use super::{Endpoints, LoopHost, OAuth, OAuthError, Profile, Redirect, one_line, random, request};
use crate::http::{self, Transport};
use crate::providers::KeyPlace;
use crate::secrets::{SecretStore, key_name};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

/// Sign in with ChatGPT: the issuer (OpenAI's published settings).
pub const CHATGPT_ISSUER: &str = "https://auth.openai.com";
/// Sign in with ChatGPT: where the browser is sent.
pub const CHATGPT_AUTHORIZE: &str = "https://auth.openai.com/api/accounts/authorize";
/// Sign in with ChatGPT: where codes and refresh tokens are exchanged.
pub const CHATGPT_TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
/// Sign in with ChatGPT: where a sign-in is ended (`revocation_endpoint`).
pub const CHATGPT_REVOKE: &str = "https://auth.openai.com/api/accounts/oauth/revoke";
/// Sign in with ChatGPT: the keys its identity tokens are signed with.
pub const CHATGPT_JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
/// Sign in with ChatGPT: the `resource` of every exchange and renewal, and
/// the address the chats go to.
pub const CHATGPT_RESOURCE: &str = "https://api.openai.com/v1";
/// Sign in with ChatGPT: the client id a first sign-in starts from ("the
/// first-time registration entrypoint, not the client ID to save or use for
/// token exchange").
pub const CHATGPT_FIRST_CLIENT: &str = "dynamic_agent_client";
/// Sign in with ChatGPT: the scope that lets a chat use the ChatGPT plan.
pub const CHATGPT_PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
/// Sign in with ChatGPT: the identity scopes and the plan usage scopes.
pub const CHATGPT_SCOPES: [&str; 6] = [
    "openid",
    "profile",
    "email",
    "offline_access",
    "resource.invoke",
    CHATGPT_PLAN_SCOPE,
];
/// Sign in with ChatGPT: the callback's path ("for example
/// `http://127.0.0.1:1455/auth/callback`").
pub const CHATGPT_CALLBACK: &str = "/auth/callback";
/// Sign in with ChatGPT: the port tried first (the guide's example); any
/// free port when it is taken ("only the port may vary").
pub const CHATGPT_PORT: u16 = 1455;
/// Sign in with ChatGPT: the app's name (`agent_name_hint`), "your app's
/// actual name, used consistently across installations".
pub const AGENT_NAME: &str = "OpenStation";
/// Sign in with ChatGPT: where the user manages the plan's usage.
pub const CHATGPT_USAGE_URL: &str = "https://chatgpt.com/settings/usage";

/// OpenRouter: where the browser is sent.
pub const OPENROUTER_AUTHORIZE: &str = "https://openrouter.ai/auth";
/// OpenRouter: where the code is exchanged for a key.
pub const OPENROUTER_KEYS: &str = "https://openrouter.ai/api/v1/auth/keys";
/// OpenRouter: the key's label on openrouter.ai (`key_label`, optional).
pub const OPENROUTER_KEY_LABEL: &str = "OpenStation";

/// Microsoft Entra ID: the host of every endpoint.
pub const ENTRA_HOST: &str = "https://login.microsoftonline.com";
/// Microsoft Entra ID: the scopes asked for by default: Foundry's resource
/// ("bearer tokens scoped to `https://ai.azure.com/.default`"), a refresh
/// token and the identity.
// ASSUMPTION: Microsoft's pages read for the brief do not say which API
// permission the app registration needs for this scope, nor whether
// `offline_access` belongs in a renewal's scope; it is sent there because
// a renewal sends the scopes first asked (docs/decisions.md, package
// M8-3a5). The scopes can be changed per provider.
pub const ENTRA_SCOPES: [&str; 4] = [
    "https://ai.azure.com/.default",
    "offline_access",
    "openid",
    "profile",
];

/// Any other OpenID Connect server: the scopes asked for by default.
// ASSUMPTION: no page read for the brief names a default; `openid` gives
// the identity token and `offline_access` asks for a refresh token
// (docs/decisions.md, package M8-3a5). The scopes can be changed per
// provider.
pub const OIDC_SCOPES: [&str; 2] = ["openid", "offline_access"];

/// The tenants of Microsoft Entra ID that are not one organisation: their
/// published issuer is a template (`{tenantid}`), so it cannot be compared.
const ENTRA_SHARED_TENANTS: [&str; 3] = ["organizations", "common", "consumers"];

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

impl OAuth {
    /// Sign in with ChatGPT, as OpenAI's guide for open-source apps
    /// describes it (see the top of this file). No sign-in with a code is
    /// documented, so none is offered.
    #[must_use]
    pub fn chatgpt() -> Self {
        Self {
            profile: Profile::ChatGpt,
            client_id: CHATGPT_FIRST_CLIENT.to_owned(),
            scopes: owned(&CHATGPT_SCOPES),
            resource: Some(CHATGPT_RESOURCE.to_owned()),
            endpoints: Endpoints::Fixed {
                authorize: CHATGPT_AUTHORIZE.to_owned(),
                token: CHATGPT_TOKEN.to_owned(),
                device: None,
                revoke: Some(CHATGPT_REVOKE.to_owned()),
                issuer: Some(CHATGPT_ISSUER.to_owned()),
                jwks: Some(CHATGPT_JWKS.to_owned()),
                // OpenAI's settings: `authorization_response_iss_parameter_supported`
                // is true, so an answer without `iss` is refused (RFC 9207).
                iss_param: true,
            },
            redirect: Redirect {
                host: LoopHost::Ip4,
                path: CHATGPT_CALLBACK.to_owned(),
                preferred_port: CHATGPT_PORT,
            },
            place: KeyPlace::Bearer,
            device: false,
        }
    }

    /// OpenRouter's sign-in, which ends with an API key: no client id, no
    /// scopes, no renewal.
    // ASSUMPTION: OpenRouter's page documents `localhost` callbacks on any
    // port and says nothing of `127.0.0.1`, so `localhost` is used and both
    // loopback addresses are listened on (docs/decisions.md, package
    // M8-3a5).
    #[must_use]
    pub fn openrouter() -> Self {
        Self {
            profile: Profile::OpenRouterKey,
            client_id: String::new(),
            scopes: Vec::new(),
            resource: None,
            endpoints: Endpoints::Fixed {
                authorize: OPENROUTER_AUTHORIZE.to_owned(),
                token: OPENROUTER_KEYS.to_owned(),
                device: None,
                revoke: None,
                issuer: None,
                jwks: None,
                iss_param: false,
            },
            redirect: Redirect {
                host: LoopHost::Localhost,
                path: "/callback".to_owned(),
                preferred_port: 0,
            },
            place: KeyPlace::Bearer,
            device: false,
        }
    }

    /// Microsoft Entra ID for `tenant` (its id, or `organizations`,
    /// `common`, `consumers`) and the organisation's app registration
    /// `client_id`: the v2.0 endpoints under the tenant, the browser sent
    /// back to `http://localhost:<port>` with no path (the registration
    /// holds `http://localhost`, and Microsoft ignores the port of a
    /// localhost address), and a sign-in with a code. No revocation endpoint
    /// and no signature check: the identity token comes straight from the
    /// token endpoint over TLS (OpenID Connect Core §3.1.3.7 step 6).
    #[must_use]
    pub fn entra(tenant: &str, client_id: &str) -> Self {
        let tenant = entra_tenant(tenant);
        let at = |what: &str| format!("{ENTRA_HOST}/{tenant}/oauth2/v2.0/{what}");
        Self {
            profile: Profile::Entra {
                tenant: tenant.clone(),
            },
            client_id: client_id.trim().to_owned(),
            scopes: owned(&ENTRA_SCOPES),
            resource: None,
            endpoints: Endpoints::Fixed {
                authorize: at("authorize"),
                token: at("token"),
                device: Some(at("devicecode")),
                revoke: None,
                issuer: entra_issuer(&tenant),
                jwks: None,
                iss_param: false,
            },
            redirect: Redirect {
                host: LoopHost::Localhost,
                path: String::new(),
                preferred_port: 0,
            },
            place: KeyPlace::Bearer,
            device: true,
        }
    }

    /// Any OpenID Connect server, its settings read from `issuer`
    /// (OpenID Connect Discovery, else RFC 8414), for the public client
    /// `client_id`; the browser sent back to `http://127.0.0.1:<port>/callback`.
    #[must_use]
    pub fn oidc(issuer: &str, client_id: &str) -> Self {
        Self {
            profile: Profile::Oidc,
            client_id: client_id.trim().to_owned(),
            scopes: owned(&OIDC_SCOPES),
            resource: None,
            endpoints: Endpoints::Discover {
                issuer: issuer.trim().to_owned(),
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

    /// Any OAuth 2.0 server whose endpoints are given one by one (no
    /// published settings): a sign-in with a code is offered when `device`
    /// is given.
    #[must_use]
    pub fn oidc_fixed(
        authorize: &str,
        token: &str,
        device: Option<&str>,
        revoke: Option<&str>,
        client_id: &str,
    ) -> Self {
        let trimmed = |s: Option<&str>| {
            s.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let device = trimmed(device);
        Self {
            device: device.is_some(),
            endpoints: Endpoints::Fixed {
                authorize: authorize.trim().to_owned(),
                token: token.trim().to_owned(),
                device,
                revoke: trimmed(revoke),
                issuer: None,
                jwks: None,
                iss_param: false,
            },
            ..Self::oidc("", client_id)
        }
    }
}

/// `text` is a GUID in its usual form (`8-4-4-4-12` hexadecimal digits).
fn is_guid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `tenant` as OpenStation writes it: trimmed, and a tenant id in lower
/// case. RFC 9562 §4: UUID hex digits "are output as lower case characters
/// and are case insensitive on input", so an id pasted in upper case is the
/// same tenant.
// ASSUMPTION: Microsoft Entra ID writes the tenant id in an identity
// token's `iss` in that canonical lower-case form (no page the brief read
// shows the case); `jwt::check_claims` compares `iss` exactly, so the id is
// lower-cased here (docs/decisions.md, package M8-3a5).
fn entra_tenant(tenant: &str) -> String {
    let tenant = tenant.trim();
    if is_guid(tenant) {
        tenant.to_ascii_lowercase()
    } else {
        tenant.to_owned()
    }
}

/// The issuer an identity token of Microsoft Entra ID's `tenant` names:
/// `https://login.microsoftonline.com/<tenant>/v2.0` for a tenant given by
/// its id (the published issuer is that address with `{tenantid}`; the id
/// in lower case, see `entra_tenant`), `None` for the shared tenants and for
/// a tenant given by a domain name, whose tokens name the tenant's id, which
/// is not known here.
// ASSUMPTION: the brief's pages show the issuer template for
// `organizations` only; `consumers` is treated like `organizations` and
// `common`, and a tenant written as a domain name is not compared
// (docs/decisions.md, package M8-3a5).
#[must_use]
pub fn entra_issuer(tenant: &str) -> Option<String> {
    let tenant = entra_tenant(tenant);
    if ENTRA_SHARED_TENANTS
        .iter()
        .any(|t| t.eq_ignore_ascii_case(&tenant))
        || !is_guid(&tenant)
    {
        return None;
    }
    Some(format!("{ENTRA_HOST}/{tenant}/v2.0"))
}

/// The name this computer's host id for Sign in with ChatGPT is kept under
/// in the credential store (`OpenStation/ai/host-id`). The Windows store
/// keeps it on this computer only, so a settings file copied to another
/// computer cannot give two hosts one id.
#[must_use]
pub fn host_id_name() -> String {
    key_name("host-id")
}

/// The forms of host id Sign in with ChatGPT accepts (`ext_agent_host_id`).
pub const HOST_ID_FORMS: [&str; 3] = [
    "urn:ietf:params:oauth:jwk-thumbprint:",
    "urn:uuid:",
    "did:key:",
];

/// `id` has one of the forms of [`HOST_ID_FORMS`] and something after it.
#[must_use]
pub fn is_host_id(id: &str) -> bool {
    HOST_ID_FORMS
        .iter()
        .any(|form| id.strip_prefix(form).is_some_and(|rest| !rest.is_empty()))
        && !id.contains(char::is_whitespace)
}

/// A new host id: `urn:uuid:` and a version 4 UUID made of random bytes
/// (RFC 9562 §5.4: the version 0b0100 in "the most significant 4 bits of
/// octet 6", the variant bits "MUST be set to 1 and 0" in octet 8; written
/// as 8-4-4-4-12 hexadecimal digits, §4).
///
/// # Errors
/// [`OAuthError::Local`] when the computer gives no random bytes.
pub fn new_host_id() -> Result<String, OAuthError> {
    let mut b = [0u8; 16];
    random::fill(&mut b).map_err(OAuthError::Local)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// This computer's host id for Sign in with ChatGPT: the one kept in
/// `store` ([`host_id_name`]), or a new one ([`new_host_id`]) that is kept
/// there first ("Generate and persist a stable `ext_agent_host_id` for each
/// host separately"). A kept value of another form is replaced.
///
/// # Errors
/// [`OAuthError::Store`] when the store cannot be read or written;
/// [`OAuthError::Local`] when no random bytes come.
pub fn host_id(store: &dyn SecretStore) -> Result<String, OAuthError> {
    let name = host_id_name();
    if let Some(kept) = store.get(&name).map_err(OAuthError::Store)? {
        let kept = kept.trim();
        if is_host_id(kept) {
            return Ok(kept.to_owned());
        }
    }
    let id = new_host_id()?;
    store.set(&name, &id).map_err(OAuthError::Store)?;
    Ok(id)
}

/// Sign in with ChatGPT: the plan may be used. True when the granted scopes
/// hold [`CHATGPT_PLAN_SCOPE`] ("After a successful OAuth exchange, check
/// the returned scopes for `chatgpt.tokens.use.direct`"); an answer without
/// `scope` granted what was asked (RFC 6749 §5.1: "OPTIONAL, if identical to
/// the scope requested by the client"), so `requested` is read then.
#[must_use]
pub fn plan_usage(tokens: &TokenSet, requested: &[String]) -> bool {
    match &tokens.scope {
        Some(granted) => granted.iter().any(|s| s == CHATGPT_PLAN_SCOPE),
        None => requested.iter().any(|s| s == CHATGPT_PLAN_SCOPE),
    }
}

/// The error of a ChatGPT sign-in whose plan may not be used: the sign-in
/// is kept, but no chat is sent with it.
#[must_use]
pub fn plan_not_allowed(provider_id: &str) -> OAuthError {
    OAuthError::NotSignedIn(format!(
        "ChatGPT plan use is not allowed for the sign-in to {provider_id}: sign in again and \
         allow it, or use an API key"
    ))
}

/// A model a ChatGPT sign-in may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// What a request names as `model` (`slug`).
    pub slug: String,
    /// What the window shows (`display_name`; the slug when it has none).
    pub display_name: String,
}

/// The models of a model list answer (Sign in with ChatGPT: "a `models`
/// array"; only entries with `visibility == "list"` are kept, "Show
/// `display_name` in your UI and pass the selected `slug` as `model`").
///
/// # Errors
/// An answer other than 200 ([`OAuthError::Server`] with the provider's
/// words, cut to one line), or one that holds no `models` list.
pub fn parse_models(status: u16, body: &[u8]) -> Result<Vec<Model>, OAuthError> {
    if status != 200 {
        let words = one_line(&crate::providers::error_message(body), 200);
        return Err(OAuthError::Server {
            status,
            error: None,
            description: Some(if words.is_empty() {
                "the model list could not be read".to_owned()
            } else {
                format!("the model list could not be read: {words}")
            }),
        });
    }
    let json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let Some(list) = json.get("models").and_then(Value::as_array) else {
        return Err(OAuthError::Server {
            status,
            error: None,
            description: Some("the model list holds no models".to_owned()),
        });
    };
    Ok(list
        .iter()
        .filter(|m| m.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter_map(|m| {
            let slug = m.get("slug").and_then(Value::as_str)?.trim();
            if slug.is_empty() {
                return None;
            }
            let shown = m
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .unwrap_or(slug);
            Some(Model {
                slug: slug.to_owned(),
                display_name: one_line(shown, 120),
            })
        })
        .collect())
}

/// The models a ChatGPT sign-in may use: `GET <base_url>/models` with the
/// access token as `Authorization: Bearer` ("`GET
/// https://api.openai.com/v1/models` with the same bearer token"), read by
/// [`parse_models`].
///
/// # Errors
/// [`OAuthError::Cancelled`], [`OAuthError::Network`], and the errors of
/// [`parse_models`].
pub fn models(
    t: &dyn Transport,
    base_url: &str,
    access_token: &str,
    cancel: &AtomicBool,
) -> Result<Vec<Model>, OAuthError> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let (name, value) = KeyPlace::Bearer.header(access_token);
    let (head, body) = http::fetch(t, &request::get(&url).header(&name, &value), cancel)?;
    parse_models(head.status, &body)
}

/// The model to switch to after a ChatGPT sign-in: `None` while `current`
/// is among `models` (or the list is empty), else the first model of the
/// list ("pass the selected `slug` as `model`").
#[must_use]
pub fn pick_model<'a>(current: &str, models: &'a [Model]) -> Option<&'a Model> {
    if models.iter().any(|m| m.slug == current.trim()) {
        None
    } else {
        models.first()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;

    #[test]
    fn host_ids_are_v4_uuids_kept_once() {
        let id = new_host_id().unwrap();
        let rest = id.strip_prefix("urn:uuid:").unwrap();
        let groups: Vec<&str> = rest.split('-').collect();
        assert_eq!(
            groups.iter().map(|g| g.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(
            rest.chars()
                .all(|c| c == '-' || c.is_ascii_digit() || ('a'..='f').contains(&c))
        );
        // Version 4 and the variant 0b10.
        assert!(groups[2].starts_with('4'), "{id}");
        assert!(matches!(&groups[3][..1], "8" | "9" | "a" | "b"), "{id}");
        assert!(is_host_id(&id));
        assert_ne!(new_host_id().unwrap(), id);

        // Kept once, then read back; a value of another form is replaced.
        let s = MemoryStore::default();
        let first = host_id(&s).unwrap();
        assert_eq!(host_id(&s).unwrap(), first);
        assert_eq!(s.get(&host_id_name()).unwrap().as_deref(), Some(&*first));
        assert_eq!(host_id_name(), "OpenStation/ai/host-id");
        s.set(&host_id_name(), "not-an-id").unwrap();
        let replaced = host_id(&s).unwrap();
        assert_ne!(replaced, "not-an-id");
        assert!(is_host_id(&replaced));
        // The three documented forms, and nothing else.
        assert!(is_host_id("did:key:z6Mk"));
        assert!(is_host_id(
            "urn:ietf:params:oauth:jwk-thumbprint:sha-256:abc"
        ));
        for bad in ["urn:uuid:", "uuid:1234", "", "urn:uuid:a b"] {
            assert!(!is_host_id(bad), "{bad}");
        }
    }

    #[test]
    fn entra_issuers_only_for_tenant_ids() {
        let id = "11111111-2222-3333-4444-555555555555";
        assert_eq!(
            entra_issuer(id).as_deref(),
            Some("https://login.microsoftonline.com/11111111-2222-3333-4444-555555555555/v2.0")
        );
        for t in [
            "organizations",
            "common",
            "Consumers",
            "contoso.onmicrosoft.com",
            "1111-2222",
            "",
        ] {
            assert_eq!(entra_issuer(t), None, "{t}");
        }
    }

    #[test]
    fn entra_tenant_id_in_upper_case_is_lowered() {
        // RFC 9562 §4: UUID hex digits are case insensitive on input and
        // written in lower case; the issuer compared and the endpoints use
        // the lower-case id.
        let upper = " 6A1D2C3B-4E5F-4A7B-8C9D-0E1F2A3B4C5D ";
        let lower = "6a1d2c3b-4e5f-4a7b-8c9d-0e1f2a3b4c5d";
        let want = format!("https://login.microsoftonline.com/{lower}/v2.0");
        assert_eq!(entra_issuer(upper).as_deref(), Some(want.as_str()));
        let e = OAuth::entra(upper, "app-1");
        assert_eq!(
            e.profile,
            Profile::Entra {
                tenant: lower.to_owned()
            }
        );
        assert!(matches!(
            &e.endpoints,
            Endpoints::Fixed { authorize, issuer: Some(iss), .. }
                if *authorize == format!("https://login.microsoftonline.com/{lower}/oauth2/v2.0/authorize")
                    && *iss == want
        ));
        // A domain name or a shared tenant keeps its letters as typed.
        let d = OAuth::entra("Contoso.onmicrosoft.com", "app-1");
        assert_eq!(
            d.profile,
            Profile::Entra {
                tenant: "Contoso.onmicrosoft.com".to_owned()
            }
        );
    }

    #[test]
    fn plan_usage_reads_granted_then_requested_scopes() {
        let mut t = super::super::token::parse_token_response(
            200,
            br#"{"access_token":"a","token_type":"Bearer"}"#,
            0,
        )
        .unwrap();
        let asked = owned(&CHATGPT_SCOPES);
        assert!(plan_usage(&t, &asked));
        assert!(!plan_usage(&t, &owned(&["openid"])));
        t.scope = Some(owned(&["openid", "offline_access"]));
        assert!(!plan_usage(&t, &asked));
        t.scope = Some(owned(&["openid", CHATGPT_PLAN_SCOPE]));
        assert!(plan_usage(&t, &owned(&[])));
        let text = plan_not_allowed("chatgpt").to_string();
        assert_eq!(
            text,
            "ChatGPT plan use is not allowed for the sign-in to chatgpt: sign in again and allow \
             it, or use an API key."
        );
    }

    #[test]
    fn model_lists_keep_listed_models_only() {
        let body = br#"{"models":[
            {"slug":"m-1","display_name":"Model one","visibility":"list"},
            {"slug":"m-2","display_name":"Hidden","visibility":"hide"},
            {"slug":"m-3","visibility":"list"},
            {"slug":"","display_name":"No slug","visibility":"list"},
            {"display_name":"Nothing","visibility":"list"}
        ]}"#;
        let models = parse_models(200, body).unwrap();
        assert_eq!(
            models,
            [
                Model {
                    slug: "m-1".to_owned(),
                    display_name: "Model one".to_owned()
                },
                Model {
                    slug: "m-3".to_owned(),
                    display_name: "m-3".to_owned()
                },
            ]
        );
        assert_eq!(pick_model("m-3", &models), None);
        assert_eq!(pick_model("gpt-6.1-sol", &models).unwrap().slug, "m-1");
        assert_eq!(pick_model("x", &[]), None);
        assert!(matches!(
            parse_models(200, br#"{"data":[]}"#),
            Err(OAuthError::Server { .. })
        ));
        let e = parse_models(401, br#"{"error":{"message":"bad token"}}"#).unwrap_err();
        assert_eq!(
            e.to_string(),
            "The sign-in server answered with an error (HTTP 401, the model list could not be \
             read: bad token)."
        );
    }

    #[test]
    fn builders_fill_every_profile() {
        let c = OAuth::chatgpt();
        assert_eq!(c.client_id, CHATGPT_FIRST_CLIENT);
        assert_eq!(c.redirect.preferred_port, 1455);
        assert!(!c.device);
        let e = OAuth::entra(" organizations ", " app-1 ");
        assert_eq!(
            e.profile,
            Profile::Entra {
                tenant: "organizations".to_owned()
            }
        );
        assert_eq!(e.client_id, "app-1");
        let o = OAuth::oidc_fixed(
            "https://sso.example/a",
            "https://sso.example/t",
            Some(" "),
            None,
            "c",
        );
        assert!(!o.device);
        let o = OAuth::oidc_fixed(
            "https://sso.example/a",
            "https://sso.example/t",
            Some("https://sso.example/d"),
            Some("https://sso.example/r"),
            "c",
        );
        assert!(o.device);
        assert!(matches!(
            &o.endpoints,
            Endpoints::Fixed { device: Some(d), revoke: Some(r), .. }
                if d == "https://sso.example/d" && r == "https://sso.example/r"
        ));
        assert_eq!(o.scopes, ["openid", "offline_access"]);
    }
}
