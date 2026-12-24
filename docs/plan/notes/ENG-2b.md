# ENG-2b - codec::http1: one HTTP/1.1 head and body reader

Package of `docs/plan/eng-2.md` (Decision 6), on top of ENG-2a. `codec` gains the module `http1`; the Robot Web Services transport, its mock controller, the WebSocket handshake, the sign-in's loopback listener and the mock sign-in server read HTTP heads through it. No engine command, no window, no scenario: internal only.

## Changelog

Internal. `codec` gains `http1`, one HTTP/1.1 reader (message head, body framing, bodies by length and in chunks, an answer writer for local servers). The Robot Web Services transport, its mock controller, the WebSocket handshake, the sign-in's loopback listener and the mock sign-in server read through it in place of two readers of their own; each keeps what it took and refused, and every message a user can see is word for word what it was.

## User guide

Nothing user-facing.

## Decisions and assumptions

### The two readers before the move (written before any code)

**A** is `controller-comms/src/http.rs`, `read_head` to `read_response`. Its users: `TcpTransport` (a controller's answers), `mock.rs` `read_request` (the requests the mock controller receives), `ws.rs` `WsClient::upgrade` (the answer to the WebSocket handshake), and the scripted server of its own tests.

**B** is `ai-core/src/oauth/http1.rs`. Its users: `loopback.rs` `Pending::poll` (the browser's request, through `head_end` and `parse_head`), `mock.rs` `Shared::serve` (requests to the mock sign-in server, through `read_head` and `read_body`), and `mock.rs` `exchange` (the answers `PlainHttp` and `MockBrowser` read, through `read_head`).

Every sentence in quotation marks is the text given today, word for word. "Drop" means the loopback listener closes the connection without an answer.

In column A a sentence without a named user is the transport's, and the WebSocket handshake passes the same sentence on. The mock controller never gives these sentences: whatever the reader refuses in the head of a request (rows 7 to 10 and the head limits of row 19), it answers with one text of its own, 400 "the request is not HTTP the mock reads (mock)". That was so before the move and is unchanged.

| # | Point | A (RWS transport, mock controller, WebSocket handshake) | B (loopback listener, mock sign-in server, `PlainHttp`) |
|---|---|---|---|
| 1 | How bytes are taken | From a buffered reader, a line at a time; never a byte past the head. | Reads of up to 4096 bytes into one buffer until `\r\n\r\n` is in it; what came behind the head is handed back as the start of the body. |
| 2 | Line endings | CRLF, or a bare LF (RFC 9112 section 2.2 lets a reader take it). The head ends at the first empty line after the start line. Any other CR stays in its line (refused in a name or a value, kept in the start line). | CRLF only. The head ends at the first `\r\n\r\n`. A bare LF or CR is part of its line (kept inside a value, trimmed off its ends). A head written with bare LF never ends: it runs into the limit, the patience or the end of the connection. |
| 3 | Text | Each byte is the character of the same number (ISO Latin-1); bytes over 127 are taken. | The head must be UTF-8. If not: "the message head is broken" (`PlainHttp`: "no answer from {host} (the message head is broken)"; the mock server closes; the listener: Drop). Seen only once the head is whole. |
| 4 | Empty start line | Read as a head with an empty start line; each user then refuses it its own way: the transport "the answer is not HTTP (it starts with \"\"). Check that the address and the port are those of the controller's Robot Web Services.", the mock controller 400 "the request line is not HTTP (mock)", the handshake "the answer to the request for the event stream is not HTTP." | "the message head is broken", as row 3. |
| 5 | Request line | Mock controller: three words with one space between them, the third starts with `HTTP/1.`, the first is not empty, the second starts with `/`. Else 400 "the request line is not HTTP (mock)". | Three words with one space between them, the third starts with `HTTP/1.`, the first and second are not empty (any target). Else: the listener drops, the mock server closes. |
| 6 | Status line | Transport: `HTTP/1.0` or `HTTP/1.1`, one space, three digits, then the end or a space; 100 to 599. Else "the answer is not HTTP (it starts with \"...\"). Check that ...". Handshake (`ws.rs`): the second word is a number that fits 16 bits, nothing else is looked at. | `PlainHttp`: the first word starts with `HTTP/1.`, the second has three characters and reads as a 16-bit number by Rust's rule (so `+12` is 12 and `099` is 99); no range. Else "the answer from {host} has no status line". |
| 7 | Field names | One or more token characters (RFC 9110 section 5.6.2) with the colon right behind. Else, transport and handshake: "a header line has a name HTTP does not allow."; mock controller: 400 "the request is not HTTP the mock reads (mock)". | Whatever stands before the first colon, with white space trimmed; it may be empty or hold blanks. |
| 8 | A line without a colon | Transport and handshake: "a header line has no colon."; mock controller: 400 "the request is not HTTP the mock reads (mock)". | Left out without a word. |
| 9 | Obsolete line folding | A line that starts with a blank continues the value before it, joined with one space (RFC 9112 section 5.2); it does not count as a header line. As the first header line, transport and handshake: "its first header line starts with a blank."; mock controller: 400 "the request is not HTTP the mock reads (mock)". | Not known. Such a line is a field of its own when it has a colon (its name trimmed) and is left out otherwise. |
| 10 | Control characters in a value | Refused, except the tab (NUL, a bare CR, DEL, ...). Transport and handshake: "a header line has a control character."; mock controller: 400 "the request is not HTTP the mock reads (mock)". | Kept. |
| 11 | Trimming a value | Spaces and tabs at both ends. | Every Unicode white space at both ends (`str::trim`). |
| 12 | A name that comes twice | Both are kept, in order; a lookup gives the first, whatever the case of the name. | The same. |
| 13 | `Content-Length` | Transport: every `Content-Length` line and every item of its comma list; digits only, at most 19; all the same text. Else "the answer's Content-Length is not a number." or "the answer gives two different lengths." Checked even where the answer has no body. Mock controller (requests): the first line only, white space trimmed, a 64-bit number by Rust's rule; not a number, or over 64 MiB: 400 "the request body is too large for the mock (mock)". | The first line only, a number by Rust's rule (a leading `+` passes); later lines are not looked at. Not a number: `PlainHttp` "the answer from {host}: the Content-Length header is not a number"; the mock server reads it as 0 and closes when it is over 1 MiB. |
| 14 | `Transfer-Encoding` | Transport: exactly `chunked` (any case) gives a chunked body; anything else "the answer uses a transfer coding OpenStation does not read (...)." Mock controller: any `Transfer-Encoding` line is answered 501 "the mock reads no chunked request (mock)". | `PlainHttp`: a first `Transfer-Encoding` line that holds `chunked` is refused, "the plain transport reads no chunked answers"; any other coding is not looked at. The mock server does not look at the line. |
| 15 | `Transfer-Encoding` with `Content-Length` | Transport: the chunks win (RFC 9112 section 6.3) and the connection is not used again. Mock controller: 501, as row 14. | `PlainHttp`: refused as chunked. The mock server reads `Content-Length` bytes. |
| 16 | Chunks | Size: 1 to 16 hex digits, blanks around them trimmed, then an optional `;extension`, which is read and dropped; the line at most 1024 bytes. Else "a chunk of the answer has no valid size." Data not followed by a line end: "a chunk of the answer is longer than its size says." | No chunked bodies (row 14). |
| 17 | Trailers | Read under the rules of rows 7 to 10 and dropped; at most `head_bytes` and `headers` again. | None. |
| 18 | Neither a length nor chunks | Transport: the body runs to the end of the connection, which is not used again. No body at all for an answer to HEAD and for 1xx, 204, 304. Mock controller (requests): no body. | `PlainHttp`: to the end of the connection. The mock server: no body. |
| 19 | Limits | Exact, in bytes of the wire: the head (start line, header lines and their line ends; 64 KiB by default) "the head of the answer is larger than the {n} bytes OpenStation reads."; header lines (100 by default, folded lines not counted) "the head of the answer has more than the {n} header lines OpenStation reads."; the body (32 MiB by default) "the answer's body is larger than the {n} bytes OpenStation reads."; a chunk-size line (1024) "a chunk-size line of the answer is larger than the 1024 bytes OpenStation reads."; the line end behind a chunk (1024) "the end of a chunk of the answer is larger than ..."; the trailer "the trailer of the answer is larger than ..." and "the trailer of the answer has more than ...". These are the transport's sentences; the handshake reads its head with the default limits and passes the two head sentences on. Mock controller (requests, the default limits): a head over 64 KiB or with more than 100 header lines is answered 400 "the request is not HTTP the mock reads (mock)"; its body limit is that of row 13; it reads no chunks (row 14), so the chunk and trailer limits never apply to it. | Looked at between reads: refused when more than the limit has arrived and no empty line is among it (listener, 16 KiB: Drop; mock server and `PlainHttp`, 64 KiB: "the message head is longer than {limit} bytes"). A head that ends inside the read that crosses the limit passes (up to 4096 bytes more). No limit on the number of lines. Body: the mock server at most 1 MiB; `PlainHttp` hands it on as it comes. |
| 20 | The connection ends inside the head | `Closed`: the transport "the controller closed the connection without answering" or "the connection closed before the answer was complete", the handshake "the connection closed before the event stream was open", the mock controller closes. | "the connection closed before the message head"; inside a body "the connection closed inside the body"; the listener: Drop. |
| 21 | Waiting | The reader's own deadline; a wait that ran out is an I/O error the transport turns into its timeout. | The caller's patience and stop flag, asked after each read that brought nothing: "stopped", "no message head arrived in time", "the body did not arrive in time". |
| 22 | Interim answers (1xx) | Transport: up to five are skipped, then "the controller keeps sending interim answers (1xx) and no result." | None: the status is handed on as it is. |
| 23 | Writing an answer | Mock controller: status line with a phrase for 101, 200, 201, 202, 204, 400, 401, 403, 404, 415, 426, 501, 503 (else `Status`); its headers; `Content-Type: application/xhtml+xml` when there is a body; `Content-Length`, but not for 101 and 204, which also get no body; `Connection: close` when it closes. | Status line with a phrase for 200, 302, 400, 401, 403, 404, 405, 500 (else `Status`); the given headers; `Content-Length` always; `Connection: close` always; the body. It never sends 1xx or 204. |

What the table decides:

- The two readers differ in both directions (A takes a bare LF and bytes over 127 that B refuses; B takes names, lines and control characters that A refuses), so neither can stand in for the other. `codec::http1` has one reader with two named sets of rules, `Rules::Strict` (A, rows 2 to 11 left column) and `Rules::Loose` (B, right column), and each caller passes the one it had.
- The errors are what was wrong with the bytes, one variant per refusal of the table: `Closed`, `Io`, `TooLong { part, limit }`, `TooManyFields { part, limit }`, `NoColon`, `FieldName`, `FoldedFirst`, `ControlCharacter`, `NotText`, `NoStartLine`, `LengthNotANumber`, `TwoLengths`, `Coding`, `BodyTooLarge { limit }`, `ChunkSize`, `ChunkOverrun`. The sentences stay in the crates.
- Rows 19 to 22 (how limits are counted on a socket that does not wait, patience, the stop flag, interim answers) are about waiting and policy, not about the bytes of one message. They stay with their callers, unchanged.

### What `codec::http1` holds

- `Limits { head_bytes, headers, body_bytes }` (the type `controller-comms` had, with its defaults of 64 KiB, 100 lines and 32 MiB), `Rules::{Strict, Loose}`, `Part`, `Error`.
- `Head { start, headers }` with `header(name)`, `request_line()`, `status_line(rules)` and `content_length(rules)`. Its `Debug` prints the header names and the size of the start line, never a value.
- `read_head(reader, limits, rules)` for a buffered reader (it takes nothing behind the head), `head_end(bytes, rules)` and `parse_head(bytes, rules)` for a caller that gathers bytes itself.
- `plan(method, status_line, head)` (the framing of an answer and whether the connection is kept), `read_body`, `read_chunked`, `read_exactly`.
- `reason(status)`, `is_bodiless(status)` and `response(status, headers, body, close)` for the servers on this computer.

A new caller reads by `Rules::Strict`. `Rules::Loose` exists only so that the sign-in code takes exactly what it took.

### How each caller keeps its behaviour

| Caller | Head | Start line | Body length | Limits | Its sentences |
|---|---|---|---|---|---|
| `TcpTransport` (`controller-comms/src/http.rs`) | `read_head`, `Strict` | `status_line(Strict)` | `plan` (which reads `content_length(Strict)`), `read_body` | the transport's `Limits`, exact | `impl From<codec::http1::Error> for Broken`, one arm per finding, the old texts |
| WebSocket handshake (`ws.rs`, not edited) | `http::read_head`, so `Strict` | its own two lines, as before: the second word as a number | none | `Limits::default()` | through `Broken`, as before |
| Mock controller (`controller-comms/src/mock.rs`) | `http::read_head`, so `Strict` | `request_line()` and "the target starts with `/`" | `content_length(Loose)`: the first line, as before; over 64 MiB or not a number is its 400 | `Limits::default()` | its own, unchanged |
| Loopback listener (`ai-core/src/oauth/loopback.rs`, not edited) | `http1::head_end` and `http1::parse_head` of the door, so `Loose` | `request_line()` | none | its own, between reads (16 KiB) | none (it drops) |
| Mock sign-in server and `PlainHttp` (`ai-core/src/oauth/mock.rs`) | the door's `read_head`, so `Loose` | `request_line()`, `status_line(Loose)` | `content_length(Loose)` | their own, between reads (64 KiB) | the door's, unchanged |

`ai-core/src/oauth/http1.rs` stays as the door: a `Head` that wraps the shared one under the old method names, `head_end`, `parse_head` and `response` as one-line calls into `codec`, and what is not about the bytes of a message (the waiting loops `read_head` and `read_body` with their patience and stop flag, `is_retry`, `is_stopped`, and the page helpers `html_escape` and `page`).

### What differs from before (all of it; nothing a user can see)

1. **Reason phrases come from one table**, the union of the two. On the wire: the mock controller would now write `Found`, `Method Not Allowed` and `Internal Server Error` for 302, 405 and 500, where it wrote `Status`. It sends none of these by itself; a test could ask for one through `Fault::RefuseUpload { status, .. }`, and the tests in the tree ask for 403. The sign-in servers would write the phrases of 101, 201, 202, 204, 415, 426, 501 and 503, which they never send. No reader in the tree looks at the phrase.
2. **No `Content-Length` and no body for every 1xx and for 204** in the writer (RFC 9110 section 8.6: "A server MUST NOT send a Content-Length header field in any response with a status code of 1xx (Informational) or 204 (No Content)"). The mock controller did this for 101 and 204 and sends no other 1xx. The sign-in servers wrote a length for every status and never send 1xx or 204.
3. **`Debug` of a head prints no value.** The sign-in's private `Head` derived `Debug` and printed everything, the request target with its sign-in code included; nothing printed it outside test failures.
4. **`parse_head` of the sign-in door wants the empty line.** Bytes without one gave a head before and give `None` now. Both callers pass exactly the bytes up to `head_end`, which end with the empty line, so no call changes.
5. **`controller_comms::Limits`** (also `controller_comms::http::Limits`) is now the re-export of `codec::http1::Limits`: the same three public fields, the same defaults, the same derives. No crate outside `controller-comms` names it today.
6. One sentence was added that nothing can show: `Broken` maps the two findings of the loose rules (`NotText`, `NoStartLine`) to "the head of the answer is not HTTP.", because `controller-comms` reads by the strict rules only.

### Test assertions that had to change

None. No line inside a test module of `ai-core` or `controller-comms` was edited (the diff of `controller-comms/src/http.rs` ends before its test module, and so does that of `ai-core/src/oauth/http1.rs`). The same 364 tests of the two crates ran at the base commit and after the change: the lists of test names are identical and all pass.

### Deviations from the brief

1. **Two named sets of rules, not the stricter reader for everyone.** Decision 6 takes the RWS reader as the base "because it is the stricter one". The table shows it is not stricter throughout (it takes a bare LF, bytes over 127 and an empty start line, which the sign-in reader refuses), and the lead note forbids making either side stricter or laxer. So the base is the RWS reader's code and shape (`Limits`, the line reader with its budget, framing, chunks), and the sign-in reader's rules are a second option of the same functions.
2. **`loopback.rs` is not edited.** It calls `http1::head_end`, `http1::parse_head`, `request_line`, `page` and `response` of the door, which keep their signatures.
3. **The waiting loops stay in `ai-core`.** `read_head` and `read_body` of the door loop over a socket with a short timeout, a patience and a stop flag, and count the head limit between reads. That is not parsing; the head they gather is found and read by `codec`.
4. **`ws.rs` keeps its own reading of the status word** (the second word of the start line as a number, without a look at the version). It is a third reading of a status line; changing it to `status_line(Strict)` would turn some refusals from "the controller answered 99" into "not HTTP". Left for the lead to decide.
5. **The response writer takes a `close` flag** where the brief only says "a response writer": the sign-in servers always close, the mock controller keeps the connection.
6. **`controller-comms/src/cookies.rs` keeps `is_token_byte`**, a one-line predicate that `codec::http1` now has too (private). The file is not among this package's files, and `http.rs` still needs `is_token` from it for writing requests.

### Copies outside this package's files

- `mcp/src/http.rs`: a third HTTP/1.1 request reader and answer writer (`read_request`, `is_request_line`, `HttpResponse::write_to`, `reason`), the one the local MCP server over HTTP uses. The brief names two readers and the lead note names the files, so it is not touched. Before it moves, its row has to be added to the table above: it is neither of the two sets of rules.
- Test code that writes or reads a head by hand (the scripted servers in the tests of `controller-comms/src/ws.rs` and `watch.rs`, `ai-core/tests/winhttp_local.rs`): left as test code.
- The marker comment in `ai-core/src/oauth/rsa.rs` that ENG-2a reported is gone already; no `Shared-primitive candidate` line is left in `crates/`.

### Facts and their sources

No `// ASSUMPTION:` was added. The rules are the replaced code's, with the sections it already cited. The quotations in the new comments were read in the published texts (rfc-editor.org, 2026-12-23):

- RFC 9112 section 2.2: "a recipient MAY recognize a single LF as a line terminator and ignore any preceding CR".
- RFC 9112 section 3: "request-line = method SP request-target SP HTTP-version"; section 4: "status-line = HTTP-version SP status-code SP [ reason-phrase ]".
- RFC 9112 section 5.2: a user agent replaces a folded line end with one or more spaces before it reads the value.
- RFC 9112 section 6.3: "the Transfer-Encoding overrides the Content-Length"; section 7.1: "chunked-body = *chunk last-chunk trailer-section CRLF", "chunk-size = 1*HEXDIG"; section 7.1.1: "A recipient MUST ignore unrecognized chunk extensions."
- RFC 9110 section 8.6: the sentence quoted under point 2 above; section 5.6.2 for token characters; section 15 for the reason phrases.

### Entry for docs/decisions.md (addendum to the `codec` ADR of ENG-2a)

> **`codec::http1`: one HTTP/1.1 reader (D11, Decision 6 of `docs/plan/eng-2.md`).** Accepted 2026-12-23.
>
> *Context.* Two crates read HTTP/1.1 heads with code of their own: the Robot Web Services transport (with its mock controller and the WebSocket handshake) and the sign-in code (the loopback listener, the mock sign-in server). The two took different input, in both directions.
>
> *Decision.* `codec::http1` reads a message head, decides how an answer's body ends, reads bodies by length, in chunks and to the end of the connection, and writes answers for servers on this computer. It reads by one of two named sets of rules: `Rules::Strict` (RFC 9112 as a careful reader applies it; every new caller) and `Rules::Loose` (what the sign-in's local servers have always taken; kept so that nothing they accept or refuse changes). Its errors say what was wrong with the bytes and carry no sentence; each crate maps them to its own messages. It opens no socket and waits for nothing: readers, deadlines, patience and stop flags stay with the callers.
>
> *Consequences.* A change to what a reader accepts is made in one place and shows in one table. `mcp/src/http.rs` is a third reader still to be moved. The WebSocket handshake reads its status word by a rule of its own.

### Row for the crate map in docs/architecture.md (replaces ENG-2a's row)

| `codec` | Shared primitives: SHA-256, HMAC-SHA-256, SHA-1, MD5 (protocols that name them only), CRC-32, Adler-32, hex, Base64 standard and URL-safe, and an HTTP/1.1 reader (`http1`: message heads by strict or loose rules, body framing, chunked bodies, an answer writer for local servers); zero-dependency, standard library only, opens no socket; used by ai-core, controller-comms and mcp (D11) |

## Progress

Done:

- `crates/codec/src/http1.rs` with 30 tests: one per row of the table that is about bytes (rows 2 to 18 and 23), each limit at its boundary (the head, the number of header lines, the body by each of the three framings, the chunk-size line, the line end behind a chunk with CRLF and with bare LF, the trailer in bytes and in lines), a head cut at every byte position across two reads and a byte at a time (by both sets of rules), a chunked body cut at every position with a reader that refills five bytes at a time, a head cut short at every position, a reader that fails, `head_end` against the reader, the writer and its phrases, `Debug` and `Display`.
- `controller-comms/src/http.rs`: the reader (about 380 lines) is replaced by the door: `Broken` and its mapping, `read_head`, `status_line`, `read_response`. `mock.rs` reads its request line and length through `codec` and writes its answers with `codec::http1::response`.
- `ai-core/src/oauth/http1.rs`: the door described above. `mock.rs`: two lines (`head.headers()`, `answer.into_headers()`).
- The settled marker comments are removed (`ai-core/src/oauth/http1.rs`, two in `controller-comms/src/http.rs`).

Stubbed: nothing.

[UNVERIFIED]:

- `openstation-app` was not built in this lane (the lane builds small crates only). It depends on `ai-core` and `mcp`, of which no public item changed, and not on `controller-comms`.
- macOS and Linux: `cargo clippy -p codec -p controller-comms -p ai-core --all-targets -- -D warnings` ran clean for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` on this PC (decision D9); the tests ran on Windows only. CI runs them on the other two.

How to run (this lane, Windows, quoted from the run):

- `cargo test -p codec -p controller-comms -p ai-core -p mcp --offline --target x86_64-pc-windows-msvc`
  - codec: `test result: ok. 52 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s` (22 before, 30 new in `http1`)
  - controller-comms lib: `test result: ok. 125 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.44s`; `tests\rws6_link.rs`: `test result: ok. 17 passed; 0 failed; ...`; `tests\rws6_mock.rs`: `test result: ok. 75 passed; 0 failed; ...`
  - ai-core lib: `test result: ok. 109 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.01s`; `tests\oauth_flows.rs`: `test result: ok. 27 passed; 0 failed; ...`; `tests\parallel_calls.rs`: `8 passed`; `tests\winhttp_local.rs`: `3 passed`
  - mcp lib (it depends on `codec`): `test result: ok. 61 passed; 0 failed; ...`
  - These are the lines of the run after the review fixes below; the run before them gave the same counts.
- The same command for `controller-comms` and `ai-core` at the base commit (the work set aside with `git stash`, then put back): 125, 17, 75, 109, 27, 8 and 3 passed, the same 364 test names.
- `cargo clippy -p codec -p controller-comms -p ai-core -p mcp --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: finished with no warnings.
- `cargo fmt --all --check`: clean.
- The tests can fail. With the byte budget off by one and the loose rules taking a bare LF, on purpose, four `codec` tests failed (`line_ends_are_crlf_or_lf_when_strict_and_crlf_alone_when_loose`, `the_head_limit_holds_to_the_byte`, `the_chunk_line_and_trailer_limits_hold_to_the_byte`, `head_end_is_where_the_reader_stops`: `test result: FAILED. 26 passed; 4 failed`). With the rules swapped in the two doors, `oauth::http1::tests::heads_are_found_and_read` failed in `ai-core` and `http::tests::head_limits_refuse_oversize` and `http::tests::head_every_prefix_is_a_head_or_an_error` in `controller-comms`. All four changes were put back before the final runs above.

Review fixes (same commit):

1. The limit on the line end behind a chunk was tested far over the limit only (5000 bytes of run-on data). `the_chunk_line_and_trailer_limits_hold_to_the_byte` now has the boundary pair, with CRLF and with bare LF: a line of exactly `MAX_CHUNK_LINE` bytes, line end included, behind a chunk's data is `ChunkOverrun`, and one byte more is `TooLong { part: ChunkEnd, limit: MAX_CHUNK_LINE }`. With the budget of that line set to `MAX_CHUNK_LINE + 1` on purpose the test failed at the second assertion, and with `MAX_CHUNK_LINE - 1` at the first (`test result: FAILED. 51 passed; 1 failed` both times); the budget was put back. No code outside the test changed.
2. The table above did not say what the mock controller answers when the strict reader refuses a request head. It is in rows 7 to 10 and 19 now, and in the paragraph in front of the table: 400 "the request is not HTTP the mock reads (mock)", as before the move (`mock.rs`, `read_request`; `mock_refuses_what_is_not_a_request` in `tests/rws6_mock.rs` covers the status of the no-colon case, not the text).
3. `Limits::headers` is counted under `Rules::Strict` only; the loose rules never counted lines. The code and the test said so (`the_header_count_limit_holds_to_the_line`), the comments did not: the field's comment, the Errors section of `read_head` and a new row of the module's table now do. Behaviour is unchanged. A later caller that wants a line count under the loose rules has to count the headers of the head it gets back.
- `cargo doc -p codec --no-deps` with `RUSTDOCFLAGS=-D warnings`: finished with no warnings (the links in the changed comments resolve).

## Boxes

None (the brief: not on the path of an acceptance box).

## Roadmap rows

None.
