# REL-c2 - HTTPS off Windows through the system curl

## Changelog

- **macOS and Linux reach AI providers over HTTPS** through the system's own `curl` program (`ai_core::curl::Curl`). Until now every request there failed with "AI providers over HTTPS are not built for this system yet". Windows still uses WinHTTP; its behaviour does not change.
- Through curl, Stop ends a request within a tenth of a second, also while the provider sends nothing (WinHTTP only notices Stop between pieces of the answer).
- Nothing secret goes on curl's command line: it is always `curl -q -K -`. The address, the headers and the body go through curl's standard input. A body over 1 MiB goes through a private temporary file, which is removed when the request ends.
- A server that cannot be reached gives the same "cannot reach ..." messages on every system (curl's exit codes 6, 7, 28 and 60).

## User guide

Section **"The assistant"**, list **"Notes on the providers:"** (after the bullet about the dot that marks the provider new chats use). Add:

```markdown
- **macOS and Linux** reach the providers through the system's `curl`
  program. That includes the models on this computer, since every request
  goes through it. macOS has `curl` already. On Linux install it if it is
  missing (on Ubuntu: `sudo apt install curl`; `openstation.sh setup`
  will do it once the launcher package REL-c5 lands). Without it, a
  request says "curl was not found: install curl to reach AI providers".
  - Proxies come from the environment: `HTTPS_PROXY` (or `ALL_PROXY`) for
    the proxy, `NO_PROXY` for the hosts that skip it. A proxy that needs a
    password takes it in the address: `http://user:password@proxy:8080`.
    Addresses on this computer never use the proxy.
  - Certificates: macOS uses the system's trust store. Linux uses the
    distribution's certificate bundle; add a company root certificate
    with the distribution's own tool (on Ubuntu:
    `update-ca-certificates`).
  - OpenStation starts curl as `curl -q -K -`: your `~/.curlrc` is not
    read, and keys, addresses and messages are passed on standard input,
    never on the command line.
```

In the same section, step 1's bullet "The key goes into Windows Credential Manager." is unchanged by this package (keys on macOS and Linux are REL-c3).

## Decisions and assumptions

### For docs/decisions.md: ADR-013 addendum "HTTPS off Windows through the system curl" (REL-c2, 2026-12-24)

**Context.** ADR-013 planned `ureq` + `rustls` + `rustls-platform-verifier` for HTTPS on macOS and Linux (decisions.md, ADR-013; m8-ai.md §9). Decision D8 of the completion plan proposed the system's `curl` program instead. The user approved D8 on 2026-12-23 (docs/plan/README.md, "Decisions of record").

**Decision.** Off Windows the transport behind `ai_core::http::system()` is `ai_core::curl::Curl::system()`: the system's own `curl` program as a child process. Windows keeps WinHTTP. `curl.rs` compiles on every system and is tested on Windows against `%SystemRoot%\System32\curl.exe` (curl 8.23.0, Schannel). CI runs it on Linux and macOS.

**Comparison** (brief docs/plan/xplat.md §2; the facts below with their sources):

| | (a) ureq + rustls + rustls-platform-verifier | (b) native-tls | (c) system `curl` (chosen) |
|---|---|---|---|
| Licences | MIT/Apache, ISC; ring "Apache-2.0 AND ISC" or aws-lc-rs | MIT/Apache; OpenSSL on Linux | none added |
| C compiler | yes (ring, aws-lc-rs), also for `cargo check` | Linux yes (+ OpenSSL headers, pkg-config) | no |
| Checkable on the development PC | no | Linux no | yes, and it runs there (Windows ships curl.exe) |
| New crates in Cargo.lock | about 10-15 | several + system OpenSSL | 0 |
| Proxy | environment | environment | environment (`HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`); no PAC |
| Certificates | OS verifier | OS store | macOS system trust store; Linux distribution bundle |
| Cost | a TLS stack in the app | OpenSSL ABI per distribution | one process per request; Ubuntu desktop must install `curl` |

**Why ureq/rustls was dropped.** Neither can be built, checked or tested on the development PC, which has no C compiler (ring and aws-lc-sys compile C in their build scripts, and build scripts run under `cargo check` too). They would add about 10 to 15 crates. curl adds none, matches WinHTTP's model (the system's own client, proxies and certificates), and keeps every secret off the command line.

**Honest cost.** Ubuntu's desktop images ship no `curl` program; they do ship libcurl. Users who build from source get it from the launcher's setup (REL-c5). Users of a prebuilt binary install it themselves; the error says how. A later option, not built: load `libcurl.so.4` at run time (`dlopen`, no C compiler). It needs `unsafe` FFI and cannot be tested on the development PC, so it waits until users ask.

**Facts used** (brief docs/plan/xplat.md, "Facts"; sources as given there):
- Fact 4: ring needs a C toolchain (https://github.com/briansmith/ring/blob/main/BUILDING.md). Fact 5: aws-lc-rs non-FIPS needs a C/C++ compiler (https://aws.github.io/aws-lc-rs/requirements/index.html). Fact 9: build scripts run under `cargo check` (https://doc.rust-lang.org/cargo/reference/build-scripts.html).
- Facts 1-3, 6-8: crate versions and licences (crates.io API pages listed in the brief).
- Fact 11 (https://curl.se/docs/manpage.html, `-K`, `-q`): options from standard input with `-K -`, one per line; quoted values with the escapes `\\ \" \t \n \r \v`; a URL must be given with `url`; `-q` first skips the curlrc.
- Fact 12 (same manpage): `no-buffer`, `noproxy "*"`, `proto =http,https`, `speed-limit`/`speed-time`, `connect-timeout`, `suppress-connect-headers`, `show-error`, `data-binary` (a leading `@` names a file), `include` (old name of `--show-headers`, "The previous name remains functional"; headers "in the same stream/output as the data").
- Fact 13 (same manpage, ENVIRONMENT): proxies from `http_proxy`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`; `CURL_CA_BUNDLE`/`SSL_CERT_FILE`/`SSL_CERT_DIR` are ignored under Schannel.
- Fact 14 (same manpage, EXIT CODES): 6 "Could not resolve host", 7 "Failed to connect to host", 28 "Operation timeout", 35 "SSL connect error", 60 "Peer certificate cannot be authenticated with known CA certificates". Fact 29: 2 "Failed to initialize".
- Fact 15: `--variable` only since 8.3.0 (why the design does not use it). Fact 16: Apple's curl trusts the system trust store (https://daniel.haxx.se/blog/2024/03/08/the-apple-curl-security-incident-12604/).
- Fact 26: Ubuntu 24.04 and 26.04 desktop manifests have `libcurl4t64` but no `curl` (https://releases.ubuntu.com/24.04/ubuntu-24.04.5.1-desktop-amd64.manifest, https://releases.ubuntu.com/26.04/ubuntu-26.04.1-desktop-amd64.manifest).
- Fact 27: Windows' curl 8.23 accepts this configuration on stdin; an unknown option gives exit 2. Fact 28: config file syntax.

**How it is built** (`crates/ai-core/src/curl.rs`):
- Command line always `-q -K -` (`Curl::argv`). The configuration (`config_text`) holds the url, the method, `silent`, `show-error`, `no-buffer`, `include`, `suppress-connect-headers`, `globoff`, `proto "=http,https"`, `connect-timeout 30`, `speed-limit 1`, `speed-time` = the request's time-out rounded up to seconds (default 300), the user agent, `noproxy "*"` for addresses on this computer, `header "Expect:"`, the request's headers, and the body. Every value is quoted.
- A body goes into the configuration when it is UTF-8, has no NUL, does not start with `@` and is at most 1 MiB. Otherwise it goes into a temporary file (`openstation-curl-<pid>-<n>.body`), created with `create_new` and, on Unix, mode 0600 from the start. The file is removed when the request ends, on every path (a `Drop` guard declared before the process).
- `globoff`: curl's manual, option `-g`/`--globoff`: "you can specify URLs that contain the letters {}[] without having curl itself interpret them" (`curl --help all`: "Disable URL globbing with {} and []"). Without it an address such as `...?filter[a]=1` failed with exit code 3, "bad range" (seen against System32's curl.exe). With it curl sends the path and query as written. WinHTTP sends the same address with `{}[]` percent-escaped (`%7B`, `%5B`, ...; its default escaping, seen in `brackets_and_braces_reach_the_server_unchanged`), so the two transports agree on the resource up to those escapes.
- A line break or NUL in the address, the method or a header is refused before anything starts (no header injection).
- The network guard: `netguard::check(req.purpose, Connect{host, port})` before any file or process; `curl --version` checks `Purpose::Spawn`.
- The process: the readers of standard output and standard error start first, then a writer thread feeds the configuration. The caller's thread looks at Stop every 100 ms. A guard kills and waits for curl whenever it is dropped before curl was seen to end: Stop, a sink that wants no more, an error, a panic.
- The head of the answer is found and read by `codec::http1::{head_end, parse_head}` with `Rules::Strict`; 1xx blocks are dropped. The status line is read in `curl.rs`, because curl prints an HTTP/2 answer's status line as `HTTP/2 200`, which is no HTTP/1.x status line. **codec::http1's table needs no new row:** curl's head lines are read by the strict rules as they stand. `codec` was not edited (ENG-2d is editing that module).
- The end: exit 0 with a head gives the head. Exits 6, 7, 28 and 60 become `HttpError::Unreachable` with `NoName`, `NoConnection`, `TimedOut` and `Certificate`. Any other exit gives curl's `curl: (N) ...` line without its prefix, passed through `secrets::Redactor::scrub`. Exit 2 adds the curl version. A missing curl gives `HttpError::Unsupported("curl was not found: install curl to reach AI providers (on Ubuntu: sudo apt install curl)")`.
- **Why `auth::process::run` did not fit** (README lead note L8): it closes the program's standard input, hands the output back only after the program ends, and asks the guard about `TokenHelper`. curl needs its configuration on standard input, its output read while it runs (streamed answers), Stop at any moment, and the guard asked about the request's own purpose. So `curl.rs` has its own start: exactly one `Command::new`, shared by requests and `--version`, guarded as above. It is listed in `crates/openstation-app/tests/network_sites.rs` with two rows (`request`, `Spawn`).
- `http::Unavailable` stays as a transport that sends nothing (tests use it). Its text is now "no HTTPS transport here: this request was not sent".

### Assumptions (each marked `// ASSUMPTION:` in the code, unless said otherwise)

- **Inline bodies at most 1 MiB** (`curl::INLINE_LIMIT`): curl documents a 10 MB line limit only since 8.2.0 and none before (brief A-X3).
- **`curl --version` may take 10 s** (`VERSION_LIMIT`); after that curl counts as missing. OpenStation's choice.
- **Without `%SystemRoot%`** on Windows, `curl.exe` is looked for through PATH (`default_program`). Never seen on a working Windows.
- **An empty header value is written `Name;`**: curl's manual, option `-H`: "If you send the custom header with no-value then its header must be terminated with a semicolon, such as -H "X-Custom-Header;" to send "X-Custom-Header:"." This is the curl manpage (the same source as Fact 11), but the brief did not quote this sentence.
- **HTTP/2 and HTTP/3 status lines** (brief A-X4, marked above `HeadParser`): the parser takes any `HTTP/<version> <code>`, so the exact form curl prints does not matter. Not seen here: the local servers speak HTTP/1.1.
- No code comment for these, recorded here:
  - **Time-outs are late through curl.** curl's speed check measures over its last few seconds. Measured on the development PC with `timeout_ms = 1000`: a server that never answers ended after 7.1 to 8.1 s; a stream that fell silent after its head ended after about 3.0 to 3.1 s. WinHTTP ended both after about 4 s. The tests accept up to 15 s and 10 s. With the default of 300 s this is about 2 % late.
  - **An empty POST** sends no `data-binary` line (as the brief says), so curl sends no `Content-Length: 0`; WinHTTP does. No OpenStation request posts an empty body today.
  - **The body file on Windows** gets no ACL of its own. It lies in the per-user temporary folder, whose default ACL is the user's. On Unix it is 0600 from creation.
  - **Trailers.** curl with `include` might print trailer fields after a chunked body. Provider streams send none; not handled.
  - **Through a proxy**, a refused connection (exit 7) names the target host, not the proxy.

### Test-server fix (worth one line in decisions.md, package REL-c2)

The local test servers of `tests/http_local.rs` closed the socket right after writing the answer. On Windows this can reset the connection before the client has read the end. WinHTTP then reports `Reach::Reset`: 1 of 13 runs of `large_body_reaches_the_server`, and once in `encoded_path_reaches_the_server_unchanged` (a test from before this package). The servers now shut down their sending side and wait for the client to close (`close_after_answer`, at most 5 s). After the change: 37 runs of the file, 0 failures.

## Progress

**Done (REL-c2).**
- `crates/ai-core/src/curl.rs`: the transport as above, compiled on every system.
- `http.rs`: `system()` picks `Curl` off Windows; module docs and `Unavailable` updated. `lib.rs`: `pub mod curl`.
- `tests/winhttp_local.rs` renamed with `git mv` to `tests/http_local.rs` (git shows it as a rename). Every existing test now runs for each transport through `each(..)`: WinHTTP on Windows, and curl wherever it is found (on Windows it must be found).
- New tests: `stop_ends_a_silent_stream_quickly` (curl only), `large_body_reaches_the_server`, `non_ascii_body_arrives_exactly`, `brackets_and_braces_reach_the_server_unchanged` (added after review: without `globoff` its curl case failed with `Io("(3) bad range in position 47:")`). The brief's `closed_port_is_no_connection` is the existing `refused_port_is_no_connection` (M8-2a6a), kept under its name and now run on both transports.
- `tests/curl_guard_off.rs`: `refused_request_starts_no_curl`, one test in its own process. With the assistant off, the request is refused, one denied `AiProvider` attempt is recorded, nothing for `Spawn`, and no body file is written.
- `tests/net_denied.rs`: the system transport is now checked on every system, not only on Windows.
- `tests/oauth_flows.rs`: `auth_code_through_system_transport` runs on every system, and on Windows through curl as well.
- `crates/openstation-app/tests/network_sites.rs`: rows for `ai-core/src/curl.rs` (`Command::new`, purposes `request` and `Spawn`).
- `e2e/scenarios/SC-M8-02-assistant.md`: the test file's new name and what it covers.

**Unit tests in `curl.rs`:** `config_quotes_escapes_and_refuses_line_breaks`, `config_has_no_secret_outside_stdin`, `config_uses_include_not_dump_header`, `config_local_skips_proxy`, `config_speed_time_follows_timeout`, `inline_body_rules`, `a_body_file_is_private_and_removed` (0600 asserted on Unix), `big_bodies_go_to_a_private_file` (real curl; the file is gone after an answer, an error and Stop), `no_curl_is_left_running` (real curl; after Stop, after a sink that refuses, after an error and after an answer, the started curl's process id is no longer running: checked with `tasklist` on Windows, `kill -0` on Unix), `head_parser_skips_1xx_and_reads_http2_and_http11`, `head_parser_waits_for_split_crlf`, `curl_exit_codes_map_to_reach`, `curl_error_line_becomes_io_error`, `missing_curl_is_unsupported`, `the_program_is_the_systems_own`, `version_is_the_first_line_and_asked_once`.

**Shown to fail:** with the kill in the process guard switched off, `no_curl_is_left_running` failed with "stop: curl 19780 still runs" (that curl ended by itself afterwards; none was left running). With the body file's removal pointed at another name, `a_body_file_is_private_and_removed`, `big_bodies_go_to_a_private_file` and `missing_curl_is_unsupported` failed (the four files that run left behind were deleted). Both changes were put back.

**Stubbed:** nothing.

**[UNVERIFIED]**
- curl on Linux and macOS has not run: only `cargo clippy` for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` (clean, below). The CI run on ubuntu-latest and macos-latest is the first real run. The ubuntu runner needs curl, which REL-c6 installs; the GitHub image is expected to have it already.
- The 0600 assertion and `kill -0` run only on Unix, so in CI.
- Apple's curl (LibreSSL) and an HTTP/2 answer through curl; proxies through curl; a real provider through curl (`https_reaches_a_provider_when_asked` stays behind `OPENSTATION_TEST_NETWORK=1`, not set in this lane).
- A temporary folder whose path is not ASCII, on Windows.
- `crates/openstation-app/tests/network_sites.rs` was not run as the app's test: this lane does not build the app. The unchanged file was compiled as the only test of a scratch crate, against a copy of every crate's `src/`: `every_network_site_is_guarded ... ok`, 3 passed. Without the curl rows it fails with `"ai-core/src/curl.rs:143: Command::new is not a listed site: ..."`. The lead runs the real test.
- The app was not built: `http::system()` keeps its signature. The only public item whose behaviour changed is `http::Unavailable`'s error text; no app source quotes it.

**How to run** (in the repository; Windows):

```
cargo test -p ai-core --offline --target x86_64-pc-windows-msvc
cargo test -p ai-core --offline --target x86_64-pc-windows-msvc --test http_local -- --nocapture
```

Real result lines of this package's run after the review fixes (2026-12-24):
- `curl --version` first line: `curl 8.23.0 (Windows) libcurl/8.23.0 Schannel zlib/1.3.2 WinIDN WinLDAP`
- lib (with the 16 `curl::tests`): `test result: ok. 309 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.38s`
- `tests/curl_guard_off.rs`: `test result: ok. 1 passed; 0 failed; ...`
- `tests/http_local.rs` (WinHTTP and System32's curl.exe; the output shows `transport: WinHTTP` and `transport: curl` for each test): `test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 11.12s`, with `curl: Stop answered after 34.6519ms`, `curl: a silent server timed out after 7.0781905s`, `curl: a silent stream timed out after 3.0461485s`, `WinHTTP: a silent server timed out after 4.0132301s`, `curl: GET /v1/x{resource}/y?filter[a]=1&r=[1-3]&s={b,c} HTTP/1.1`, `WinHTTP: GET /v1/x%7Bresource%7D/y?filter%5Ba%5D=1&r=%5B1-3%5D&s=%7Bb,c%7D HTTP/1.1`
- `tests/net_denied.rs`: `1 passed`; `tests/oauth_flows.rs`: `27 passed`; `tests/oauth_tokens.rs`: `14 passed`; `tests/parallel_calls.rs`: `8 passed`; `tests/sigv4_vectors.rs`: `2 passed`; all `0 failed`.
- `cargo clippy -p ai-core --all-targets --offline --target <t> -- -D warnings`: `Finished` with no warning for `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` (exit 0 each).
- `cargo fmt --all --check`: exit 0.

## Boxes

none (the brief: REL-c "closes no box by itself").

## Roadmap rows

Row 51 (the built-in assistant, SC-M8-02), last clause of its status column. Replace "macOS/Linux have no HTTPS transport yet" with:

> macOS/Linux: HTTPS through the system's `curl` program (`ai_core::curl`), tested on Windows against System32's curl.exe (`crates/ai-core/tests/http_local.rs`, both transports; REL-c2); on Linux and macOS [UNVERIFIED] until CI runs it

For docs/milestones/m8-ai.md:
- §9, line 241, replace the line with: "**HTTPS on macOS/Linux**: the system's `curl` program, driven with `curl -q -K -` and its options on standard input (ADR-013 addendum, decision D8, package REL-c2). No TLS crate is added; `ureq` + `rustls` were dropped because they cannot be built or checked without a C compiler."
- line 318, replace with: "**macOS/Linux**: the HTTPS transport (curl) is built and tested on Windows against curl.exe; on macOS and Linux it is [UNVERIFIED] until CI runs it. The secret store there is still to come (REL-c3)."
