# M6-a1a - primitives, form encoding, XHTML reader, RwsError

Package of `docs/plan/m6-rws.md`. Crate: `controller-comms` only. No engine command, no window, no scenario (library only, as the brief says).

## Changelog

Internal. `controller-comms` gets its first code towards the Robot Web Services (RWS) client: the error type with the messages a user will see, the reader for RWS answers and events, form and path spelling as the RWS manual's samples spell them, and the hashes and base64 that sign-in and the WebSocket handshake need. Nothing opens a connection yet, and nothing is reachable from the window.

## User guide

Nothing user-facing.

## Decisions and assumptions

Entries for `docs/decisions.md`. Assumption numbers are allocated at integration (the next free ones after A40); below they are named by the brief's R-numbers.

### Reference log (docs/references.md policy)

Read on 2026-12-23: *Application manual - Robot Web Services*, 3HAC050973-001 rev M (released with RobotWare 6.16), at `https://developercenter.robotstudio.com/api/rwsApi/<page>.html`, pages `index`, `ctrl_identity_get_page`, `rwsystem_get_system`, `panel_ctrlstate_get_page`, `panel_opmode_get_page`, `panel_speedratio_get_page`, `rapid_execution_get_page`, `rapid_tasks_get_page`, `rapid_task_pcp_get_page`, `rapid_modules_get_page`, `user_rmmp_poll_page`, `user_rmmp_resource_page`, `ios_signal_get_page`, `elog_domain_get_page`, `msh_resources_page`, `rapid_execution_subscribe_page`, `rapid_pcp_subscribe_page`, `common_return_codes`.

- The example documents of those pages are the fixtures of the XHTML reader's tests (`crates/controller-comms/src/xhtml.rs`, test module), kept as printed, with three stated changes: the identity example's controller name, id and MAC address are placeholders; the system example's option list is shortened (options 3 to 12 left out); the signal-list example, printed with a trailing "...", has its closing tags added.
- The 16 return codes of the brief's Fact 42 were compared against `common_return_codes` (name, number, description): all agree. They are `error::RETCODES`, pinned by the test `retcode_table_matches_the_manual`.
- The value lists of `OpMode` and `CtrlState` are the lists of `panel_opmode_get_page` and `panel_ctrlstate_get_page` (Facts 20 and 21). The `CtrlState` variants are documented by their wire words only; no meaning of a state is claimed.
- Answers are read as UTF-8 on the strength of the example documents' `encoding="UTF-8"` declarations and Fact 10 ("from UTF-8 to Latin1"); no other sentence of the manual is quoted for it.
- The manual covers RobotWare 6.16; that the same shapes hold on 6.10 stays the brief's R1, verified only by the live checklist.

### Assumptions added in code (`// ASSUMPTION:`)

- **R13, form values** (`form.rs`, `encode_component`): only `%`, `&`, `=`, `+`, the space, control characters and non-ASCII bytes are percent-encoded; `/ ; $ : , - . _ ~`, letters and digits stay literal, copying `curl -d` in the manual's samples. That the controller decodes `%XX` in a form value is not stated in the manual. Settled only by the live checklist.
- **Non-ASCII form text** (`form.rs`, `encode_component`): a character outside ASCII is sent as the percent-encoded bytes of its UTF-8 form. The manual says only that the controller's text is ISO Latin-1 and that a character it cannot hold becomes '?' (Fact 10). Not verified against a controller.
- **R13, path segments** (`form.rs`, `path_segment`): letters, digits, `- . _ ~` and `$` stay literal (the manual writes `/fileservice/$home/test.txt`); every other byte is percent-encoded, so a segment cannot add a path level, a query or a `;` parameter. A segment that is exactly `.` or `..` (a dot segment, RFC 3986 section 5.2.4) is written `%2E` or `%2E%2E`, so no literal dot segment is ever sent; this is no guarantee against a server that decodes before it resolves, so callers must still refuse `.` and `..` as names. That the controller decodes `%XX` in a path is not stated in the manual.

### Design decisions

- **Shared primitives (D11).** `codec` does not exist, so MD5, SHA-1, SHA-256, hex and base64 are a private module `controller-comms/src/hash.rs` with the comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)`. SHA-256's tables and round are a copy of `backup::sha256`. MD5 and SHA-1 are there only because HTTP digest (RFC 7616) and the WebSocket handshake (RFC 6455) name them. Vectors: RFC 1321 A.5 (all seven), RFC 3174 TEST1 and TEST2, FIPS 180-4 examples, RFC 4648 section 10, RFC 6455 section 1.3; the MD5 constant table is also recomputed from the sine rule of RFC 1321 section 3.4. The values of the 56-byte edge case were computed with a second implementation (.NET's `HashAlgorithm`).
- **`hash.rs` has no caller yet.** Its first callers are `digest.rs` (M6-a1b) and `ws.rs` (M6-a3). The module carries `#![cfg_attr(not(test), expect(dead_code, ...))]`, not `allow`: once every function has a caller, the compiler reports the expectation as unfulfilled and the line must go. No lint is switched off.
- **No third-party crate.** Errors implement `Display` and `std::error::Error` by hand, as `backup` does (docs/conventions.md names `thiserror`; the crate stays dependency-free, as the brief requires).
- **The reader treats a cut document as an error.** `xhtml::parse` is tolerant of the manual's printed slips, but a document that stops before its elements close is `RwsError::Protocol`, never a shorter list (test `xhtml_every_prefix_is_a_doc_or_an_error`). Limits: 8 MiB, 20 000 items (both from the brief), 200 000 properties and links counted together (`xhtml::MAX_PARTS`, an OpenStation guard: without it a document of nothing but short `<a>` tags took many times its own size in memory), and 64 levels of nesting (an OpenStation guard so a closing tag never searches a deep stack; the manual's deepest example is eight). The work is linear in the input (`xhtml_hostile_input_is_linear`).
- **`< a href=...>`.** The manual's event example prints one tag with a space after the `<`. The reader accepts white space before a tag name only in that shape: the name of an element it knows, then white space and at least one `name=`, and the closing `>` before any other `<`. Every other `<` followed by white space is text, so `value < limit` in a property stays a value and the closing tag after it is still seen. A `<` directly before a letter is read as a tag, as XML has it. This is an OpenStation choice, not a documented rule.
- **`simulated></span>`.** The manual's only WebSocket event example prints a stray `>` at the end of a value. The reader drops a `>` that is written as itself directly before `</span>`; `&gt;` is kept, and so is a `>` elsewhere in the text. Cost: a real value ending in an unescaped `>` loses that character. This is an OpenStation choice, not a documented rule.
- **Bytes that are not UTF-8** in an answer become U+FFFD instead of failing the whole answer, so an error message still reaches the user.
- **Controller text is network input.** `RwsError::controller` strips control characters and line breaks from the controller's `msg` and cuts it at 600 characters with "..." (an OpenStation limit).

### Deviations from the brief (smallest that keep its intent)

1. **`RwsError::Controller` has one more field, `doing: Box<Doing>`.** The brief's messages for a refused load ("... refused to load module {module} into {task} ...") and for other refusals ("... refused {doing} ...") need the module name and a phrase that the brief's fields (`status`, `path`, `code`, `name`, `description`, `msg`) cannot supply. `Doing` is `LoadModule { module, task }` or `Request(String)`. It is boxed because the inline form made `RwsError` 154 bytes and tripped `clippy::result_large_err`; all the brief's fields stay inline and are matched as the brief writes them. Uploads are still recognised by the path (`/fileservice/...`), as the brief says.
2. **`OpMode` and `CtrlState` are defined in this package** (`error.rs`), because `NotAllowed::ManualMode(OpMode)` and `NotAllowed::MotorsOff(CtrlState)` name them and the typed client (M6-a2) does not exist yet. Each has `from_wire` / `as_wire` and an `Unknown(String)` variant, as the brief asks of typed decoders. M6-a2 should use these, not declare its own.
3. **Message parts the brief left open** are fixed here and pinned by `error_messages_exact`:
   - upload `{code_part}` is `, NAME (code)`, or `, code N` for a code without a name, or nothing;
   - a refused load without any code ends in `(HTTP status).`;
   - `(manual)` is printed only for `MANR` and `MANF`; another mode that is not automatic (for example `AUTO_CH`) prints without it;
   - `Refused` with an address that has no port ends "... is reachable there.";
   - `Timeout` prints whole seconds as `10 s`, other waits of a second or more with one decimal (`1.5 s`), waits under a second in whole milliseconds (`30 ms`) and waits under a millisecond as `less than 1 ms`, so a short wait never reads as "0 s";
   - texts for the variants the brief gave no text for: `Ipv6Only`, `NotAllowed::Running`, `NotLatin1`, `TooLarge`, `Protocol` ("Unexpected answer from the controller: ..."), `Tls`, `Cancelled`. `Denied` prints `why` as it is, as the brief says.
4. **Additions beside the brief's API** (all small, all tested): `form::decode` (the reverse of `form::encode`, for the mock of M6-b1 and for round-trip tests), `form::path`, `Item::link`, `Doc::item`, `Doc::items_of`, `Doc::link`, `RwsError::controller` (builds a refusal from an answer's status block and the return-code table), `error::RETCODES` / `retcode()` and one constant per code.
5. **Size.** About 1 750 lines without tests against the brief's "about 900"; the difference is doc comments, the return-code table with its constants, and the message texts.

## Progress

Done:
- `controller-comms/src/hash.rs` (private): MD5, SHA-1, SHA-256, hex, base64 encode and decode.
- `controller-comms/src/form.rs`: `encode_component`, `encode`, `decode`, `path_segment`, `path`.
- `controller-comms/src/xhtml.rs`: `parse` into `Doc { status, links, items }`, with the limits above.
- `controller-comms/src/error.rs`: `RwsError` (with `Denied { why }` from the start), `NotAllowed`, `Doing`, `OpMode`, `CtrlState`, the return-code table.
- `controller-comms/src/lib.rs`: modules, re-exports, the contract text corrected (this crate is one of those that use the network, beside `ai-core` and the app's loopback listeners).

Stubbed: nothing.

[UNVERIFIED]:
- Everything about a real controller (the brief's R1 and R13): the form and path spelling, and that the reader's shapes match what a RobotWare 6.10 controller sends. Only the live checklist can settle it.
- The tests were run on Windows only (`x86_64-pc-windows-msvc`). The code uses std only and opens no socket, so it is expected to pass in CI on Linux and macOS; that run has not happened yet.

How to run (run on 2026-12-23, Windows):

```
cargo test -p controller-comms
cargo clippy -p controller-comms --all-targets -- -D warnings
cargo fmt --all --check
```

Result lines of that run (the last one, after the review's fixes):

```
running 27 tests
test result: ok. 27 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.74s
```

Clippy with warnings denied finished clean; `cargo fmt --all --check` gave no output (exit 0).

The brief's tests, all present under these names: `md5_rfc1321_vectors`, `sha1_rfc3174_abc`, `sha256_abc`, `base64_rfc4648_vectors`, `base64_roundtrip`, `ws_accept_rfc6455_sample` (hash.rs); `form_keeps_dollar_slash_semicolon`, `form_encodes_ampersand_equals_space_non_ascii`, `path_keeps_dollar_home` (form.rs); `xhtml_reads_documented_examples`, `xhtml_tolerates_doc_typos`, `xhtml_status_code_and_msg`, `xhtml_every_prefix_is_a_doc_or_an_error` (xhtml.rs); `error_messages_exact` (error.rs). Added: `md5_table_follows_the_sine_rule`, `padding_edges_give_distinct_digests`, `form_decodes_what_curl_would_send`, `form_roundtrips_every_character`, `path_segment_stays_one_segment`, `xhtml_survives_damaged_examples`, `xhtml_limits`, `xhtml_hostile_input_is_linear`, `documented_error_answer_becomes_a_message`, `controller_text_is_tidied`, `retcode_table_matches_the_manual`, `panel_words_read_both_ways`.

For the next packages:
- M6-a1b: `hash::{md5, sha256, hex}` are ready for `digest.rs`; map netguard's refusal into `RwsError::Denied { why }`.
- M6-b1: `form::decode` reads request bodies; the fixtures in `xhtml.rs`'s tests are the printed examples the mock's documents should follow.
- M6-a2: build refusals with `RwsError::controller(status, path, Doing::..., doc.status.as_ref())`; decode panel values with `OpMode::from_wire` and `CtrlState::from_wire`; the E2E texts to assert are the ones in `error_messages_exact`.
- M6-a3: `hash::{sha1, base64_encode}` for the WebSocket accept value; when they get their caller, remove the `expect(dead_code)` line in `hash.rs`.

## Boxes

None. The M6 acceptance boxes are closed by later packages (the mock E2E, failure injection, the live checklist); this package only supplies the message texts they will assert.

## Roadmap rows

None.
