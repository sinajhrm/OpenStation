# ENG-2c: the app and station-model use `codec`

Brief: [../eng-2.md](../eng-2.md), section ENG-2c; lead note L25 in [../README.md](../README.md).

## Changelog

Internal: the PNG writer of the app, the transfer-package hashes of `backup`, the Base64 of `mcp` and the Base64 helpers in tests take their primitives from the shared `codec` crate; no file, digest or encoded text changes.

## User guide

Nothing user-facing.

## Decisions and assumptions

Entry for docs/decisions.md, under "Shared primitives", after ENG-2b:

#### The last private copies go to `codec` (ENG-2c)

Brief: plan/eng-2.md, section ENG-2c; lead note L25. No `// ASSUMPTION:` was added and no crate was added; `codec` is a workspace crate with no dependencies. Every digest, checksum and encoded text is byte for byte what it was (proof under 5).

1. **The app's PNG writer** (`openstation-app/src/shot.rs`) takes `codec::checksum::crc32_iter` (as `crc32`, the iterator form, because a chunk's CRC runs over its type and its data, two slices) and `codec::checksum::adler32`. Its own bit-at-a-time CRC-32 and its Adler-32 are gone. `openstation-app` gains the dependency `codec`.
2. **`backup::sha256` is a door module**, like `ai-core`'s `crypto.rs` (ENG-2a, decision 2 of the brief): `digest` is `codec::hash::sha256`, `hex_digest` is `codec::hex::encode` of it. Kept because `package.rs` (with what M7-a7 added), `tests/malformed.rs` and several briefs call `backup::sha256::hex_digest`. Its own SHA-256 is gone.
3. **`mcp::b64` is a door module with a named lenient path.** `encode` is `codec::base64::encode`. `decode` is built on `codec::base64::decode_lenient` and keeps exactly what the old reader accepted, which is more than `decode_lenient` accepts: any number of `=` at the end (`Zg=`, `Zg===` read as `f`) and a lone character in the last group (`Z` reads as nothing, `Zm9vY` as `foo`) once it is checked to be a base64 character. So `sign::open` (the signed request state) and the `=?base64?...?=` header values of the HTTP transport read as before. The brief allowed either `decode_lenient` or a named lenient path; `decode_lenient` alone would have refused those inputs (none of which any encoder writes), and the lead note asks that behaviour does not change. The module keeps no alphabet table: the only character rule of its own is "ASCII letter, digit, `+` or `/`" for the dropped lone character.
4. **The Base64 helpers in tests:** `station-model/src/import.rs` takes `codec::base64::encode` (station-model gains `codec` as a dev-dependency); `station-model/tests/malformed_inputs/mod.rs` holds its two embedded glTF buffers as written-out Base64 text, because that module is also built in the cargo-fuzz workspace (`crates/station-model/fuzz/`), which has no `codec` and whose lock file could not be updated or checked offline; the new test `gltf_seed_buffers_are_their_base64` checks each text against `codec::base64::encode` of its buffer, and the existing `fuzz_seed_folders_hold_the_harness_seeds` checks the seeds byte for byte. Two more copies the search found: the SHA-256 hex in `openstation-app/tests/licence_rule.rs` (`format!("{b:02x}")` per byte over `mcp::sign::sha256`) now uses `codec::hex::encode(&codec::hash::sha256(..))`; the hand-written base64url reader in `ai-core/tests/oauth_flows.rs` (`header_of`) now uses `codec::base64::decode_url`, which `codec`'s RFC 4648 tests pin, so the test still does not read the token through the sign-in code under test.
5. **Proof that nothing changed:**
   - PNG: before the change, the bytes of both writers were taken with the old code and pinned in the new test `shot::tests::written_bytes_are_pinned` (two whole files of 77 and 80 bytes, and the SHA-256 of three larger files: the stored writer at 200x90, the compressing writer at 320x200 and 200x90); it passed with the old checksums and passes with `codec`'s. The five existing tests of `shot.rs` pass unchanged. A deliberately broken chunk CRC (type left out) failed three of them, the two new ones included.
   - `mcp::b64::decode`: before the change, the old reader's answers to all 111 111 texts of up to five characters drawn from ten (letters with zero and non-zero low bits, `+`, `/`, `=`, `-`, a space, a non-ASCII letter) were folded into one SHA-256 and pinned in `decode_reads_every_short_text_as_it_always_did`. The first version of the new reader changed it (an `=` just before a lone last character, `AAA=A`, was read as padding); the fix restored the digest. A temporary comparison with the old code on 1 200 000 random texts of up to 42 characters found no difference (removed before the commit, so that no copy stays). Two named tests pin what it forgives and what it refuses.
   - SHA-256 of `backup`: the existing tests of `package.rs` pin manifest lines and hashes; they pass unchanged.
   - Base64 in station-model's tests: the seeds in `fuzz/seeds/` (written by the harness, compared byte for byte) are unchanged.
6. **Test functions before and after:** `backup/src/sha256.rs` 2 → 1 (the NIST vectors, the million-`a` vector and the block edges are in `codec::hash`'s tests; the door keeps the manifest form); `mcp/src/b64.rs` 1 → 4; `openstation-app/src/shot.rs` 5 → 7; `station-model/tests/malformed.rs` 37 → 38. No test was removed elsewhere.
7. **Left as it is: the HTTP/1.1 reader in `mcp/src/http.rs`** (`read_request`, `HttpResponse::write_to`, a `reason` table). ENG-2b found it, and the lead's note at ENG-2b's integration says ENG-2c takes it "with the copies of L25", its row to be added to `codec::http1`'s table before it moves; but the brief's ENG-2c section does not list it, and this package's lead note says to follow the brief and say where it leaves one. Moving it needs that row (a third rule set or proof that one of `Strict` / `Loose` reads exactly as it does), so it is a package of its own size; it is left for the lead to place.
8. **The search that shows no private copy is left** (run on the tree as committed, over `crates/**/*.rs`): the pattern `fn (sha256|sha1|md5|hmac\w*|crc32\w*|adler32|hex|hex_digest|digest|\w*base64\w*|\w*b64\w*)\b|ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef|(?i)edb8_?8320|65_?521|6a09_?e667|b'-' => 62` finds, outside `crates/codec/`: the one-line door functions in `ai-core/src/crypto.rs`, `backup/src/sha256.rs` and `mcp/src/sign.rs`; `controller-comms/src/digest.rs` (`Session::digest`, a constructor, and a test name); test names in `mcp/src/client/http.rs` and `station-model/tests/malformed.rs`; `openstation-app/src/look.rs` `hex` (a colour as `#rrggbb`, not a byte encoder); a doc comment in `ai-core/src/crypto.rs`; and an alphanumeric set for random names in `ai-core/src/eventstream.rs`'s tests. `mcp::b64::{encode, decode}` are the door of 3. Other `{:02x}` / `{:02X}` uses are percent-encoding, escapes in messages and colours, not hex encoding of bytes.

## Progress

Done: the four copies of lead note L25 and the two more the search found are gone; the app and station-model use `codec`; the PNG writer has a test that writes a screenshot file and reads it back (chunks and CRCs, zlib stream and Adler-32, scanlines, pixels) and a test that pins the written bytes.

Stubbed: nothing. Left on purpose: `mcp/src/http.rs`'s HTTP reader (decision 7).

[UNVERIFIED]: Linux and macOS (no math-library call is involved: every pinned value is integer arithmetic). The cargo-fuzz workspace (`crates/station-model/fuzz/`) builds `tests/malformed_inputs/mod.rs` into its five import targets with `#[path]`, and that module changed (the embedded glTF buffers became written-out Base64 text, new `pub` items, its encoder removed); that workspace was not built in this lane (it needs nightly cargo-fuzz; a plain `cargo check --offline --locked` of it on Windows stopped in `getrandom`, which wants `dlltool.exe`, before reaching the module). The nightly CI fuzz job is the check. The module uses only `std`, `glam` and `station_model`, which that workspace has, and it compiles unchanged inside station-model's `malformed` test.

How to run (this lane, Windows, `--offline --target x86_64-pc-windows-msvc`):
- `cargo test -p openstation-app -p mcp -p backup -p station-model -p ai-core -p codec`: every binary passed, among them `openstation_app` (lib) "test result: ok. 371 passed; 0 failed", `licence_rule` "test result: ok. 16 passed; 0 failed", `windows_imports` "test result: ok. 6 passed; 0 failed", `e2e_scenarios` "test result: ok. 39 passed; 0 failed", `mcp` "test result: ok. 64 passed; 0 failed", `backup` (lib) "test result: ok. 116 passed; 0 failed", `station-model` (lib) "test result: ok. 192 passed; 0 failed", station-model `malformed` "test result: ok. 38 passed; 0 failed", station-model `fuzz_files` "test result: ok. 6 passed; 0 failed", `ai-core` (lib) "test result: ok. 224 passed; 0 failed", `oauth_flows` "test result: ok. 27 passed; 0 failed", `codec` "test result: ok. 52 passed; 0 failed".
- `cargo clippy -p mcp -p backup -p station-model -p ai-core -p openstation-app --all-targets -- -D warnings`: clean.
- `cargo fmt --all --check`: clean.

## Boxes

None (internal; the brief closes no box).

## Roadmap rows

None.

Crate map (`docs/architecture.md`): `openstation-app` → `codec` (the PNG checksums); `station-model` → `codec` under `[dev-dependencies]` only (tests' Base64; nothing under `src/` outside `#[cfg(test)]` uses it).
