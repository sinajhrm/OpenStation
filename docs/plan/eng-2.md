# One home for the shared primitives (`codec`) — brief

**Packages:** ENG-2a, ENG-2b, ENG-2c · **Closes:** nothing by itself; it carries out decision D11 in [README.md](README.md), approved by the user on 2026-12-23 · **Written:** 2026-12-23 by the lead, from the code as it stood at commit b9e9d72

## What exists

Decision D11 let each package write the primitive it needed as a small private module, marked `// Shared-primitive candidate: see docs/completion-plan.md (codec)`, until one crate takes them over. The copies today:

| Primitive | Where | Notes |
|---|---|---|
| SHA-256 | `ai-core/src/crypto.rs` (`sha256`), `controller-comms/src/hash.rs` (`sha256`), `mcp/src/sign.rs` (`pub fn sha256`) | three copies |
| HMAC-SHA-256 | `ai-core/src/crypto.rs` (`hmac_sha256`), `mcp/src/sign.rs` (`pub fn hmac_sha256`) | two copies |
| SHA-1 | `ai-core/src/crypto.rs` (`sha1`), `controller-comms/src/hash.rs` (`sha1`) | two copies |
| MD5 | `controller-comms/src/hash.rs` (`md5`) | digest sign-in of RWS 6 only; never for anything new |
| CRC-32 | `ai-core/src/crypto.rs` (`crc32`), `openstation-app/src/shot.rs` (`crc32`, over an iterator) | two copies |
| Adler-32 | `openstation-app/src/shot.rs` (`adler32`) | the PNG writer |
| Hex (lowercase) | `ai-core/src/crypto.rs` (`hex`), `controller-comms/src/hash.rs` (`hex`), a test helper in `mcp/src/sign.rs` | three copies |
| Base64, standard | `ai-core/src/crypto.rs` (`b64_encode`, `b64_decode`), `controller-comms/src/hash.rs` (`base64_encode`, `base64_decode`), a test helper in `station-model/src/import.rs` | three copies |
| Base64, URL-safe without padding | `ai-core/src/crypto.rs` (`b64url_encode`, `b64url_decode`) | one copy |
| HTTP/1.1 head and body reading | `ai-core/src/oauth/http1.rs` (the loopback listener and the mock authorization server: `head_end`, `Head`, `parse_head`, `read_head`, `read_body`, `response`), `controller-comms/src/http.rs` from `read_head` to `read_response` (the RWS transport and its mock: `Limits`, `Framing`, `plan`, `read_chunked`, `chunk_size`) | two readers of different shape |

`ai-core/src/oauth/rsa.rs` also carries the marker. It stays where it is (see Decisions).

Every copy is pinned by published vectors in its own test module (RFC 1321, RFC 3174, FIPS 180-4, RFC 4231, RFC 4648, the CRC-32 check value `0xCBF43926`, Adler-32 `0x091E01DE` for `"123456789"`).

## What is missing

The crate `codec`, and the three crates and the app using it in place of their copies.

## Decisions

1. **`crates/codec`: no dependencies, `publish = false`, std only, no `unsafe`.** Modules and names:
   - `codec::hash`: `sha256(&[u8]) -> [u8; 32]`, `sha1(&[u8]) -> [u8; 20]`, `md5(&[u8]) -> [u8; 16]`, `hmac_sha256(key, data) -> [u8; 32]`. One-shot functions, as every caller uses them today. A streaming type is added by the first package that needs one, not here.
   - `codec::checksum`: `crc32(&[u8]) -> u32`, `crc32_iter(impl IntoIterator<Item = u8>) -> u32` (the PNG writer hashes a chain of two slices), `adler32(&[u8]) -> u32`.
   - `codec::hex`: `encode(&[u8]) -> String` (lowercase). A `decode` only if a caller in the tree needs one.
   - `codec::base64`: `encode`, `decode` (standard alphabet, padded), `encode_url`, `decode_url` (URL-safe alphabet, no padding).
   - `codec::http1` (ENG-2b): see below.
   - Module docs say what each is for and what it must not be used for: MD5 and SHA-1 exist for protocols that name them (RWS 6 digest sign-in, the WebSocket handshake), never for a new design; nothing here is constant-time, so no secret-dependent comparison is done with these functions' outputs through `==` in new code without a note (the existing callers and what they compare are listed in the package notes).
2. **The crates keep their door modules.** `ai-core/src/crypto.rs` and `controller-comms/src/hash.rs` stay as crate-private modules that re-export from `codec` under the names their callers use today (`pub(crate) use codec::base64::encode as b64_encode;` and so on). Call sites do not change. Reasons: other packages are being written against `crate::crypto::…` and `crate::hash::…` at the same time, and a door module is one line to read. `mcp::sign` keeps its two public functions as thin wrappers (the app may call them); `seal` and `open` use `codec` inside.
3. **Where two copies accept different input, say so before choosing.** The package first lists, per primitive, every difference between the copies (for example what `b64_decode` and `base64_decode` do with white space, missing padding, or bits left over in the last character). The stricter behaviour becomes `codec`'s only if every existing test of every caller still passes unchanged; otherwise `codec` gets two named functions and the notes say which caller uses which and why.
4. **Tests move with the code and none is lost.** `codec`'s test modules hold the union of the vectors of all copies. Each door module keeps the protocol-level tests that are not about the primitive itself (for example `ws_accept_rfc6455_sample`) and gains nothing new. A count of test functions before and after goes into the notes.
5. **RSA stays in `ai-core`.** `oauth/rsa.rs` has one user (the ID-token signature check), is not in D11's list, and must never meet a private key; it is not a general primitive. Its marker comment is removed.
6. **One HTTP/1.1 reader (ENG-2b).** `codec::http1` takes the RWS transport's reader as its base, because it is the stricter one (limits on every length, the framing rules, chunked bodies): `Limits`, `Head` (start line and fields, case-insensitive lookup), a start line read as either a request line or a status line, `read_head`, the framing decision, `read_body`, `read_chunked`, and a response writer for the two mock servers and the loopback listener. Errors are a small enum of what was wrong with the bytes; each crate maps it to its own error type (`Broken`, `OAuthError`), so every message a user can see today stays word for word. The page helpers of the loopback listener (`html_escape`, `page`) are not HTTP parsing and stay in `ai-core`.
   - This package is behaviour-preserving. Proof: every existing test of `ai-core` (`oauth::http1`, `oauth::loopback`, `oauth::mock`, `tests/oauth_flows.rs`) and of `controller-comms` (`http`, `mock`, `tests/rws6_mock.rs`) passes without a change to its assertions. A test whose assertion had to change is listed in the notes with the reason, and the lead decides.
7. **No behaviour visible to a user changes in any of the three packages.** No engine command, no UI, no scenario file: these are internal. Each package's notes carry the changelog line ("internal"), the crate-map row for `docs/architecture.md`, and (ENG-2a) the ADR text: why one crate, what it holds, what it refuses to hold.

## Packages

### ENG-2a — the crate and the hashes, checksums, hex and Base64 (M; small crates only)

- **Depends on:** M8-3a6 and M8-5b3b (the last packages that added to `ai-core/src/crypto.rs` and `mcp`), M6-a1b (`controller-comms/src/hash.rs`).
- **Files:** new `crates/codec/{Cargo.toml, src/lib.rs, src/hash.rs, src/checksum.rs, src/hex.rs, src/base64.rs}`; `ai-core/Cargo.toml` and `src/crypto.rs`; `controller-comms/Cargo.toml` and `src/hash.rs`; `mcp/Cargo.toml` and `src/sign.rs`. The workspace picks the crate up through `members = ["crates/*"]`.
- **Steps:** write the difference list of Decision 3 first; build `codec` with the union of the vectors; turn the two door modules into re-exports and `mcp::sign` into wrappers; remove the marker comments that are settled; run the tests of `codec`, `ai-core`, `controller-comms`, `mcp` and of the small crates that depend on them.
- **Tests (in `codec`):** the published vectors named above per primitive; SHA-256 and SHA-1 at the block edges (55, 56, 63, 64, 65, 119, 120 bytes); HMAC with a key longer than a block; CRC-32 of the empty input and the check value; `crc32_iter` equal to `crc32` over the same bytes split at every position of a short input; Base64 round trips for every length 0..=64 and every refusal the copies make today.
- **Not in this package:** `adler32`'s move and the app's use of `codec` (ENG-2c); HTTP reading (ENG-2b).

### ENG-2b — one HTTP/1.1 reader (M; small crates only)

- **Depends on:** ENG-2a; M6-b2 (the last package of the RWS chain that touches `controller-comms/src/http.rs` and the mock before the OmniCore work); M8-3a3 (the last one that touched the mock authorization server).
- **Files:** `crates/codec/src/http1.rs`; `ai-core/src/oauth/{http1.rs, loopback.rs, mock.rs}`; `controller-comms/src/{http.rs, mock.rs}` (and `mock/*.rs` if M6-b2 split it).
- **Steps:** Decision 6. Start by writing down, side by side, what each reader accepts and refuses today (line endings, field-name characters, obsolete line folding, duplicate `Content-Length`, `Transfer-Encoding` with `Content-Length`, chunk extensions, trailers, the limits) and which message each refusal gives; that table goes into the notes and decides the enum of errors.
- **Tests (in `codec`):** one per row of that table, plus a head split at every byte position across two reads, a chunked body with a chunk-size line split across reads, and each limit at its boundary (accepted at the limit, refused one byte over).

### ENG-2c — the app and station-model use `codec` (S; builds the app)

- **Depends on:** ENG-2a.
- **Files:** `openstation-app/Cargo.toml`, `openstation-app/src/shot.rs` (the PNG writer's `crc32` and `adler32`; ENG-2a already put `adler32` into `codec::checksum`), `station-model/Cargo.toml` (dev-dependency) and the Base64 test helper in `station-model/src/import.rs`; the two copies ENG-2a found outside its files: `mcp/src/b64.rs` (keep what `sign::open` accepts today: use `codec::base64::decode_lenient` or keep a named lenient path, and say which) and `backup/src/sha256.rs`; any other private copy found by a search for the function names in the table above.
- **Tests:** the PNG writer's existing tests pass unchanged (they pin the bytes of a written file).
- **Docs:** a search result in the notes showing that no private copy of a `codec` primitive is left in the workspace.

### ENG-2d — the MCP server's HTTP/1.1 reader moves to `codec::http1` (S; small crates only; added by the lead 2026-12-24)

- **Why:** ENG-2b found a third HTTP/1.1 reader in `crates/mcp/src/http.rs` (`read_request`, `HttpResponse::write_to`, a table of reason phrases), and ENG-2c left it in place: moving it needs its own row in `codec::http1`'s table of what each reader accepts and refuses, which was not in ENG-2c's list (decisions.md, ENG-2c, decision 7). It is the last private copy of something `codec` has (decision D11).
- **Depends on:** ENG-2b, ENG-2c; M8-3c1 (the network guard puts its check in front of the MCP server's listener in the same file; this package comes after it, never beside it).
- **Steps:** (1) Write down what `mcp/src/http.rs` accepts and refuses today, in the columns of ENG-2b's table (line endings, field-name characters, obsolete line folding, duplicate `Content-Length`, `Transfer-Encoding` with `Content-Length`, chunked bodies, the limits on the head and the body, what each refusal answers with); that row goes into the notes and into `codec::http1`'s module comment. (2) If one of the existing rule sets (`Strict`, `Loose`) reads exactly as it does, use it; if not, either add a third rule set with its tests in `codec`, or change the MCP server to the stricter existing one and list in the notes every request that was accepted before and is refused now, with the reason that a local MCP client cannot send it. A request the MCP specification's Streamable HTTP transport allows must still be accepted: quote the specification's sentence for each such case, as the brief of the MCP server did. (3) The response writer and the reason phrases move only if `codec::http1` already writes responses for another crate; otherwise they stay and the notes say so.
- **Must not change:** every answer the MCP server gives to a request it accepts today, byte for byte (the tests of `crates/mcp` that speak HTTP to the server pass unchanged), and its limits.
- **Tests:** in `codec`, one per cell of the new row, as ENG-2b's; in `mcp`, the existing HTTP tests unchanged, plus one request for each case the table marks as newly refused, if any.
- **Files:** `crates/codec/src/http1.rs`, `crates/mcp/src/http.rs`, `crates/mcp/Cargo.toml` if the edge to `codec` is not there yet.
- **Docs:** the notes carry the row and a search result showing that no HTTP/1.1 reader outside `codec` is left in the workspace (tests and mocks that use `codec::http1` count as users, not copies).

### ENG-2e — the shared part of the golden-file helper moves to `fuzzkit::golden` (S; small crates only; added by the lead 2026-12-24)

- **Why:** the app's own golden traces (the `.trace` files of M4-a3a and M4-b2, the north-star's `run.log` and `report.json`) are logs of the same engine and need the same two holds: exact on the machine that wrote the files, in a debug build, and close everywhere else (lead note L28). The helper that does this is a test module of `virtual-controller` (`tests/common/golden.rs`), out of the app's reach, and a second copy in the app would be a second set of tolerances. The north-star brief gave the move to M4-d1b as its first step (its paragraph "Golden files across machines", point 5); M4-b2 needs it earlier, for a trace that holds a move. This is a shared test primitive, not one of `codec`'s; it is listed here because this brief is where shared primitives are tracked.
- **Depends on:** M3-c11 and M4-c7 (the last packages that changed the helper or the tests around it). It is built beside M4-c4, which adds tests that use the helper and does not edit it: every name the virtual controller's tests use today therefore stays reachable under `common::golden`.
- **Steps:** (1) New `crates/fuzzkit/src/golden.rs` holds what does not know the virtual controller's report: the fingerprint of the floating-point library, the machine record (read and written at a path the caller gives), which hold applies (`Hold`, `decide_hold`, `may_bless`, the environment variables), the exact difference, the close comparison with its tolerances, trace headers and its rule for rounded numbers, the deviation line and file, and `compare_or_bless` / `compare`. There is one record for the whole workspace: `crates/virtual-controller/tests/golden/machine.txt` stays where it is, and one function of `fuzzkit::golden` gives its path to any crate of the workspace, so the app's golden files are held by the same record. (2) `crates/virtual-controller/tests/common/golden.rs` keeps what knows `RunReport` (`report_text`, `assert_same_report`, `check_unit_run`, the list of runs made and its checks) and re-exports the rest (`pub use fuzzkit::golden::...`), so the `#[path]` include in `exec.rs`, the files under `tests/` and `tests/golden_rules.rs` compile unchanged. `virtual-controller` gains `fuzzkit` under `[dev-dependencies]` only (lead note L20). (3) The module comment (the two holds, blessing, moving the files to another machine) moves with the code; the virtual controller's file keeps a short comment that points to it. (4) The rule for rounded numbers knows the engine's printed formats; it moves as it is, and its comment says whose formats they are. `tests/golden_rules.rs` stays in `virtual-controller`: its scan reads that crate's sources.
- **Must not change:** what any golden test checks. Every golden file passes in the exact hold on the development PC with nothing blessed, the optimized build passes in the close hold with the same widest deviation as before, the tests of `tests/golden_rules.rs` pass unchanged, and a mutation that widens a tolerance or skips the blessing guard still fails the same tests (shown in the notes).
- **Not here:** the record-by-record comparison of a canonical log (M4-d1b adds it to `fuzzkit::golden`), and any golden file of the app.
- **Tests:** unit tests in `fuzzkit` only for what `golden_rules.rs` cannot reach (the record's path, a folder given by the caller); everything else is covered by the existing tests, which is the point.
- **Files:** `crates/fuzzkit/src/golden.rs`, `crates/fuzzkit/src/lib.rs`, `crates/virtual-controller/tests/common/golden.rs`, `crates/virtual-controller/Cargo.toml`, `Cargo.lock`.
- **Docs:** decisions.md (where the helper lives, one record for the workspace), the golden-file bullets of testing.md point to `fuzzkit::golden`.

### ENG-2f — the scan of the engine's number formats cannot be fooled, and the close hold knows the TPWrite number (S; small crates only; added by the lead 2026-12-24)

- **Why:** a second reader went over `crates/virtual-controller/tests/golden_rules.rs` and `fuzzkit::golden` on 2026-12-24 (lead note L36) and found seven defects, each confirmed by another reader who reproduced it. None bites today; each would let a rounded number slip past the guard, or fail the close hold on another system although nothing is wrong.
- **Depends on:** ENG-2e.
- **The close hold (`crates/fuzzkit/src/golden.rs`):** (1) The number that ends a `TPWrite: ` line is printed by `fmt_rapid_num` to six significant digits with a precision worked out at run time, which no scan of `{:.N}` can see. `rounding_slack` gives that number one unit of its sixth digit. (2) In a printed line, a whole number on one side and a number with a point on the other are compared as numbers with that slack; today the pair counts as different text, although `fmt_num` and `fmt_rapid_num` print a whole value without a point and a value one last bit off it with one. Lines printed in full stay as they are. The module comment and the comment of `rounding_slack` say both.
- **The scan (`tests/golden_rules.rs`, `fixed_place_formats` and its test):** (3) a placeholder's opening brace is the last one before its closing brace (a code brace earlier on the line gave a wrong text before it, and a known format was reported as unknown); (4) a precision the scan cannot read (`{:.2e}`, `{:.2?}`, `{:.*}`, `{:.p$}`, a width taken from an argument, a placeholder split over two lines) is reported as unknown, not dropped; (5) comment lines are not code; (6) what the test accepts as known is narrowed to what `rounding_slack` really gives slack to: the three formats that print a whole value or get their unit on a later line are named by file and by the text of their line; (7) the test fails when the scan would skip engine code: an entry of `src` that is not a `.rs` file, code in the first column after the scan's stop that is not directly under `#[cfg(test)]`, and a `#[cfg(` line that mentions `test` without being exactly `#[cfg(test)]`.
- **Must not change:** the 47 formats the scan finds today, none of them unknown; every golden file in the exact hold with nothing blessed; the optimized build's widest deviation; every assertion `golden_rules.rs` makes today.
- **Tests:** `a_tpwrite_number_at_a_rounding_edge_agrees` (`123456` against `123457`, `2` against `2.00001` and `99999.9` against `100000` agree; `123456` against `123458` and `0.5` against `0.6` differ), and one test for each defect of the scan that gives the scan the offending source as text (the scan gains a way to read a folder the test names), so that no scratch file is ever put into `src`.
- **Files:** `crates/fuzzkit/src/golden.rs`, `crates/virtual-controller/tests/golden_rules.rs`.

## Order and care

ENG-2a can run beside the RWS and sign-in packages because of Decision 2 (no call site changes). ENG-2b waits for M6-b2. ENG-2c runs in an app lane whenever one is free. None of the three is on the path of an acceptance box; they keep later packages (SigV4, the token store, the OmniCore client, the extension host) from adding a fourth copy.
