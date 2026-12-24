//! Time-boxed fuzzer for station-model's readers (REL-a3a).
//!
//! ```text
//! cargo run --release -p station-model --example import_fuzz -- --secs 60 --format step
//! ```
//!
//! `--format step|part21|sat|stl|obj|gltf` picks one reader (default: all
//! of them in turn); the other flags are fuzzkit's common ones (`--help`).
//! Inputs run in child processes of this program (`--worker`), so a panic,
//! an abort, a stack overflow or a hang is reported, saved under `--out`
//! with a description, and does not end the run. Saved inputs replay with
//! `--replay <file or folder>` (the extension names the reader).
//!
//! The seeds, dictionaries and the oracle are the malformed-input test's
//! (`tests/malformed_inputs/mod.rs`): an error must name its format, and the
//! Part 21 parser's must name the line. The last line printed is fuzzkit's
//! common summary.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line developer tool reports on the terminal"
)]

#[path = "../tests/malformed_inputs/mod.rs"]
mod malformed_inputs;

use std::collections::HashSet;
use std::io;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use fuzzkit::bytes::{self, HOSTILE_NUMBERS};
use fuzzkit::cli::{self, Cli, EXIT_FAILURE, EXIT_USAGE, Options, Summary};
use fuzzkit::guard::{Outcome, run_guarded};
use fuzzkit::pool::{Pool, Verdict};
use fuzzkit::rng::SplitMix64;
use malformed_inputs::Target;

const NAME: &str = "import_fuzz";
/// The worker's stack: what a background thread of the app gets.
const WORKER_STACK: usize = 2 << 20;

fn main() -> ExitCode {
    let opts = match cli::parse(NAME, std::env::args().skip(1)) {
        Ok(Cli::Run(opts)) => opts,
        Ok(Cli::Help(text)) => {
            println!(
                "{text}\n  --format F       step, part21, sat, stl, obj or gltf (default: all)"
            );
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{NAME}: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let targets = match targets(&opts.extra) {
        Ok(t) => t,
        Err(why) => {
            eprintln!("{NAME}: {why} (run with --help for the flags)");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    if opts.worker {
        return worker();
    }
    if let Some(path) = &opts.replay {
        return replay(path, &opts);
    }
    fuzz(&opts, &targets)
}

/// The readers named by `--format` (all when it is absent).
fn targets(extra: &[String]) -> Result<Vec<Target>, String> {
    let mut it = extra.iter();
    let mut chosen = None;
    while let Some(arg) = it.next() {
        let value = if let Some(v) = arg.strip_prefix("--format=") {
            v.to_owned()
        } else if arg == "--format" {
            it.next().cloned().ok_or("--format needs a value")?
        } else {
            return Err(format!("unknown argument '{arg}'"));
        };
        let target = Target::from_name(&value).ok_or_else(|| {
            format!("--format must be step, part21, sat, stl, obj or gltf, got '{value}'")
        })?;
        chosen = Some(target);
    }
    Ok(chosen.map_or_else(|| Target::ALL.to_vec(), |t| vec![t]))
}

/// Serve inputs on standard input; the tag names the reader.
fn worker() -> ExitCode {
    // Panics are answered as failures; the default hook's message would
    // only add noise.
    std::panic::set_hook(Box::new(|_| {}));
    let served = std::thread::Builder::new()
        .name("import-fuzz-worker".into())
        .stack_size(WORKER_STACK)
        .spawn(|| {
            fuzzkit::pool::serve(io::stdin().lock(), io::stdout().lock(), |input, tag| {
                match Target::from_tag(tag) {
                    Some(target) => target.run(input).map(|()| false),
                    None => Err(format!("unknown tag {tag}")),
                }
            })
        })
        .map(|h| h.join());
    match served {
        Ok(Ok(Ok(()))) => ExitCode::SUCCESS,
        _ => ExitCode::from(EXIT_USAGE),
    }
}

/// Run each saved input once, in this process, and say what happened.
fn replay(path: &std::path::Path, opts: &Options) -> ExitCode {
    let files = match cli::replay_files(path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{NAME}: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let mut failures = 0;
    for file in files {
        let Some(target) = file
            .extension()
            .and_then(|e| e.to_str())
            .and_then(Target::from_extension)
        else {
            continue; // the descriptions beside the inputs
        };
        let input = match std::fs::read(&file) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{}: cannot read: {e}", file.display());
                failures += 1;
                continue;
            }
        };
        let started = Instant::now();
        let outcome = run_guarded(move || target.run(&input), opts.timeout());
        let took = started.elapsed();
        let verdict = match outcome {
            Outcome::Done(Ok(())) => "ok".to_owned(),
            Outcome::Done(Err(why)) => {
                failures += 1;
                format!("FAILED: {why}")
            }
            Outcome::Panicked(m) => {
                failures += 1;
                format!("PANICKED: {m}")
            }
            Outcome::TimedOut => {
                failures += 1;
                format!("HANG: longer than {} ms", opts.timeout_ms)
            }
            Outcome::NotStarted(m) => {
                failures += 1;
                format!("NOT RUN: {m}")
            }
        };
        println!(
            "{} [{}] {:.3} s: {verdict}",
            file.display(),
            target.name(),
            took.as_secs_f64()
        );
    }
    if failures > 0 {
        ExitCode::from(EXIT_FAILURE)
    } else {
        ExitCode::SUCCESS
    }
}

/// One input waiting for its verdict.
struct Case {
    target: Target,
    input: Vec<u8>,
    how: String,
}

fn fuzz(opts: &Options, targets: &[Target]) -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{NAME}: cannot find this program to start its workers: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let mut pool = Pool::new(
        move || {
            let mut c = Command::new(&exe);
            c.arg("--worker").stderr(Stdio::null());
            c
        },
        opts.jobs,
        opts.timeout(),
    );
    let seeds: Vec<(Target, &'static str, Vec<u8>)> = targets
        .iter()
        .flat_map(|&t| t.seeds().into_iter().map(move |(n, s)| (t, n, s)))
        .collect();
    let mut rng = SplitMix64::new(opts.seed);
    let started = Instant::now();
    let mut summary = Summary {
        name: NAME.to_owned(),
        seed: opts.seed,
        elapsed: Duration::ZERO,
        execs: 0,
        jobs: pool.jobs(),
        corpus: seeds.len(),
        crashes: 0,
        hangs: 0,
        max_len: 0,
    };
    let mut seen = HashSet::new();
    // The seeds first, unchanged: they must pass.
    let mut queue: Vec<Case> = seeds
        .iter()
        .map(|(t, n, s)| Case {
            target: *t,
            input: s.clone(),
            how: format!("seed {n}"),
        })
        .collect();
    loop {
        if queue.is_empty() {
            if started.elapsed() >= opts.duration() {
                break;
            }
            queue = (0..pool.jobs())
                .filter_map(|_| next_case(&mut rng, &seeds))
                .collect();
        }
        let batch: Vec<Case> = queue.drain(..queue.len().min(pool.jobs())).collect();
        let requests: Vec<(&[u8], u8)> = batch
            .iter()
            .map(|c| (c.input.as_slice(), c.target.tag()))
            .collect();
        let verdicts = match pool.run_batch(&requests) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{NAME}: {e}");
                return ExitCode::from(EXIT_USAGE);
            }
        };
        for (case, verdict) in batch.iter().zip(verdicts) {
            summary.execs += 1;
            summary.max_len = summary.max_len.max(case.input.len());
            let signature = match verdict {
                Verdict::Clean | Verdict::Novel => continue,
                Verdict::Failed(record) => record,
                Verdict::Died(how) => format!("died: {how}"),
                Verdict::Hang => {
                    summary.hangs += 1;
                    format!("hang: longer than {} ms", opts.timeout_ms)
                }
            };
            let first_line = signature.lines().next().unwrap_or_default().to_owned();
            if !signature.starts_with("hang") {
                if !seen.insert((case.target.name(), first_line.clone())) {
                    continue; // the same failure again
                }
                summary.crashes += 1;
            }
            let info = format!(
                "reader: {}\nhow: {}\nseed: {}\n\n{signature}\n",
                case.target.name(),
                case.how,
                opts.seed
            );
            match fuzzkit::crash::save_as(
                &opts.out,
                &first_line,
                &case.input,
                &info,
                case.target.extension(),
            ) {
                Ok(p) => println!(
                    "{}: {first_line}\n  saved {}",
                    case.target.name(),
                    p.display()
                ),
                Err(e) => eprintln!("{NAME}: {e}"),
            }
        }
        if summary.crashes + summary.hangs >= opts.max_crashes {
            break;
        }
    }
    summary.elapsed = started.elapsed();
    println!("{summary}");
    ExitCode::from(summary.exit_code())
}

/// A new input: a seed with one to four changes - byte and line mutations
/// with the format's tokens, hostile numbers, or a cut.
fn next_case(rng: &mut SplitMix64, seeds: &[(Target, &'static str, Vec<u8>)]) -> Option<Case> {
    let (target, name, seed) = rng.pick(seeds)?;
    let mut input = seed.clone();
    let max_len = seed.len() * 2 + 64;
    let mut how = Vec::new();
    for _ in 0..1 + rng.index(4) {
        match rng.index(10) {
            0..=5 => {
                if let Some(m) = bytes::mutate(rng, &mut input, target.dictionary(), max_len) {
                    how.push(m.name().to_owned());
                }
            }
            6..=8 => {
                if bytes::replace_number(rng, &mut input, HOSTILE_NUMBERS, max_len) {
                    how.push("hostile-number".to_owned());
                }
            }
            _ => {
                let cut = rng.index(input.len() + 1);
                input.truncate(cut);
                how.push(format!("cut-at-{cut}"));
            }
        }
    }
    Some(Case {
        target: *target,
        input,
        how: format!("seed {name}: {}", how.join(", ")),
    })
}
