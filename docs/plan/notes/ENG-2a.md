# ENG-2a - codec crate: hashes, checksums, hex and Base64 in one home

Package of `docs/plan/eng-2.md`, carrying out decision D11 (approved by the user on 2026-12-23). New crate `codec`; `ai-core`, `controller-comms` and `mcp` take their hashes and encodings from it through their existing door modules. No engine command, no window, no scenario: internal only.

## Changelog

Internal. A new standard-library-only crate `codec` holds SHA-256, HMAC-SHA-256, SHA-1, MD5, CRC-32, Adler-32, hex and Base64 (standard and URL-safe), pinned by the published test vectors. `ai-core`, `controller-comms` and `mcp` use it in place of their own copies; nothing a user sees changes.

## User guide

Nothing user-facing.

## Decisions and assumptions

### Difference list (Decision 3), worked out from the copies before the code

Each primitive, every copy, what each accepts and returns. "Same" means the same output for every input (the hashes and encoders are total functions; the only inputs where copies could differ are the decoders').

| Primitive | Copies | Differences |
|---|---|---|
| SHA-256 | `ai-core/src/crypto.rs`, `controller-comms/src/hash.rs`, `mcp/src/sign.rs` | None in output. `ai-core` and `mcp` copy the whole message into a padded buffer; `controller-comms` pads only the last one or two blocks (no copy of the message). All three compute the bit length as `len * 8` wrapping. `codec` takes the `controller-comms` form. |
| HMAC-SHA-256 | `ai-core`, `mcp` | None: the same code, word for word (key over 64 bytes hashed first). |
| SHA-1 | `ai-core`, `controller-comms` | None in output (whole-message buffer vs last-blocks padding, as for SHA-256). |
| MD5 | `controller-comms` | One copy. |
| CRC-32 | `ai-core` (table, over a slice); the app's `shot.rs` (bit at a time, over an iterator) is ENG-2c's | None in output; `codec` has `crc32(&[u8])` and `crc32_iter(impl IntoIterator<Item = u8>)` for the app's chained input, and a test pins the table against the bit-at-a-time rule. |
| Hex | `ai-core`, `controller-comms`, the test helper of `mcp/src/sign.rs` (`format!("{x:02x}")`) | None: lowercase, two digits a byte. |
| Base64 encode (standard, padded) | `ai-core` `b64_encode`, `controller-comms` `base64_encode` | None. |
| Base64 decode (standard) | `ai-core` `b64_decode`, `controller-comms` `base64_decode` | **Two differences.** (1) Padding: `controller-comms` requires the text length to be a multiple of four (padding present); `ai-core` accepts the padding left out (`Zg`, `Zm9`), and when it is present it must fill the last group. (2) Unused bits of the last character: `controller-comms` refuses them when they are not zero (`Zh==`, `Zm9=`); `ai-core` ignores them. Both refuse white space and every other character outside the alphabet, more than two `=`, `=` in the middle, and a lone character in the last group. |
| Base64url encode (no padding) | `ai-core` `b64url_encode` | One copy. |
| Base64url decode | `ai-core` `b64url_decode` | One copy: the `ai-core` standard decoder's rules with the URL-safe alphabet (the right padding is accepted, not required). |

Choice for the standard decoder: the stricter `controller-comms` behaviour could not become the only one, because `ai-core`'s own test `base64_round_trip_and_rfc4648_vectors` decodes text without its padding. So `codec::base64` has two functions:

- `decode`: strict (the `controller-comms` rules). Used by `controller-comms` as `hash::base64_decode` (the mock's WebSocket key check, Basic sign-in, the handshake test).
- `decode_lenient`: the `ai-core` rules. Used by `ai-core` as `crypto::b64_decode` (today only the test of the published event-stream message; the callers that land with the next sign-in packages read identity-provider and AWS answers).

`decode_url` keeps the `ai-core` base64url rules (one copy, nothing to choose). The tests `decode_refuses_what_decode_lenient_forgives` and `standard_decoders_refuse_what_is_not_base64` pin each difference input by input.

### Copies outside this package's files (found by a search for the tables' constants)

Left alone because the lead note limits this package to the files the brief lists; for ENG-2c or a later package:

- `mcp/src/b64.rs` (`encode`, `decode`): a third standard Base64 copy, used by `mcp::sign::seal` / `open` and the MCP transports. Its decoder is laxer than both above: it strips any number of trailing `=` (`Zg===` reads as `f`), accepts a lone character (`Z` reads as no bytes) and padding that does not fill the group (`Zg=`). `seal` and `open` keep calling it, so what `open` accepts is unchanged; moving it means a third named decoder or a decision that the strict one is enough for every MCP caller.
- `backup/src/sha256.rs` (`digest`, `hex_digest`, public): a fourth SHA-256 copy (the `controller-comms` copy's comment names it as its source).
- `openstation-app/src/shot.rs` (`crc32`, `adler32`) and the Base64 test helper in `station-model/src/import.rs`: ENG-2c, as the brief says.
- `ai-core/src/oauth/rsa.rs` still carries the line `// Shared-primitive candidate: see docs/completion-plan.md (codec)`. Decision 5 says to remove it, but the lead note limits this package to `ai-core/Cargo.toml` and `src/crypto.rs` in `ai-core`; the integrator (or the next package in that file) deletes that one line.

### Deviations from the brief

1. **`ai-core/src/crypto.rs` keeps one-line functions, not `pub(crate) use` re-exports** (Decision 2 shows a `use`). `ai-core/src/lib.rs` (not this package's file) puts `#[cfg_attr(not(test), expect(dead_code, ...))]` on `mod crypto` until the next sign-in packages call the remaining names. Unused `use` re-exports raise `unused_imports`, not `dead_code`, so the expectation would go unfulfilled and clippy with `-D warnings` would fail. Functions keep the dead-code warnings the attribute waits for, and call sites still do not change. The module has `#![cfg_attr(test, allow(dead_code, reason = ...))]` because its test build no longer calls `hmac_sha256` and `b64_encode` (their tests moved to `codec`). When `lib.rs`'s attribute goes, the functions may become `use` lines. `controller-comms/src/hash.rs` has no such attribute and uses `pub(crate) use` as the brief says.
2. **`adler32` is in `codec::checksum` already** (Decision 1 lists it there; the brief's ENG-2c says "if ENG-2a did not already carry it"). The app's copy is not touched; ENG-2c only switches the app over.
3. **Protocol-level tests stay in the doors** (Decision 4): `ai-core` keeps `crc32_matches_the_published_event_stream_message` (the CRCs of AWS's printed event-stream message) and the SHA-1 sign-in cache names, split out of the old `sha1_known_values` as `sha1_names_of_a_sign_in_cache`; `controller-comms` keeps `ws_accept_rfc6455_sample`; `mcp` keeps both of its tests (they test its public `sha256` / `hmac_sha256`, now wrappers, and `seal` / `open`).

### Test functions before and after (Decision 4)

| File | Before | After |
|---|---|---|
| `ai-core/src/crypto.rs` | 13 | 2 |
| `controller-comms/src/hash.rs` | 8 | 1 |
| `mcp/src/sign.rs` | 2 | 2 |
| `codec/src/*.rs` | - | 22 |
| Total | 23 | 27 |

Where each moved test went (every assertion kept): `sha256_fips_vectors`, `sha256_at_the_block_edges`, `hmac_sha256_rfc4231_vectors`, `sha1_at_the_block_edges`, `crc32_check_value`, `hex_is_two_lowercase_digits_a_byte`, `b64url_rfc4648_vectors`, `b64url_refuses_what_is_not_base64url` (ai-core) and `md5_rfc1321_vectors`, `md5_table_follows_the_sine_rule`, `padding_edges_give_distinct_digests`, `base64_rfc4648_vectors` (controller-comms) under the same names in `codec`; `sha256_abc` (controller-comms) in `codec::hash::sha256_fips_vectors`; `sha1_rfc3174_abc` (controller-comms) and the standards part of `sha1_known_values` (ai-core) in `sha1_rfc3174_vectors`; `base64_round_trip_and_rfc4648_vectors` and `b64url_round_trip_no_padding` (ai-core) in `base64_rfc4648_vectors` and `round_trips_at_every_length`; `base64_refuses_what_is_not_base64` (ai-core) and the refusals of `base64_roundtrip` (controller-comms) in `standard_decoders_refuse_what_is_not_base64` and `decode_refuses_what_decode_lenient_forgives`; the round trips of `base64_roundtrip` in `round_trips_at_every_length` and `round_trips_from_every_start_byte_up_to_64`. New in `codec`: `crc32_table_agrees_with_the_bitwise_rule`, `crc32_iter_equals_crc32_over_every_split`, `adler32_check_value`, `adler32_long_input_agrees_with_the_plain_rule`, `hex_equals_the_formatter_for_every_byte`, `round_trips_from_every_start_byte_up_to_64`.

### Existing callers that compare these functions' outputs (Decision 1's list)

Nothing in `codec` is constant-time. Today's comparisons:

- `mcp/src/sign.rs` `open`: compares the request state's MAC with an XOR fold over every byte (no early exit), the one comparison of a secret-derived value in shipped code. Unchanged.
- `controller-comms/src/mock/state.rs` (the digest check of the mock RWS server): `param("response") == want`. Test-only server on 127.0.0.1.
- `ai-core/src/oauth/mock.rs` (the mock authorization server): the PKCE challenge with `!=`. Test-only server.

### Entry for docs/decisions.md (ADR text)

> **ADR-0xx: `codec`, one crate for the shared primitives (D11).** Status: accepted 2026-12-23 (decision D11 approved by the user).
>
> *Context.* Until D11 was decided, each package that needed a hash or an encoding wrote it as a private module: SHA-256 three times, SHA-1, hex and Base64 two or three times, HMAC-SHA-256 twice, CRC-32 twice. Every later package (request signing, the token store, the OmniCore client, the extension host) would have added another copy, and the copies had already drifted in what their Base64 decoders accept.
>
> *Decision.* A workspace crate `crates/codec`: no dependencies, standard library only, no `unsafe`, `publish = false`. It holds `hash` (sha256, hmac_sha256, sha1, md5; one-shot), `checksum` (crc32, crc32_iter, adler32), `hex` (encode) and `base64` (encode, decode, decode_lenient, encode_url, decode_url); ENG-2b adds an HTTP/1.1 head and body reader. Every function is pinned by its standard's published vectors. Crates keep their private door modules (`ai-core::crypto`, `controller-comms::hash`) so call sites do not change; a package that needs one of these primitives takes it from `codec` and writes no new copy.
>
> *What it refuses to hold.* Anything with a key pair (RSA stays in `ai-core/src/oauth/rsa.rs`, its one user, which must never meet a private key), random numbers, streaming hash types until a caller needs one, and anything needing a third-party crate. MD5 and SHA-1 are there only for protocols that name them (RWS 6 digest sign-in, the WebSocket handshake, file names other programs build with SHA-1); nothing is constant-time, so new code does not compare secret-derived outputs with `==` without a note.
>
> *Consequences.* Two standard Base64 decoders exist on purpose (strict `decode` for the RWS client, `decode_lenient` for the sign-in code) because the replaced copies differed and their callers' tests rely on each behaviour; the difference list is in this package's notes. `mcp/src/b64.rs` and `backup/src/sha256.rs` are copies still to be moved (ENG-2c or later).

No `// ASSUMPTION:` was added: every constant and rule is the replaced code's, with the standards it already cited (RFC 1321, RFC 3174, FIPS 180-4, RFC 2104, RFC 4231, RFC 4648, RFC 7636, RFC 1950 for Adler-32). The block-edge reference values of SHA-1 and SHA-256 were computed with .NET by the packages that wrote the copies (the comments say so) and are checks of the code, not facts.

### Row for the crate map in docs/architecture.md

| `codec` | Shared primitives: SHA-256, HMAC-SHA-256, SHA-1, MD5 (protocols that name them only), CRC-32, Adler-32, hex, Base64 standard and URL-safe; zero-dependency, standard library only; used by ai-core, controller-comms and mcp through their door modules (D11) |

## Progress

Done:

- `crates/codec` with `hash`, `checksum`, `hex`, `base64` and 22 tests.
- `ai-core/src/crypto.rs` and `controller-comms/src/hash.rs` are doors to `codec` with the same names and signatures; `mcp::sign::{sha256, hmac_sha256}` are wrappers with the same signatures, and `seal` / `open` sign with `codec::hash::hmac_sha256`.
- The marker comment removed from `crypto.rs` and `hash.rs`.

Stubbed (left out, not faked):

- Decision 5's removal of the settled marker line in `ai-core/src/oauth/rsa.rs` (RSA stays in `ai-core`, so the marker is settled). The lead note keeps this package out of that file; the integrator, or the next package that edits it, deletes that one line. The markers in `ai-core/src/oauth/http1.rs` and `controller-comms/src/http.rs` are not settled: they belong to ENG-2b (the HTTP/1.1 reader).

[UNVERIFIED]: the app (`openstation-app`, the only other crate that depends on `ai-core` and `mcp`) was not built in this lane; no public item it can see changed (`mcp::sign`'s two functions keep their signatures, the doors are crate-private). macOS and Linux not compiled here (CI).

How to run (this lane, Windows, quoted from the run):

- `cargo test -p codec -p ai-core -p controller-comms -p mcp --offline --target x86_64-pc-windows-msvc`
  - codec: `test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.20s`
  - ai-core lib: `test result: ok. 109 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.37s`; `tests\oauth_flows.rs`: `27 passed`; `tests\parallel_calls.rs`: `8 passed`; `tests\winhttp_local.rs`: `3 passed`
  - controller-comms lib: `test result: ok. 99 passed; 0 failed; ...`; `tests\rws6_mock.rs`: `70 passed`
  - mcp lib: `test result: ok. 61 passed; 0 failed; ...`
- `cargo clippy -p codec -p ai-core -p controller-comms -p mcp --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: finished with no warnings.
- `cargo fmt --all --check`: clean.
- The tests can fail: with the strict decoder's leftover-bits check disabled and one MD5 message index changed on purpose, `decode_refuses_what_decode_lenient_forgives`, `md5_rfc1321_vectors` and `padding_edges_give_distinct_digests` failed (`test result: FAILED. 19 passed; 3 failed`); both changes were put back.

## Boxes

None (the brief: not on the path of an acceptance box).

## Roadmap rows

None.
