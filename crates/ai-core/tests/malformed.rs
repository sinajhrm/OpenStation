//! Malformed-input tests for ai-core's readers (REL-a3b): Server-Sent Events,
//! the providers' answers (each wire format's stream decoder, and error
//! bodies), the providers' saved settings, the usage ledger, addresses, and
//! the readers added since the brief was written: the AWS binary event
//! stream, the AWS `config` / `credentials` files and the kept sign-in
//! record.
//!
//! Every reader is run on the empty input, on truncations of valid seeds, on
//! seeded byte and line mutations, on hostile numbers and on hand-made
//! hostile inputs (deep nesting, a megabyte without a line end). The
//! oracle: no panic, done within 2 s in a debug build (fuzzkit's guard); a
//! refusal is a short sentence that says where (fuzzkit's oracle plus each
//! reader's own words); a lenient reader keeps a known-good part as it was
//! when the mutation did not touch it.
//!
//! No test touches the network, the OS key store or the user's files: each
//! reader is fed bytes, or a file in the test's own temporary folder.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use ai_core::chat::{ChatRequest, Message};
use ai_core::eventstream::{self, Value as H};
use ai_core::http::Url;
use ai_core::oauth::flow::Record;
use ai_core::oauth::store;
use ai_core::oauth::token::TokenSet;
use ai_core::providers::{self, Kind, Provider};
use ai_core::secrets::{MemoryStore, SecretStore};
use ai_core::sse;
use ai_core::usage::{self, Entry, Ledger};
use fuzzkit::bytes::{self, HOSTILE_NUMBERS};
use fuzzkit::guard::{Outcome, run_guarded};
use fuzzkit::oracle::{check_quoting_sentence, check_sentence};
use fuzzkit::rng::SplitMix64;
use serde_json::{Value, json};

/// The time one input may take in a debug build.
const LIMIT: Duration = Duration::from_secs(2);
/// Truncations per seed.
const TRUNCATIONS: usize = 16;
/// Mutated inputs per seed.
const MUTATIONS: usize = 32;
/// Inputs with hostile numbers per seed.
const HOSTILE: usize = 32;

// ---- The harness -------------------------------------------------------------------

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

/// The cases of one kind for a seed: (description, input).
fn truncation_cases(name: &str, seed: &[u8]) -> Vec<(String, Vec<u8>)> {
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
    cases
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

fn mutation_cases(
    rng: &mut SplitMix64,
    name: &str,
    seed: &[u8],
    dict: &[&str],
) -> Vec<(String, Vec<u8>)> {
    (0..MUTATIONS)
        .map(|k| {
            let (input, how) = mutated(rng, seed, dict);
            (format!("seed {name} mutation {k} ({how})"), input)
        })
        .collect()
}

fn hostile_cases(rng: &mut SplitMix64, name: &str, seed: &[u8]) -> Vec<(String, Vec<u8>)> {
    (0..HOSTILE)
        .map(|k| {
            let mut input = seed.to_vec();
            let swaps = 1 + rng.index(3);
            for _ in 0..swaps {
                bytes::replace_number(rng, &mut input, HOSTILE_NUMBERS, seed.len() * 2 + 64);
            }
            (
                format!("seed {name} with {swaps} hostile numbers, case {k}"),
                input,
            )
        })
        .collect()
}

/// A folder of its own under the test's temporary folder, empty.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("malformed-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ---- sse -----------------------------------------------------------------------------

/// A stream shaped as Anthropic documents it (the decoder's own unit test
/// uses the same shape): thinking with its signature, text, a tool call
/// whose arguments arrive in pieces, the stop and the usage.
const ANTHROPIC_STREAM: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-opus-5-5\",\"content\":[],\"usage\":{\"input_tokens\":120,\"cache_creation_input_tokens\":2000,\"cache_read_input_tokens\":0,\"output_tokens\":1}}}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Find the table first.\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig123\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Looking it up.\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"find\",\"input\":{}}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"text\\\": \\\"ta\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"ble\\\"}\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n\
event: ping\ndata: {\"type\": \"ping\"}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":45}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

const RESPONSES_STREAM: &str = include_str!("fixtures/responses_two_calls.sse");
const CHAT_STREAM: &str = include_str!("fixtures/chat_two_calls.sse");
const GEMINI_STREAM: &str = include_str!("fixtures/gemini_two_calls_one_chunk.sse");

const SSE_TOKENS: &[&str] = &[
    "event:", "data:", "id:", "retry:", ":", " ", "\n", "\r", "\r\n", "\n\n", "{", "}", "\"",
    "[DONE]",
];

/// The events of `input`: all of it fed at once, and the stream ended.
fn sse_whole(input: &[u8]) -> Vec<sse::Event> {
    let mut p = sse::Parser::new();
    let mut out = p.feed(input);
    out.extend(p.finish());
    out
}

/// The same, fed one byte at a time.
fn sse_bytewise(input: &[u8]) -> Vec<sse::Event> {
    let mut p = sse::Parser::new();
    let mut out = Vec::new();
    for b in input {
        out.extend(p.feed(std::slice::from_ref(b)));
    }
    out.extend(p.finish());
    out
}

/// The SSE reader is lenient: any bytes give events. Where a chunk ends must
/// not change them, and an event's type is one line.
fn sse_judge(input: &[u8]) -> Result<(), String> {
    let whole = sse_whole(input);
    let bytewise = sse_bytewise(input);
    if whole != bytewise {
        return Err(format!(
            "fed whole it gives {} events, fed byte by byte {}",
            whole.len(),
            bytewise.len()
        ));
    }
    if let Some(e) = whole.iter().find(|e| e.event.contains(['\r', '\n'])) {
        return Err(format!("an event type with a line end: {:?}", e.event));
    }
    Ok(())
}

fn sse_seeds() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("anthropic", ANTHROPIC_STREAM.as_bytes().to_vec()),
        ("responses", RESPONSES_STREAM.as_bytes().to_vec()),
        ("crlf", ANTHROPIC_STREAM.replace('\n', "\r\n").into_bytes()),
    ]
}

fn sse_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("sse", &what, &input, move || sse_judge(&owned));
    }
}

#[test]
fn sse_never_panics_on_truncations() {
    for (name, seed) in sse_seeds() {
        sse_cases(truncation_cases(name, &seed));
    }
}

#[test]
fn sse_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_1000);
    for (name, seed) in sse_seeds() {
        sse_cases(mutation_cases(&mut rng, name, &seed, SSE_TOKENS));
    }
    // The first event stays as it was when only the bytes after it change.
    let first_end = ANTHROPIC_STREAM.find("\n\n").unwrap() + 2;
    let (prefix, tail) = ANTHROPIC_STREAM.split_at(first_end);
    let first = sse_whole(prefix.as_bytes()).remove(0);
    assert_eq!(first.event, "message_start");
    for k in 0..MUTATIONS {
        let (mutated_tail, how) = mutated(&mut rng, tail.as_bytes(), SSE_TOKENS);
        let mut input = prefix.as_bytes().to_vec();
        input.extend_from_slice(&mutated_tail);
        let events = sse_whole(&input);
        assert_eq!(events.first(), Some(&first), "tail mutation {k} ({how})");
    }
}

#[test]
fn sse_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_1100);
    for (name, seed) in sse_seeds() {
        sse_cases(hostile_cases(&mut rng, name, &seed));
    }
    let hostile: Vec<(&str, Vec<u8>)> = vec![
        ("a megabyte without a line end", vec![b'x'; 1 << 20]),
        (
            "a megabyte of one data line",
            format!("data: {}\n\n", "y".repeat(1 << 20)).into_bytes(),
        ),
        (
            "100 000 data lines",
            "data: z\n".repeat(100_000).into_bytes(),
        ),
        ("100 000 empty lines", "\n".repeat(100_000).into_bytes()),
        ("100 000 lone CRs", "\r".repeat(100_000).into_bytes()),
        (
            "bytes that are not UTF-8",
            [0xFF, 0xFE, b'\n', 0xC3, b'\n', b'\n'].repeat(1000),
        ),
        (
            "10 000 nested brackets",
            bytes::deep_nesting("data: [", "", "]", 10_000).into_bytes(),
        ),
    ];
    for (what, input) in hostile {
        let owned = input.clone();
        expect_robust("sse", what, &input, move || sse_judge(&owned));
    }
    // 100 000 data lines are one event, their data joined by line ends.
    let events = sse_whole("data: z\n".repeat(100_000).as_bytes());
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data.len(), 100_000 * 2 - 1);
}

// ---- provider (stream decoders, error bodies, saved settings) -----------------------

/// The ready-made provider of a wire format, on its standard route.
fn provider(kind: Kind) -> Provider {
    providers::presets()
        .into_iter()
        .map(|p| p.provider)
        .find(|p| p.kind == kind && p.route == providers::Route::Standard)
        .unwrap()
}

/// A Bedrock Converse answer as `sse::Event`s, the form the event-stream
/// reader hands the decoder (`eventstream::to_sse`): the member names the
/// Converse decoder's module documents (messageStart, contentBlockStart,
/// contentBlockDelta, contentBlockStop, messageStop, metadata), written as
/// an SSE text so the same mutators apply.
fn converse_stream() -> String {
    let events = [
        ("messageStart", json!({"role": "assistant"})),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex": 0, "delta": {"text": "Looking it up."}}),
        ),
        ("contentBlockStop", json!({"contentBlockIndex": 0})),
        (
            "contentBlockStart",
            json!({"contentBlockIndex": 1, "start": {"toolUse": {"toolUseId": "tooluse_A", "name": "find"}}}),
        ),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex": 1, "delta": {"toolUse": {"input": "{\"text\": \"table\"}"}}}),
        ),
        ("contentBlockStop", json!({"contentBlockIndex": 1})),
        ("messageStop", json!({"stopReason": "tool_use"})),
        (
            "metadata",
            json!({"usage": {"inputTokens": 120, "outputTokens": 45, "totalTokens": 165}}),
        ),
    ];
    events
        .iter()
        .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
        .collect()
}

/// Each wire format's decoder with a stream it reads to a turn.
fn decoder_seeds() -> Vec<(&'static str, Provider, Vec<u8>)> {
    vec![
        (
            "anthropic",
            provider(Kind::Anthropic),
            ANTHROPIC_STREAM.as_bytes().to_vec(),
        ),
        (
            "responses",
            provider(Kind::OpenAiResponses),
            RESPONSES_STREAM.as_bytes().to_vec(),
        ),
        (
            "chat",
            provider(Kind::OpenAiChat),
            CHAT_STREAM.as_bytes().to_vec(),
        ),
        (
            "gemini",
            provider(Kind::Gemini),
            GEMINI_STREAM.as_bytes().to_vec(),
        ),
        (
            "converse",
            provider(Kind::BedrockConverse),
            converse_stream().into_bytes(),
        ),
    ]
}

const DECODER_TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "null",
    "true",
    "-1",
    "0",
    "4294967295",
    "1e400",
    "\"index\"",
    "\"type\"",
    "\"delta\"",
    "\"usage\"",
    "\"error\"",
    "\"message\"",
    "\"contentBlockIndex\"",
    "\"output_index\"",
    "\"candidates\"",
    "\"choices\"",
    "\"tool_calls\"",
    "event: error\n",
    "data: ",
    "\n\n",
];

/// Read `input` as an SSE stream into the provider's decoder. A refusal
/// (the provider's error, or a stream that ends without a turn) is a
/// non-empty text; a turn is whatever the stream held.
fn decode_judge(p: &Provider, input: &[u8]) -> Result<(), String> {
    let mut d = providers::decoder(p);
    let mut out = Vec::new();
    for e in sse_whole(input) {
        if let Err(e) = d.on_event(&e, &mut out) {
            return judge_wire_message(&e.message);
        }
    }
    match d.finish() {
        Ok(turn) => {
            // What the window does with a turn: its text, its calls, its
            // tokens.
            let _ = turn.message.text();
            let _ = turn.message.tool_calls().count();
            let _ = turn.usage.total();
            Ok(())
        }
        Err(e) => judge_wire_message(&e.message),
    }
}

/// A decoder's refusal is shown to the user. It may quote the provider's
/// own words, which can be long; it must not be empty or a debug print.
fn judge_wire_message(message: &str) -> Result<(), String> {
    if message.trim().is_empty() {
        return Err("an empty error from the decoder".to_owned());
    }
    for artefact in ["Some(", "Ok(", "Err(", "panicked", "unwrap"] {
        if message.contains(artefact) {
            return Err(format!("a debug artefact {artefact:?} in: {message:?}"));
        }
    }
    Ok(())
}

fn decoder_cases(name: &str, p: &Provider, cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let (p, owned) = (p.clone(), input.clone());
        expect_robust(&format!("decoder-{name}"), &what, &input, move || {
            decode_judge(&p, &owned)
        });
    }
}

#[test]
fn provider_never_panics_on_truncations() {
    for (name, p, seed) in decoder_seeds() {
        // Each seed is a whole turn.
        let mut d = providers::decoder(&p);
        let mut out = Vec::new();
        for e in sse_whole(&seed) {
            d.on_event(&e, &mut out).unwrap();
        }
        d.finish()
            .unwrap_or_else(|e| panic!("seed {name}: {}", e.message));
        decoder_cases(name, &p, truncation_cases(name, &seed));
    }
}

#[test]
fn provider_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_2000);
    for (name, p, seed) in decoder_seeds() {
        decoder_cases(
            name,
            &p,
            mutation_cases(&mut rng, name, &seed, DECODER_TOKENS),
        );
    }
}

#[test]
fn provider_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_2100);
    for (name, p, seed) in decoder_seeds() {
        decoder_cases(name, &p, hostile_cases(&mut rng, name, &seed));
        // Indices and token counts at the edges of every width, one field
        // at a time.
        let text = String::from_utf8(seed.clone()).unwrap();
        let mut cases = Vec::new();
        for field in [
            "\"index\":",
            "\"output_index\":",
            "\"contentBlockIndex\":",
            "\"input_tokens\":",
            "\"output_tokens\":",
            "\"inputTokens\":",
            "\"promptTokenCount\":",
        ] {
            for value in [
                "18446744073709551615",
                "-1",
                "1e400",
                "4294967296",
                "null",
                "\"0\"",
            ] {
                if text.contains(field) {
                    cases.push((
                        format!("every {field} set to {value}"),
                        text.replace(field, &format!("{field}{value},\"was\":"))
                            .into_bytes(),
                    ));
                }
            }
        }
        decoder_cases(name, &p, cases);
    }
    // A deeply nested data line and a megabyte of text in one event.
    let p = provider(Kind::Anthropic);
    let deep = format!(
        "event: content_block_delta\ndata: {}\n\n",
        bytes::deep_nesting("[", "", "]", 10_000)
    );
    let big = format!(
        "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\
         \"delta\":{{\"type\":\"text_delta\",\"text\":\"{}\"}}}}\n\n",
        "w".repeat(1 << 20)
    );
    decoder_cases(
        "anthropic",
        &p,
        vec![
            ("10 000 nested brackets".to_owned(), deep.into_bytes()),
            ("a megabyte of text".to_owned(), big.into_bytes()),
        ],
    );
}

/// `error_message` reads a provider's error body: JSON or text, never a
/// panic, a text body cut to 400 characters.
#[test]
fn provider_error_bodies_never_panic() {
    let seeds: [(&str, &[u8]); 4] = [
        ("anthropic", br#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#),
        ("gemini", br#"[{"error":{"code":429,"message":"Resource has been exhausted","status":"RESOURCE_EXHAUSTED"}}]"#),
        ("detail", br#"{"detail":"Not Found"}"#),
        ("text", b"502 Bad Gateway\r\n<html><body>upstream error</body></html>"),
    ];
    let mut rng = SplitMix64::new(0x0A3B_2200);
    for (name, seed) in seeds {
        let mut cases = truncation_cases(name, seed);
        cases.extend(mutation_cases(&mut rng, name, seed, DECODER_TOKENS));
        cases.extend(hostile_cases(&mut rng, name, seed));
        cases.push(("a megabyte of text".to_owned(), vec![b'e'; 1 << 20]));
        cases.push((
            "10 000 nested brackets".to_owned(),
            bytes::deep_nesting("[", "", "]", 10_000).into_bytes(),
        ));
        for (what, input) in cases {
            let owned = input.clone();
            expect_robust("error-body", &what, &input, move || {
                let message = providers::error_message(&owned);
                let is_json = serde_json::from_slice::<Value>(&owned).is_ok();
                if !is_json && message.chars().count() > 401 {
                    return Err(format!(
                        "a text body shown as {} characters",
                        message.chars().count()
                    ));
                }
                Ok(())
            });
        }
    }
    assert_eq!(providers::error_message(seeds[0].1), "Overloaded");
    assert_eq!(
        providers::error_message(seeds[1].1),
        "Resource has been exhausted"
    );
}

/// The providers' settings (`ai.json`'s `providers` list): a provider is
/// read whole or left out, and one that is read saves and reads back the
/// same; building its request never panics.
#[test]
fn provider_settings_never_panic() {
    let seeds: Vec<(String, Vec<u8>)> = providers::presets()
        .into_iter()
        .take(12)
        .map(|p| {
            (
                p.provider.id.clone(),
                p.provider.to_json().to_string().into_bytes(),
            )
        })
        .collect();
    let mut rng = SplitMix64::new(0x0A3B_2300);
    for (name, seed) in &seeds {
        let mut cases = truncation_cases(name, seed);
        cases.extend(mutation_cases(&mut rng, name, seed, DECODER_TOKENS));
        cases.extend(hostile_cases(&mut rng, name, seed));
        for (what, input) in cases {
            let owned = input.clone();
            expect_robust("provider-settings", &what, &input, move || {
                let Ok(v) = serde_json::from_slice::<Value>(&owned) else {
                    return Ok(());
                };
                let Some(p) = Provider::from_json(&v) else {
                    return Ok(());
                };
                let again = Provider::from_json(&p.to_json());
                if again.as_ref() != Some(&p) {
                    return Err("a provider read from its own settings came back different".into());
                }
                let msgs = [Message::user("hello")];
                let req = ChatRequest {
                    model: &p.model,
                    system: "s",
                    messages: &msgs,
                    tools: &[],
                    max_output: p.max_output,
                    effort: p.effort,
                };
                let _ = providers::request(&p, &req);
                let _ = providers::framing(&p);
                let _ = p.is_local();
                Ok(())
            });
        }
    }
}

// ---- usage (the ledger file) ---------------------------------------------------------

/// Two turns a few minutes ago, as the ledger writes them (one JSON object
/// per line).
fn ledger_text(now: u64) -> String {
    let entry = |at: u64, chat: &str, input: u64| {
        json!({"at": at, "provider": "anthropic", "model": "claude-opus-5-5", "chat": chat,
               "input": input, "cache_read": 10, "cache_write": 20, "output": 30, "cost": 0.25})
    };
    format!(
        "{}\n{}\n",
        entry(now - 300, "chat-1", 100),
        entry(now - 200, "chat-2", 200)
    )
}

/// Load the ledger from a file holding `input` and use it as the window
/// does: totals of a chat, a day and a month, the per-day chart, the CSV.
fn ledger_judge(path: &Path, input: &[u8], now: u64) -> Result<(), String> {
    std::fs::write(path, input).map_err(|e| format!("cannot write the test file: {e}"))?;
    let ledger = Ledger::load(Some(path.to_path_buf()));
    let _ = ledger.totals("chat-1", now);
    let _ = ledger.totals_for("chat-1", Some("anthropic"), now);
    let _ = ledger.per_day(now, 30, None);
    let _ = ledger.per_day(u64::MAX, u64::MAX, Some("anthropic"));
    let csv = ledger.csv();
    if csv.lines().count() != ledger.entries().len() + 1 {
        return Err("the CSV has not one line per turn".into());
    }
    Ok(())
}

fn ledger_cases(name: &str, cases: Vec<(String, Vec<u8>)>, now: u64) {
    let dir = scratch(&format!("ledger-{name}"));
    for (k, (what, input)) in cases.into_iter().enumerate() {
        let path = dir.join(format!("usage-{k}.jsonl"));
        let owned = input.clone();
        expect_robust("usage", &what, &input, move || {
            ledger_judge(&path, &owned, now)
        });
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const LEDGER_TOKENS: &[&str] = &[
    "{",
    "}",
    "\"",
    ":",
    ",",
    "\n",
    "null",
    "-1",
    "1e400",
    "18446744073709551615",
    "\"at\"",
    "\"input\"",
    "\"output\"",
    "\"cost\"",
    "\"chat\"",
];

#[test]
fn usage_never_panics_on_truncations() {
    let now = usage::now();
    ledger_cases(
        "cut",
        truncation_cases("ledger", ledger_text(now).as_bytes()),
        now,
    );
}

#[test]
fn usage_never_panics_on_mutations() {
    let now = usage::now();
    let seed = ledger_text(now);
    let mut rng = SplitMix64::new(0x0A3B_3000);
    ledger_cases(
        "mutated",
        mutation_cases(&mut rng, "ledger", seed.as_bytes(), LEDGER_TOKENS),
        now,
    );
    // The first turn stays as it was when only the lines after it change.
    let (first_line, tail) = seed.split_at(seed.find('\n').unwrap() + 1);
    let dir = scratch("ledger-known-good");
    let path = dir.join("usage.jsonl");
    for k in 0..MUTATIONS {
        let (mutated_tail, how) = mutated(&mut rng, tail.as_bytes(), LEDGER_TOKENS);
        let mut input = first_line.as_bytes().to_vec();
        input.extend_from_slice(&mutated_tail);
        std::fs::write(&path, &input).unwrap();
        let ledger = Ledger::load(Some(path.clone()));
        let first = ledger.entries().first();
        assert_eq!(
            first.map(|e| (e.chat.as_str(), e.usage.input, e.at)),
            Some(("chat-1", 100, now - 300)),
            "tail mutation {k} ({how})"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn usage_hostile_counts_are_handled() {
    let now = usage::now();
    let seed = ledger_text(now);
    let mut rng = SplitMix64::new(0x0A3B_3100);
    ledger_cases(
        "hostile",
        hostile_cases(&mut rng, "ledger", seed.as_bytes()),
        now,
    );
    // Every token count at the top of u64, in every field and in two turns
    // of one chat: the sums stay at the top instead of overflowing.
    let top = u64::MAX;
    let line = |chat: &str| {
        json!({"at": now - 60, "provider": "p", "model": "m", "chat": chat, "input": top,
               "cache_read": top, "cache_write": top, "output": top, "cost": 1e308})
        .to_string()
    };
    let text = format!("{}\n{}\n", line("c"), line("c"));
    ledger_cases(
        "top",
        vec![
            (
                "token counts at the top of u64".to_owned(),
                text.clone().into_bytes(),
            ),
            (
                "a megabyte line".to_owned(),
                format!("{{\"at\": {now}, \"chat\": \"{}\"}}\n", "c".repeat(1 << 20)).into_bytes(),
            ),
            (
                "10 000 nested brackets".to_owned(),
                bytes::deep_nesting("[", "", "]", 10_000).into_bytes(),
            ),
        ],
        now,
    );
    let dir = scratch("ledger-top");
    let path = dir.join("usage.jsonl");
    std::fs::write(&path, &text).unwrap();
    let ledger = Ledger::load(Some(path));
    let (chat, day, month) = ledger.totals("c", now);
    assert_eq!((chat.tokens, day.tokens, month.tokens), (top, top, top));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression (found by `usage_never_panics_on_mutations`): one byte that
/// is not UTF-8 in the ledger made the whole file unreadable, so every
/// earlier turn and its cost were lost to the budgets. Now only that line
/// is skipped.
#[test]
fn usage_a_bad_byte_spoils_only_its_line() {
    let now = usage::now();
    let mut text = ledger_text(now).into_bytes();
    let second = text.iter().position(|&b| b == b'\n').unwrap() + 3;
    text[second] = 0xFF;
    text.extend_from_slice(ledger_text(now).lines().nth(1).unwrap().as_bytes());
    text.push(b'\n');
    let dir = scratch("ledger-bad-byte");
    let path = dir.join("usage.jsonl");
    std::fs::write(&path, &text).unwrap();
    let chats: Vec<String> = Ledger::load(Some(path))
        .entries()
        .iter()
        .map(|e| e.chat.clone())
        .collect();
    assert_eq!(chats, ["chat-1", "chat-2"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression (found by the app's `ai_settings_hostile_counts_are_handled`,
/// input "10 000 per-provider budgets"): `Budgets::from_json` compared every
/// provider id with every kept one, so `ai.json` with 10 000 per-provider
/// budgets took longer than 2 s. It now reads them in one pass, and ids
/// that differ only in case still keep the later one, as `Budgets::set`.
#[test]
fn budgets_many_providers_read_in_time() {
    let many: serde_json::Map<String, Value> = (0..20_000)
        .map(|i| (format!("p{i}"), json!({"day_usd": i})))
        .collect();
    let per_provider = Value::Object(many);
    let input = per_provider.to_string().into_bytes();
    expect_robust(
        "budgets",
        "20 000 per-provider budgets",
        &input,
        move || {
            let b = usage::Budgets::from_json(None, Some(&per_provider));
            // "p0" has no limit (0 is not a limit), so it keeps no entry.
            if b.per_provider.len() == 19_999 {
                Ok(())
            } else {
                Err(format!("{} budgets kept", b.per_provider.len()))
            }
        },
    );
    // The same answer as entry by entry through `set`, for ids that differ
    // only in case and for an empty budget that drops an earlier one.
    let doc = json!({"A": {"day_usd": 1}, "B": {"day_usd": 2}, "a": {"day_usd": 3},
        "b": {}, "c": {"chat_tokens": 5}});
    let read = usage::Budgets::from_json(None, Some(&doc));
    let mut by_set = usage::Budgets::default();
    for (id, v) in doc.as_object().unwrap() {
        by_set.set(id, usage::Budget::from_json(v));
    }
    assert_eq!(read, by_set);
    assert_eq!(read.per_provider.len(), 2, "{read:?}");
}

/// Regression (found by `provider_hostile_counts_are_handled`): a stream
/// whose token count is the top of u64 panicked when the turn's tokens were
/// added up. The sum now stops at the top.
#[test]
fn provider_token_counts_at_the_top_do_not_overflow() {
    let stream = ANTHROPIC_STREAM.replace(
        "\"input_tokens\":120",
        "\"input_tokens\":18446744073709551615",
    );
    let p = provider(Kind::Anthropic);
    let mut d = providers::decoder(&p);
    let mut out = Vec::new();
    for e in sse_whole(stream.as_bytes()) {
        d.on_event(&e, &mut out).unwrap();
    }
    let turn = d.finish().unwrap();
    assert_eq!(turn.usage.input, u64::MAX);
    assert_eq!(turn.usage.total(), u64::MAX);
    assert_eq!(turn.usage.plus(turn.usage).output, 90);
}

/// A turn recorded and loaded again reads as written.
#[test]
fn usage_seed_reads_back() {
    let dir = scratch("ledger-seed");
    let path = dir.join("usage.jsonl");
    let mut ledger = Ledger::load(Some(path.clone()));
    let e = Entry {
        at: usage::now(),
        provider: "anthropic".into(),
        model: "m".into(),
        chat: "c".into(),
        usage: ai_core::Usage {
            input: 1,
            cache_read: 2,
            cache_write: 3,
            output: 4,
        },
        cost: Some(0.5),
    };
    ledger.record(e.clone()).unwrap();
    assert_eq!(Ledger::load(Some(path)).entries(), [e]);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- url ---------------------------------------------------------------------------

const URL_SEEDS: [(&str, &str); 4] = [
    ("anthropic", "https://api.anthropic.com/v1/messages"),
    ("local", "http://localhost:11434/v1"),
    ("ipv6", "http://[::1]:8080/x?y=1"),
    ("query", "https://example.com?key=abc"),
];

const URL_TOKENS: &[&str] = &[
    "https://", "http://", ":", "/", "?", "#", "[", "]", "@", "%", "%00", "65535", "65536", "-1",
    " ",
];

/// An address is read, or refused with a short sentence that names the
/// address (shown by its start when long) and never a secret in it.
fn url_judge(input: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(input);
    match Url::parse(&text) {
        Ok(u) => {
            if u.host.is_empty() || !u.path.starts_with('/') {
                return Err(format!("read an address without a host or path: {u:?}"));
            }
            Ok(())
        }
        Err(e) => {
            let message = e.to_string();
            check_quoting_sentence(&message)?;
            if !message.contains("address") {
                return Err(format!(
                    "an address error that does not say so: {message:?}"
                ));
            }
            Ok(())
        }
    }
}

fn url_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("url", &what, &input, move || url_judge(&owned));
    }
}

#[test]
fn url_never_panics_on_truncations() {
    for (name, seed) in URL_SEEDS {
        url_cases(truncation_cases(name, seed.as_bytes()));
    }
}

#[test]
fn url_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_4000);
    for (name, seed) in URL_SEEDS {
        url_cases(mutation_cases(&mut rng, name, seed.as_bytes(), URL_TOKENS));
    }
}

#[test]
fn url_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_4100);
    for (name, seed) in URL_SEEDS {
        url_cases(hostile_cases(&mut rng, name, seed.as_bytes()));
    }
    let long = format!("https://{}.example.com:99999/", "h".repeat(100_000));
    let cases: Vec<(String, Vec<u8>)> = [
        long.as_str(),
        "http://",
        "https://:443/",
        "http://[::1",
        "http://[::1]:x/",
        "http://host:4294967296/",
        "http://host:-1/",
        "ftp://example.com/",
        "https://exämple.com/ä",
        "http://\0/",
    ]
    .iter()
    .map(|u| (format!("{:.40}", u), u.as_bytes().to_vec()))
    .collect();
    url_cases(cases);
}

#[test]
fn url_errors_say_where() {
    // The address is named, with why it cannot be read.
    let err = Url::parse("ftp://example.com/").unwrap_err().to_string();
    assert_eq!(
        err,
        "cannot read the address \"ftp://example.com/\" (it does not start with http:// or https://)"
    );
    let err = Url::parse("http://host:99999/").unwrap_err().to_string();
    assert!(err.contains("port") && err.contains("host:99999"), "{err}");
    let err = Url::parse("http:///x").unwrap_err().to_string();
    assert!(err.contains("no host"), "{err}");
    // A long address is shown by its start and its length.
    let long = format!("ftp://{}", "h".repeat(10_000));
    let err = Url::parse(&long).unwrap_err().to_string();
    check_quoting_sentence(&err).unwrap();
    assert!(
        err.contains(&format!("({} bytes long)", long.len())),
        "{err}"
    );
    // A key in the address never reaches the message.
    let err = Url::parse("https://example.com:99999/v1?key=SECRET123")
        .unwrap_err()
        .to_string();
    assert!(!err.contains("SECRET123"), "{err}");
}

// ---- eventstream (AWS binary event stream; newer reader) ---------------------------

/// The Converse answer of [`converse_stream`] framed as Bedrock frames it:
/// one event-stream message per event.
fn eventstream_seed() -> Vec<u8> {
    let text = converse_stream();
    sse_whole(text.as_bytes())
        .iter()
        .flat_map(|e| {
            eventstream::encode(
                &[
                    (":message-type", H::Str("event".into())),
                    (":event-type", H::Str(e.event.clone())),
                    (":content-type", H::Str("application/json".into())),
                ],
                e.data.as_bytes(),
            )
            .unwrap()
        })
        .collect()
}

/// The messages of `input` (or its refusal), fed in pieces of `piece` bytes.
fn eventstream_read(
    input: &[u8],
    piece: usize,
) -> Result<Vec<eventstream::Message>, eventstream::FrameError> {
    let mut p = eventstream::Parser::new();
    let mut out = Vec::new();
    for chunk in input.chunks(piece.max(1)) {
        out.extend(p.feed(chunk)?);
    }
    p.finish()?;
    Ok(out)
}

/// The same messages or the same refusal whatever the pieces; a refusal is
/// a sentence naming the event stream and a byte; each message turns into
/// an event a decoder reads without a panic.
fn eventstream_judge(input: &[u8]) -> Result<(), String> {
    let whole = eventstream_read(input, input.len());
    let bytewise = eventstream_read(input, 1);
    let sevens = eventstream_read(input, 7);
    if whole != bytewise || whole != sevens {
        return Err("the answer depends on where the chunks end".to_owned());
    }
    match whole {
        Ok(messages) => {
            let mut d = providers::decoder(&provider(Kind::BedrockConverse));
            let mut out = Vec::new();
            for m in &messages {
                if let Err(e) = d.on_event(&eventstream::to_sse(m), &mut out) {
                    return judge_wire_message(&e.message);
                }
            }
            Ok(())
        }
        Err(e) => {
            let message = e.to_string();
            check_quoting_sentence(&message)?;
            if !(message.contains("event stream") || message.contains("event-stream"))
                || !message.contains("byte")
            {
                return Err(format!(
                    "an event-stream error that does not say where: {message:?}"
                ));
            }
            Ok(())
        }
    }
}

fn eventstream_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("eventstream", &what, &input, move || {
            eventstream_judge(&owned)
        });
    }
}

/// `bytes` with both checksums of the message at `at` written anew, so a
/// change inside it reaches the header and payload reader.
fn fix_checksums(bytes: &mut [u8], at: usize) {
    let Some(total) = bytes
        .get(at..at + 4)
        .map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize)
    else {
        return;
    };
    if bytes.len() < at + 12 {
        return;
    }
    let prelude = codec::checksum::crc32(&bytes[at..at + 8]);
    bytes[at + 8..at + 12].copy_from_slice(&prelude.to_be_bytes());
    if total >= 16 && at + total <= bytes.len() {
        let crc = codec::checksum::crc32(&bytes[at..at + total - 4]);
        bytes[at + total - 4..at + total].copy_from_slice(&crc.to_be_bytes());
    }
}

/// Where each message of a valid stream starts.
fn message_starts(bytes: &[u8]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut at = 0;
    while let Some(b) = bytes.get(at..at + 4) {
        starts.push(at);
        at += u32::from_be_bytes(b.try_into().unwrap()) as usize;
    }
    starts
}

#[test]
fn eventstream_never_panics_on_truncations() {
    let seed = eventstream_seed();
    assert_eq!(eventstream_read(&seed, 5).unwrap().len(), 8);
    eventstream_cases(truncation_cases("converse", &seed));
}

#[test]
fn eventstream_never_panics_on_mutations() {
    let seed = eventstream_seed();
    let mut rng = SplitMix64::new(0x0A3B_5000);
    eventstream_cases(mutation_cases(&mut rng, "converse", &seed, &[]));
    // Byte changes inside one message, its checksums made right again: the
    // header reader and the decoder get the damaged bytes.
    let starts = message_starts(&seed);
    let mut cases = Vec::new();
    for k in 0..MUTATIONS * 2 {
        let at = starts[rng.index(starts.len())];
        let total = u32::from_be_bytes(seed[at..at + 4].try_into().unwrap()) as usize;
        let mut input = seed.clone();
        for _ in 0..1 + rng.index(3) {
            let i = at + 12 + rng.index(total - 16);
            input[i] = rng.byte();
        }
        fix_checksums(&mut input, at);
        cases.push((
            format!("message at byte {at} changed inside, case {k}"),
            input,
        ));
    }
    eventstream_cases(cases);
}

#[test]
fn eventstream_hostile_counts_are_handled() {
    let seed = eventstream_seed();
    let starts = message_starts(&seed);
    let mut cases = Vec::new();
    // Each length field of each message at the edges of u32, its prelude
    // checksum made right so the length is used.
    for &at in &starts {
        for field in [0, 4] {
            for &value in fuzzkit::bytes::HOSTILE_U32 {
                let mut input = seed.clone();
                input[at + field..at + field + 4].copy_from_slice(&value.to_be_bytes());
                fix_checksums(&mut input, at);
                cases.push((
                    format!("message at byte {at}, field {field} = {value}"),
                    input,
                ));
            }
        }
    }
    // A header block of 60 000 distinct true headers (made here: `encode`
    // checks each name against every earlier one, which takes most of a
    // minute for this many in a debug build), and a header whose text
    // length runs past the block.
    let mut block = Vec::new();
    for i in 0..60_000 {
        let name = format!("h{i}");
        block.push(name.len() as u8);
        block.extend_from_slice(name.as_bytes());
        block.push(0);
    }
    cases.push(("60 000 headers".to_owned(), frame(&block, b"{}")));
    let mut runs_past = eventstream::encode(&[("a", H::Str("xyz".into()))], b"").unwrap();
    runs_past[12 + 3] = 0xFF; // the text length's high byte
    fix_checksums(&mut runs_past, 0);
    cases.push(("a header text running past its block".to_owned(), runs_past));
    cases.push(("64 MiB of zeros".to_owned(), vec![0; 64 << 20]));
    eventstream_cases(cases);
}

#[test]
fn eventstream_errors_say_where() {
    let seed = eventstream_seed();
    let starts = message_starts(&seed);
    // A flipped byte in the third message's payload: its checksum fails,
    // and the message's place is named.
    let mut damaged = seed.clone();
    damaged[starts[2] + 40] ^= 0x01;
    let err = eventstream_read(&damaged, 64).unwrap_err().to_string();
    assert!(err.contains(&format!("at byte {}", starts[2])), "{err}");
    // A stream cut inside the fourth message.
    let err = eventstream_read(&seed[..starts[3] + 20], 64)
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with(&format!(
            "the event stream ended inside the event-stream message at byte {}",
            starts[3]
        )),
        "{err}"
    );
    // A header name of 200 characters given twice is shown by its start and
    // its length (encode refuses a name twice, so the block is made here).
    let mut block = Vec::new();
    for _ in 0..2 {
        block.push(200);
        block.extend_from_slice("n".repeat(200).as_bytes());
        block.push(0); // type 0: true, no value bytes
    }
    let err = eventstream_read(&frame(&block, b""), 64)
        .unwrap_err()
        .to_string();
    check_sentence(&err).unwrap();
    assert!(
        err.contains("appears twice") && err.contains("(200 bytes long)"),
        "{err}"
    );
    // A name with a control character in it is not copied as it is.
    let block = [3, b'a', 0x1B, b'b', 99];
    let err = eventstream_read(&frame(&block, b""), 64)
        .unwrap_err()
        .to_string();
    check_sentence(&err).unwrap();
    assert!(
        err.contains("header \"a?b\" has the unknown type 99"),
        "{err}"
    );
}

/// One event-stream message around a header block and a payload, with its
/// lengths and both checksums.
fn frame(block: &[u8], payload: &[u8]) -> Vec<u8> {
    let total = (12 + block.len() + payload.len() + 4) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&(block.len() as u32).to_be_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(block);
    out.extend_from_slice(payload);
    out.extend_from_slice(&[0; 4]);
    fix_checksums(&mut out, 0);
    out
}

// ---- ini (the AWS config and credentials files; newer reader) ----------------------

const INI_SEED: &str = "[default]\nregion = eu-west-1\noutput = json\n\n\
[profile dev]\nregion = us-east-1\nsso_session = corp\ns3 =\n  max_concurrent_requests = 20\n\n\
[sso-session corp]\nsso_region = us-east-1\nsso_start_url = https://example.awsapps.com/start\n";

const INI_TOKENS: &[&str] = &[
    "[",
    "]",
    "=",
    "#",
    ";",
    " ",
    "\t",
    "\n",
    "\r\n",
    "profile ",
    "sso-session ",
    "default",
    "\u{feff}",
];

/// Lenient: any text gives sections; no entry has an empty key or a line
/// end, and the first section is `[default]` with its region when the text
/// before it was not touched.
fn ini_judge(input: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(input);
    let sections = ai_core::auth::ini::parse(&text);
    for s in &sections {
        if let Some((k, v)) = s
            .entries
            .iter()
            .find(|(k, v)| k.is_empty() || k.contains('\n') || v.contains('\n'))
        {
            return Err(format!("an entry read as {k:?} = {v:?}"));
        }
    }
    Ok(())
}

fn ini_cases(cases: Vec<(String, Vec<u8>)>) {
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("ini", &what, &input, move || ini_judge(&owned));
    }
}

#[test]
fn ini_never_panics_on_truncations() {
    ini_cases(truncation_cases("config", INI_SEED.as_bytes()));
}

#[test]
fn ini_never_panics_on_mutations() {
    let mut rng = SplitMix64::new(0x0A3B_6000);
    ini_cases(mutation_cases(
        &mut rng,
        "config",
        INI_SEED.as_bytes(),
        INI_TOKENS,
    ));
    let prefix_end = INI_SEED.find("\n\n").unwrap() + 2;
    let (prefix, tail) = INI_SEED.split_at(prefix_end);
    for k in 0..MUTATIONS {
        let (mutated_tail, how) = mutated(&mut rng, tail.as_bytes(), INI_TOKENS);
        let text = format!("{prefix}{}", String::from_utf8_lossy(&mutated_tail));
        // (A later `region` line can join this section when the mutation
        // deletes the next heading, so the first entry is compared.)
        let sections = ai_core::auth::ini::parse(&text);
        let first = sections.first().unwrap();
        assert_eq!(first.name, "default", "tail mutation {k} ({how})");
        assert_eq!(
            first.entries.first(),
            Some(&("region".to_owned(), "eu-west-1".to_owned())),
            "tail mutation {k} ({how})"
        );
    }
}

#[test]
fn ini_hostile_counts_are_handled() {
    let mut rng = SplitMix64::new(0x0A3B_6100);
    ini_cases(hostile_cases(&mut rng, "config", INI_SEED.as_bytes()));
    ini_cases(vec![
        (
            "a megabyte line".to_owned(),
            "x".repeat(1 << 20).into_bytes(),
        ),
        (
            "100 000 sections".to_owned(),
            "[profile p]\na = 1\n".repeat(100_000).into_bytes(),
        ),
        (
            "100 000 indented settings".to_owned(),
            format!("[default]\ns3 =\n{}", "  k = v\n".repeat(100_000)).into_bytes(),
        ),
        (
            "10 000 nested brackets".to_owned(),
            bytes::deep_nesting("[", "", "]", 10_000).into_bytes(),
        ),
    ]);
}

// ---- the kept sign-in record (oauth::store; newer reader) ---------------------------

fn record() -> Record {
    Record {
        tokens: Some(TokenSet {
            access_token: "ACCESS-TOKEN-VALUE".into(),
            token_type: "Bearer".into(),
            saved_at: 1_766_448_000,
            expires_at: Some(1_766_451_600),
            refresh_token: Some("REFRESH-TOKEN-VALUE".into()),
            id_token: None,
            scope: Some(vec!["openid".into()]),
            earliest_refresh_at: None,
        }),
        client_id: Some("client".into()),
        account: Some("someone".into()),
        subject: None,
        plan_usage: None,
    }
}

/// A kept record is read, or refused with the one fixed sentence that never
/// shows what was kept.
fn record_judge(input: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(input);
    match store::decode_record(&text) {
        Ok(_) => Ok(()),
        Err(e) => {
            let message = e.to_string();
            check_sentence(&message)?;
            if message.contains("TOKEN-VALUE") {
                return Err(format!("a refusal shows the kept token: {message:?}"));
            }
            Ok(())
        }
    }
}

#[test]
fn oauth_record_never_panics() {
    let seed = store::encode_record(&record());
    assert_eq!(store::decode_record(&seed).unwrap(), record());
    let mut rng = SplitMix64::new(0x0A3B_7000);
    let mut cases = truncation_cases("record", seed.as_bytes());
    cases.extend(mutation_cases(
        &mut rng,
        "record",
        seed.as_bytes(),
        &["=", "-", "_", "+", "/"],
    ));
    // Mutations of the JSON inside, written in base64url again.
    let json = record_json();
    for k in 0..MUTATIONS {
        let (inner, how) = mutated(&mut rng, json.as_bytes(), DECODER_TOKENS);
        cases.push((
            format!("record JSON mutation {k} ({how})"),
            codec::base64::encode_url(&inner).into_bytes(),
        ));
    }
    for k in 0..HOSTILE {
        let mut inner = json.clone().into_bytes();
        bytes::replace_number(&mut rng, &mut inner, HOSTILE_NUMBERS, json.len() * 2);
        cases.push((
            format!("record JSON with a hostile number, case {k}"),
            codec::base64::encode_url(&inner).into_bytes(),
        ));
    }
    cases.push((
        "10 000 nested brackets".to_owned(),
        codec::base64::encode_url(bytes::deep_nesting("[", "", "]", 10_000).as_bytes())
            .into_bytes(),
    ));
    for (what, input) in cases {
        let owned = input.clone();
        expect_robust("oauth-record", &what, &input, move || record_judge(&owned));
    }
}

fn record_json() -> String {
    let kept = store::encode_record(&record());
    String::from_utf8(codec::base64::decode_url(&kept).unwrap()).unwrap()
}

/// A value kept in parts whose first entry is damaged, or whose parts are
/// missing, is refused with a sentence; never a panic or a huge allocation.
#[test]
fn oauth_parts_never_panic() {
    for first in [
        "osparts:",
        "osparts::",
        "osparts:0:x",
        "osparts:65:x",
        "osparts:18446744073709551616:x",
        "osparts:-1:x",
        "osparts:2:x",
        "osparts:64:x",
        "osparts:3",
    ] {
        let owned = first.to_owned();
        expect_robust("oauth-parts", first, first.as_bytes(), move || {
            let kept = MemoryStore::default();
            kept.set("n", &owned).map_err(|e| format!("store: {e}"))?;
            kept.set("n.p1", "y").map_err(|e| format!("store: {e}"))?;
            match store::get_long(&kept, "n") {
                Ok(_) => Ok(()),
                Err(e) => check_sentence(&e.to_string()),
            }
        });
    }
}

// ---- The harness itself ------------------------------------------------------------

#[test]
fn the_oracle_can_fail() {
    assert!(url_judge(b"https://example.com/").is_ok());
    assert!(judge_wire_message("").is_err());
    assert!(judge_wire_message("Some(3)").is_err());
    assert!(judge_wire_message("Overloaded").is_ok());
    // A reader that answers differently by chunk is caught: here two
    // streams that differ are compared as if they were one.
    assert_ne!(
        sse_whole(b"data: a\n\n"),
        sse_whole(b"data: b\n\n"),
        "the comparison the SSE judge makes can fail"
    );
    let panicked = match run_guarded(|| -> u8 { panic!("planted") }, LIMIT) {
        Outcome::Panicked(m) => m,
        other => panic!("expected a panic, got {other:?}"),
    };
    assert_eq!(panicked, "planted");
}
