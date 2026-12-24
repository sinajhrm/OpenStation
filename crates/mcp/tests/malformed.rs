//! Malformed-input tests for the MCP crate's readers (REL-a3b): JSON-RPC
//! messages as they arrive on a line (stdio) or in a request body (HTTP),
//! the signed request state a client hands back (`sign::open`), and the
//! HTTP server's request reader (`http::read_request`).
//!
//! Every reader is run on the empty input, on truncations of valid seeds, on
//! seeded byte and line mutations, on hostile numbers and on hand-made
//! hostile inputs (10 000 nested brackets, a megabyte line). The oracle: no
//! panic, done within 2 s in a debug build (fuzzkit's guard); a message that
//! is not JSON-RPC is answered with the error response JSON-RPC 2.0 names
//! (parse error -32700 or invalid request -32600), its message a short
//! sentence, a parse error's saying where (line and column); a state that
//! was changed in any way never opens.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::time::Duration;

use fuzzkit::bytes::{self, HOSTILE_NUMBERS};
use fuzzkit::guard::{Outcome, run_guarded};
use fuzzkit::oracle::check_sentence;
use fuzzkit::rng::SplitMix64;
use mcp::rpc::{self, Incoming};
use mcp::sign;
use mcp::{Map, Value, code, json};

/// The time one input may take in a debug build.
const LIMIT: Duration = Duration::from_secs(2);
/// Truncations per seed.
const TRUNCATIONS: usize = 16;
/// Mutated inputs per seed.
const MUTATIONS: usize = 32;
/// Inputs with hostile numbers per seed.
const HOSTILE: usize = 32;

/// Run `judge` under the guard; on a panic, a time-out or a broken rule,
/// save the input under the test's temporary folder and fail naming both.
fn expect_robust<F>(target: &str, what: &str, input: &[u8], judge: F)
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    let why = match run_guarded(judge, LIMIT) {
        Outcome::Done(Ok(())) => return,
        Outcome::Done(Err(why)) => why,
        Outcome::Panicked(message) => format!("panicked: {message}"),
        Outcome::TimedOut => format!("took longer than {} s", LIMIT.as_secs()),
        Outcome::NotStarted(why) => why,
    };
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("malformed")
        .join(target);
    let saved = fuzzkit::crash::save_as(&folder, &why, input, what, "bin")
        .map_or_else(|e| format!("(not saved: {e})"), |p| p.display().to_string());
    panic!(
        "{target} on {what} ({} bytes): {why}\ninput saved at {saved}",
        input.len()
    );
}

fn mutated(rng: &mut SplitMix64, seed: &[u8], dict: &[&str]) -> (Vec<u8>, String) {
    let mut input = seed.to_vec();
    let max_len = seed.len() * 2 + 64;
    let mut applied = Vec::new();
    for _ in 0..1 + rng.index(4) {
        if let Some(m) = bytes::mutate(rng, &mut input, dict, max_len) {
            applied.push(m.name());
        }
    }
    (input, applied.join(", "))
}

/// The seed, its truncations, its mutations and its hostile numbers.
fn all_cases(
    rng: &mut SplitMix64,
    name: &str,
    seed: &[u8],
    dict: &[&str],
) -> Vec<(String, Vec<u8>)> {
    let mut cases = vec![(format!("seed {name}"), seed.to_vec())];
    cases.extend(
        bytes::truncations(seed, TRUNCATIONS)
            .into_iter()
            .map(|cut| {
                (
                    format!("seed {name} cut to {} bytes", cut.len()),
                    cut.to_vec(),
                )
            }),
    );
    for k in 0..MUTATIONS {
        let (input, how) = mutated(rng, seed, dict);
        cases.push((format!("seed {name} mutation {k} ({how})"), input));
    }
    for k in 0..HOSTILE {
        let mut input = seed.to_vec();
        bytes::replace_number(rng, &mut input, HOSTILE_NUMBERS, seed.len() * 2 + 64);
        cases.push((
            format!("seed {name} with a hostile number, case {k}"),
            input,
        ));
    }
    cases
}

// ---- jsonrpc -----------------------------------------------------------------------

/// Lines a client and a server send: a request with parameters, a
/// notification, a result and an error response.
const RPC_SEEDS: [(&str, &str); 4] = [
    (
        "initialize",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{"elicitation":{}},"clientInfo":{"name":"Client","version":"1.0"}}}"#,
    ),
    (
        "notification",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    ),
    (
        "result",
        r#"{"jsonrpc":"2.0","id":"a7","result":{"content":[{"type":"text","text":"done"}],"isError":false}}"#,
    ),
    (
        "error",
        r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32601,"message":"no such method","data":{"x":1}}}"#,
    ),
];

const RPC_TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "null",
    "true",
    "false",
    "-1",
    "0",
    "1e400",
    "\"jsonrpc\"",
    "\"2.0\"",
    "\"id\"",
    "\"method\"",
    "\"params\"",
    "\"result\"",
    "\"error\"",
    "\\u0000",
    "\\ud800",
    "\n",
];

/// A message is read, or answered with the error response JSON-RPC names
/// for it; a request read is written back and read again the same.
fn rpc_judge(input: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(input);
    match rpc::parse(&text) {
        Ok(Incoming::Request { id, method, params }) => {
            if !(id.is_string() || id.is_number()) {
                return Err(format!("a request read with the id {id}"));
            }
            let again = rpc::parse(&rpc::request(&id, &method, params.clone()).to_string());
            match again {
                Ok(Incoming::Request {
                    id: id2,
                    method: m2,
                    params: p2,
                }) if id2 == id && m2 == method && p2 == params => Ok(()),
                other => Err(format!("a request written back reads as {other:?}")),
            }
        }
        Ok(Incoming::Notification { .. } | Incoming::Response { .. }) => Ok(()),
        Err(response) => check_error_response(&response),
    }
}

/// An error response: `{"jsonrpc": "2.0", "id": null, "error": {"code",
/// "message"}}` with the code of a parse error or of an invalid request, the
/// message a sentence, a parse error's naming its line and column.
fn check_error_response(response: &Value) -> Result<(), String> {
    if response["jsonrpc"] != "2.0" || !response["id"].is_null() {
        return Err(format!("not an error response: {response}"));
    }
    let code = response["error"]["code"].as_i64();
    let Some(message) = response["error"]["message"].as_str() else {
        return Err(format!("an error response without a message: {response}"));
    };
    check_sentence(message)?;
    match code {
        Some(code::PARSE) if message.contains("line") && message.contains("column") => Ok(()),
        Some(code::PARSE) => Err(format!(
            "a parse error that does not say where: {message:?}"
        )),
        Some(code::INVALID_REQUEST) => Ok(()),
        other => Err(format!(
            "an error response with the code {other:?}: {message:?}"
        )),
    }
}

fn rpc_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("jsonrpc", &what, &input, move || rpc_judge(&owned));
    }
}

#[test]
fn jsonrpc_never_panics_on_truncations() {
    for (name, seed) in RPC_SEEDS {
        rpc_cases(
            std::iter::once((format!("seed {name}"), seed.as_bytes().to_vec()))
                .chain(
                    bytes::truncations(seed.as_bytes(), TRUNCATIONS)
                        .into_iter()
                        .map(|c| (format!("seed {name} cut to {} bytes", c.len()), c.to_vec())),
                )
                .collect(),
        );
    }
}

#[test]
fn jsonrpc_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_8000);
    for (name, seed) in RPC_SEEDS {
        rpc_cases(
            (0..MUTATIONS)
                .map(|k| {
                    let (input, how) = mutated(&mut rng, seed.as_bytes(), RPC_TOKENS);
                    (format!("seed {name} mutation {k} ({how})"), input)
                })
                .collect(),
        );
    }
}

#[test]
fn jsonrpc_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_8100);
    for (name, seed) in RPC_SEEDS {
        rpc_cases(
            all_cases(&mut rng, name, seed.as_bytes(), RPC_TOKENS)
                .into_iter()
                .filter(|(what, _)| what.contains("hostile"))
                .collect(),
        );
    }
    let hostile: Vec<(&str, String)> = vec![
        (
            "10 000 nested brackets",
            bytes::deep_nesting("[", "", "]", 10_000),
        ),
        (
            "params nested 10 000 deep",
            format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"m","params":{}}}"#,
                bytes::deep_nesting("{\"a\":", "1", "}", 10_000)
            ),
        ),
        (
            "a megabyte method name",
            format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"{}"}}"#,
                "m".repeat(1 << 20)
            ),
        ),
        (
            "an id of 400 digits",
            format!(
                r#"{{"jsonrpc":"2.0","id":{},"method":"m"}}"#,
                "9".repeat(400)
            ),
        ),
        (
            "a batch",
            r#"[{"jsonrpc":"2.0","id":1,"method":"m"}]"#.to_owned(),
        ),
        (
            "an id that is an object",
            r#"{"jsonrpc":"2.0","id":{},"method":"m"}"#.to_owned(),
        ),
        (
            "100 000 members",
            format!("{{{}\"jsonrpc\":\"2.0\"}}", "\"k\":1,".repeat(100_000)),
        ),
        (
            "bytes that are not UTF-8",
            "{\"jsonrpc\":\"2.0\",\"method\":\"\u{fffd}\"}".to_owned(),
        ),
    ];
    for (what, text) in hostile {
        let owned = text.clone().into_bytes();
        expect_robust("jsonrpc", what, text.as_bytes(), move || rpc_judge(&owned));
    }
}

#[test]
fn jsonrpc_errors_say_where() {
    let err = rpc::parse("{\"jsonrpc\":\"2.0\",\n\"id\":1,").unwrap_err();
    assert_eq!(err["error"]["code"], code::PARSE);
    let message = err["error"]["message"].as_str().unwrap();
    assert!(message.contains("line 2"), "{message}");
    let err = rpc::parse(&bytes::deep_nesting("[", "", "]", 10_000)).unwrap_err();
    check_error_response(&err).unwrap();
    let err = rpc::parse(r#"{"jsonrpc":"1.0","id":1,"method":"m"}"#).unwrap_err();
    assert_eq!(err["error"]["code"], code::INVALID_REQUEST);
}

// ---- signed_state --------------------------------------------------------------------

fn sealed() -> String {
    let mut answers = Map::new();
    answers.insert(
        "pick".into(),
        json!({"action": "accept", "content": {"name": "Path_10"}}),
    );
    answers.insert("count".into(), json!(3));
    sign::seal(&answers)
}

/// A state opens only to the answers sealed in this run: a change to the
/// sealed body opens to nothing. (The MAC's Base64 is read with its padding
/// optional, so the state without its last `=` still opens, to the same
/// answers: the MAC checked is the same bytes.)
fn state_judge(input: &[u8], original: &str) -> Result<(), String> {
    let text = String::from_utf8_lossy(input);
    match sign::open(&text) {
        Some(answers) if Some(&answers) != sign::open(original).as_ref() => {
            Err("a changed state opened to other answers".to_owned())
        }
        Some(_)
            if text.split_once('.').map(|(b, _)| b) != original.split_once('.').map(|(b, _)| b) =>
        {
            Err("a state with a changed body opened".to_owned())
        }
        Some(_) => Ok(()),
        None if text == original => Err("the sealed state did not open".to_owned()),
        None => Ok(()),
    }
}

fn state_cases(cases: Vec<(String, Vec<u8>)>, original: &str) {
    for (what, input) in cases {
        let (owned, original) = (input.clone(), original.to_owned());
        expect_robust("signed_state", &what, &input, move || {
            state_judge(&owned, &original)
        });
    }
}

const STATE_TOKENS: &[&str] = &[".", "=", "+", "/", "-", "_", "A", "\0", "..", " "];

#[test]
fn signed_state_never_panics_on_truncations() {
    let seed = sealed();
    state_cases(
        std::iter::once(("seed state".to_owned(), seed.as_bytes().to_vec()))
            .chain(
                bytes::truncations(seed.as_bytes(), TRUNCATIONS)
                    .into_iter()
                    .map(|c| (format!("seed state cut to {} bytes", c.len()), c.to_vec())),
            )
            .collect(),
        &seed,
    );
}

#[test]
fn signed_state_never_panics_on_mutations() {
    let seed = sealed();
    let mut rng = SplitMix64::new(0x0A3B_9000);
    state_cases(
        (0..MUTATIONS)
            .map(|k| {
                let (input, how) = mutated(&mut rng, seed.as_bytes(), STATE_TOKENS);
                (format!("seed state mutation {k} ({how})"), input)
            })
            .collect(),
        &seed,
    );
}

#[test]
fn signed_state_hostile_counts_are_handled() {
    let seed = sealed();
    let mut rng = SplitMix64::new(0x0A3B_9100);
    state_cases(
        all_cases(&mut rng, "state", seed.as_bytes(), STATE_TOKENS)
            .into_iter()
            .filter(|(what, _)| what.contains("hostile"))
            .collect(),
        &seed,
    );
    let (body, mac) = seed.split_once('.').unwrap();
    // A body that is valid JSON but sealed by nobody, under the real MAC.
    let forged_body = codec::base64::encode(br#"{"pick":{"action":"decline"}}"#);
    let cases: Vec<(String, Vec<u8>)> = [
        String::new(),
        ".".to_owned(),
        "..".repeat(10_000),
        format!("{body}.{mac}.{mac}"),
        format!("{body}..{mac}"),
        format!("{forged_body}.{mac}"),
        format!("{}.{mac}", "A".repeat(1 << 20)),
        format!("{body}.{}", "A".repeat(1 << 20)),
        format!("{body}.{}", &mac[..mac.len() - 1]),
        format!("{body}.{mac}="),
        format!("{body}\0.{mac}"),
        format!("{body}.{}", "=".repeat(44)),
    ]
    .into_iter()
    .map(|s| (format!("{:.40}", s), s.into_bytes()))
    .collect();
    state_cases(cases, &seed);
    // The sealed state still opens, with its answers.
    let opened = sign::open(&seed).unwrap();
    assert_eq!(opened["count"], 3);
}

// ---- http_request (the HTTP server's request reader, `http::read_request`) --------

/// A request as an MCP client sends it to the HTTP server.
fn http_seed() -> Vec<u8> {
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:47815\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nMcp-Session-Id: s-1\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// `None` only for an empty connection; a request read has the body its
/// `Content-Length` names (none without one) and reads the same when
/// another request follows it on the connection; a refusal is a short
/// sentence.
fn http_judge(input: &[u8]) -> Result<(), String> {
    let mut reader = std::io::Cursor::new(input);
    match mcp::http::read_request(&mut reader, None) {
        Ok(None) if input.is_empty() => Ok(()),
        Ok(None) => Err("a connection with bytes read as ended".to_owned()),
        Ok(Some(req)) => {
            let named = req
                .header("content-length")
                .map_or(Some(0), |v| v.parse::<usize>().ok());
            if named != Some(req.body.len()) {
                return Err(format!(
                    "a body of {} bytes under Content-Length {named:?}",
                    req.body.len()
                ));
            }
            let twice = [input, input].concat();
            let mut reader = std::io::Cursor::new(twice.as_slice());
            match mcp::http::read_request(&mut reader, None) {
                Ok(Some(first)) if first == req => Ok(()),
                _ => Err("the request read differently with another after it".to_owned()),
            }
        }
        Err(e) => check_sentence(&e.to_string()),
    }
}

fn http_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("http_request", &what, &input, move || http_judge(&owned));
    }
}

const HTTP_TOKENS: &[&str] = &[
    "\r\n",
    "\n",
    "\r\n\r\n",
    ":",
    " ",
    "Content-Length: ",
    "Transfer-Encoding: chunked\r\n",
    "HTTP/1.1",
    "POST ",
    "\0",
];

#[test]
fn http_request_never_panics_on_truncations() {
    let seed = http_seed();
    http_cases(
        std::iter::once(("seed request".to_owned(), seed.clone()))
            .chain(
                bytes::truncations(&seed, TRUNCATIONS)
                    .into_iter()
                    .map(|c| (format!("seed request cut to {} bytes", c.len()), c.to_vec())),
            )
            .collect(),
    );
}

#[test]
fn http_request_never_panics_on_mutations() {
    let seed = http_seed();
    let mut rng = SplitMix64::new(0x0A3B_9200);
    http_cases(
        (0..MUTATIONS)
            .map(|k| {
                let (input, how) = mutated(&mut rng, &seed, HTTP_TOKENS);
                (format!("seed request mutation {k} ({how})"), input)
            })
            .collect(),
    );
}

#[test]
fn http_request_hostile_counts_are_handled() {
    let seed = http_seed();
    let mut rng = SplitMix64::new(0x0A3B_9300);
    http_cases(
        all_cases(&mut rng, "request", &seed, HTTP_TOKENS)
            .into_iter()
            .filter(|(what, _)| what.contains("hostile"))
            .collect(),
    );
    let with_length = |n: &str| format!("POST /mcp HTTP/1.1\r\nContent-Length: {n}\r\n\r\n{{}}");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "Content-Length at the top of u64",
            with_length("18446744073709551615").into_bytes(),
        ),
        (
            "Content-Length of 40 digits",
            with_length(&"9".repeat(40)).into_bytes(),
        ),
        (
            "Content-Length just over 16 MB",
            with_length("16777217").into_bytes(),
        ),
        (
            "Content-Length of 16 MB, no body",
            with_length("16777216").into_bytes(),
        ),
        ("Content-Length of -1", with_length("-1").into_bytes()),
        (
            "a chunked body",
            b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n"
                .to_vec(),
        ),
        ("a megabyte request line", vec![b'P'; 1 << 20]),
        (
            "a megabyte header line",
            [
                b"POST /mcp HTTP/1.1\r\nX: ".as_slice(),
                &vec![b'x'; 1 << 20],
                b"\r\n\r\n",
            ]
            .concat(),
        ),
        (
            "100 000 headers",
            format!("POST /mcp HTTP/1.1\r\n{}\r\n", "A: b\r\n".repeat(100_000)).into_bytes(),
        ),
        (
            "headers that never end",
            b"POST /mcp HTTP/1.1\r\nA: b\r\n".to_vec(),
        ),
        ("a request line of one word", b"POST\r\n\r\n".to_vec()),
        (
            "bytes that are not UTF-8",
            [0xFF, 0xFE, b'\r', b'\n', 0xC3, b'\r', b'\n'].repeat(1000),
        ),
    ];
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("http_request", what, &input, move || http_judge(&owned));
    }
}

// ---- The harness itself ------------------------------------------------------------

#[test]
fn the_oracle_can_fail() {
    let ok = rpc::parse("nope").unwrap_err();
    assert!(check_error_response(&ok).is_ok());
    let no_where = rpc::error(&Value::Null, code::PARSE, "the message is not JSON", None);
    assert!(check_error_response(&no_where).is_err());
    let wrong_code = rpc::error(&Value::Null, -1, "x at line 1 column 1", None);
    assert!(check_error_response(&wrong_code).is_err());
    let with_id = rpc::error(&json!(1), code::INVALID_REQUEST, "bad", None);
    assert!(check_error_response(&with_id).is_err());
    let seed = sealed();
    assert!(state_judge(seed.as_bytes(), &seed).is_ok());
    assert!(state_judge(seed.as_bytes(), "something else").is_err());
    let panicked = match run_guarded(|| -> u8 { panic!("planted") }, LIMIT) {
        Outcome::Panicked(m) => m,
        other => panic!("expected a panic, got {other:?}"),
    };
    assert_eq!(panicked, "planted");
}
