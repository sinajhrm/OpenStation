# M8 stage 3: sign-in flows (PKCE loopback, device code, OIDC, refresh, mock server) - brief

**Packages:** M8-3a (split below into M8-3a1 to M8-3a7) - **Closes:** the PKCE part of stage 3 "**Flows.** API key, bearer, custom headers, token helper, authorization code + PKCE loopback (ChatGPT, OpenRouter, OIDC, Entra ID), device code, ..." with its sub-boxes "SigV4 and PKCE are checked against the published test vectors" (PKCE half), "The flows are tested against a mock authorization server", "Tokens refresh before they expire". AWS, Google ADC, Azure CLI and SigV4 are M8-3b. The Flows box itself is ticked only when M8-3b is also done. - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 19 facts confirmed, 3 corrected (7, 18, 19), 0 moved to unverified; 7 facts added (23-29), which settle three items the first pass had left unread (RFC 9207, RFC 8017, the Responses `namespace` tool). Code claims corrected: `Helpers` is not shared process-wide; `quota()` already matches the ChatGPT usage-limit code. Design corrected: refreshes must be serialized across processes, not only threads; one shared `ai-core/src/crypto.rs` with M8-3b; RFC 9207 `iss` check; Entra redirect URI and refresh scope; full ChatGPT request shape; Entra and OIDC become `auth=` words, not presets.

**Reconciled with the plan 2026-12-23 (and with the lead's notes the same day):** the sign-in now plugs into M8-3b's single `auth::apply` step (M8-3b-2 owns the step, `AuthCtx` and the named `Helpers`; M8-3a4 adds only `Helpers.oauth`, the `OAuth` arm and `impl From<OAuthError> for auth::SignInError`), names netguard's purposes at every network site (`SignIn`, and `Mock` for the mock server), follows the decided test-store, redaction, shared-primitive and signature-check rules, uses scenario SC-M8-09, and states what runs in CI.

Everything below was read in this session: the repository code, and the web sources quoted under Facts (RFCs downloaded from rfc-editor.org as text). Nothing was built or run. No code was changed.

## What exists

- `crates/ai-core/src/providers/mod.rs:107-166` `enum Auth { None, StoredKey(KeyPlace), EnvKey(KeyPlace, String), Helper { command, place, ttl_s } }`, `#[derive(Debug, Clone, PartialEq, Eq)]`, with `to_json`/`from_json`. An unknown `type` falls back to `None` (`:163`). So an older build that reads an `ai.json` with `"type":"oauth"` would save it back as `none`. This is a downgrade risk only, not a bug to fix here. `KeyPlace` (`:64-105`) puts a key as `x-api-key`, `Authorization: Bearer`, `x-goog-api-key` or a named header.
- `providers/mod.rs:169-256` `Provider { id, kind, base_url, model, auth, headers, effort, max_output, context_window, compact_tools }`, saved in `ai.json` without secrets. `presets()` (`:300-385`) has 8 presets. OpenRouter (`:360-368`) is `Auth::StoredKey(KeyPlace::Bearer)` with a pasted key. There is no OAuth anywhere in the code.
- `crates/ai-core/src/secrets.rs`
  - `trait SecretStore: Send + Sync { get, set, delete }` (`:17-33`); `key_name(id) = "OpenStation/ai/<id>"` (`:37`); `MemoryStore` (`:43`), `NoStore` (`:66`), `system()` (`:84`).
  - Windows Credential Manager (`:95-192`): `CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`, the whole value as one blob (`:153-165`). There is **no size handling**, and the blob limit is 2560 bytes (Fact 21). OAuth token sets are larger.
  - `Helpers(Mutex<HashMap<String,(String, Instant)>>)` (`:195-243`), a tuple struct deriving `Debug, Default`: a cache of token-command output, `token()` / `forget()`.
  - `headers(p, store, helpers)` (`:249-279`) resolves sign-in headers per `Auth`. It has no transport, so it cannot refresh anything. Its tests (`:287-317`) call it directly.
- `crates/ai-core/src/client.rs`
  - `Client { transport, secrets, helpers }` (`:105-112`).
  - `turn()` (`:119-247`) calls `secrets::headers` at the top of every attempt (`:128-129`, the only non-test caller). On 401/403 it forgets a `Helper` token (`:218-222`) and does not retry (401 is not in `retryable`).
  - `quota()` (`:75-87`) lists substrings of 429 bodies that are not retried. One of them is `"usage_limit_exceeded"`. That substring already matches `subscription_sharing_usage_limit_exceeded` (Fact 18), so **no change is needed there**; a test pins it.
- **Planned before this brief's sign-in step lands (M8-3b-2, `docs/plan/m8-s3-clouds.md` §0 and §3):** `Client::turn` is reordered to `providers::request` → `auth::apply(p, &mut HttpRequest, &AuthCtx)` → send; `AuthCtx { secrets, helpers, transport, env, now, cancel }`; `Helpers` becomes the named struct `pub struct Helpers { tokens: Mutex<HashMap<String, (String, Instant)>>, pub creds: CredCache }` keeping `Default`, `token()` and `forget()`; `auth::SignInError { Missing(String), Expired { what: String, fix: String }, Failed(String) }`, the only sign-in error in ai-core; one retry rule after 401 (and 403 for SigV4) through `auth::forget`. M8-3b-2 removes `secrets::headers` and moves its tests into the `auth` tests. This brief (M8-3a4) adds only the field `pub oauth: oauth::TokenCache` to `Helpers`, the `OAuth` arm of `apply` and `forget`, and `impl From<OAuthError> for auth::SignInError`; it does not reorder `client.rs` and adds no other `Helpers` member or constructor.
- **`Helpers` is not one per process.** `assistcmds.rs:338` (`ai.test` without a window) makes a new `Helpers::default()` on every call. `assistant/session.rs:161` makes one per `Session`, and `with_helpers` (`:179`) lets the window pass its own `Arc` (`ui/assistant.rs:86`). Headless `ai.ask` goes through `assistant::ask_headless`. A cache kept only inside a per-call `Helpers` would therefore not serialize refreshes between `ai.test`, a chat and another OpenStation process (window, `--mcp`, `--serve`, `--exec`).
- `crates/ai-core/src/http.rs`
  - `HttpRequest { method, url, headers, body }` (`:15-24`), `post_json` (`:29`), `header` (`:40`).
  - `redacted()` (`:47-60`) hides header values whose name is `authorization` or contains `key`/`token`, and anything after `key=` in the URL. It does **not** touch bodies, and nothing calls it except its own test (`:252-261`).
  - Also `HttpHead`, `HttpError`, `trait Transport { send(req, sink, cancel) }`, `Url::parse`/`is_local`, `system()`. There is no form-encoded request and no helper that collects a whole body. (M8-3b-1 adds `http::form_urlencode`; this brief reuses it.)
- `crates/ai-core/src/winhttp.rs`: the WinHTTP transport. Local addresses skip the proxy (`:61-65`). `crates/ai-core/tests/winhttp_local.rs` talks to a `TcpListener` on `127.0.0.1:0`.
- `crates/ai-core/Cargo.toml:19`: `windows-sys 0.61` with features `Win32_Foundation`, `Win32_Networking_WinHttp`, `Win32_Security_Credentials`. The app has the same crate with clipboard features (`openstation-app/Cargo.toml:43`).
- `crates/ai-core/src/providers/openai_responses.rs` `request()` (`:132-165`) sends `model`, `input`, `max_output_tokens` (`:140`), `stream:true`, `store:false`, `instructions` (`:144-146`), plain `{"type":"function",...}` tools with `tool_choice:"auto"` and `parallel_tool_calls:true` (`:147-155`), and `reasoning` for reasoning models (`:156-162`). History `function_call` items (`:124`) carry `call_id`, `name`, `arguments` and no `namespace`. No `role:"system"` item is ever produced.
- Primitives in other crates: `crates/mcp/src/sign.rs:23-96` (SHA-256, HMAC, FIPS/RFC 4231 vectors), `crates/mcp/src/b64.rs` (standard base64 with padding, no URL-safe form), `crates/backup/src/sha256.rs`. decisions.md line 3215: "SHA-256 is written again in `mcp` (the `backup` crate has its own): a UI-agnostic protocol crate does not depend on the backup crate." `ai-core` depends on neither crate.
- **Shared primitives (decision D11):** the target is one zero-dependency crate `codec`, pending the user's OK. Until then M8-3b-1 creates `crates/ai-core/src/crypto.rs` (sha256, hmac, sha1, crc32, hex, base64) as a crate-private module (`mod crypto;` in `lib.rs`, every function `pub(crate)`) with the standard vectors; this brief adds `pub(crate)` base64url functions there. No separate `oauth/crypto.rs`, and no crypto function becomes part of ai-core's public API.
- `crates/mcp/src/lib.rs:87-101` `random_hex()` uses std `RandomState`, time and pid. It is not a documented CSPRNG and must not be used for PKCE verifiers or state.
- App:
  - `crates/openstation-app/src/api/assistcmds.rs`: `ai.provider.add|list|remove|use`, `ai.key`, `ai.model`, `ai.test`, `ai.ask`, chats, usage, budget, prices.
    - `auth()` (`:56-77`) parses `auth=key|none|env:VAR|helper:<cmd>`.
    - `provider_add` (`:80-173`) checks `Url::parse(&p.base_url)` (`:154`), so every preset needs a real URL.
    - `provider_remove` deletes `key_name(id)` (`:239`).
    - `with_ai` (`:15-37`) edits the window's settings or the ones on disk.
  - Commands are registered in `api/commands.rs`. `ai.*` is hidden from AI clients by `agent.rs:66` `hidden()` (assistcmds.rs header `:1-3`).
  - `crates/openstation-app/src/assistant.rs:456-599`: `AiSettings { providers, default, budget, compact_at, mode, where_ }`. `in_memory_only()` (`:570`) is `where_.is_none()`, true in tests and verification runs. `secrets_for(memory)` (`:583-593`) returns a **process-wide static** `MemoryStore` for memory runs, so every test in one test binary shares it: tests must use unique provider ids. (Decision D16 replaces this for tests with `AiSettings::with_store(folder, store)` and `keys_in_memory()`, landed by M8-3c3.)
  - `crates/openstation-app/src/ui/assistant.rs`
    - `WINDOW_COMMANDS: [&str; 9]` (`:33-43`) are run by the window; the array length changes when a command is added (other stage-2 packages may add entries first).
    - `assist.transport: Option<Arc<dyn Transport>>` (`:88`) with `assist_transport()` (`:94-100`): "a verification scene brings its own". The opener for the browser is injected the same way (below).
    - `ai.test` runs on its own thread with a receiver and a repaint wake (`:251-273`). This is the pattern to copy for sign-in.
    - Preferences > AI providers (`:1090-1277`): a row per provider with a sign-in status line (`:1124-1143`), a key field for `StoredKey` (`:1144-1172`), Test/Remove, the preset combo + Add, and the budget.
    - `assistant_demo` (`:1282`) refuses unless `in_memory_only()`; `assistant_prefs_demo` (`:1309`) is the scene for `--demo-menu aiproviders` (`ui.rs:837-840`).
  - i18n strings `AiPref*` start at `i18n.rs:2930`; the glyph test is `i18n.rs:3005` `every_interface_character_has_a_glyph`.
  - Nothing in the app opens a URL in the browser: eframe is built without default features (`openstation-app/Cargo.toml:30`), and there is no `webbrowser` crate.
- The local cargo registry has `windows-sys 0.61.2`:
  - `BCryptGenRandom` (bcrypt.dll) and `BCRYPT_USE_SYSTEM_PREFERRED_RNG = 2` (`Win32/Security/Cryptography/mod.rs:38,1293`), feature `Win32_Security_Cryptography`;
  - `ShellExecuteW` (shell32.dll, `Win32/UI/Shell/mod.rs:758`), feature `Win32_UI_Shell`, gated also on `Win32_UI_WindowsAndMessaging` (for `SHOW_WINDOW_CMD`);
  - `CoInitializeEx`, `CoUninitialize`, `COINIT_APARTMENTTHREADED = 2`, `COINIT_DISABLE_OLE1DDE = 4` (`Win32/System/Com/mod.rs:52,88,375,376`), feature `Win32_System_Com`.
  - All are linked through `windows_link::link!` (raw-dylib), so no C compiler or import library is needed.
- **Planned by other briefs that this one must fit:** netguard (decision D6, M8-3c1 in `docs/plan/m8-s6-everywhere.md` §1) with `Purpose::SignIn` (allowed while the "Use the assistant" switch is on) and `Purpose::Mock` (allowed while `policy.mock` is set: tests and in-memory scenes); the secret Redactor and `SECRET_KEYS` additions `access_token`, `refresh_token`, `id_token`, `client_secret` (M8-3c3); ENG-1's `api::Spec.kind: CmdKind` (`docs/completion-plan.md`), which every command this brief adds sets; the macOS/Linux curl transport and `security` / `secret-tool` key stores (decision D8, REL-c2 / REL-c3 in `docs/plan/xplat.md`). The Keychain store accepts account names of `[A-Za-z0-9._/-]` and values of printable ASCII only; the Secret Service store refuses values with CR/LF (xplat §3).

## What is missing

- Auth code + PKCE with a loopback redirect: verifier, challenge, state, nonce, the listener, opening the browser, the code exchange, the RFC 9207 `iss` check.
- A real random source in `ai-core`.
- base64url without padding; query parsing.
- The device authorization grant, with polling, `slow_down`, expiry and Cancel.
- OIDC discovery (and the RFC 8414 fallback), issuer check, `code_challenge_methods_supported` check, ID-token claim checks.
- Tokens kept in the OS store, including values over 2560 bytes and in the forms every planned store accepts. Refresh before expiry inside the sign-in step, serialized per provider **across threads and processes**. One forced refresh and retry on 401. Sign-out, with revocation where the server has an endpoint.
- Provider profiles:
  - Sign in with ChatGPT: dynamic registration, host id, the `resource` parameter, a scope check, the ID-token signature check, and the Responses request shape it requires;
  - OpenRouter: PKCE that returns an API key;
  - Microsoft Entra ID: the organisation's tenant and client id, auth code and device code;
  - any OIDC issuer.
- Engine commands `ai.provider.signin` / `ai.provider.signout`, and `ai.provider.add` parameters for OAuth.
- Preferences UI: Sign in / Sign in with a code / Sign out, a waiting card with Cancel, a device-code card.
- A mock authorization server for tests; the PKCE vector test; failure cases.
- The E2E scenario SC-M8-09 and its test file.
- The "Not offered: Claude subscription" note, quoted from Anthropic's page (Fact 19).

## Facts

1. **The PKCE verifier is 43 to 128 unreserved characters.** RFC 7636 §4.1, https://www.rfc-editor.org/rfc/rfc7636.html. "code-verifier = 43*128unreserved"; it is a "high-entropy cryptographic random STRING using the unreserved characters".
2. **How S256 works, and that it is required.** RFC 7636 §4.2. "code_challenge = BASE64URL-ENCODE(SHA256(ASCII(code_verifier)))". "If the client is capable of using "S256", it MUST use "S256"". Base64url drops "all trailing '=' characters" (§3, Appendix A).
3. **The PKCE test vector.** RFC 7636 Appendix B (text lines 935-977 of rfc7636.txt).
   - The 32 octets: `[116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212, 37, 77, 105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121]`.
   - code_verifier: `dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk`.
   - code_challenge: `E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM`.
4. **The loopback redirect may use any port.** RFC 8252 §7.3, https://www.rfc-editor.org/rfc/rfc8252.html. Example "http://127.0.0.1:51004/oauth2redirect/example-provider". "The authorization server MUST allow any port to be specified at the time of the request for loopback IP redirect URIs". §8.3: "the use of localhost is NOT RECOMMENDED"; "Clients should listen on the loopback network interface only".
5. **Native apps use PKCE and the system browser, without a client secret.** RFC 8252 §6: "Public native app clients MUST implement the Proof Key for Code Exchange". §5: "native apps MUST use an external user-agent to perform OAuth authorization requests." §8.12: "native apps MUST NOT use embedded user-agents". §8.5: "it is NOT RECOMMENDED for authorization servers to require client authentication of public native apps clients using a shared secret". §8.9: "include a high-entropy secure random number in the "state" parameter of the authorization request and reject any incoming authorization responses without a state value that matches".
6. **The device authorization request and response.** RFC 8628 §3.1-3.2, https://www.rfc-editor.org/rfc/rfc8628.html.
   - The request is a form-encoded POST carrying `client_id` and `scope`.
   - The response holds `device_code`, `user_code`, `verification_uri`, optionally `verification_uri_complete`, `expires_in` and optionally `interval`. "If no value is provided, clients MUST use 5 as the default."
7. **Polling for the device token.** RFC 8628 §3.4-3.5. *(Second pass: the slow_down quote is corrected to the RFC's words.)*
   - `grant_type` "Value MUST be set to "urn:ietf:params:oauth:grant-type:device_code"", with `device_code` and `client_id`.
   - `authorization_pending`: keep polling. `slow_down`: "the interval MUST be increased by 5 seconds for this and all subsequent requests". `access_denied`: stop. `expired_token`: stop. "If the client receives an error response with any other error code, it MUST stop polling".
   - §3.3: the client "displays or otherwise communicates the "user_code" and the "verification_uri"".
   - §4: the metadata name is `device_authorization_endpoint`.
8. **Refreshing a token.** RFC 6749 §6, https://www.rfc-editor.org/rfc/rfc6749.html. `grant_type` "Value MUST be set to "refresh_token"", with `refresh_token` and optionally `scope`. "the client MUST discard the old refresh token and replace it with the new refresh token."
   - §5.1: `access_token`, `token_type`, `expires_in` (recommended), and optionally `refresh_token` and `scope`.
   - §5.2: the errors are `invalid_request`, `invalid_client`, `invalid_grant`, `unauthorized_client`, `unsupported_grant_type`, `invalid_scope`. `invalid_grant` means the grant or refresh token "is invalid, expired, revoked, does not match the redirection URI used in the authorization request, or was issued to another client".
   - §4.1.3: `grant_type=authorization_code` ("Value MUST be set to "authorization_code""), `code`, `redirect_uri` (when it was sent), `client_id`.
9. **OIDC discovery.** OpenID Connect Discovery 1.0 §4, https://openid.net/specs/openid-connect-discovery-1_0.html. "If the Issuer value contains a path component, any terminating / MUST be removed before appending /.well-known/openid-configuration." §4.3: "The issuer value returned MUST be identical to the Issuer URL that was used as the prefix to /.well-known/openid-configuration". §3 defines `issuer`, `authorization_endpoint`, `token_endpoint`, `jwks_uri`, `scopes_supported`, `response_types_supported`, `grant_types_supported`.
10. **RFC 8414 discovery.** https://www.rfc-editor.org/rfc/rfc8414.html. `code_challenge_methods_supported`: "If omitted, the authorization server does not support PKCE." Its well-known path is inserted between host and path (issuer `https://example.com/issuer1` gives `GET /.well-known/oauth-authorization-server/issuer1`). `revocation_endpoint`: "URL of the authorization server's OAuth 2.0 revocation endpoint [RFC7009]".
11. **Checking an ID token.** OIDC Core §3.1.3.7, https://openid.net/specs/openid-connect-core-1_0.html.
    - Step 6: "If the ID Token is received via direct communication between the Client and the Token Endpoint (which it is in this flow), the TLS server validation MAY be used to validate the issuer in place of checking the token signature."
    - Step 2: the issuer "MUST exactly match the value of the iss (issuer) Claim". Step 3: "The ID Token MUST be rejected if the ID Token does not list the Client as a valid audience". Step 9: "The current time MUST be before the time represented by the exp Claim." Step 11: "If a nonce value was sent in the Authentication Request, a nonce Claim MUST be present and its value checked".
12. **Entra ID authorization code flow.** https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow (updated 2026-12-05)
    - The authorize endpoint is `https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize`. "Valid values are `common`, `organizations`, `consumers`, and tenant identifiers."
    - Native apps use "`http://localhost` for apps that use system browsers". `code_challenge_method` "*SHOULD* be `S256`". The success response comes as `GET http://localhost?code=...&state=...` with `response_mode=query`.
    - "Public clients, which include native applications and single page apps, must not use secrets or certificates when redeeming an authorization code."
    - The token request is a POST to `/{tenant}/oauth2/v2.0/token` with `client_id`, `scope` (optional: "The scopes must all be from a single resource, along with OIDC scopes (`profile`, `openid`, `email`)"), `code`, `redirect_uri` ("The same `redirect_uri` value that was used to acquire the `authorization_code`"), `grant_type`, `code_verifier`.
    - `refresh_token`: "Only provided if `offline_access` scope was requested." On refresh, "Replace the old refresh token with this newly acquired refresh token".
13. **Entra localhost redirects.** https://learn.microsoft.com/en-us/entra/identity-platform/reply-url (updated 2026-12-18)
    - "the port component (for example, `:5001` or `:443`) is ignored for the purposes of matching a localhost redirect URI. As a result, all of these URIs are considered equivalent: `http://localhost/MyApp`, `http://localhost:1234/MyApp` ..."
    - "use the IP literal loopback address `127.0.0.1` in your redirect URI instead of `localhost`". "You can't, however, use the **Redirect URIs** text box in the Azure portal to add a loopback-based redirect URI that uses the `http` scheme" (127.0.0.1 needs the manifest's `replyUrlsWithType`).
    - "The IPv6 loopback address (`[::1]`) isn't currently supported."
    - "Redirect URIs *not* configured with a path segment are returned with a trailing slash ('`/`') in the response. ... `http://localhost:7071` is returned as `http://localhost:7071/`".
14. **Entra device code.** https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-device-code
    - `POST https://login.microsoftonline.com/{tenant}/oauth2/v2.0/devicecode` with `client_id` and `scope`. The response has `device_code`, `user_code`, `verification_uri`, `expires_in`, `interval`, `message`. "The `verification_uri_complete` response field is not included or supported at this time." "the user has 15 minutes to sign in. This is the default value for `expires_in`."
    - Polling errors: `authorization_pending`, `authorization_declined` ("Stop polling and revert to an unauthenticated state"), `bad_verification_code`, `expired_token` ("Stop polling ..."). A `refresh_token` is "Issued if the original `scope` parameter included `offline_access`."
    - https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-configuration: "For apps using system browsers, use the exact value: `http://localhost`" (platform "Mobile and desktop applications"). For device code: "Under **Advanced settings**, for **Allow public client flows**, select **Yes**."
15. **Entra discovery for multi-tenant apps has a templated issuer.** Fetched `https://login.microsoftonline.com/organizations/v2.0/.well-known/openid-configuration` on 2026-12-23 (both passes). `"issuer":"https://login.microsoftonline.com/{tenantid}/v2.0"`; `"device_authorization_endpoint":"https://login.microsoftonline.com/organizations/oauth2/v2.0/devicecode"`; `code_challenge_methods_supported` and `authorization_response_iss_parameter_supported` are absent, although Fact 12 says S256 is supported. Two design rules follow: a strict issuer check cannot be used for `organizations`/`common`, and a missing `code_challenge_methods_supported` must not stop PKCE.
16. **The Foundry / Azure OpenAI scope.** https://learn.microsoft.com/en-us/azure/foundry/concepts/authentication-authorization-foundry: "Microsoft Entra ID uses OAuth 2.0 bearer tokens scoped to `https://ai.azure.com/.default`." "A custom subdomain is required for token-based authentication." The data-plane role is Foundry User (`53ca6127-db72-4b80-b1b0-d745d6d5456d`); a 403 means "Missing RBAC role assignment".
17. **OpenRouter PKCE.** https://openrouter.ai/docs/guides/overview/auth/oauth
    - Authorize at `https://openrouter.ai/auth?callback_url=<YOUR_SITE_URL>&code_challenge=<CODE_CHALLENGE>&code_challenge_method=S256`; "The `code_challenge` and `code_challenge_method` parameters are required."
    - Exchange: `POST https://openrouter.ai/api/v1/auth/keys`, `Content-Type: application/json`, body `code`, `code_verifier`, `code_challenge_method`. It returns `{ key }`.
    - "Localhost callbacks are supported on **any port**" (example `http://localhost:51423/callback`). `state` is "Returned unchanged as a `state` query parameter on the callback URL after the user authorizes".
    - Errors: "400 Invalid code_challenge_method", "403 Invalid code or code_verifier", "403 Authorization code expired".
    - The page says nothing about `127.0.0.1`. "The defaults are no credit limit and no expiry."
18. **Sign in with ChatGPT for open-source apps.** Downloaded `https://developers.openai.com/siwc/llms-full.txt` (233 KB, the combined export of https://developers.openai.com/siwc/token-sharing-open-source/ pages) on 2026-12-23 and searched it; line numbers below are in that file. *(Second pass: confirmed; corrected and extended where marked.)*
    - Scope of the program: "These docs explain ChatGPT plan usage for open-source and locally hosted apps." "Eligible ChatGPT Plus and Pro users can use their ChatGPT plan for AI requests in participating apps."
    - First registration (l. 2621): "Start first-time registration with `client_id=dynamic_agent_client`, include the host's `ext_agent_host_id`, and set `agent_name_hint` to your app's actual name, used consistently across installations." "`dynamic_agent_client` is the first-time registration entrypoint, not the client ID to save or use for token exchange. This direct flow needs neither a client secret nor a partner API key."
    - Authorize (l. 2642-2658) at `https://auth.openai.com/api/accounts/authorize`. Parameters:
      - `response_type=code`;
      - `redirect_uri`: "Use an HTTP loopback callback on `127.0.0.1` from initial registration onward, for example `http://127.0.0.1:1455/auth/callback`. Start the listener before opening the browser. Later sign-ins may use another available port ...; only the port may vary. Keep the scheme, host, and path unchanged ... Within each authorization attempt, send the exact same URI ... in the authorization request and code exchange. Do not substitute with `localhost`.";
      - `scope`: "Identity scopes: `openid profile email`. ChatGPT plan usage scopes: `offline_access resource.invoke chatgpt.tokens.use.direct`.";
      - `resource` `https://api.openai.com/v1`; `state`; `nonce`; `code_challenge_method` `S256`; `code_challenge`;
      - `agent_name_hint`: "include it only on initial dynamic-registration requests. Omit it from reauthorization with an issued client ID."; `ext_agent_host_id`: "Required host identifier, distinct for each host.";
      - for reauthorization, `id_token_hint` ("The hint may be expired") / `login_hint`; "redact authorization URLs containing that hint from logs and diagnostics".
    - Callback: "A successful **new registration** returns `code`, `state`, and the issued `client_id`." "On reauthorization, the callback may omit `client_id`". "If the callback supplies a different client ID, reject the result".
    - Exchange: "POST a form-encoded `authorization_code` grant to `https://auth.openai.com/api/accounts/oauth/token`" with the issued `client_id`, `code`, `code_verifier`, the same `redirect_uri`, and the same `resource`. "No client secret is required." Examples send `Content-Type: application/x-www-form-urlencoded` and `Accept: application/json`.
    - ID token: "Verify its signature against OpenAI's published JWKS." "Check the issuer, audience against the issued client ID, expiration, and the nonce saved for this attempt." "After a successful OAuth exchange, check the returned scopes for `chatgpt.tokens.use.direct`."
    - Refresh: form-encoded `grant_type=refresh_token`, the saved issued `client_id`, the saved `refresh_token`, and `resource=https://api.openai.com/v1`; omit `scope` to retain the grant. **Correction:** the serialization rule is across processes, not only threads (l. 2151): "Store and use the latest replacement, and serialize refreshes for the same session so two processes do not race a rotating token."
    - Lifetimes: "Access tokens are valid for one hour (`expires_in: 3600`)." "Refresh tokens are valid for 30 days." "Each successful refresh returns a replacement refresh token with a fresh 30-day lifetime." (l. 2757) "The token response includes `access_token`, `refresh_token`, `id_token`, `token_type`, `expires_in`, `scope`, and `earliest_refresh_at`." No sentence explains `earliest_refresh_at`.
    - Sign-out: "revoke the renewable session using the `revocation_endpoint`." "Send a form-encoded `POST` with `token=<REFRESH_TOKEN>`, `token_type_hint=refresh_token`, and the issued `client_id`." "An empty HTTP `200` is the revocation success response, including for an already-invalid token."
    - Use (l. 2285-2289, 2603-2607): "send the OAuth access token as `Authorization: Bearer <ACCESS_TOKEN>` to `POST https://api.openai.com/v1/responses`"; "do not point it at ChatGPT's `backend-api` endpoints". "Set `store: false` and `stream: true`." "Use `instructions` or developer messages; explicit `{type: "message", role: "system"}` items are rejected." **Correction (the first pass listed only three fields):** "Omit `background`, `conversation`, `max_output_tokens`, `max_tool_calls`, `metadata`, `moderation`, `multi_agent`, `prompt`, `prompt_cache_retention`, `safety_identifier`, `temperature`, `top_logprobs`, `top_p`, `truncation`, and `user`." "Omit `previous_response_id` over HTTP". "Group function/custom tools in namespaces or supply them through `additional_tools` input items." Unsupported: "... hosted MCP/connectors, and Responses `tool_search`."
    - Models (l. 2272-2281): `GET https://api.openai.com/v1/models` with the same bearer token returns "a `models` array"; keep `visibility == "list"` entries; "Show `display_name` in your UI and pass the selected `slug` as `model`". The doc's example model is `gpt-6.1-sol`.
    - Errors (l. 2242-2249): `subscription_sharing_usage_limit_exceeded` 429: "Pause new requests ... and link to [ChatGPT settings → Usage](https://chatgpt.com/settings/usage)". Also `subscription_sharing_user_not_eligible` 403 ("do not repeat the same request or loop through OAuth"), `subscription_sharing_usage_unavailable` 503 ("retry later with bounded backoff"), `subscription_sharing_invalid_user` 401. A usage-limit error "can arrive as `response.failed` ... after streaming has begun" (l. 2591). Refresh errors, unusable refresh token: "`invalid_grant` on refresh, `invalid_refresh_token`, `token_expired`, `refresh_token_expired`, `refresh_token_invalidated`, or `refresh_token_reused`."
    - Host id: "Generate and persist a stable `ext_agent_host_id` for each host separately." The accepted formats are `urn:ietf:params:oauth:jwk-thumbprint:...`, `urn:uuid:...` and `did:key:<key>`.
    - Branding: "show a Sign in with ChatGPT button labeled **Continue with ChatGPT**".
    - The live discovery document (fetched `https://auth.openai.com/.well-known/openid-configuration`, both passes) has `issuer` `https://auth.openai.com`, `authorization_response_iss_parameter_supported` `true`, `revocation_endpoint` `https://auth.openai.com/api/accounts/oauth/revoke`, `jwks_uri` `https://auth.openai.com/.well-known/jwks.json`, `code_challenge_methods_supported` `["S256"]`, `response_modes_supported` `["query"]`, `id_token_signing_alg_values_supported` `["RS256"]`, `token_endpoint_auth_methods_supported` including `none`.
19. **A Claude subscription sign-in may not be offered.** https://code.claude.com/docs/en/legal-and-compliance ("Authentication and credential use"): "Anthropic does not permit third-party developers to offer Claude.ai login into their own applications, or to route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users. Moreover, developers may not collect, store, or intermediate Claude.ai credentials or session tokens — sign-in to a Claude account must complete through Anthropic's own flow." Developers "should use API key authentication through Claude Console or a supported cloud provider." **Correction:** the plan list includes Ultra; the UI note below names it.
20. **The random source and the browser opener.**
    - `BCryptGenRandom`, https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptgenrandom: "BCRYPT_USE_SYSTEM_PREFERRED_RNG ... Use the system-preferred random number generator algorithm. The *hAlgorithm* parameter must be **NULL**." Success is `STATUS_SUCCESS`. The default provider "complies with the NIST SP800-90 standard, specifically the CTR_DRBG portion of that standard".
    - `ShellExecuteW`, https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecutew: "If the function succeeds, it returns a value greater than 32." "COM should be initialized before **ShellExecute** is called ... `CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)`". `lpFile` "specifies the file or object on which to execute the specified verb" (the page does not mention URLs).
21. **Credential Manager size limits.** https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw: `CredentialBlobSize` "cannot be larger than **CRED_MAX_CREDENTIAL_BLOB_SIZE** (5*512) bytes." A generic `TargetName` "cannot be longer than **CRED_MAX_GENERIC_TARGET_NAME_LENGTH** (32767) characters" and "This member is case-insensitive." `CRED_PERSIST_LOCAL_MACHINE`: "not visible to logon sessions for this user on other computers".
22. **An RS256 test vector.** RFC 7515 Appendix A.2, https://www.rfc-editor.org/rfc/rfc7515.html: "Example JWS Using RSASSA-PKCS1-v1_5 SHA-256", header `{"alg":"RS256"}`, JWK `"e":"AQAB"`, encoding in A.2.1 and validation in A.2.2 (lines 2173-2400 of rfc7515.txt). Copy the key and the JWS bytes from that text when coding M8-3a6.
23. **RFC 9207, the `iss` parameter in the authorization response** (added). https://www.rfc-editor.org/rfc/rfc9207.html §2.4: "Clients that support this specification MUST extract the value of the iss parameter from authorization responses they receive if the parameter is present. ... This comparison MUST use simple string comparison ... If the value does not match the expected issuer identifier, clients MUST reject the authorization response and MUST NOT proceed with the authorization grant." "Clients MUST reject authorization responses without the iss parameter from authorization servers that do support the parameter according to the client's configuration." §3: `authorization_response_iss_parameter_supported` "If omitted, the default value is false." OpenAI advertises `true` (Fact 18); Entra does not (Fact 15).
24. **The Responses `namespace` tool** (added; settles the first pass's open item). https://developers.openai.com/api/docs/guides/function-calling.md, "Defining namespaces": "Use namespaces to group related tools by domain", example `{"type": "namespace", "name": "crm", "description": "CRM tools for customer lookup and order management.", "tools": [{"type": "function", "name": "get_customer_profile", "description": ..., "parameters": {...}}, ...]}` given as a tools entry. The reference (https://developers.openai.com/api/reference/resources/responses/methods/create) describes the namespace tool as "Groups function/custom tools under a shared namespace". Its `name` is "The namespace name used in tool calls". The `FunctionCall` item has `namespace`, "The namespace of the function to run", and `function_call_output` has an optional `namespace`.
25. **EMSA-PKCS1-v1_5 for RS256** (added). RFC 8017 §8.2.2 and §9.2, https://www.rfc-editor.org/rfc/rfc8017.html. Verification: "If the length of the signature S is not k octets, output "invalid signature""; `m = RSAVP1((n, e), s)`, `EM = I2OSP(m, k)`, then compare with `EM' = EMSA-PKCS1-V1_5-ENCODE(M, k)`. Encoding: "EM = 0x00 || 0x01 || PS || 0x00 || T", PS is "emLen - tLen - 3 octets with hexadecimal value 0xff". For SHA-256, "T ... is equal to ... (0x)30 31 30 0d 06 09 60 86 48 01 65 03 04 02 01 05 00 04 20 || H."
26. **Scope in token responses and refresh** (added). RFC 6749 §5.1: `scope` is "OPTIONAL, if identical to the scope requested by the client; otherwise, REQUIRED." §6: the refresh `scope` "if omitted is treated as equal to the scope originally granted by the resource owner."
27. **Token revocation** (added). RFC 7009 §2.1-2.2, https://www.rfc-editor.org/rfc/rfc7009.html: "token REQUIRED", "token_type_hint OPTIONAL"; "The authorization server responds with HTTP status code 200 if the token has been revoked successfully or if the client submitted an invalid token."
28. **Entra refresh scope** (added). Fact 12's page, "Refresh the access token": `scope` is optional; "The scopes requested in this leg must be equivalent to or a subset of the scopes requested in the original `authorization_code` request leg. If the scopes specified in this request span multiple resource server, then the Microsoft identity platform returns a token for the resource specified in the first scope." "Refresh tokens for web apps and native apps don't have specified lifetimes." "Single page apps get a token with a 24-hour lifetime" (not this case: OpenStation registers "Mobile and desktop applications", not `spa`).
29. **More OpenRouter details** (added; Fact 17's page). Authorization codes expire 10 minutes after issuance. `state` is not returned "if the user denies access or in headless mode". Optional authorize parameters include `key_label`, `limit` and `expiration`.

## Assumptions / unverified

Each item gets a `// ASSUMPTION:` in the code and a decisions.md line (take the next free A-numbers at implementation; other briefs allocate in parallel).

- **ShellExecuteW opens an `https://` URL in the default browser.** The MS page speaks of "file or object" and does not mention URLs. Verify by hand on the development PC (Windows, no C compiler, no admin rights): Preferences > Sign in opens the browser. Not testable in CI (no desktop session, and tests never open a real browser).
- **Entra redirect form.** Registered value `http://localhost` (Fact 14); the request sends `http://localhost:<port>` with no path, which Fact 13 makes equivalent ("the port component ... is ignored"); the answer arrives at path `/` (Fact 13, trailing slash). Two things are untested: the browser resolving `localhost` must reach the listener (bind 127.0.0.1, and `[::1]` when that bind works), and Entra must accept the path-less form with a port. Verify with a real tenant.
- **Entra scope string.** Assumption: the default `https://ai.azure.com/.default offline_access openid profile` returns a token the Foundry endpoint accepts when the app registration has permission to that resource. The pages read do not say which API permission to add (or whether admin consent is needed). Verify on a real tenant. The scope is configurable (`scopes=`). Whether `offline_access` is accepted inside the refresh `scope` is not stated (Fact 28 says "equivalent", Fact 12 names only `profile`, `openid`, `email` as OIDC scopes); the refresh sends the original string, and a mock test pins only that it is sent.
- **Entra and generic OIDC ID-token signatures are not checked** (decision D22). Their ID token arrives straight from the token endpoint over TLS, where OIDC Core §3.1.3.7 step 6 allows "the TLS server validation MAY be used to validate the issuer in place of checking the token signature" (Fact 11). The ID token is used there only for the account label and `sub`; the access token is what reaches the resource. The Entra pages read in this pass contain no instruction that the client must verify the ID-token signature in this flow; that was not searched for separately, so a later reading that finds one turns signature checks on for Entra too (the verifier from M8-3a6 already exists).
- **Sign in with ChatGPT eligibility for OpenStation.** It must count as an "open-source and locally hosted" app (the repository is to be public, N1), and the user must have Plus/Pro. [UNVERIFIED] until the user signs in.
- **The ChatGPT tools wrapper on the live service.** The namespace shape is documented (Fact 24); whether the ChatGPT route accepts OpenStation's tool schemas inside one namespace, and `strict:false`, is [UNVERIFIED] until a live turn.
- **`earliest_refresh_at`.** Neither its meaning nor its format is documented. Parse a JSON number as unix seconds and ignore any other form. Do not refresh before it unless the token has expired or a 401 came back.
- **OpenRouter loopback.** `http://localhost:<port>/callback` works with any port (documented). `127.0.0.1` is not mentioned, so use `localhost` and bind v4 and v6. A denial returns no `state` (Fact 29) and its exact callback shape is not documented, so a denial on OpenRouter waits until the user presses Cancel or the 300 s timeout.
- **Sizes.** Entra and OpenAI refresh/ID tokens fit after chunking at 2000-byte parts; no fixed upper size is documented.
- **Cross-process lock file.** The lock (below) uses `std::fs::OpenOptions::create_new` on a file in the settings folder. It assumes `create_new` is atomic on local NTFS and on the local file systems of the CI runners (std documents `create_new` as failing if the file exists; atomicity on network drives is not claimed). A crash leaves a stale file; it is taken over after 120 s.
- **Entra templated issuer.** For `organizations`/`common` the `iss` equality check is skipped (Fact 15). Substituting the token's `tid` into `{tenantid}` is a common practice but no page read documents it; do not rely on it.
- **macOS/Linux.** `/dev/urandom` for random bytes is exercised by the CI runs on Linux and macOS (`random::tests`, the flow tests). `open` / `xdg-open` for the browser stays [UNVERIFIED] (tests inject `MockBrowser`; CI has no desktop). Real sign-ins there also need REL-c2's curl transport and REL-c3's key stores (decision D8).
- **Not in my area.** The existing `anthropic-console` preset (`ant auth print-credentials --access-token`) is Anthropic's own CLI flow. Whether its token is a Console API credential, and not a Claude.ai session token, was not checked here. Fact 19 forbids apps collecting Claude.ai session tokens. Flag it for M8-2a.

## Approach

### Crate placement
- All protocol code goes in `ai-core::oauth` (UI-agnostic, std threads, std `TcpListener`, the existing `Transport`).
- The app gets the commands, the Preferences cards and the i18n strings.
- No new crate from this brief. `ai-core`'s `windows-sys` gains the features `Win32_Security_Cryptography` (BCryptGenRandom), `Win32_UI_Shell` + `Win32_UI_WindowsAndMessaging` (ShellExecuteW, SW_SHOWNORMAL) and `Win32_System_Com` (CoInitializeEx). Log a justification line in decisions.md: the same crate, no C compiler, raw-dylib through `windows-link`.
- **Shared primitives (D11).** SHA-256 comes from `ai-core/src/crypto.rs` (created by M8-3b-1, crate-private: `mod crypto`, `pub(crate)` functions). This brief adds `pub(crate) fn b64url_encode` / `pub(crate) fn b64url_decode` (no padding, RFC 4648 §5) to that file, pinned by RFC 4648 §10 vectors re-encoded in the URL-safe alphabet and by the RFC 7636 Appendix B vector, with the comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)`. If the `codec` crate is approved before M8-3a1 starts, M8-3a1 uses `codec::{sha256, base64url}` instead and adds nothing to `crypto.rs`. The HTTP/1.1 head parsing that the loopback listener, the mock server and `PlainHttp` need lives in one private `oauth/http1.rs` with the same comment (S8: it moves to `codec` if that crate is approved).
- **The CSPRNG (S7).** `ai_core::oauth::random` is the project's CSPRNG (BCryptGenRandom / `/dev/urandom`). Other crates that need random secrets may call it rather than writing a second one.

### Modules

```
ai-core/src/crypto.rs     (M8-3b-1's crate-private file) + pub(crate) b64url_encode / b64url_decode (no padding)
ai-core/src/http.rs       + HttpRequest::post_form(url, &[(k,v)]) built on M8-3b-1's form_urlencode;
                          parse_query(&str) -> Vec<(String,String)>; pct_decode; fetch(t, req, cancel)
                          -> Result<(HttpHead, Vec<u8>), HttpError> (1 MiB cap); redacted() also hides
                          id_token_hint= / login_hint= / code= / refresh_token= values in the URL
ai-core/src/auth/mod.rs   (M8-3b-2's file) + the `Auth::OAuth` arm of apply() and forget(),
                          impl From<OAuthError> for SignInError (all three by M8-3a4)
ai-core/src/oauth/
  mod.rs        pub types (OAuth, Profile, Endpoints, Redirect, LoopHost), OAuthError (Display, what_to_do), re-exports
  random.rs     fill(&mut [u8]) -> Result<(), String>; token(n_bytes) -> String (b64url)
  pkce.rs       Pkce { verifier, challenge }; Pkce::new(); Pkce::from_bytes(&[u8;32]) (vector test)
  http1.rs      private: request-line / head parsing, Content-Length body read (shared by loopback, mock, PlainHttp)
  request.rs    request(method, url) -> HttpRequest: the ONE constructor for every sign-in request
                (token, discovery, device, revoke, JWKS, models); marked `// netguard: SignIn`,
                M8-3c1 sets `purpose: Purpose::SignIn` here
  discovery.rs  Metadata { issuer, authorization_endpoint, token_endpoint, device_authorization_endpoint,
                revocation_endpoint, jwks_uri, code_challenge_methods: Option<Vec<String>>, iss_param: bool };
                discover(t, issuer, cancel) -> Result<Metadata, OAuthError>
  loopback.rs   Loopback::bind(LoopHost, preferred_port, path) / redirect_uri() / wait(..)
  browser.rs    trait Opener: Send + Sync { fn open(&self, url: &str) -> Result<(), String> }; SystemBrowser
  token.rs      TokenSet; token_request(t, endpoint, form, cancel); parse_token_response
  flow.rs       sign_in_browser / sign_in_device / refresh / revoke
  jwt.rs        claims(id_token) -> Value (payload only); check_claims(..); verify_rs256(..) [3a6]
  rsa.rs        [3a6] modexp, EMSA-PKCS1-v1_5 SHA-256 check (and sign, for the mock only)
  store.rs      put_long / get_long / delete_long over SecretStore; Record (JSON, base64url) load/save
  cache.rs      TokenCache (per-provider slot, in-process mutex + cross-process lock file; set_lock_dir)
  mock.rs       MockAuth server + PlainHttp transport + MockBrowser (always compiled, std only)
```

### Data structures (ai-core)

```rust
// providers/mod.rs (M8-3a4): one new Auth variant (to_json/from_json, "type":"oauth"); derives Debug, Clone, PartialEq, Eq
pub enum Auth { None, StoredKey(KeyPlace), EnvKey(KeyPlace, String), Helper{..}, OAuth(oauth::OAuth), /* M8-3b's AwsSigV4, GoogleAdc, AzureCli */ }
// (M8-3b adds its variants to the same enum: merge, do not reorder.)

// oauth/mod.rs (M8-3a1 defines the data, all four profiles; M8-3a5 adds the profile behaviour and presets).
// Same derives as Auth, so Auth keeps Debug, Clone, PartialEq, Eq.
pub struct OAuth {
    pub profile: Profile,
    pub client_id: String,           // organisation's app id (Entra/OIDC); "dynamic_agent_client" seed for ChatGPT; "" for OpenRouter
    pub scopes: Vec<String>,
    pub resource: Option<String>,    // RFC 8707 `resource` (ChatGPT: https://api.openai.com/v1)
    pub endpoints: Endpoints,
    pub redirect: Redirect,
    pub place: KeyPlace,             // Bearer for every profile
    pub device: bool,                // offer "Sign in with a code"
}
pub enum Profile { Oidc, Entra { tenant: String }, ChatGpt, OpenRouterKey }
pub enum Endpoints {
    Discover { issuer: String },
    Fixed { authorize: String, token: String, device: Option<String>, revoke: Option<String>,
            issuer: Option<String>, jwks: Option<String>, iss_param: bool },
}
pub struct Redirect { pub host: LoopHost, pub path: String, pub preferred_port: u16 } // 0 = any; path "" allowed
pub enum LoopHost { Ip4, Localhost }   // Localhost binds 127.0.0.1 and tries [::1] on the same port

// oauth/token.rs
pub struct TokenSet {
    pub access_token: String, pub token_type: String,
    pub saved_at: u64,                 // unix s when the response arrived
    pub expires_at: Option<u64>,       // saved_at + expires_in; None when not given
    pub refresh_token: Option<String>, pub id_token: Option<String>,
    pub scope: Option<Vec<String>>,    // None = not in the response = as requested (Fact 26)
    pub earliest_refresh_at: Option<u64>,
}
// oauth/store.rs: the record kept in the OS store (JSON, base64url-encoded, chunked)
pub struct Record {
    pub tokens: Option<TokenSet>,      // None after sign-out / ended sign-in
    pub client_id: Option<String>,     // ChatGPT issued client id, kept across sign-outs
    pub account: Option<String>,       // label from the ID token: email / preferred_username / name
    pub subject: Option<String>,       // validated `sub`
    pub plan_usage: Option<bool>,      // ChatGPT: chatgpt.tokens.use.direct granted
}
// oauth/mod.rs (M8-3a1): the protocol's own error, `oauth::OAuthError`. Named so it never clashes with auth::SignInError.
pub enum OAuthError {
    Cancelled, TimedOut, Browser(String /*url to open by hand*/), Denied(String),
    StateMismatch, IssuerMismatch, Expired, InvalidGrant(String), InvalidClient(String),
    Server { status: u16, error: Option<String>, description: Option<String> },
    Network(String), Discovery(String), IdToken(String), NotSignedIn(String), Store(String),
    RefreshEnded { provider: String },   // built only by the OAuth arm when a refresh answers InvalidGrant
}
impl std::fmt::Display for OAuthError { /* one plain sentence that needs no provider context */ }
impl OAuthError { pub fn what_to_do(&self, provider: &str, o: &OAuth) -> String } // fuller sentence for the app

// auth/mod.rs (M8-3a4), next to SignInError, which M8-3b-2 owns:
impl From<OAuthError> for SignInError { /* mapping below */ }
```

Mapping into the sign-in step's error (`auth::SignInError { Missing(String), Expired { what: String, fix: String }, Failed(String) }`, owned by M8-3b-2), written by M8-3a4 as `impl From<OAuthError> for SignInError` so the `OAuth` arm uses `?`:
- `NotSignedIn(text)` → `Missing(text)` (the arm builds the text with the provider id: "not signed in to <id>: Preferences, AI providers, Sign in (or ai.provider.signin id=<id>)").
- `RefreshEnded { provider }` → `Expired { what: "the sign-in to <provider>", fix: "sign in again: Preferences, AI providers, Sign in (or ai.provider.signin id=<provider>)" }`. The arm turns an `InvalidGrant` from `flow::refresh` into `RefreshEnded` with `p.id`, so the mapping needs no extra context.
- every other variant → `Failed(e.to_string())` (the `Display` sentence).

The sign-in flows themselves (`sign_in_browser`, `sign_in_device`, `revoke`) are not part of a chat turn and return `OAuthError` straight to the app, which shows `what_to_do`.

`what_to_do` returns one plain sentence (English, like every other ai-core error text; the app shows it as is); it adds what only the provider's settings know (client id, tenant). Examples:
- Entra `InvalidClient` / `unauthorized_client`: "The app registration (client X, tenant Y) refuses this sign-in: in the Entra admin center, App registrations, Authentication, add the platform Mobile and desktop applications with http://localhost, and for a code sign-in set Allow public client flows to Yes."
- Entra 403 on a chat turn (not a sign-in error, but the client maps it): "Signed in, but this account has no role on the resource: ask for the Foundry User role" (Fact 16).
- `TimedOut`: "No answer from the browser in 5 minutes: sign in again."
- `Browser(url)`: "The browser did not open: open this address yourself: <url>." The UI shows the link and a Copy button.

Secret names in the OS store (all under `OpenStation/ai/`, so every name is made of `[A-Za-z0-9._/-]` plus the provider id, which the Keychain store accepts):
- `<id>/oauth`: the Record, chunked;
- `<id>`: unchanged, the key; for OpenRouter it holds the key returned by the exchange;
- `host-id`: ChatGPT's `ext_agent_host_id` (`urn:uuid:` + a v4 UUID from `random`). It stays on this machine because the Windows store is `CRED_PERSIST_LOCAL_MACHINE` (Fact 21), so a copied `ai.json` cannot give two hosts one id (Fact 18).

Encoding and chunking (`store.rs`):
- The Record is serialized to JSON and then **base64url-encoded** before it reaches the store. The stored text is therefore printable ASCII with no space, CR or LF, which every planned store accepts (Credential Manager; the Keychain store's printable-ASCII rule and the Secret Service store's CR/LF refusal, xplat §3), and a split never falls inside a UTF-8 character.
- Values of 2000 bytes or less are stored as they are. A longer value stores `osparts:<N>:<part 0>` under the name, and parts 1..N-1 under `<name>.p<k>` (no `#`: the Keychain store refuses it). `get_long` reassembles the parts; a missing part is a `Store` error, never a panic. `delete_long` deletes the parts named by the header, then `.p1..p64` while they exist. The limit is Fact 21. TargetName is case-insensitive (Fact 21), which is fine for these names.

### Random, PKCE, state, nonce
- `random::fill`:
  - Windows: `BCryptGenRandom(null, buf, len, BCRYPT_USE_SYSTEM_PREFERRED_RNG)`, success when the NTSTATUS is 0, with a SAFETY note. Chunk calls so `len` fits `u32`.
  - Other systems: read exactly `len` bytes from `/dev/urandom`.
  - Errors are returned; never fall back to `random_hex`.
- `Pkce::new()`: 32 random bytes, `verifier = b64url(bytes)` (43 chars), `challenge = b64url(sha256(verifier))`.
- `state` and `nonce` are each `b64url(16 random bytes)`.
- Unit test `pkce_matches_rfc7636_appendix_b`: `Pkce::from_bytes(&APPENDIX_B_OCTETS)` gives exactly Fact 3's verifier and challenge.

### Loopback listener (`loopback.rs`)
- `bind(host, preferred, path)`:
  - Try `127.0.0.1:preferred` when it is not 0, else `127.0.0.1:0`. If the preferred port is taken (for example Codex already holds 1455), fall back to 0.
  - With `LoopHost::Localhost`, also try `[::1]:<same port>`; a failure there is ignored.
  - `redirect_uri()` = `http://127.0.0.1:<port><path>` for `Ip4`, `http://localhost:<port><path>` for `Localhost`. `path` may be empty (Entra).
  - Both binds go through one private function `listen(addr)`, the single place netguard's check is added (see Network guard).
- `wait(&self, expect: &Expect, pages, deadline, cancel) -> Result<Vec<(String,String)>, OAuthError>` where `Expect { state, issuer: Option<String>, iss_required: bool }`:
  - Every listener is non-blocking; poll `accept` every 50 ms and check `cancel` and `deadline`.
  - Per connection: a 5 s read timeout, read at most 16 KiB up to `\r\n\r\n`, and parse `GET <target> HTTP/1.x` (`http1.rs`).
  - Path not the expected path (an empty `path` expects `/`): answer 404 and keep waiting (covers `favicon.ico`).
  - `state` missing or wrong: answer 400 with `pages.not_ours` and keep waiting, but remember it for the timeout message (Fact 5, §8.9).
  - RFC 9207 (Fact 23): when `iss` is present it must equal `expect.issuer` by plain string comparison, else answer `pages.failed` and return `IssuerMismatch`; when `iss_required` and `iss` is absent, the same. For error responses, the error is reported but "MUST NOT assume that the error originates from the intended authorization server": the text says "the sign-in page reported: <error>".
  - `error` present with the right state: answer `pages.failed`, return `Denied` for `access_denied` / `authorization_declined`, else `Server` with the error and its description.
  - `code` with the right state: answer `pages.ok`, return the parameters.
  - Every answer is `HTTP/1.1 <code>`, `Content-Type: text/html; charset=utf-8`, `Cache-Control: no-store`, `Connection: close`, `Content-Length`, with an HTML-escaped body. The page texts come from the app (`Pages { ok, failed, not_ours }`, built from i18n strings), so ai-core holds no UI text.
- The default deadline is 300 s.

### The browser (`browser.rs`)
- `SystemBrowser::open(url)` refuses anything but `https://`, or `http://` to 127.0.0.1/localhost (the mock), so no other string can ever be "opened".
- On Windows it spawns a short thread: `CoInitializeEx(null, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)`, `ShellExecuteW(null, "open", url, null, null, SW_SHOWNORMAL)`, success when the result cast to `isize` is greater than 32 (Fact 20), then `CoUninitialize` only if `CoInitializeEx` succeeded.
- macOS: `open <url>`; Linux: `xdg-open <url>`, through `std::process::Command` with the URL as one argument, never through a shell.
- Tests inject `mock::MockBrowser`.

### Flows (`flow.rs`)

```rust
pub enum Step { Discovering, BrowserOpened { url_redacted: String, url: String }, Waiting { left_s: u64 },
                Exchanging, Device { user_code: String, verification_uri: String,
                complete: Option<String>, message: Option<String>, expires_in: u64 }, Polling { left_s: u64 } }

pub fn sign_in_browser(t: &dyn Transport, opener: &dyn Opener, o: &OAuth, prev: Option<&Record>,
    host_id: Option<&str>, pages: &Pages, deadline: Duration, now: u64, cancel: &AtomicBool, on: &mut dyn FnMut(Step))
    -> Result<SignedIn, OAuthError>;
pub fn sign_in_device(t: &dyn Transport, o: &OAuth, now: u64, cancel: &AtomicBool, opts: DeviceOpts, on: &mut dyn FnMut(Step))
    -> Result<SignedIn, OAuthError>;
pub fn refresh(t: &dyn Transport, o: &OAuth, rec: &Record, now: u64, cancel: &AtomicBool) -> Result<TokenSet, OAuthError>;
pub fn revoke(t: &dyn Transport, o: &OAuth, rec: &Record, cancel: &AtomicBool) -> Result<(), OAuthError>;
pub enum SignedIn { Tokens(Record), Key(String) /* OpenRouter */ }
pub struct DeviceOpts { pub slow_down_step: Duration /* 5 s; tests shorten */, pub min_interval: Duration /* 0 */ }
pub fn device_wait(interval: Option<u64>, opts: &DeviceOpts) -> Duration  // pure, unit-tested (5 s default)
```

`now` (unix seconds) is passed in so `TokenSet.saved_at`/`expires_at` and the claim checks use the same clock the sign-in step's `AuthCtx.now` uses; tests fix it.

Browser flow:
1. Resolve the endpoints (`Discover` uses `discovery::discover`; `Fixed` is used as given).
2. `Loopback::bind` (before opening the browser, Fact 18) and make a fresh `Pkce`, `state` and `nonce`.
3. Build the authorize URL with `http::form_urlencode`: `response_type=code`, `client_id`, `redirect_uri`, `scope` (space-joined), `state`, `code_challenge`, `code_challenge_method=S256`, `nonce` when `openid` is in the scopes, `resource` when set, plus the profile's extras.
4. `opener.open(url)`. On an error, emit the Step anyway with the URL so the UI can show it, and keep waiting.
5. `wait`, then the exchange.

Exchange: `HttpRequest::post_form` (through `oauth::request`), `Accept: application/json`, with `grant_type=authorization_code`, `code`, `redirect_uri` (byte-identical to step 3), `client_id`, `code_verifier`, and `resource` when set. Never a client secret (Facts 5, 12, 18). Parse 200 into a `TokenSet`. A 400/401 maps its JSON `error`: `invalid_grant` gives `InvalidGrant`; `invalid_client` and `unauthorized_client` give `InvalidClient`. The authorization code never appears as an engine command argument (M8-3c3 does not mask an argument named `code`, because the word is an ordinary argument name elsewhere).

After the exchange, when an `id_token` came back and `openid` was asked:
- `jwt::check_claims(id_token, expected_issuer, client_id, nonce, now)` checks `iss` equality (skipped for Entra `organizations`/`common`, Fact 15; checked for a tenant id against `https://login.microsoftonline.com/<tenant>/v2.0`), `aud` contains the client id, `exp > now - 60` (60 s clock leeway: an OpenStation choice), and `nonce` matches (Fact 11).
- Signature (decision D22): checked only where the provider's documentation requires it for a token taken straight from the token endpoint over TLS. OpenAI's guide does ("Verify its signature against OpenAI's published JWKS", Fact 18), so the ChatGPT profile calls `jwt::verify_rs256` (M8-3a6) against the issuer's JWKS and refuses the sign-in with `IdToken` on failure. Entra and generic OIDC rely on TLS validation as OIDC Core §3.1.3.7 step 6 allows (Fact 11: "the TLS server validation MAY be used to validate the issuer in place of checking the token signature"); see Assumptions.

Profile specifics:
- **Oidc**:
  - `Discover { issuer }` fetches the OIDC path (Fact 9), and on 404 the RFC 8414 path (Fact 10), and requires `issuer` equality. `iss_param` comes from `authorization_response_iss_parameter_supported` (default false, Fact 23).
  - When `code_challenge_methods_supported` is present and lacks `S256`, refuse: "this server does not offer PKCE with S256". When it is absent, still send S256 (Fact 15 shows a real server that supports S256 without listing it).
  - Redirect `LoopHost::Ip4`, path `/callback`, port 0.
- **Entra { tenant }**:
  - `Fixed` endpoints `https://login.microsoftonline.com/{tenant}/oauth2/v2.0/{authorize,token,devicecode}`, no revoke, no discovery, `iss_param: false`.
  - Default scopes `https://ai.azure.com/.default offline_access openid profile` (Fact 16).
  - Redirect `LoopHost::Localhost`, **path empty** (sent as `http://localhost:<port>`, matching the registered `http://localhost` up to the port, Facts 13-14), port 0; the listener accepts `/`. `redirect=127.0.0.1` switches to `Ip4` with path empty for registrations that added it through the manifest (Fact 13).
  - Code exchange: no `scope` (optional, Fact 12). **Refresh: send the original space-joined scope string** (Fact 28: "equivalent to or a subset"), so the new token is for the same resource.
  - `device: true`.
- **ChatGpt**:
  - `Fixed` endpoints from Fact 18 (authorize, token, revoke, issuer `https://auth.openai.com`, jwks `https://auth.openai.com/.well-known/jwks.json`), `iss_param: true` (Fact 23: the callback must carry `iss` = `https://auth.openai.com`).
  - Redirect `Ip4`, path `/auth/callback`, preferred port 1455, falling back to any port.
  - Scopes `openid profile email offline_access resource.invoke chatgpt.tokens.use.direct`; `resource=https://api.openai.com/v1`.
  - First sign-in: `client_id=dynamic_agent_client`, `agent_name_hint=OpenStation`, `ext_agent_host_id=<host-id>`.
  - Later sign-ins: the saved issued `client_id`, no `agent_name_hint`, the same `ext_agent_host_id`, plus `id_token_hint` when one is kept (omitted after sign-out, Fact 18); `url_redacted` hides it.
  - Callback: on first registration the `client_id` parameter must be present (else `Server{"registration incomplete"}`); on reauthorization it may be absent; when present and different from the saved one, refuse (Fact 18).
  - ID token: claims as above, audience = the issued client id, plus the RS256 signature against the JWKS (D22, M8-3a6).
  - After the exchange, `plan_usage` = granted scopes (or, when `scope` is absent, the requested ones, Fact 26) contain `chatgpt.tokens.use.direct`. Without it, the sign-in is kept, but the sign-in step answers `NotSignedIn("ChatGPT plan use is not allowed for this sign-in: sign in again and allow it, or use an API key")`.
  - Model: after sign-in, `GET https://api.openai.com/v1/models` with the token; if the provider's model is not among `visibility == "list"` slugs, set it to the first one and report it (Fact 18 "Models"). The preset's placeholder model is the doc's example `gpt-6.1-sol`.
  - `device: false` (no device flow is documented).
- **OpenRouterKey**:
  - Authorize at `https://openrouter.ai/auth` with `callback_url` (not `redirect_uri`), `code_challenge`, `code_challenge_method=S256`, `state`, and `key_label=OpenStation` (optional, Fact 29).
  - Redirect `Localhost`, path `/callback`.
  - Exchange `POST https://openrouter.ai/api/v1/auth/keys` with JSON `{code, code_verifier, code_challenge_method:"S256"}`, which returns `SignedIn::Key(key)`, kept under `key_name(id)`. The code expires after 10 minutes (Fact 29), within the 300 s deadline anyway.
  - No refresh or expiry (Fact 17). The sign-in step reads it like `StoredKey(Bearer)`.

Device flow:
1. POST the device endpoint (`client_id`, `scope`) and emit `Step::Device`.
2. Poll: wait `device_wait(interval, opts)` (= `max(interval.unwrap_or(5) s, min_interval)`) in cancellable 50 ms steps, then POST `grant_type=urn:ietf:params:oauth:grant-type:device_code`, `device_code`, `client_id`.
3. Answers:
   - `authorization_pending`: continue.
   - `slow_down`: interval += `slow_down_step` (5 s), for all later polls (Fact 7).
   - `access_denied` / `authorization_declined`: `Denied`.
   - `expired_token`: `Expired`.
   - Anything else (including Entra `bad_verification_code`): `Server`, stop (Facts 7, 14).
   - Deadline `expires_in` reached: `Expired`. Cancel: `Cancelled`.

Refresh: POST `grant_type=refresh_token`, `refresh_token`, `client_id` (ChatGPT: the issued one), `resource` when set, and `scope` only for Entra (above). Keep the old refresh token if none came back, else replace it (Fact 8). Any `error` in the unusable list of Fact 18, or `invalid_grant`, gives `InvalidGrant`.

Revoke (sign-out): only when the endpoint is known (ChatGPT, or discovery's `revocation_endpoint`). POST `token=<refresh>`, `token_type_hint=refresh_token`, `client_id`. 200 means done, also for an already-invalid token (Facts 18, 27). On a network error, a 5xx, or a refusal by netguard (assistant off), clear the local tokens anyway and say "remote revocation was not confirmed; you can disconnect the app in ChatGPT settings" (for the netguard case: "the assistant is off, so the sign-in was removed here only").

### Tokens in use: the `OAuth` arm of the sign-in step (`auth/mod.rs`, `cache.rs`, `secrets.rs`)

This follows M8-3b's single sign-in step (`docs/plan/m8-s3-clouds.md` §0): request → `auth::apply(p, &mut HttpRequest, &AuthCtx)` → send. M8-3b-2 lands the reorder, `AuthCtx`, the named `Helpers` struct and `SignInError`, and removes `secrets::headers`; M8-3a4 adds one field, one arm, one forget case and the `From<OAuthError>` mapping, nothing else.

- `Helpers` (named struct from M8-3b-2) gains exactly one field, `pub oauth: oauth::TokenCache`. `Helpers::default()` stays the only constructor; the lock dir is set on the field after construction (`helpers.oauth.set_lock_dir(dir)`), so no `Helpers` constructor is added.
- `TokenCache { slots: Mutex<HashMap<String, Arc<Mutex<Slot>>>>, lock_dir: OnceLock<PathBuf> }` (derives `Default`, `Debug`, like `Helpers`), where `Slot { rec: Option<Record>, loaded: bool, forced: bool }`. The inner mutex serializes threads. `TokenCache::set_lock_dir(&self, PathBuf) -> bool` (first call wins; without it there is no cross-process lock), `put(id, Record)` (after a sign-in), `drop_slot(id)` (after sign-out), `force(id)` (after a 401).
- Cross-process (only when a lock dir is set): when a refresh is due, while holding the slot mutex, take `lock_dir/oauth-<hex(sha256(id))[..16]>.lock` with `OpenOptions::new().write(true).create_new(true)`. Retry every 50 ms until `ctx.cancel` or 10 s. Take over a file older than 120 s. Remove it when done. **After taking the lock, read the Record again from `ctx.secrets`**: if its `expires_at` is later than the slot's, another process refreshed, so adopt it and do not refresh.
- `auth::apply` for `Auth::OAuth(o)` with a profile other than `OpenRouterKey`:
  1. Lock the provider's slot and load the Record from `ctx.secrets` on first use; no tokens means `OAuthError::NotSignedIn("not signed in to <id>: Preferences, AI providers, Sign in (or ai.provider.signin id=<id>)")`, which `?` turns into `SignInError::Missing`.
  2. `needs_refresh(ctx.now)` = `expires_at.is_some_and(|e| now + margin >= e) && earliest_refresh_at.map_or(true, |r| now >= r)`, with `margin = clamp((expires_at - saved_at) / 10, 60 s, 300 s)`. The slot's `forced` flag (set by `forget` after a 401) skips `earliest_refresh_at` and the margin.
  3. If it is due and there is a refresh token: lock, re-read, `flow::refresh(ctx.transport, ..., ctx.now, ctx.cancel)`, save the Record to `ctx.secrets`, update the slot, clear `forced`, unlock.
  4. On `InvalidGrant`: set `tokens = None` (keep `client_id` and the account label), save that, and fail with `OAuthError::RefreshEnded { provider: p.id }`, which `?` turns into `SignInError::Expired` (mapping above).
  5. On a network failure while the access token is still before `expires_at`: use it. If it has expired: fail with the network message.
  6. Insert `place.header(access_token)` into the request.
- `Auth::OAuth` with `OpenRouterKey` reads `key_name(id)` like `StoredKey`.
- `auth::forget` for `Auth::OAuth` (not `OpenRouterKey`): `ctx.helpers.oauth.force(&p.id)`. The client's single retry rule (M8-3b §0: after a 401, forget and retry once without counting an attempt, only for credentials that come from a cache) then covers OAuth: `OAuth` is in that list, `OpenRouterKey` behaves like a stored key and is not retried. 403 is not retried for OAuth (Entra 403 = missing role, Fact 16; ChatGPT `subscription_sharing_user_not_eligible` = do not loop, Fact 18).
- `quota()` needs **no change**: its `"usage_limit_exceeded"` already matches `subscription_sharing_usage_limit_exceeded`; add the test `quota_covers_chatgpt_usage_limit`. The 503 `subscription_sharing_usage_unavailable` is already retried with backoff by `retryable`.
- Speed: the store is read once per provider per process, plus once per refresh. The hot path takes one uncontended mutex and does an integer compare.
- **Where the Redactor hooks in (D16, M8-3c3).** `ai_core::secrets::Redactor` is landed by M8-3c3, which comes right after M8-3a4 in the secrets order (M8-3b-2 → M8-3a4 → M8-3c3 → M8-3c1 → REL-c3) and lands before the stage 5 packages. M8-3a4 marks its registration points with `// Redactor: register (M8-3c3)`: `TokenCache` after a load and after a refresh (access token, refresh token, ID token); M8-3c3 turns them into `Redactor::register` calls. M8-3a7's point is `assistant::sign_in` after an exchange (the same three, and the OpenRouter key): if M8-3c3 has landed when M8-3a7 starts, M8-3a7 calls `Redactor::register` directly; otherwise it writes the same comment and M8-3c3 converts it (M8-3c3's file list already covers `ai-core/src/oauth/*` and `assistant.rs`).

### ChatGPT request shape (`providers/openai_responses.rs`)
When `p.auth` is `OAuth` with `Profile::ChatGpt`:
- omit `max_output_tokens` (the body today sets it at `:140`); never send any other field of Fact 18's omit list (today none of them is sent; a test asserts the whole list is absent);
- keep `store:false`, `stream:true`, `instructions`;
- send the tools as one `{"type":"namespace","name":"openstation","description":"OpenStation station tools","tools":[<the function tools as today>]}` (Fact 24); keep `tool_choice` and `parallel_tool_calls` (not on the omit list);
- never send the client `tool_search` tool (Fact 18 lists Responses `tool_search` as unsupported); if M8-2a5's optional native tool search for OpenAI Responses is built, it is switched off for this profile;
- history `function_call` items carry `"namespace":"openstation"`; the decoder reads the optional `namespace` on `function_call` output items and ignores it for dispatch (tool names are unique);
- the decoder maps a `response.failed` carrying `subscription_sharing_*` to a `WireError` with the documented recovery text (usage limit: not retryable, link to https://chatgpt.com/settings/usage).

M8-2a5 (tool search, decoders) and M8-2a1 also edit this file; M8-3a5 lands after them in the waves and rebases on their decoder.

### Network guard (decision D6)

netguard lands with M8-3c1, after this brief's ai-core packages and after M8-3c3 (secrets order M8-3b-2 → M8-3a4 → M8-3c3 → M8-3c1 → REL-c3). M8-3c1 guards every site already written; this brief keeps each of its sites behind one function, marks each with the comment `// netguard: <Purpose>` (so M8-3c1 finds them with one grep), and lists them here with the exact calls of netguard's API (`netguard::check(purpose: Purpose, reach: Reach) -> Result<(), Denied>`, `Reach::{Connect { host, port }, Listen { port }, Spawn { program }}`) for M8-3c1's allow-list in `crates/openstation-app/tests/network_sites.rs`. The denial's `Denied` sentence is returned as the site's error (`OAuthError::Network(denied.to_string())`).

| Site | File | Purpose | Reach | How the check is applied |
|---|---|---|---|---|
| Discovery, token, device, revoke, JWKS and `/v1/models` requests | `oauth/request.rs` (every sign-in request is built there) | `SignIn` | Connect | M8-3c1 adds `HttpRequest.purpose` (default `AiProvider`) and sets `purpose: Purpose::SignIn` in `oauth::request`; the transports (`WinHttp::send`, REL-c2's curl transport, `PlainHttp::send`) check `req.purpose` before their OS call. A request built anywhere else would carry `AiProvider`, a misleading purpose, so `oauth::request` is the only constructor `oauth/` may use (unit test `oauth_builds_requests_only_through_request_rs`). The cloud token calls of M8-3b go through the analogous `auth::token_request`, which M8-3c1 also sets to `SignIn`. |
| Loopback listener | `oauth/loopback.rs` `listen(addr)`, called only by `Loopback::bind` | `SignIn` | Listen | `netguard::check(Purpose::SignIn, Reach::Listen { port })` before `TcpListener::bind`. |
| System browser | `oauth/browser.rs` `SystemBrowser::open` | `SignIn` | Spawn | `netguard::check(Purpose::SignIn, Reach::Spawn { program })` before `ShellExecuteW` (program `"browser"`) and before `Command::new("open" / "xdg-open")`. The purpose is `SignIn`, not `Spawn`: the browser is started in order to reach the sign-in server, so it must be refused while the assistant is off. |
| Mock authorization server | `oauth/mock.rs` `MockAuth::start` | `Mock` | Listen | `netguard::check(Purpose::Mock, Reach::Listen { port: 0 })` before `TcpListener::bind` on 127.0.0.1 (allowed while `policy.mock` is set). |
| `PlainHttp` (test and in-memory-scene transport) | `oauth/mock.rs` `PlainHttp::send` | the request's purpose | Connect | `netguard::check(req.purpose, Reach::Connect { host, port })` before `TcpStream::connect`, like the real transports, so chat turns to the mock record `AiProvider` and sign-in requests `SignIn`. m8-s6-everywhere's site table lists `MockAuth::start` but not this connect; M8-3c1's source scan finds `TcpStream::connect` in `oauth/mock.rs` and adds the row `oauth/mock.rs: TcpStream::connect → request purpose` beside `TcpListener::bind → Mock`. |

- Chat turns of an OAuth provider are ordinary `AiProvider` requests.
- Tests: once M8-3c1 has landed, every test in `ai-core/tests/oauth_flows.rs` and `openstation-app/tests/assistant_signin.rs` first calls `netguard::allow(|p| { p.assistant = true; p.mock = true; })` (M8-3c1 updates the tests that exist when it lands, as it does for `winhttp_local.rs`); the `--demo-menu aisignin` scene, which only runs with in-memory settings, ORs in the same two flags before it starts `MockAuth`.
- `ai.provider.signin` refuses while the assistant is off (`Settings.ai_enabled` false) with the same sentence as `ai.test` ("The assistant is off (Preferences, AI, Use the assistant)."), checked at the command before any transport. M8-3c1 adds this check to `ai.provider.signin` together with `ai.test`, `ai.ask` and M8-3b-8's `ai.auth.check`. `ai.provider.signout` works while off: it clears the local tokens and skips revocation with the notice above.
- Fallback if the `netguard` crate is declined (D6): the same sites call `ai_core::netguard::check`, a module in ai-core with the same API.

### Secrets in tests (decision D16)

- No default test run reaches the real OS store (D16). The one API is `AiSettings::with_store(folder: Option<PathBuf>, store: Arc<dyn SecretStore>)` plus `keys_in_memory()`, landed by M8-3c3 right after M8-3a4 (secrets order M8-3b-2 → M8-3a4 → M8-3c3 → M8-3c1 → REL-c3). If M8-3c3 has landed when M8-3a7 starts, M8-3a7's tests use `with_store(None, Arc::new(MemoryStore::default()))` from the start. Otherwise they use `AiSettings::in_memory()` with a unique provider id per test (the shared static `MemoryStore`), and M8-3c3 converts them together with the other existing tests. The only exception is the opt-in real-store test (below), behind `OPENSTATION_TEST_CREDENTIALS=1`, which never runs by default and runs only in a dedicated CI job (L10).
- `AiSettings::helpers(&self) -> Arc<Helpers>`, one `Helpers` per secret store so a token cache never answers from another store's records:
  - the system store: a process-wide `OnceLock<Arc<Helpers>>` holding a `Helpers::default()` whose `oauth.set_lock_dir(<settings folder>)` was called;
  - the static memory store (`in_memory()`): a process-wide `OnceLock<Arc<Helpers>>` with no lock dir;
  - an injected store (`with_store`): an `Arc<Helpers>` kept beside the injected store, with `oauth.set_lock_dir(folder)` when a folder is given. Whichever of M8-3a7 and M8-3c3 lands second adds this case (M8-3a7 if `with_store` already exists, else M8-3c3).
  - `assistcmds.rs:338`, `session.rs:161` and the window (`ui/assistant.rs:86`) all use it.
- The planted-secret test (M8-3c4, `crates/openstation-app/tests/secret_leaks.rs`, scenario SC-M8-11) includes an in-process sign-in step against `MockAuth` (an OIDC provider, a refresh, a sign-out, planted `S_access`, `S_refresh`, `S_id`) and checks that no access token, refresh token or ID token reaches any file, log, chat or archive. M8-3c4 adds that step; it uses `MockAuth` and `PlainHttp`, not a new server (S8).
- `SECRET_KEYS` gains `access_token`, `refresh_token`, `id_token`, `client_secret` (M8-3c3). The diagnostics redaction (REL-a1) calls `Redactor::scrub` first (D16), so registered tokens are also scrubbed there.

### App
- Engine commands (`api/assistcmds.rs`, registered in `api/commands.rs`; `ai.*` stays hidden from AI clients). ENG-1 runs first in the app lane and gives `api::Spec` the field `kind: CmdKind` (`pub enum CmdKind { Read, Edit, Setting, File, Controller }`); M8-3a7 sets `kind: CmdKind::Setting` on both new specs `ai.provider.signin` and `ai.provider.signout` (the existing `ai.provider.*` specs already carry their kind from ENG-1):
  - `ai.provider.add`:
    - new presets `chatgpt` (OpenAiResponses, `https://api.openai.com/v1`, ChatGpt profile) and `openrouter-signin` (OpenAiChat, `https://openrouter.ai/api/v1`, OpenRouterKey);
    - new `auth=` words for any provider (including M8-3b's `azure-openai` / `foundry-claude` presets): `auth=entra tenant=<id|organizations|common> client=<app id>` and `auth=oidc issuer=<url> client=<id>` (or `authorize=` + `token=` [`device=`] [`revoke=`] instead of `issuer=`). Both take `scopes=` (space or comma separated), `resource=`, `redirect=127.0.0.1|localhost`, `port=`, `codes=true|false` (device offered). `entra` and `oidc` refuse without `client=`. Entra and OIDC are not presets: their base URL depends on the user's resource or gateway, and `provider_add` requires a URL that parses (`:154`). M8-3b-8 adds its own words (`aws`, `adc`, `azure-cli`, ...) to the same parser; `resource=` is shared with M8-3b-8 (for an Azure resource name there) and means the RFC 8707 resource only when `auth=entra|oidc`.
  - `ai.provider.signin id=<provider> [flow=browser|device] [timeout=300] [cancel=true]`.
    - In the window it is a WINDOW_COMMAND: it runs on a thread like `ai.test` (`ui/assistant.rs:251`), shows the card, and `cancel=true` sets its cancel flag.
    - Headless it blocks until done, timeout or Ctrl+C. For `flow=device` it writes the code line through a console note hook, `crate::api::note(&str)`: a `OnceLock<fn(&str)>` set by `main.rs` to `eprintln!`, a no-op otherwise. The result rows are "signed in to <id> as <account>", "token renews by itself (next in 52 min)", and for ChatGPT "plan usage: allowed / not allowed" and the model chosen.
  - `ai.provider.signout id=<provider>`: revoke when possible, set the Record's tokens to none (keep `client_id` / host id), drop the cache slot, report.
  - `ai.provider.list`: OAuth rows show "signed in as X, renews in N min" / "not signed in (ai.provider.signin id=X)".
  - `ai.provider.remove` also calls `delete_long(<id>/oauth)` and drops the cache slot.
  - `id=a,b` is refused by signin/signout (one-thing commands).
- Core function for both window and engine: `assistant::sign_in(ai: &AiSettings, id: &str, flow: Flow, t: &dyn Transport, opener: &dyn Opener, cancel: &AtomicBool, on: &mut dyn FnMut(Step)) -> Result<Outcome, String>`. It writes the Record to `ai.secrets()`, puts it into `ai.helpers().oauth`, and for ChatGPT fetches the models. Tests call it with the mock transport and the mock browser.
- Window: `assist.opener: Option<Arc<dyn Opener>>` beside `assist.transport` (`ui/assistant.rs:88`), defaulting to `SystemBrowser`; the verification scene sets `MockBrowser` and the mock transport together, and only when `in_memory_only()`.
- Preferences > AI providers (`ui/assistant.rs:1124+`), for `Auth::OAuth`:
  - Status: "signed in as X" / "not signed in".
  - Buttons: "Sign in in the browser" ("Continue with ChatGPT" for ChatGPT, Fact 18 branding), "Sign in with a code" when `device`, "Sign out". While the assistant is off (D6) the sign-in buttons are disabled with the hint "Turn the assistant on first" (Sign out stays enabled).
  - While running, a card:
    - browser: "Waiting for the browser", a selectable link, Open again, Copy link, Cancel;
    - device: the user code large and selectable with Copy, "Open <verification_uri>" (opened by the same `Opener`), `message` when given, a countdown, Cancel.
  - Errors show `what_to_do` in the error colour.
  - Entra/Oidc rows show editable tenant / client id / scopes / issuer fields that run `ai.provider.add` with the same id; the auth chooser on a row offers key / environment / token command / Entra / OIDC (M8-3b-8 adds its cloud entries to the same chooser).
  - ChatGPT, first time signed in with plan usage: a one-time notice "You are using your ChatGPT plan: usage is managed in ChatGPT settings" with a link to https://chatgpt.com/settings/usage.
  - Under the preset list, the fixed note: "Claude Free, Pro, Max and Ultra subscriptions cannot sign in here: Anthropic allows that sign-in only in its own apps. Use an API key, or Claude through Bedrock, Vertex AI or Foundry." (Fact 19).
  - All new strings go in `i18n.rs`, with no arrow, curly quote, triangle or superscript glyphs.
- One identical window: Preferences is the same for station, backup and `.ostation`; nothing is mode-specific.

### Mock authorization server (`oauth/mock.rs`, always compiled, std only, 127.0.0.1:0)
- Always compiled because the release exe's verification scene (`--demo-menu aisignin`) uses it; it binds 127.0.0.1 only and runs only when a test or an in-memory scene starts it. Its bind is a guarded `Mock` site (Network guard), allowed only while `policy.mock` is set.
- Public and general on purpose (S8): M8-3c4's fake provider and xplat's SC-M8-30 reuse `MockAuth` and `PlainHttp` instead of writing new servers; they may add config fields (for example an echo of the received authorization header into the reply) without changing the routes below.
- `MockAuth::start(MockConfig) -> MockAuth { pub base: String }`, with `requests() -> Vec<Seen{method, path, form, headers}>` and `refresh_count()`. Dropping it stops the server (a stop flag + a self-connect to wake `accept`).
- `MockConfig`: `client_id`, `issued_client_id: Option<String>` (dynamic registration), `access_ttl: u64`, `rotate_refresh: bool`, `device_pending: u32`, `device_slow_down_on: Option<u32>`, `iss_param: bool`, `fail: Option<MockFail>`, `api_requires_bearer: bool`, `scope_in_response: bool`, `sign_id_token: bool` (3a6).
- `MockFail`: `DenyConsent | WrongState | WrongIss | DropIss | DropClientId | OtherClientId | InvalidGrantExchange | InvalidGrantRefresh | Server500 | DeviceExpired | DeviceDenied | IssuerMismatch | NoS256 | NoPlanScope | BadSignature | SlowCallback(Duration)`.
- Routes (each package adds the routes its tests need):
  - M8-3a2: `GET /.well-known/openid-configuration` (and `/.well-known/oauth-authorization-server`); `GET /authorize` (checks `response_type=code`, a loopback `redirect_uri`, `code_challenge_method=S256` and the client id; answers `302 Location: <redirect_uri>?code&state[&client_id][&iss]` or `error=access_denied&state`); `POST /token` authorization_code (checks `b64url(sha256(verifier)) == challenge`, the byte-identical `redirect_uri`, no `client_secret`, and the `resource` echo);
  - M8-3a3: `POST /device` (user_code `WDJB-MJHT`, `interval:0`) and the device grant on `/token` with the counters;
  - M8-3a4: the refresh grant on `/token` (rotates, and refuses a reused refresh token with `invalid_grant`, modelling `refresh_token_reused`, Fact 18); `POST /revoke` (an empty 200); `POST /v1/chat/completions` and `POST /v1/responses` (a minimal SSE answer, 401 unless `Authorization: Bearer <current access>`);
  - M8-3a5: `POST /api/v1/auth/keys` (OpenRouter shape, `{key}`); `GET /v1/models` (`{"models":[{"slug":"mock-model","display_name":"Mock","visibility":"list"}]}`);
  - M8-3a6: `GET /jwks.json` and RS256-signed ID tokens (the RFC 7515 A.2 key).
- The ID token is unsigned (`alg` none) until M8-3a6; the ChatGPT profile (M8-3a5) comes after M8-3a6 in the chain, so its tests always see signed tokens when M8-3a6 is built (see the order below).
- `PlainHttp` (implements `Transport`, `http://` only, `Content-Length` / read to close) lets the flow tests run without WinHTTP or curl. One test per flow also goes through `ai_core::http::system()`.
- `MockBrowser` (implements `Opener`): GET the authorize URL, read `Location`, GET it on the loopback, return. It never touches the real browser.

### Alternatives rejected
- An `oauth2` / `openidconnect` crate: async-leaning, and it pulls `reqwest`/`url`/`ring` (ring is believed to build C/assembly sources, which the development PC cannot compile; not checked in this pass). The project builds its own small protocol code.
- `getrandom` / `rand`: a direct dependency is not needed when BCryptGenRandom is one call in the existing `windows-sys`.
- The `webbrowser` / `open` crates: ShellExecuteW is one call.
- An embedded web view: forbidden by RFC 8252 §8.12.
- One flat secret string per provider: does not fit the 2560-byte limit.
- Storing the Record as raw JSON: names and accounts may hold spaces and non-ASCII characters, which the Keychain store refuses; base64url avoids it.
- Keeping tokens in `ai.json`: secrets live only in the OS store (milestone §8).
- A Windows named mutex for the cross-process lock: would need another windows-sys feature and a separate non-Windows path; the std lock file works everywhere and is testable with two caches.
- Separate `entra` / `oidc` presets: they would need placeholder base URLs that `provider_add` refuses; `auth=` words compose with any preset.
- Giving `secrets::headers` a transport and cancel parameter (this brief's first design): replaced by M8-3b's single `auth::apply` step (conflict C5).

## Work packages

Order: M8-3a1, then M8-3a2, then M8-3a3 / M8-3a4 / M8-3a6 (any order), then M8-3a5, then M8-3a7. In the chain M8-3a6 (the signature check) comes **before** M8-3a5, so the ChatGPT profile never exists without the check. M8-3a6 is built only if D22's condition holds: the provider's documentation requires the client to verify the ID-token signature when the token comes straight from the token endpoint over TLS. For the ChatGPT profile it holds: OpenAI's guide says "Verify its signature against OpenAI's published JWKS" (Fact 18) for the token taken from the token endpoint in this very flow. The coder re-reads that sentence when M8-3a6 starts; if it is gone, M8-3a6 is not built, M8-3a5 depends on M8-3a3 and M8-3a4 only, the ChatGPT profile relies on TLS validation like Entra and OIDC (OIDC Core §3.1.3.7 step 6, Fact 11), and the decisions.md line quotes the rule. Cross-brief dependencies follow the ai-core file order of the plan (F14, F15): M8-3b-1 → M8-3a1 → M8-3b-2 → ... → M8-3a4 → ... → M8-3a6 → M8-3a5. On `secrets.rs` the order is M8-3b-2 → M8-3a4 → M8-3c3 → M8-3c1 → REL-c3.

Every package ends compiling with clippy `-D warnings` and fmt clean and no `unwrap`/`expect`/`panic` outside tests. The ai-core packages build and test only small crates (`cargo test -p ai-core`); M8-3a7 builds the app and finishes with the launcher's `smoke` and `doctor`.

**M8-3a1: oauth core (S).** Small crates only (ai-core). Depends on M8-3b-1 (`crypto.rs`, `http::form_urlencode`).
- Files: `ai-core/src/crypto.rs` (add `pub(crate)` `b64url_*` under the file's shared-primitive comment, keeping the module crate-private; or use `codec` if approved, D11), `ai-core/src/oauth/{mod,random,pkce,request,token,jwt}.rs` (`mod.rs` holds `OAuth`, `Profile`, `Endpoints`, `Redirect`, `LoopHost`, `OAuthError` with `Display` and `what_to_do`; no `From` into `auth::SignInError`, which does not exist yet); change `lib.rs` (`pub mod oauth`), `http.rs` (`post_form`, `parse_query`, `pct_decode`, `fetch`, URL redaction of `id_token_hint`/`login_hint`/`code`/`refresh_token`) and `Cargo.toml` (windows-sys feature `Win32_Security_Cryptography`).
- Tests:
  - `crypto::tests::b64url_round_trip_no_padding`, `b64url_rfc4648_vectors`;
  - `pkce::tests::pkce_matches_rfc7636_appendix_b`, `verifier_is_43_unreserved_chars`;
  - `random::tests::two_draws_differ_and_fill_whole_buffer`;
  - `http::tests::form_encode_reserved_and_space`, `parse_query_plus_and_percent`, `redacted_hides_hints_and_codes`;
  - `token::tests::parses_rfc6749_and_entra_and_openai_shapes`, `missing_expires_in_is_none`, `missing_scope_is_none`, `error_body_maps_invalid_grant`;
  - `jwt::tests::claims_checked_iss_aud_exp_nonce` (one case per failing claim, so each check can fail on its own);
  - `request::tests::oauth_builds_requests_only_through_request_rs` (scans `src/oauth/*.rs` text for `HttpRequest {` and `post_json(` outside `request.rs`);
  - `oauth::tests::oauth_error_display_is_one_sentence_per_variant`.
- Docs: decisions.md (the windows-sys feature line; `b64url` in the crate-private `crypto.rs` as a codec candidate; `oauth::random` as the CSPRNG).

**M8-3a2: loopback + auth code + mock server (M).** Small crates only (ai-core). Depends on M8-3a1.
- Files: add `oauth/{http1,loopback,browser,discovery,flow,mock}.rs` (mock with the M8-3a2 routes only; the sites `listen`, `SystemBrowser::open`, `MockAuth::start` and `PlainHttp::send` marked `// netguard: SignIn` / `// netguard: Mock` / `// netguard: <request purpose>`); Cargo features `Win32_UI_Shell`, `Win32_UI_WindowsAndMessaging`, `Win32_System_Com`.
- Tests: `ai-core/tests/oauth_flows.rs`, all against `MockAuth` with `PlainHttp` and `MockBrowser`:
  - `auth_code_pkce_round_trip` (the mock checks S256, the same `redirect_uri` and no `client_secret`);
  - `discovery_oidc_then_rfc8414_fallback`, `discovery_issuer_mismatch_refused`, `no_s256_refused_absent_list_allowed`;
  - `iss_param_checked_when_present_and_required_when_advertised` (`WrongIss` and `DropIss` with `iss_param:true` both fail with `IssuerMismatch`; `iss_param:false` without `iss` succeeds);
  - `wrong_state_is_ignored_until_timeout` (deadline 300 ms), `access_denied_reports_denied`, `invalid_grant_on_exchange`;
  - `cancel_stops_waiting_within_200ms`, `preferred_port_taken_falls_back`, `favicon_request_gets_404_and_flow_continues`, `empty_path_accepts_root`;
  - `opener_refuses_non_http_urls`;
  - `auth_code_through_system_transport` (through `ai_core::http::system()`: `cfg(windows)` until REL-c2's curl transport exists, then on every system).

**M8-3a3: device code (S).** Small crates only (ai-core). Depends on M8-3a2 (the mock).
- Files: `oauth/flow.rs` (device flow), `oauth/mock.rs` (device routes).
- Tests (in `oauth_flows.rs`):
  - `device_pending_then_tokens`;
  - `device_slow_down_adds_step` (`DeviceOpts.slow_down_step = 50 ms`; asserts the gap between the polls after `slow_down` grew by at least 50 ms);
  - `device_default_interval_is_5s_when_absent` (a unit test on `device_wait(None, &default)`, no sleeping);
  - `device_expired`, `device_denied_and_entra_declined`, `device_cancel`, `device_unknown_error_stops`.

**M8-3a4: storage, cache, the `OAuth` arm of `auth::apply`, refresh, sign-out (M).** Small crates only (ai-core). Depends on M8-3a2 (the mock), M8-3b-2 (`auth::apply`, `AuthCtx`, named `Helpers`, the retry rule) and M8-2a4 (its `Provider` field additions land first in `providers/mod.rs`).
- Files: add `oauth/{store,cache}.rs` (`TokenCache` with `set_lock_dir`; the `// Redactor: register (M8-3c3)` points); change `auth/mod.rs` (the `OAuth` arm of `apply` and `forget`, and `impl From<OAuthError> for SignInError`), `secrets.rs` (only the field `pub oauth: oauth::TokenCache` on M8-3b-2's `Helpers`), `providers/mod.rs` (the `Auth::OAuth(oauth::OAuth)` variant and its JSON round trip), `.github/workflows/ci.yml` (one step in a dedicated Windows job that sets `OPENSTATION_TEST_CREDENTIALS=1` and runs only `cargo test -p ai-core credential_manager_round_trip_when_asked`, beside REL-c6's Keychain and Secret Service jobs; it extends the file, never recreates it), `oauth/flow.rs` (refresh, revoke), `oauth/mock.rs` (refresh, revoke and chat routes). `client.rs` is not changed (the retry rule is M8-3b-2's; `OAuth` is in its cached list).
- Tests:
  - `store::tests::long_values_chunk_and_reassemble`, `delete_long_removes_all_parts`, `missing_part_is_an_error`, `stored_text_is_printable_ascii_without_spaces_or_newlines`, `part_names_avoid_hash` (a `CappedStore` test wrapper over MemoryStore that refuses blobs over 2560 bytes, like Credential Manager, and names or values the Keychain / Secret Service stores would refuse);
  - `refresh_before_expiry_inside_apply` (mock `access_ttl=3600`, `AuthCtx.now` moved to 30 s before expiry, two turns, the second refreshes once);
  - `rotated_refresh_token_replaces_old`, `reused_refresh_token_ends_sign_in` (the error is `SignInError::Expired` with the sign-in fix);
  - `oauth_error_maps_into_sign_in_error` (`NotSignedIn` → `Missing`, `RefreshEnded` → `Expired` naming the provider, `Network` → `Failed` with the `Display` text);
  - `concurrent_turns_refresh_once` (two threads, one `Helpers`, the mock counts one refresh);
  - `two_caches_one_lock_dir_refresh_once` (two `Helpers::default()`, each with `oauth.set_lock_dir(tmp)`, over one store stand for two processes; the mock counts one refresh; the second adopts the stored record);
  - `stale_lock_file_is_taken_over` (a lock file with an old mtime);
  - `unauthorized_forces_one_refresh_then_retries`, `second_401_is_reported`, `openrouter_key_is_not_retried_after_401`;
  - `quota_covers_chatgpt_usage_limit` (`quota(br#"{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}"#)` is true);
  - `signout_revokes_and_clears_keeps_client_id`, `revoke_failure_still_clears_with_notice`;
  - `oauth_auth_json_round_trips`;
  - the existing `credential_manager_round_trip_when_asked`, extended with a 6 KB value through `put_long` (only with `OPENSTATION_TEST_CREDENTIALS=1`: never in a default run, only in the dedicated Windows CI job above, L10).

**M8-3a6: RS256 ID-token signature (M).** Small crates only (ai-core). Built only if D22's condition holds (see Order above); it holds for the ChatGPT profile (OpenAI's guide: "Verify its signature against OpenAI's published JWKS", Fact 18). Comes before M8-3a5 in the chain. Depends on M8-3a2 (the mock; JWKS fetch through `oauth::request`).
- Files: `oauth/rsa.rs` (big-number modexp for e = 65537 on keys up to 4096 bits, EMSA-PKCS1-v1_5 SHA-256 check per Fact 25: length check, `s < n`, `EM == 0x00 0x01 FF..FF 0x00 || T || H` with at least 8 `FF` octets, compared as a whole; a `sign` used only by the mock with the A.2 private exponent), `jwt.rs` `verify_rs256(token, jwks_json)` (refuse any `alg` other than `RS256`), JWKS fetch with `kid` selection and one refetch on an unknown `kid`; `oauth/mock.rs` (`/jwks.json`, `sign_id_token`, `BadSignature`).
- Tests: `rsa::tests::rfc7515_a2_verifies` (the complete JWS and JWK from Fact 22), `tampered_payload_fails`, `short_padding_fails`, `alg_none_refused`, `wrong_kid_refetches_once`, `mock_signed_token_verifies`.
- Docs: decisions.md (no RSA crate, keeping ADR-013's "no RSA dependency"; D22 and the OpenAI quote).

**M8-3a5: profiles and presets (M).** Small crates only (ai-core). Depends on M8-3a3, M8-3a4, M8-3a6 (when built, see Order), and on M8-2a5a / M8-2a1 (their edits to `openai_responses.rs` land first; M8-2a5b edits no ai-core file, so this package does not wait for it: lead note L31).
- Files: `providers/mod.rs` (presets `chatgpt`, `openrouter-signin`), `oauth/mod.rs` and `flow.rs` (the profile behaviour and extras; ChatGPT calls `verify_rs256`), `providers/openai_responses.rs` (the ChatGPT request shape), `oauth/mock.rs` (OpenRouter keys and models routes).
- Tests:
  - `chatgpt_first_registration_sends_dynamic_client_host_and_name` (asserts on mock `requests()`), `chatgpt_reauth_uses_issued_client_same_host_no_name_and_hint_redacted`;
  - `chatgpt_missing_issued_client_is_incomplete`, `chatgpt_different_client_refused`, `chatgpt_reauth_without_client_param_accepted`;
  - `chatgpt_bad_id_token_signature_refused` (mock `BadSignature`; exists only when M8-3a6 is built);
  - `chatgpt_without_plan_scope_blocks_turns_with_message`, `chatgpt_absent_scope_counts_as_requested`, `chatgpt_refresh_sends_resource_no_scope`;
  - `chatgpt_request_omits_every_listed_field` (none of Fact 18's 15 fields, nor `previous_response_id`, in the body), `chatgpt_tools_in_one_namespace`, `chatgpt_history_function_call_carries_namespace`, `chatgpt_never_sends_tool_search`;
  - `chatgpt_model_picked_from_models_list`;
  - `openrouter_exchange_keeps_key_as_stored_key`;
  - `entra_endpoints_from_tenant_and_pathless_localhost_redirect`, `entra_refresh_sends_original_scope`, `entra_organizations_skips_issuer_equality`, `entra_id_token_signature_not_required`;
  - `presets_round_trip_and_urls_parse` (extends the existing test).
- Docs: decisions.md lines with each profile's sources (Facts 12-18, 23, 24, 28, 29).

**M8-3a7: app, engine, UI, E2E SC-M8-09 (L).** Builds the app (openstation-app). Depends on M8-3a5 (and so M8-3a6 when built), M8-3b-2 (its app caller changes), ENG-1 (`api::Spec.kind: CmdKind`), and the stage-2 packages that edit `ui/assistant.rs` and `assistcmds.rs` before it in the waves (M8-2a8, M8-2a10). M8-3b-8 follows it on the same files.
- Also here (lead note L43, from REL-c3b's findings): `ai.provider.remove` forgets the provider's sign-in too (`oauth::store::delete`: the record and every part of it), not only its key; and `ai.provider.list` stops reading kept keys on the window's thread (it answers from `SecretStore::peek` and the newest `KeyCheck`, as Preferences does since REL-c3, and asks the store off the window's thread when nothing is known). Tests: a removed provider leaves no `OpenStation/ai/<id>/oauth` record or part in the store; a list in the window with a store whose `get` waits never waits on the window's thread.
- Files: `api/assistcmds.rs` (signin/signout/add parameters/list/remove), `api/commands.rs` (specs of `ai.provider.signin` and `ai.provider.signout`, each with `kind: CmdKind::Setting`), `api/mod.rs` (`note` hook), `main.rs` (installs the hook), `assistant.rs` (`sign_in` with its Redactor point, `helpers()`), `assistant/session.rs` and `assistcmds.rs:338` (use `helpers()`), `ui/assistant.rs` (cards, `WINDOW_COMMANDS` grows by one with `ai.provider.signin`, `assist.opener`, the demo scene `--demo-menu aisignin` with `MockAuth` in in-memory runs only; add `aisignin` to `ui::DEMO_MENUS`), `i18n.rs`.
- Tests: `crates/openstation-app/tests/assistant_signin.rs`, all with `MockAuth` and `MockBrowser`, settings per "Secrets in tests" (each test with its own provider id while the shared memory store is used):
  - `oidc_sign_in_then_chat_turn_uses_bearer` (sign in through `assistant::sign_in`, then a `Client::turn` to the mock's `/v1/chat/completions` succeeds; the store holds `OpenStation/ai/<id>/oauth`; `ai.json` text contains no `access_token`/`refresh_token` value);
  - `token_refreshes_before_expiry_during_chat`;
  - `device_flow_from_engine_reports_code_and_signs_in`;
  - `signout_then_turn_says_not_signed_in`;
  - `engine_commands_add_list_signin_signout_parse_and_refuse_lists` (one-thing commands refuse `id=a,b`; `auth=entra` without `client=` refused);
  - `ai_signin_hidden_from_mcp_tools` (asserts `agent.rs` `hidden("ai.provider.signin")`);
  - `signin_and_signout_are_setting_commands` (both specs have `kind == CmdKind::Setting`);
  - the existing `every_interface_character_has_a_glyph` (`i18n.rs:3005`) covers the new strings.
- E2E **SC-M8-09** (`e2e/scenarios/SC-M8-09-sign-in.md`, tests in `assistant_signin.rs` named `sc_m8_09_*`):
  - GIVEN Preferences > AI providers with an OIDC provider pointed at the mock authorization server (in-memory settings, mock browser, the assistant switch on);
  - WHEN the user clicks *Sign in in the browser* (the test runs the same `ai.provider.signin` call the button runs);
  - THEN the card shows waiting, the mock browser completes the redirect, the row says "signed in as test@example.invalid", a chat turn is answered with the bearer token, the token is refreshed once before it expires (mock `refresh_count() == 1`), and *Sign out* clears it, after which the next turn says how to sign in again.
  - Second case: GIVEN an Entra-profile provider on the mock with `device: true`, WHEN *Sign in with a code*, THEN the card shows the user code and link, polling survives `authorization_pending` and `slow_down`, and Cancel stops it within a second.
  - Screenshots: `--demo-menu aisignin` (device card) and `--demo-menu aiproviders` (signed-in row), checked in a station window and a backup window (same panel).
- Docs: m8-ai.md (stage 3 notes; the Sources section gains the Facts 12-19 and 23-29 URLs), progress.md (with [UNVERIFIED] lines), CHANGELOG, decisions.md (ADR line for the OAuth design, the assumptions), USER_GUIDE.md (signing in), the CLAUDE.md status line, the roadmap row for SC-M8-09.

## What runs in CI

CI runs on Windows, Linux and macOS (N1, N3).
- `cargo test -p ai-core`, which holds every unit test above and `tests/oauth_flows.rs` (MockAuth, PlainHttp, MockBrowser; loopback sockets on 127.0.0.1 only): all three systems. This verifies `random::fill` on BCryptGenRandom (Windows) and `/dev/urandom` (Linux, macOS), the lock file on each runner's local file system, and the chunked store over the capped test store.
- `auth_code_through_system_transport`: Windows (WinHTTP); Linux and macOS once REL-c2's curl transport lands.
- `crates/openstation-app/tests/assistant_signin.rs` (including the SC-M8-09 tests): on every system where CI builds the app.
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check`: all three systems. Before pushing, the `cfg(not(windows))` code in `random.rs` and `browser.rs` is also clippy-checked locally with `--target x86_64-unknown-linux-gnu` and `--target aarch64-apple-darwin` (D9).
- Once M8-3c1 lands, its `network_sites.rs` scan (which lists this brief's sites) runs in CI too.
- The real Credential Manager test `credential_manager_round_trip_when_asked` (with the 6 KB chunked value): only in the dedicated Windows CI job that sets `OPENSTATION_TEST_CREDENTIALS=1` (added by M8-3a4); never in a default `cargo test` run, locally or in CI (D16, L10). Whether a hosted Windows runner's session accepts `CRED_PERSIST_LOCAL_MACHINE` writes is [UNVERIFIED] until the job runs once; its output is quoted in progress.md.
- Not in CI: the browser actually opening (manual, on the development PC); the window screenshots (local); live sign-ins (with the user, see Risks).

## Risks and what stays [UNVERIFIED]

- **Live sign-ins:** ChatGPT (eligibility, plan usage, namespace tools, the `iss` callback parameter, the live JWKS), Entra with a real tenant (path-less localhost redirect, scope, admin consent, public client flows), OpenRouter, and any real OIDC gateway. Each stays [UNVERIFIED] until a real account signs in once (completion-plan.md row "Sign-ins with real accounts"). Like the M8 live checks of `docs/plan/m8-live.md` (L12), these runs need not wait for the last wave: each may run as soon as M8-3a7 has landed, and each needs the user's consent, account and presence. Mock tests prove the protocol only.
- **The browser opening** through ShellExecuteW is verified only by a manual run on the development PC.
- **Credential Manager with chunked values** is tested only when `OPENSTATION_TEST_CREDENTIALS=1`, which only the dedicated Windows CI job sets (never a default run). The Keychain and Secret Service stores (REL-c3) receive base64url parts of at most 2000 bytes; their own limits are REL-c3's to check.
- **Two processes refreshing:** the lock file is tested with two caches in one process; two real OpenStation processes are [UNVERIFIED] until run side by side.
- **Corporate proxies:** token and discovery requests go through the same transport as the chats, so the proxy behaviour is the same as stage 2 (already [UNVERIFIED] for authenticated proxies).
- **A malicious local process** could race the loopback port. PKCE + state (and `iss` where offered) defend against code injection; the listener binds the loopback only.
- **Secrets in bodies:** token request and response bodies carry codes and tokens; `redacted()` does not cover bodies. Never log them; M8-3c4's planted-secret test includes an access token, a refresh token and an ID token from a mock sign-in.
- **Shared files:** `openai_responses.rs` is edited by M8-2a1 and M8-2a5 too; `Auth`, `auth/mod.rs`, `secrets.rs`, `crypto.rs` and `http.rs` by M8-3b; `assistcmds.rs` and `ui/assistant.rs` by M8-2a and M8-3b-8. The order is fixed by the waves; never two of these packages in one wave.
- **Netguard landing later:** until M8-3c1 lands, the sign-in sites are unguarded like every other site of that time; the single constructor and single bind functions, each marked `// netguard: <Purpose>`, keep M8-3c1's change to one line per site.

## Questions for the user

1. **Sign in with ChatGPT eligibility.** OpenAI documents plan usage for "open-source and locally hosted apps" and asks for a "Continue with ChatGPT" button. Recommendation: ship the preset, labelled "[UNVERIFIED] eligibility", and try it when you can sign in with a Plus/Pro account. *Not blocking.*
2. **Entra live check.** An app registration is needed: a tenant id, a client id, "Mobile and desktop applications" with `http://localhost`, "Allow public client flows" = Yes, and the Foundry User role on the resource. Recommendation: build against the mock now, and obtain a registration from a tenant administrator for the live check once M8-3a7 has landed. *Not blocking.*

## Reconciliation notes

- C5: the sign-in now plugs into M8-3b's `auth::apply(p, &mut HttpRequest, &AuthCtx)` as the `OAuth` arm; `secrets::headers` is removed by M8-3b-2 (not kept as a wrapper); refresh uses `ctx.transport`, `ctx.cancel`, `ctx.now`; the retry after 401 is M8-3b's single rule with `auth::forget` forcing a refresh; M8-3a4 no longer edits `client.rs` and depends on M8-3b-2.
- C5: the protocol error is renamed `oauth::OAuthError` and mapped into `auth::SignInError { Missing, Expired, Failed }` by `impl From<OAuthError> for SignInError` (see the L7 lines).
- C15 / D30: the scenario is SC-M8-09 (`e2e/scenarios/SC-M8-09-sign-in.md`, tests `sc_m8_09_*` in `assistant_signin.rs`); the "lowest free number" text is gone.
- D6 / C22: new "Network guard" section: every site (requests through one `oauth::request` constructor with `Purpose::SignIn`, loopback bind and browser opener with `SignIn`, MockAuth bind with `Mock`, PlainHttp with the request's purpose) listed for M8-3c1 with netguard's exact `check(Purpose, Reach)` calls; signin refused while the assistant is off, signout works locally; UI buttons disabled while off; tests call `netguard::allow(|p| { p.assistant = true; p.mock = true; })`; fallback module noted.
- D11 / S1 / S6 / S8: base64url added to M8-3b-1's `crypto.rs` with the shared-primitive comment (or `codec` if approved); HTTP/1.1 head parsing in one private `oauth/http1.rs`; old Question 2 removed.
- S7: `oauth::random` named as the project's CSPRNG for other crates.
- S8: `MockAuth` and `PlainHttp` are public for reuse by M8-3c4's fake provider and xplat's SC-M8-30; mock routes are now added per package.
- D16 / C6 / C24 / S13: new "Secrets in tests" section: `with_store`/`keys_in_memory` from M8-3c3 (used from the start if it has landed, else interim `in_memory()` with unique ids); one `Helpers` per secret store; Redactor registration points marked for M8-3c3; sign-in step in M8-3c4's planted-secret test; SECRET_KEYS additions `access_token`, `refresh_token`, `id_token`, `client_secret`.
- D22: RS256 checks for ChatGPT because OpenAI's guide requires them (quoted); Entra and generic OIDC rely on TLS validation per OIDC Core §3.1.3.7 step 6 (quoted); old Question 1 removed; M8-3a6 runs before M8-3a5 and is built only if D22's condition holds (see the L7 lines).
- D8 (with xplat §3): the stored Record is base64url-encoded and part names use `.p<k>` instead of `#<k>`, so the Keychain and Secret Service stores accept them; the chunk header has no newline.
- D15 / L2: `ai.provider.signin|signout` set `kind: CmdKind::Setting` on their specs; the field comes from ENG-1, which runs first in the app lane, so there is no "once the field exists" case; M8-3a7 depends on ENG-1 and tests the kind (`signin_and_signout_are_setting_commands`).
- D28: `ai.provider.signin|signout` stay this brief's names (m8-s2 defers them here); the `resource=` word is shared with M8-3b-8 and its meaning per `auth=` is stated.
- F14 / F15 / F17: dependencies rewritten to the plan's order (M8-3b-1 before M8-3a1, M8-3b-2 before M8-3a4, M8-2a1/M8-2a5 before M8-3a5, M8-2a8/M8-2a10 before M8-3a7, M8-3b-8 after it); `WINDOW_COMMANDS` "grows by one" instead of a fixed length.
- N1 / N3: new "What runs in CI" section; "until built there" wording for `/dev/urandom` replaced by the CI runs.
- N1 (public repository): local registry path, "this PC" and organisation-specific wording neutralised ("the development PC", "a real tenant", "a tenant administrator"); the eligibility note no longer says the repository is private.
- D9: cross-target clippy for the non-Windows code paths named.
- Work packages re-checked: ids kept; each states small crates or app; sizes S/M/L fixed (M8-3a1 S, M8-3a3 S, M8-3a7 L); tests added for the new rules (`oauth_builds_requests_only_through_request_rs`, `stored_text_is_printable_ascii_without_spaces_or_newlines`, `part_names_avoid_hash`, `openrouter_key_is_not_retried_after_401`, `mock_signed_token_verifies`, `chatgpt_bad_id_token_signature_refused`, `chatgpt_never_sends_tool_search`, `entra_id_token_signature_not_required`); no package exceeds about 1,500 new lines because the mock's routes are spread over the packages that test them.
- L7 (Helpers): M8-3a4 adds only `pub oauth: oauth::TokenCache` to M8-3b-2's named `Helpers`; `Helpers::with_lock_dir` is dropped, the lock dir is set with `TokenCache::set_lock_dir` (a `OnceLock<PathBuf>`), and the test `two_caches_one_lock_dir_refresh_once` uses two `Helpers::default()`.
- L7 (crypto): `crypto.rs` is crate-private (`mod crypto`, `pub(crate)` functions, D11); the brief's `b64url_*` are `pub(crate)` and no crypto function is public API.
- L7 (error): `oauth::OAuthError` (M8-3a1, with `Display` and `what_to_do(provider, &OAuth)`) is mapped by `impl From<OAuthError> for auth::SignInError` written by M8-3a4 in `auth/mod.rs`, replacing the old tuple `From<(OAuthError, &str, &Profile)>` in `oauth/mod.rs`; a `RefreshEnded { provider }` variant carries the id for `Expired`; new test `oauth_error_maps_into_sign_in_error` (M8-3a4) and `oauth_error_display_is_one_sentence_per_variant` (M8-3a1).
- L7 (types): `OAuth`, `Profile`, `Endpoints`, `Redirect`, `LoopHost` now live in `oauth/mod.rs` from M8-3a1 (so the flows and `what_to_do` compile before M8-3a4/M8-3a5); `providers/mod.rs` only adds `Auth::OAuth(oauth::OAuth)` (M8-3a4) and the presets (M8-3a5).
- L7 (M8-3a6): stays before M8-3a5 in the chain and is built only if D22's condition holds; the Order paragraph states the condition, why it holds for ChatGPT, and what changes if it does not; `chatgpt_bad_id_token_signature_refused` exists only when M8-3a6 is built.
- L8: Network guard table aligned to m8-s6-everywhere's API (`Purpose`, `Reach`, `check`): MockAuth's bind is `Purpose::Mock` (was `SignIn`), the browser stays `SignIn` with `Reach::Spawn`, `PlainHttp` checks the request's purpose and is named as an extra allow-list row; the request purpose is set by M8-3c1 when it adds `HttpRequest.purpose`; sites carry `// netguard: <Purpose>` comments; the stale "add `ShellExecuteW` to the scan list" sentence removed; `ai.auth.check` named beside `ai.provider.signin` in the refused-while-off list.
- L9: secrets order M8-3b-2 → M8-3a4 → M8-3c3 → M8-3c1 → REL-c3 written into the Order, Network guard, Redactor and Secrets-in-tests text; wave numbers dropped; M8-3a7 uses `with_store` when M8-3c3 has landed, and whichever of the two lands second adds the injected-store `Helpers`.
- L9 / S13 (owners): the planted-secret test with the sign-in step is M8-3c4 (`tests/secret_leaks.rs`, SC-M8-11), and the fake provider that reuses `MockAuth`/`PlainHttp` is M8-3c4's, not M8-3c3's.
- L10: `credential_manager_round_trip_when_asked` (with the 6 KB chunked value) stays opt-in behind `OPENSTATION_TEST_CREDENTIALS=1`, never in a default run, and runs only in a dedicated Windows CI job that M8-3a4 adds to `ci.yml` (no longer "by hand with the user's OK").
- L12: live sign-ins no longer wait for the last wave: each may run once M8-3a7 has landed, with the user's consent and presence; the Entra question updated to match.
