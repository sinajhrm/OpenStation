//! The RAPID fuzzer, in-process (M1-a2b): its parts, a fixed-seed run, and
//! the regression files it has found.
//!
//! The 60-second run with worker processes is `examples/rapid_fuzz.rs`;
//! these tests run on every `cargo test`, so in CI on every system.

#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::print_stdout
)]

mod common;
mod fuzz;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fuzz::mutate::{self, Donors, TokenOp};
use fuzz::oracle::{self, Failure, Novelty, Targets};
use fuzz::{Check, Engine, TARGETS, dict, minimize, run_guarded_once, run_in_process, seeds};
use fuzzkit::ddmin::Budget;
use fuzzkit::rng::SplitMix64;
use rapid_core::diag::Diagnostic;
use rapid_core::lexer::{Span, TokenKind, lex};

/// Long enough for the largest corpus file through every stage in a debug
/// build on a slow CI runner.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Inputs `fixed_seed_smoke` runs (`FUZZ_SMOKE_ITERATIONS` overrides it for
/// a longer local run). The brief planned 3,000 and asked for a count that
/// keeps the test near 10 s in a debug build: on the development PC, with
/// other builds running, 500 took 10.4 s and 1,000 took 27.1 s.
const SMOKE_ITERATIONS: u64 = 500;

const SMALL: &str = "MODULE m\nPROC p()\n    x := 1;\n    y := x + 2;\nENDPROC\nENDMODULE\n";

fn targets() -> Targets {
    Targets::new().unwrap()
}

#[test]
fn token_mutation_stays_lossless() {
    // The token texts join back to the input, for every seed.
    for seed in seeds::load().unwrap() {
        assert_eq!(
            mutate::token_texts(&seed.text).concat(),
            seed.text,
            "{}",
            seed.name
        );
    }
    // Each operation changes exactly the tokens it names.
    let tokens = mutate::token_texts(SMALL);
    let dict = vec!["ZZZ".to_owned()];
    let mut rng = SplitMix64::new(4);
    for _ in 0..50 {
        let deleted = mutate::apply_token_op(TokenOp::Delete, &mut rng, SMALL, &dict).unwrap();
        assert!(
            (0..tokens.len()).any(|i| {
                let mut t = tokens.clone();
                t.remove(i);
                t.concat() == deleted
            }),
            "{deleted:?} is not the input less one token"
        );
        let doubled = mutate::apply_token_op(TokenOp::Duplicate, &mut rng, SMALL, &dict).unwrap();
        assert!(
            (0..tokens.len()).any(|i| {
                let mut t = tokens.clone();
                t.insert(i, tokens[i]);
                t.concat() == doubled
            }),
            "{doubled:?} is not the input with one token repeated"
        );
        let swapped = mutate::apply_token_op(TokenOp::Swap, &mut rng, SMALL, &dict).unwrap();
        assert!(
            (0..tokens.len()).any(|i| (0..tokens.len()).any(|j| {
                let mut t = tokens.clone();
                t.swap(i, j);
                i != j && t.concat() == swapped
            })),
            "{swapped:?} is not the input with two tokens swapped"
        );
        let replaced = mutate::apply_token_op(TokenOp::Replace, &mut rng, SMALL, &dict).unwrap();
        assert!(
            (0..tokens.len()).any(|i| {
                let mut t = tokens.clone();
                t[i] = "ZZZ";
                t.concat() == replaced
            }),
            "{replaced:?} is not the input with one token replaced"
        );
    }
    // Nothing to work on.
    assert_eq!(
        mutate::apply_token_op(TokenOp::Delete, &mut rng, "", &dict),
        None
    );
    assert_eq!(
        mutate::apply_token_op(TokenOp::Swap, &mut rng, "x", &dict),
        None
    );
    assert_eq!(
        mutate::apply_token_op(TokenOp::Replace, &mut rng, "x", &[]),
        None
    );
}

#[test]
fn dictionary_keywords_lex_as_keywords() {
    assert_eq!(
        dict::KEYWORDS.len(),
        59,
        "the kernel lists 59 reserved words"
    );
    for word in dict::KEYWORDS {
        for spelling in [word.to_string(), word.to_lowercase()] {
            let tokens = lex(&spelling);
            assert!(
                matches!(tokens.as_slice(), [t] if matches!(t.kind, TokenKind::Keyword(_))),
                "{spelling:?} lexes as {tokens:?}, not one keyword"
            );
        }
    }
    for name in dict::NAMES {
        assert!(
            lex(name)
                .iter()
                .all(|t| !matches!(t.kind, TokenKind::Keyword(_))),
            "{name} is in NAMES but lexes as a keyword"
        );
    }
    let all = dict::dictionary();
    assert!(
        all.iter().any(|t| t == "MoveL"),
        "builtin names are missing"
    );
    assert!(all.len() > 600, "only {} entries", all.len());
    assert!(all.iter().all(|t| !t.is_empty()));
}

#[test]
fn splice_inserts_a_statement_text() {
    let donor = "MODULE d\nPROC q()\n    MoveL p1, v100, fine, tool0;\n    IF a THEN\n        b := 2;\n    ENDIF\nENDPROC\nENDMODULE\n";
    let donors = Donors::from_texts([donor]);
    let pieces = donors.pieces();
    for want in [
        "MoveL p1, v100, fine, tool0;",
        "b := 2;",
        "IF a THEN\n        b := 2;\n    ENDIF",
    ] {
        assert!(
            pieces.iter().any(|p| p == want),
            "{want:?} missing from {pieces:?}"
        );
    }
    // Only one piece, so the test knows what goes in.
    let one = Donors::from_texts([
        "MODULE d\nPROC q()\n    MoveL p1, v100, fine, tool0;\nENDPROC\nENDMODULE\n",
    ]);
    let movel = "MoveL p1, v100, fine, tool0;";
    assert!(one.pieces().iter().any(|p| p == movel));
    let only = Donors::from_texts(["MODULE d\nVAR num k := 3;\nENDMODULE\n"]);
    assert_eq!(only.pieces(), ["VAR num k := 3;"]);

    let mut rng = SplitMix64::new(9);
    let points = mutate::insertion_points(SMALL);
    for _ in 0..30 {
        let out = mutate::splice(&mut rng, SMALL, &only, false).unwrap();
        let inserted = "\nVAR num k := 3;\n";
        assert!(
            points
                .iter()
                .any(|&at| mutate::insert_at(SMALL, at, inserted) == out),
            "{out:?} is not the input with the piece at a ';' or line end"
        );
        let replaced = mutate::splice(&mut rng, SMALL, &only, true).unwrap();
        assert!(
            replaced == SMALL.replacen("x := 1;", "VAR num k := 3;", 1)
                || replaced == SMALL.replacen("y := x + 2;", "VAR num k := 3;", 1),
            "{replaced:?} did not replace one statement"
        );
    }
    // No donor piece, or no statement to replace: nothing happens.
    assert_eq!(
        mutate::splice(&mut rng, SMALL, &Donors::default(), false),
        None
    );
    assert_eq!(mutate::splice(&mut rng, "MODULE m", &only, true), None);
}

#[test]
fn mutate_respects_the_cap_and_names_what_it_did() {
    let seeds = seeds::load().unwrap();
    let donors = Donors::from_texts(seeds.iter().map(|s| s.text.as_str()));
    let dict = dict::dictionary();
    let mut rng = SplitMix64::new(77);
    let big = SMALL.repeat(mutate::MAX_INPUT / SMALL.len() + 10);
    let mut kinds = std::collections::BTreeSet::new();
    for i in 0..400 {
        let base = if i % 50 == 0 {
            big.as_str()
        } else {
            seeds[i % seeds.len()].text.as_str()
        };
        let (out, applied) = mutate::mutate(&mut rng, base, &dict, &donors);
        assert!(out.len() <= mutate::MAX_INPUT, "{} bytes", out.len());
        assert!(applied.len() <= 8);
        kinds.extend(applied);
    }
    for kind in [
        "token-delete",
        "splice-insert",
        "splice-replace",
        "depth-if",
        "depth-paren",
        "delete-line",
        "flip-bit",
    ] {
        assert!(kinds.contains(kind), "{kind} never happened: {kinds:?}");
    }
}

#[test]
fn oracle_accepts_every_corpus_file() {
    let seeds = seeds::load().unwrap();
    assert!(seeds.len() >= 110, "only {} seeds", seeds.len());
    let t = targets();
    let mut failures = Vec::new();
    for seed in &seeds {
        for tag in 0..TARGETS {
            if let Err(f) = t.run(&seed.text, tag) {
                failures.push(format!("{}: {f}", seed.name));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failure(s):\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// The cargo-fuzz targets `lex` and `parse` check parts of what `roundtrip`
/// checks (`run_lex`, `run_parse`, `run_one`): on every corpus file and
/// target the parts agree with the whole, and `run_lex` says "lexes clean"
/// exactly when the corpus helper does.
#[test]
fn oracle_stages_are_parts_of_the_whole() {
    let t = targets();
    let mut runs = 0;
    for seed in seeds::load().unwrap() {
        for tag in 0..TARGETS {
            let target = t.get(tag);
            let clean = oracle::run_lex(&seed.text, target)
                .unwrap_or_else(|f| panic!("{} lex: {f}", seed.name));
            assert_eq!(
                clean,
                common::lexes_clean(&seed.text, target),
                "{} (target {tag})",
                seed.name
            );
            let front = oracle::run_parse(&seed.text, target)
                .unwrap_or_else(|f| panic!("{} parse: {f}", seed.name));
            let whole = oracle::run_one(&seed.text, target)
                .unwrap_or_else(|f| panic!("{} round trip: {f}", seed.name));
            assert_eq!(front, whole, "{} (target {tag})", seed.name);
            runs += 1;
        }
    }
    assert!(runs >= 330, "only {runs} runs");
    // A lexical error is reported as such, not as a failure.
    assert_eq!(oracle::run_lex("x := \"open;\n", None), Ok(false));
    assert_eq!(oracle::run_lex("x := 1;\n", t.get(1)), Ok(true));
}

/// The committed dictionary of the cargo-fuzz targets
/// (`fuzz/dict/rapid.dict`) is the fuzzer's dictionary in libFuzzer's
/// format; `OPENSTATION_BLESS=1` rewrites it after `dict.rs` changes.
#[test]
fn dict_file_matches_the_dictionary() {
    let path: PathBuf = dict::LIBFUZZER_DICT
        .iter()
        .fold(PathBuf::from(env!("CARGO_MANIFEST_DIR")), |p, part| {
            p.join(part)
        });
    common::compare_or_bless(&path, &dict::libfuzzer_dictionary());
}

/// Read one libFuzzer dictionary line back to its bytes, by the rules of
/// https://llvm.org/docs/LibFuzzer.html "Dictionaries" (`\\`, `\"`, `\xAB`,
/// an optional `name=` before the quotes); written apart from
/// `dict::libfuzzer_entry` so that the test checks it.
fn read_dict_entry(line: &str) -> Option<Vec<u8>> {
    let quoted = &line[line.find('"')?..];
    let inner = quoted.strip_prefix('"')?.strip_suffix('"')?;
    let bytes = inner.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => match bytes.get(i + 1)? {
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                }
                b'"' => {
                    out.push(b'"');
                    i += 2;
                }
                b'x' => {
                    let hex = inner.get(i + 2..i + 4)?;
                    out.push(u8::from_str_radix(hex, 16).ok()?);
                    i += 4;
                }
                _ => return None,
            },
            // An unescaped quote would end the entry early.
            b'"' => return None,
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    Some(out)
}

#[test]
fn libfuzzer_entries_read_back() {
    for (token, want) in [
        ("MoveL", "\"MoveL\""),
        ("\"a\"\"b\"", "\"\\\"a\\\"\\\"b\\\"\""),
        ("\"\\\\\"", "\"\\\"\\\\\\\\\\\"\""),
        ("\r\n", "\"\\x0D\\x0A\""),
        ("\0", "\"\\x00\""),
        ("\u{e9}", "\"\\xC3\\xA9\""),
        ("\t", "\"\\x09\""),
        ("~", "\"~\""),
    ] {
        assert_eq!(dict::libfuzzer_entry(token), want, "{token:?}");
    }
    // Every entry of the generated file reads back to a dictionary token,
    // each token appears once, and nothing else is in the file.
    let text = dict::libfuzzer_dictionary();
    let tokens = dict::dictionary();
    let mut read = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let bytes = read_dict_entry(line).unwrap_or_else(|| panic!("unreadable line {line:?}"));
        let token = String::from_utf8(bytes).unwrap();
        assert!(
            tokens.contains(&token),
            "{token:?} is not in the dictionary"
        );
        assert!(!read.contains(&token), "{token:?} appears twice");
        read.push(token);
    }
    for token in &tokens {
        assert!(read.contains(token), "{token:?} is missing from the file");
    }
}

#[test]
fn oracle_accepts_the_empty_input() {
    let t = targets();
    for text in ["", "\n", " \t\r\n", "!"] {
        for tag in 0..TARGETS {
            let novelty = t.run(text, tag).unwrap_or_else(|f| panic!("{text:?}: {f}"));
            assert!(
                novelty.features.iter().any(|f| f.starts_with("outcome:")),
                "{novelty:?}"
            );
        }
    }
}

#[test]
fn oracle_features_give_shapes_not_names() {
    assert_eq!(
        oracle::shape("'move_to' takes 2 required arguments, but 1 was given"),
        "'_' takes # required arguments, but # was given"
    );
    assert_eq!(
        oracle::shape("unknown name p10 in MoveL"),
        oracle::shape("unknown name p20 in MoveJ")
    );
    assert_eq!(
        oracle::signature("panic: index out of bounds: the len is 5 but the index is 7\nmore"),
        oracle::signature("panic: index out of bounds: the len is 9 but the index is 12")
    );
    assert_ne!(oracle::signature("I3: a"), oracle::signature("I4: a"));
    // Two inputs with the same kind of mistake show nothing new the second
    // time; a different mistake does.
    let t = targets();
    let mut seen = oracle::NoveltySet::default();
    let first = t
        .run("MODULE m\nPROC p()\nx ?= 1;\nENDPROC\nENDMODULE\n", 0)
        .unwrap();
    assert!(seen.observe(&first));
    let same = t
        .run("MODULE n\nPROC q()\nyy ?= 22;\nENDPROC\nENDMODULE\n", 0)
        .unwrap();
    assert!(!seen.observe(&same), "{same:?}");
    let other = t.run("MODULE m\nPROC p()\nENDMODULE\n", 0).unwrap();
    assert!(seen.observe(&other));
}

#[test]
fn engine_reports_a_planted_panic() {
    const MARKER: &str = "PLANTED_PANIC_MARKER";
    let check: Check = Arc::new(|text: &str, _tag| {
        if text.contains(MARKER) {
            panic!("planted panic on the marker");
        }
        Ok(Novelty::default())
    });
    // Directly: the guard catches the panic and keeps its message.
    let record = run_guarded_once(&check, MARKER, 0, TIMEOUT).unwrap_err();
    assert_eq!(record, "panic: planted panic on the marker");
    assert!(run_guarded_once(&check, "fine", 0, TIMEOUT).is_ok());

    // Through the engine: the first input is the empty one, then the seed.
    let seeds = vec![seeds::Seed {
        name: "planted.mod".to_owned(),
        text: format!("MODULE m\n! {MARKER}\nENDMODULE\n"),
    }];
    let mut engine = Engine::new(1, &seeds);
    let crash = run_in_process(&mut engine, &check, 100, TIMEOUT).unwrap_err();
    assert_eq!(crash.record, "panic: planted panic on the marker");
    assert_eq!(crash.input.origin, "planted.mod");
    assert!(crash.input.text.contains(MARKER));
    assert_eq!(crash.signature(), "panic: planted panic on the marker");
}

#[test]
fn oracle_flags_an_internal_error_message() {
    let source = "MODULE m\nPROC p()\n    x := \"\u{e9}\";\nENDPROC\nENDMODULE\n";
    let x = source.find('x').unwrap();
    let well = Diagnostic::error(
        Span {
            start: x,
            end: x + 1,
        },
        "a clear message",
    );
    assert_eq!(
        oracle::check_hygiene("check", source, std::slice::from_ref(&well)),
        Ok(())
    );
    let end = Diagnostic::error(
        Span {
            start: source.len(),
            end: source.len(),
        },
        "expected ENDMODULE, found end of file",
    );
    assert_eq!(oracle::check_hygiene("parse", source, &[end]), Ok(()));

    let expect = |d: Diagnostic, what: &str| {
        let f: Failure = oracle::check_hygiene("parse", source, &[well.clone(), d]).unwrap_err();
        assert_eq!(f.invariant, "I3");
        assert!(f.what.contains(what), "{f}");
        assert!(f.record().starts_with("I3: "), "{f}");
    };
    expect(
        Diagnostic::error(
            Span { start: 0, end: 0 },
            "internal parser failure on this file - please report it",
        ),
        "internal error (internal parser failure)",
    );
    expect(
        Diagnostic::error(
            Span {
                start: x,
                end: x + 1,
            },
            "internal lowering error: jump patch index out of range",
        ),
        "internal error (internal lowering error)",
    );
    let inside_e = source.find('\u{e9}').unwrap() + 1;
    expect(
        Diagnostic::error(
            Span {
                start: inside_e,
                end: inside_e + 1,
            },
            "m",
        ),
        "span is not a range of whole characters",
    );
    expect(
        Diagnostic::error(
            Span {
                start: x,
                end: source.len() + 1,
            },
            "m",
        ),
        "span is not a range of whole characters",
    );
    expect(
        Diagnostic::error(Span { start: x, end: x }, "two\nlines"),
        "line break",
    );
    expect(Diagnostic::error(Span { start: x, end: x }, ""), "empty");
    expect(
        Diagnostic::error(Span { start: x, end: x }, "trailing "),
        "white space",
    );
}

#[test]
fn oracle_wants_a_fixpoint_after_a_lexical_error_too() {
    // An unterminated string: the input has a lexical error.
    let source = "MODULE m\nPROC p()\nx := \"abc;\ny := 1;\nENDPROC\nENDMODULE\n";
    assert!(
        lex(source)
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Error(_))),
        "the test input must have a lexical error"
    );
    let formatted = rapid_core::format::format_source(source);
    assert_ne!(
        formatted, source,
        "the formatter must change the test input"
    );
    // The formatter's own text passes.
    assert_eq!(oracle::check_round_trip(source, &formatted, None), Ok(()));
    // A "formatted" text that still has the error but that the formatter
    // would change again is an I4 failure.
    let f = oracle::check_round_trip(source, source, None).unwrap_err();
    assert_eq!(f.invariant, "I4", "{f}");
    assert!(f.what.contains("lexical error is not a fixpoint"), "{f}");
}

#[test]
fn minimizer_shrinks_a_rapid_input_to_the_marker() {
    let input = "MODULE m\nVAR num a := 1;\nPROC p()\n    x := 1;\n    Marker;\n    y := 2;\nENDPROC\nENDMODULE\n";
    let budget = Budget {
        max_candidates: 5_000,
        max_time: Duration::from_secs(60),
    };
    let planted = |c: &str| c.contains("Marker").then(|| "I3: planted".to_owned());
    let mut asked = 0;
    let out = minimize(input, "I3: planted", budget, |c| {
        asked += 1;
        planted(c)
    });
    assert_eq!(out, "Marker");
    assert!(asked > 3);

    // A candidate that fails another way does not count: here inputs of 30
    // bytes or fewer fail with another signature, so the result keeps 31.
    let out = minimize(input, "I3: planted", budget, |c| {
        if !c.contains("Marker") {
            None
        } else if c.len() > 30 {
            Some("I3: planted".to_owned())
        } else {
            Some("I4: another failure".to_owned())
        }
    });
    assert!(out.contains("Marker"), "{out:?}");
    assert_eq!(out.len(), 31, "{out:?}");

    // An input that fails when empty shrinks to nothing.
    assert_eq!(
        minimize(input, "hang", budget, |_| Some("hang".to_owned())),
        ""
    );
}

/// Inputs nested 500 levels deep (inside the parser's 512-level guard: the
/// checker, formatter and lowering then recurse 500 levels on the caller's
/// stack) and 600 levels deep (refused by the guard) pass every invariant
/// on a thread with the standard library's default stack.
#[test]
fn deep_nesting_inside_and_beyond_the_guard() {
    let check = fuzz::oracle_check().unwrap();
    for depth in [500, 600] {
        let ifs = mutate::nested_ifs_module(depth);
        let parens = format!(
            "MODULE FuzzDepth\nPROC main()\n    x := {}1{};\nENDPROC\nENDMODULE\n",
            "(".repeat(depth),
            ")".repeat(depth)
        );
        for (what, text) in [("IF blocks", &ifs), ("parentheses", &parens)] {
            for tag in 0..TARGETS {
                if let Err(record) = run_guarded_once(&check, text, tag, TIMEOUT) {
                    panic!("{depth} nested {what}, target {tag}: {record}");
                }
            }
        }
    }
}

/// [`SMOKE_ITERATIONS`] mutated inputs from seed 1, every one through every
/// invariant on a guarded thread (the seeds themselves are
/// `oracle_accepts_every_corpus_file`). Prints its time and counts (run with
/// `--nocapture`).
#[test]
fn fixed_seed_smoke() {
    let iterations: u64 = std::env::var("FUZZ_SMOKE_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(SMOKE_ITERATIONS);
    let seeds = seeds::load().unwrap();
    let check = fuzz::oracle_check().unwrap();
    let mut engine = Engine::mutations_only(1, &seeds);
    let started = Instant::now();
    match run_in_process(&mut engine, &check, iterations, TIMEOUT) {
        Ok(stats) => println!(
            "fixed_seed_smoke: execs={} corpus={} features={} max_len={} in {:.1} s",
            stats.execs,
            stats.corpus,
            engine.features_seen(),
            stats.max_len,
            started.elapsed().as_secs_f64()
        ),
        Err(crash) => panic!(
            "fixed_seed_smoke found a failure ({}):\n{}\ninput:\n{}",
            crash.input.origin, crash.record, crash.input.text
        ),
    }
    assert!(engine.corpus_len() > seeds.len(), "no input was ever new");
}

/// Every regression the fuzzer found (`tests/corpus/fuzz/*.mod`) passes
/// every invariant for every target.
#[test]
fn regressions_replay() {
    let check = fuzz::oracle_check().unwrap();
    let files = seeds::mod_files(&seeds::regressions_dir()).unwrap();
    let mut failures = Vec::new();
    for path in &files {
        let text = seeds::read_text(path).unwrap();
        assert!(
            text.lines().any(|l| l.starts_with("! fuzz: I")),
            "{}: a regression file names its invariant in a '! fuzz:' line",
            path.display()
        );
        for tag in 0..TARGETS {
            if let Err(record) = run_guarded_once(&check, &text, tag, TIMEOUT) {
                failures.push(format!("{} (target {tag}): {record}", path.display()));
            }
        }
    }
    println!("regressions_replay: {} file(s)", files.len());
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
