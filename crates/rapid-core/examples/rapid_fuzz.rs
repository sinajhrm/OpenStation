//! Developer tool: OpenStation's own RAPID fuzzer, with worker processes.
//!
//! ```text
//! cargo run --release -p rapid-core --example rapid_fuzz -- \
//!     --secs 60 [--seed N] [--jobs N] [--timeout-ms N] [--out DIR] \
//!     [--max-crashes N] [--replay FILE|DIR]
//! ```
//!
//! It makes RAPID inputs from the test corpus (seeds, dictionary, byte,
//! line, token, structure and depth mutations; `tests/fuzz/`) and runs each
//! through the lexer, parser, checker, formatter, lowering and task merge in
//! a worker process - this same program started with `--worker` - checking
//! the invariants of `tests/fuzz/oracle.rs`. A worker that panics, breaks an
//! invariant, aborts, overflows its stack or takes longer than
//! `--timeout-ms` is a crash: its input is shrunk while it fails the same
//! way, and both inputs are saved under `--out` (default
//! `target/rapid_fuzz`) with a description. Targets rotate per input: any
//! RobotWare, 6.10.01, 8.3.
//!
//! `--replay FILE|DIR` runs the file, or every file of the folder, once per
//! target instead of fuzzing. The run ends with fuzzkit's summary line;
//! exit status 0 nothing found, 1 a crash or hang found, 2 usage or set-up
//! error.
//!
//! It is a blind fuzzer with diagnostic-shape feedback, not a
//! coverage-guided one: it covers what its mutators reach.
//!
//! `--worker-sleep` (a check of the fuzzer itself) makes every worker sleep
//! instead of answering, so each input must be reported as a hang.

// CLI output is this example's user interface (same rule as rapid_check).
#![allow(clippy::print_stdout)]

#[path = "../tests/fuzz/mod.rs"]
mod fuzz;

use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use fuzz::oracle::{Targets, signature};
use fuzz::{Engine, Input, TARGETS, seeds};
use fuzzkit::bytes::decode_lossy_latin1;
use fuzzkit::cli::{self, Cli, EXIT_USAGE, Options, Summary};
use fuzzkit::crash;
use fuzzkit::ddmin::Budget;
use fuzzkit::pool::{self, Pool, Verdict};

const NAME: &str = "rapid_fuzz";

/// The test-only flag that makes workers sleep instead of answering.
const WORKER_SLEEP: &str = "--worker-sleep";

/// The worker thread's stack: the size of rapid-core's parse and stage
/// threads.
const WORKER_STACK_BYTES: usize = 64 * 1024 * 1024;

/// How often the parent prints a progress line.
const PROGRESS_EVERY: Duration = Duration::from_secs(10);

fn main() -> ExitCode {
    let options = match cli::parse(NAME, std::env::args().skip(1)) {
        Ok(Cli::Run(options)) => options,
        Ok(Cli::Help(text)) => {
            println!(
                "{text}\nrapid_fuzz only: {WORKER_SLEEP}  workers sleep instead of answering \
                 (checks that hangs are caught)"
            );
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            println!("{NAME}: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let worker_sleep = options.extra.iter().any(|a| a == WORKER_SLEEP);
    if let Some(unknown) = options.extra.iter().find(|a| *a != WORKER_SLEEP) {
        println!("{NAME}: unknown argument '{unknown}' (run with --help for the flags)");
        return ExitCode::from(EXIT_USAGE);
    }
    if options.worker {
        return worker(worker_sleep);
    }
    match options.replay.clone() {
        Some(path) => replay(&options, &path, worker_sleep),
        None => fuzz(&options, worker_sleep),
    }
}

/// Worker mode: serve inputs on standard input until it closes.
///
/// The work runs on a thread with a stack of [`WORKER_STACK_BYTES`], not on
/// the main thread (1 MiB on Windows): the oracle's own helpers
/// (`strip_spans`, the AST's derived `Clone` and `PartialEq`) recurse once
/// per nesting level, and in a debug build need more than 1 MiB at the
/// 500 levels the parser lets through. On the main thread that overflow
/// would be reported as a rapid-core crash; rapid-core's stages run on
/// their own large-stack threads, so only their recursion is judged.
fn worker(sleep: bool) -> ExitCode {
    // A panic is answered as a failure; the default hook's message on
    // standard error would only repeat it.
    std::panic::set_hook(Box::new(|_| {}));
    let spawned = std::thread::Builder::new()
        .name("rapid_fuzz worker".to_owned())
        .stack_size(WORKER_STACK_BYTES)
        .spawn(move || serve_inputs(sleep));
    match spawned {
        // A panic outside `pool::serve`'s guard (none is expected) ends the
        // worker like a broken stream.
        Ok(handle) => handle.join().unwrap_or(ExitCode::from(EXIT_USAGE)),
        Err(e) => {
            println!("{NAME} worker: cannot start the worker thread: {e}");
            ExitCode::from(EXIT_USAGE)
        }
    }
}

/// The worker's loop, on its large-stack thread.
fn serve_inputs(sleep: bool) -> ExitCode {
    let targets = match Targets::new() {
        Ok(t) => t,
        Err(e) => {
            println!("{NAME} worker: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let mut seen = fuzz::oracle::NoveltySet::default();
    let served = pool::serve(io::stdin().lock(), io::stdout().lock(), |input, tag| {
        if sleep {
            std::thread::sleep(Duration::from_secs(3600));
        }
        let text = decode_lossy_latin1(input);
        match targets.run(&text, tag) {
            Ok(novelty) => Ok(seen.observe(&novelty)),
            Err(failure) => Err(failure.record()),
        }
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        // The parent went away or the stream broke: nothing to report to.
        Err(_) => ExitCode::from(EXIT_USAGE),
    }
}

/// A pool of workers: this program, started again with `--worker`.
fn start_pool(jobs: usize, timeout: Duration, worker_sleep: bool) -> io::Result<Pool> {
    let exe = std::env::current_exe().map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("cannot find this program to start its workers: {e}"),
        )
    })?;
    Ok(Pool::new(
        move || {
            let mut command = Command::new(&exe);
            command.arg("--worker");
            if worker_sleep {
                command.arg(WORKER_SLEEP);
            }
            command
        },
        jobs,
        timeout,
    ))
}

/// A verdict as a failure record; `None` for clean and novel.
fn failure_record(verdict: &Verdict) -> Option<String> {
    match verdict {
        Verdict::Clean | Verdict::Novel => None,
        Verdict::Failed(record) => Some(record.clone()),
        Verdict::Died(how) => Some(format!("died: the worker ended without answering ({how})")),
        Verdict::Hang => Some("hang".to_owned()),
    }
}

/// Replay mode: run each file once per target.
fn replay(options: &Options, path: &Path, worker_sleep: bool) -> ExitCode {
    let files = match cli::replay_files(path) {
        Ok(f) => f,
        Err(e) => {
            println!("{NAME}: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let mut pool = match start_pool(options.jobs, options.timeout(), worker_sleep) {
        Ok(p) => p,
        Err(e) => {
            println!("{NAME}: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let started = Instant::now();
    let (mut execs, mut crashes, mut hangs, mut max_len) = (0_u64, 0, 0, 0);
    for file in &files {
        let bytes = match std::fs::read(file) {
            Ok(b) => b,
            Err(e) => {
                println!("{NAME}: cannot read {}: {e}", file.display());
                return ExitCode::from(EXIT_USAGE);
            }
        };
        max_len = max_len.max(bytes.len());
        for tag in 0..TARGETS {
            execs += 1;
            let verdict = match pool.run(&bytes, tag) {
                Ok(v) => v,
                Err(e) => {
                    println!("{NAME}: {e}");
                    return ExitCode::from(EXIT_USAGE);
                }
            };
            let target = fuzz::oracle::TARGET_NAMES[usize::from(tag)];
            match failure_record(&verdict) {
                None => println!("{}: {target}: ok", file.display()),
                Some(record) => {
                    if verdict == Verdict::Hang {
                        hangs += 1;
                    } else {
                        crashes += 1;
                    }
                    println!("{}: {target}: FAILED: {record}", file.display());
                }
            }
        }
    }
    let summary = Summary {
        name: NAME.to_owned(),
        seed: options.seed,
        elapsed: started.elapsed(),
        execs,
        jobs: pool.jobs(),
        corpus: files.len(),
        crashes,
        hangs,
        max_len,
    };
    println!("{summary}");
    ExitCode::from(summary.exit_code())
}

/// Fuzz mode.
fn fuzz(options: &Options, worker_sleep: bool) -> ExitCode {
    let seeds = match seeds::load() {
        Ok(s) => s,
        Err(e) => {
            println!("{NAME}: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let mut pool = match start_pool(options.jobs, options.timeout(), worker_sleep) {
        Ok(p) => p,
        Err(e) => {
            println!("{NAME}: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    println!(
        "{NAME}: seed={} ({}) secs={} jobs={} timeout={} ms seeds={} out={}",
        options.seed,
        if options.seed_given {
            "given"
        } else {
            "from the clock"
        },
        options.secs,
        pool.jobs(),
        options.timeout_ms,
        seeds.len(),
        options.out.display()
    );
    let mut engine = Engine::new(options.seed, &seeds);
    let started = Instant::now();
    let mut next_progress = PROGRESS_EVERY;
    let (mut execs, mut max_len) = (0_u64, 0_usize);
    let mut found: BTreeSet<String> = BTreeSet::new();
    let (mut crashes, mut hangs) = (0_usize, 0_usize);
    while started.elapsed() < options.duration() && crashes + hangs < options.max_crashes {
        let batch: Vec<Input> = (0..pool.jobs()).map(|_| engine.next_input()).collect();
        let requests: Vec<(&[u8], u8)> = batch.iter().map(|i| (i.text.as_bytes(), i.tag)).collect();
        let verdicts = match pool.run_batch(&requests) {
            Ok(v) => v,
            Err(e) => {
                println!("{NAME}: {e}");
                return ExitCode::from(EXIT_USAGE);
            }
        };
        for (input, verdict) in batch.into_iter().zip(verdicts) {
            execs += 1;
            max_len = max_len.max(input.text.len());
            let Some(record) = failure_record(&verdict) else {
                if verdict == Verdict::Novel {
                    engine.keep(input.text);
                }
                continue;
            };
            let sig = signature(&record);
            if !found.insert(sig.clone()) {
                continue;
            }
            if verdict == Verdict::Hang {
                hangs += 1;
            } else {
                crashes += 1;
            }
            report_crash(options, worker_sleep, &input, &record, &sig);
        }
        if started.elapsed() >= next_progress {
            println!(
                "{NAME}: {:.0} s execs={execs} corpus={} crashes={crashes} hangs={hangs}",
                started.elapsed().as_secs_f64(),
                engine.corpus_len()
            );
            next_progress += PROGRESS_EVERY;
        }
    }
    let summary = Summary {
        name: NAME.to_owned(),
        seed: options.seed,
        elapsed: started.elapsed(),
        execs,
        jobs: pool.jobs(),
        corpus: engine.corpus_len(),
        crashes,
        hangs,
        max_len,
    };
    println!("{summary}");
    ExitCode::from(summary.exit_code())
}

/// Shrink a crash in a pool of its own and save the original and the shrunk
/// input with their descriptions.
fn report_crash(options: &Options, worker_sleep: bool, input: &Input, record: &str, sig: &str) {
    let target = fuzz::oracle::TARGET_NAMES[usize::from(input.tag % TARGETS)];
    println!(
        "{NAME}: found {sig:?} (target {target}, {} bytes, {}); shrinking it",
        input.text.len(),
        input.origin
    );
    let info = format!(
        "seed: {}\ntarget: {target}\norigin: {}\nreplay: cargo run --release -p rapid-core \
         --example rapid_fuzz -- --replay <this file>\n\nfailure:\n{record}\n",
        options.seed, input.origin
    );
    let original = crash::save(
        &options.out,
        &format!("{sig} original"),
        input.text.as_bytes(),
        &info,
    );
    match &original {
        Ok(path) => println!("{NAME}: saved {}", path.display()),
        Err(e) => println!("{NAME}: {e}"),
    }
    let shrunk = match start_pool(1, options.timeout(), worker_sleep) {
        Ok(mut pool) => fuzz::minimize(&input.text, sig, Budget::default(), |candidate| {
            pool.run(candidate.as_bytes(), input.tag)
                .ok()
                .and_then(|v| failure_record(&v))
        }),
        Err(e) => {
            println!("{NAME}: cannot shrink it: {e}");
            return;
        }
    };
    let info = format!(
        "{info}\nshrunk from {} to {} bytes while it fails with the same signature\n",
        input.text.len(),
        shrunk.len()
    );
    match crash::save(&options.out, sig, shrunk.as_bytes(), &info) {
        Ok(path) => println!("{NAME}: saved {} ({} bytes)", path.display(), shrunk.len()),
        Err(e) => println!("{NAME}: {e}"),
    }
}
