# M6-a1b - HTTP/1.1 transport, digest sign-in, cookies, the one place that opens sockets

Package of `docs/plan/m6-rws.md`. Crate: `controller-comms` only. No engine command, no window, no scenario (library only, as the brief says). It builds on M6-a1a.

## Changelog

Internal. `controller-comms` can now carry a request to a controller and sign in: plain HTTP/1.1 over a kept connection (`TcpTransport`), HTTP digest sign-in (and Basic, over HTTPS only), the session cookies, and `Session`, which answers a controller's 401 once and renews a dropped session once. Every socket of the crate is opened in one file (`net.rs`) behind a check the application can hand in. Nothing is reachable from the window yet: the typed operations (load a module, start, stop) come with M6-a2.

## User guide

Nothing user-facing.

## Decisions and assumptions

Entries for `docs/decisions.md`. Assumption numbers are allocated at integration; below they are named by the brief's R-numbers.

### Reference log (docs/references.md policy)

- *Application manual - Robot Web Services*, 3HAC050973-001 rev M (RobotWare 6.16), index page, as quoted in the brief's Facts 3, 4, 5, 6, 12 and 16: digest is the default sign-in; a 401 asks for credentials; the session cookies are `-http-session-` and `ABBCX`; a request without the cookie is answered 503; "RequestTimeout is 25 minutes"; no IPv6. No other sentence of the manual is used by this package.
- RFC 7616 section 3.4.1 (the digest answer) and section 3.9.1 (the example with two challenges; both printed answers are tests), RFC 2617 section 3.2.2.1 and 3.5 (the answer without `qop`; the example's printed answer with `qop` is a test), RFC 7617 section 2 (Basic; the printed example is a test), RFC 9110 sections 5.6.2, 5.6.4 and 11.6.1 (tokens, quoted strings, challenge lists), RFC 9112 sections 2.2, 4, 5, 6.3, 7.1 and 9.3 (lines, status line, header lines, body framing, chunks, connection reuse), RFC 6265 sections 4.1.1 and 5.2 (cookie names, the `name=value` part of `Set-Cookie`).
- Values that no RFC prints were computed with a second implementation (.NET's `MD5` and `SHA256`, `Convert.ToBase64String`) and are marked so in the tests: the digest answer without `qop` for RFC 2617's example inputs, the answer for `nc=00000002`, the answers for a user name and password outside ASCII, one answer for a `POST` target with a query, and one Basic header with UTF-8 bytes.

### Assumptions added in code (`// ASSUMPTION:`)

- **R3, the shape of a controller's digest challenge** (`digest.rs`, `DigestState::choose`): the manual shows no `WWW-Authenticate` value. The client reads every such header and every challenge in it, and picks, in this order: MD5 with `qop=auth`, SHA-256 with `qop=auth`, MD5 without `qop`. Anything else (`MD5-sess`, `SHA-256-sess`, `auth-int` only, `userhash=true`, another scheme) is refused with a message that names what was offered, so a controller that sends another shape is noticed at once. Settled only by the live checklist.
- **R4, the cookie alone keeps the session** (`digest.rs`, `Session`): under digest sign-in no `Authorization` is sent ahead of a challenge; the cookies go with every request and only a 401 brings the credentials out again. The manual says a session "is maintained using cookies"; it shows no request sequence. Live checklist.
- **R19, a 503 inside a running session** (`digest.rs`, `Session`): treated as "the session is gone": the cookies are dropped and the request signs in anew, once; a second 503, or a 503 before any answer, is the session-limit message. The manual gives 503 both for a missing cookie and for a controller with no free session and does not say how to tell them apart.
- **Bytes of a user name and password in the digest hash** (`digest.rs`, `credential_bytes`): ISO Latin-1 when the text fits there, UTF-8 when it does not, and UTF-8 whenever the challenge says `charset=UTF-8` (RFC 7616 section 3.4). The manual says only that the controller's text is ISO Latin-1 (Fact 10). Plain ASCII is the same either way. Not verified against a controller.
- **Bytes of a user name and password in Basic sign-in** (`digest.rs`, `basic_header`): UTF-8. RFC 7617 leaves the character set open and the RobotWare 7 documentation says only "Basic". Unverified until an OmniCore controller answers (M6-a4).

### Design decisions

- **One place opens sockets.** `net.rs` holds `connect` (the gate, the name lookup, IPv4 addresses only, a time limit), `reconnect` (the gate, then the IPv4 address an earlier connection reached, no lookup) and `listen_loopback` (127.0.0.1 only, for the mock of M6-b1). The test `only_net_rs_opens_sockets` scans `src/` and fails when another file names a call that opens a socket or looks a name up (comments count too), and it checks that the scan sees those calls in `net.rs` itself.
- **The network guard (D6, pending): the fallback hook is built.** D6's `netguard` crate is not approved yet, so this package builds the brief's fallback shape, which works with either outcome: `pub type Gate = Arc<dyn Fn(&str, u16) -> Result<(), String> + Send + Sync>`, asked by `net::connect`, `net::reconnect` and `net::listen_loopback` before a name is looked up or a socket is opened, and handed in through `TcpTransport::with_gate`. The gate is always asked about the host as it was given (the name or address the user entered) and the port, on the first connection and on every later one; it never sees the IPv4 address a name resolved to in the name's place, so a guard that allows a controller by name keeps allowing it for the whole session (tests `reconnect_asks_the_gate_about_the_given_host` in `net.rs` and `http.rs`). With no gate every reach is allowed, which is the brief's "no-op until M8-3c1". A refusal becomes `RwsError::Denied { why }` (for a listener: an I/O error of kind `PermissionDenied` with the same sentence). If `netguard` is approved, M8-3c1 either hands in a closure that calls it or replaces the body of `net::check`; either way the change stays in `net.rs`.
- **The first connection fixes the address.** `TcpTransport` remembers the IPv4 address its first connection reached and reconnects to that address without a new name lookup (`net::reconnect`), so one session cannot move to another machine when a name starts to resolve elsewhere. Only the lookup is left out: the gate is asked again, about the host as given.
- **Reconnect once, and what is never repeated.** As the brief says, a kept connection that dies before any byte of the answer is replaced once and the request is sent again. Two things narrow the risk of a request acting twice: a kept connection that the controller closed while idle is found out before anything is written (a non-blocking look at the socket), so the common case sends nothing twice (pinned by `closed_idle_connection_is_replaced_before_sending`, whose server counts the bytes that reach the closed connection and finds none, and by `kept_connection_is_looked_at_before_use`); and a wait that runs out is never repeated, because the controller may still be working on the request. What remains: a controller that receives a request on a kept connection and then closes without a byte of answer gets it a second time (RFC 9112 section 9.3.1 warns about this for requests that are not idempotent). This is the brief's rule, kept, and stated in `TcpTransport`'s documentation.
- **Time limits are per phase.** The given time applies to connecting, to each write of the request, to the head of the answer (as a deadline) and to the body (as a deadline), each on its own; the error names the phase. A time above one hour is cut to one hour (the manual's own request limit is 25 minutes), so a caller's "for ever" cannot overflow the clock.
- **Limits on what a controller sends:** 64 KiB of head, 100 header lines, 32 MiB of body (the brief's numbers, `Limits`), 1 024 bytes for a chunk-size line and five interim (1xx) answers (OpenStation guards). A transfer coding other than `chunked` is refused; chunks win over a `Content-Length` and such a connection is not used again; two different lengths are refused.
- **A request cannot be split.** Before anything is sent, the method, the path (must start with `/`, visible ASCII only), the header names and values (no line break, no control character, ISO Latin-1 only) and the host are checked; a failure is `Not sent: ...` and nothing is connected. Header values go out and come in as ISO Latin-1 bytes, so a cookie returns byte for byte.
- **Nothing secret in a log line.** `Request::redacted()` shows the method, the target and the header names; `Authorization`, `Proxy-Authorization`, `Cookie` and `Set-Cookie` are followed by `••••` and no header value is shown at all. `Debug` of `Request` is that line, `Debug` of `Response` shows names and the body size only, `Debug` of `CookieJar` shows cookie names only, and `Secret` prints `••••` (test `redacted_has_no_secret`, with a planted password and its base64 form).
- **`Secret` is overwritten on drop without `unsafe`.** The workspace denies `unsafe`, so the bytes are filled with zeros and passed through `std::hint::black_box`. It is a best effort: copies the allocator or the system made earlier are not reached. The temporary `user:realm:password` buffer of the digest hash is overwritten the same way.
- **The cnonce is not from a cryptographic generator** (the brief's choice, recorded here as asked): 16 bytes from the standard library's `RandomState` keys (seeded at random by the system for each process), mixed with the clock and a counter, as 32 hex digits. A cnonce only has to differ from answer to answer.
- **A wrong password goes out once per request.** `Session` answers a 401 once; a second 401 is the sign-in message even when the controller sends a fresh nonce with it. Only `stale=true` gets one more answer. This keeps a mistyped password from being tried in a loop against the controller's user list.
- **Cookies:** `name=value` of every `Set-Cookie`, attributes dropped, at most 16 cookies of at most 4 KiB each, names must be HTTP tokens (the brief's rules); a value with a control character is left out (an OpenStation guard).

### Deviations from the brief (smallest that keep its intent)

1. **`net::connect` and `net::listen_loopback` take one more argument, `gate: Option<&Gate>`** (see "The network guard" above: D6 is pending, so its fallback shape is what is built), and **`net::reconnect(host, port, reached, timeout, gate)` is added** for a connection that replaces an earlier one.
2. **`TransportError` has four more variants:** `Protocol(String)` (the brief's own text says bad framing gives `Protocol`), `Ipv6Only { host }` and `Denied(String)` (what `net::connect` can report and an application's HTTPS transport will need too), and `NotSent(String)` (a request held back before anything was sent). `TransportError::into_rws(addr, doing)` turns each into the user's message. A connection that fails after it was made (`Io`) is shown with the "Nothing answers at ..." message, because the same things are to be checked.
3. **`NotAllowed` has one more variant, `NotSent(String)`**, a whole sentence shown as it is. It carries the two refusals of this package that had no variant: a request that could not be written as HTTP, and Basic sign-in over plain http. `error_messages_exact` pins it. No other crate uses `controller-comms` yet, so no match elsewhere is affected.
4. **`TcpTransport` holds the host, the port and the address it reached**, not a resolved `SocketAddrV4` from the start: the name is looked up at the first request, inside `net::connect`, after the gate. It has no `host_header` field; the header is written from the host and port.
5. **`Auth::Digest` holds `Option<DigestState>`** (`None` until the controller has sent a challenge), and **`DigestState` has four more private fields** (the algorithm, whether the challenge named it, `charset=UTF-8`, `stale`), which R3 and the SHA-256 test need.
6. **`Session` is added.** The brief describes the exchange (cookies on every request, answer a 401 once, `stale`, R19) under "Authentication and cookies" and lists it for this package, but names no type for it before `Rws` (M6-a2). `Session` is that exchange over any `Transport`; `Rws` should hold one. It takes the request by value so an upload's body is never copied.
7. **Additions beside the brief's API,** all small and tested: `Request::new` / `with_header` / `with_body`, `Response` and `Request` `Debug`, `TcpTransport::{new, with_limits, with_gate, address, is_connected, close}`, `Limits::default`, `CookieJar::{new, store, header, get, names, len, is_empty, clear}`, `Secret::{new, expose, is_empty}`, `DigestState::{choose, stale, realm}`, `basic_header`, `cnonce`, `error::tidy` made visible inside the crate.
8. **Size.** About 2 200 lines without tests against the brief's "about 800"; the difference is `Session`, the checks on outgoing requests, the error wording and doc comments.

## Progress

Done:
- `controller-comms/src/net.rs` (private): `connect`, `reconnect`, `listen_loopback`, the `Gate` type, socket errors as plain phrases.
- `controller-comms/src/http.rs`: `Request`, `Response`, `Transport`, `TransportError`, `Phase`, `Limits`, `TcpTransport`; head and chunked reading (marked as shared-primitive candidates, D11).
- `controller-comms/src/digest.rs`: `Secret`, challenge reading, `DigestState`, `digest_header`, `basic_header`, `cnonce`, `Auth`, `Session`.
- `controller-comms/src/cookies.rs`: `CookieJar`.
- `error.rs`: `NotAllowed::NotSent`; `lib.rs`: modules, re-exports, the status text; `hash.rs`: the reason text of its `expect(dead_code)` (MD5, SHA-256, hex and base64 now have callers; SHA-1 and the base64 reader still wait for M6-a3 and the mock).

Stubbed: nothing.

[UNVERIFIED]:
- Everything about a real controller: the challenge it sends (R3), that the cookie alone keeps the session (R4), what a 503 means in a running session (R19), the bytes of a password outside ASCII. Only the live checklist can settle these.
- Basic sign-in against an OmniCore controller (M6-a4 builds the HTTPS transport; here only the header and the "https only" rule exist).
- The tests were run on Windows only (`x86_64-pc-windows-msvc`). The code uses std sockets on 127.0.0.1 and is written for the three systems (a timed-out read is recognised under both of its error kinds), but the CI run on Linux and macOS has not happened yet, and the cross-target clippy of D9 was not run.

How to run (run on 2026-12-23, Windows):

```
cargo test -p controller-comms
cargo clippy -p controller-comms --all-targets -- -D warnings
cargo fmt --all --check
```

Result lines of that run:

```
running 74 tests
test result: ok. 74 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.69s
```

Clippy with warnings denied finished clean; `cargo fmt --all --check` gave no output (exit 0); `cargo doc -p controller-comms --no-deps` gave no warning. The suite was run three times in a row with the same result (the socket tests use real loopback connections).

After review, two things changed and three tests were added. A reconnect now asks the gate about the host as it was given, not about the IPv4 address it goes to (`net::reconnect`). And the look at a kept connection before it is used again is pinned: with that look taken out, or with the request written to the closed connection first, `closed_idle_connection_is_replaced_before_sending` and `kept_connection_is_looked_at_before_use` fail; with the old reconnect, `reconnect_asks_the_gate_about_the_given_host` fails (each was tried once by hand and then put back).

The brief's tests, all present under these names: `digest_rfc7616_mufasa_md5`, `digest_rfc7616_mufasa_sha256`, `digest_picks_md5_from_two_challenges`, `digest_without_qop_rfc2617`, `digest_refuses_md5_sess`, `digest_uri_is_exact_request_target` (digest.rs); `chunked_body_any_split`, `head_limits_refuse_oversize`, `head_every_prefix_is_a_head_or_an_error`, `keepalive_reconnects_once`, `redacted_has_no_secret` (http.rs); `cookie_jar_from_set_cookie` (cookies.rs); `ipv6_only_refused`, `only_net_rs_opens_sockets` (net.rs).

Added: `challenge_lists_are_read`, `quotes_are_escaped_in_the_answer`, `credentials_outside_ascii`, `cnonce_is_fresh_each_time`, `secret_is_never_printed`, `basic_header_is_base64_of_user_and_password`, `session_answers_a_challenge_and_keeps_the_cookies`, `wrong_password_is_tried_once`, `stale_nonce_gets_one_more_answer`, `nc_counts_per_nonce`, `dropped_session_signs_in_again_once`, `basic_goes_over_https_only`, `session_passes_failures_and_refusals_on` (digest.rs); `body_framing_and_connection_reuse`, `request_is_written_as_http11`, `broken_request_is_not_sent`, `closed_idle_connection_is_replaced_before_sending`, `kept_connection_is_looked_at_before_use`, `silent_server_times_out`, `answer_arrives_over_a_socket`, `transport_asks_its_gate`, `reconnect_asks_the_gate_about_the_given_host`, `transport_errors_become_messages` (http.rs); `cookie_jar_leaves_out_what_it_cannot_send_back`, `cookie_jar_holds_sixteen`, `cookie_jar_debug_has_no_value`, `token_characters` (cookies.rs); `connect_reaches_a_loopback_listener`, `closed_port_is_refused_with_a_reason`, `gate_is_asked_before_anything_is_reached`, `reconnect_asks_the_gate_about_the_given_host`, `empty_address_is_refused_before_a_lookup`, `socket_errors_read_as_plain_words` (net.rs).

For the next packages:
- M6-b1 (mock): open the listener with `net::listen_loopback(port, gate)`; `http::read_head` reads a request's first line and headers (it is `pub(crate)`); the challenge the client's tests use is `Digest realm="validusers@robapi.abb", nonce=..., qop="auth", algorithm=MD5`; `digest::tests::signed` shows the server's side of the check. `mock_challenges_then_sets_cookies` can drive `Session::digest(...)` over `TcpTransport` before `Rws` exists.
- M6-a2 (typed client): `Rws` holds a `Session` and a `Box<dyn Transport>`; send with `session.send(transport.as_mut(), request, "starting the program", timeout)`, then turn a status outside 2xx into `RwsError::controller(...)`. `Session` already does the 401 exchange and R19; the 50 ms pause between requests is still `Rws`'s. `Config::gate: Option<Gate>` goes to `TcpTransport::with_gate`.
- M6-a3: `stop_now` needs the worker's cookies on a second connection; `Session` owns its jar today (`cookies()` reads it), so sharing it (`Arc<Mutex<CookieJar>>`, as the brief says) is a change to make there. `ws.rs` opens its socket with `net::connect(host, port, timeout, gate)`.
- M8-3c1: the guard's check goes into `net::check` (or into a `Gate` closure); the source-scan row is `controller-comms/src/net.rs`. The host the check receives is the one the user entered, on reconnects too, so it maps onto `Reach::Connect { host, port }` as it is.

## Boxes

None. The M6 acceptance boxes are closed by later packages (the mock E2E, failure injection, the live checklist).

## Roadmap rows

None.
