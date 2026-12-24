//! The RAPID side of OpenStation's own fuzzer (M1-a2b).
//!
//! The generic engine (random numbers, byte mutators, minimiser, guard,
//! worker pool, crash files, command line) is the dev-only crate `fuzzkit`
//! (decision D12). This module adds what is RAPID's: the seeds
//! ([`seeds`]), the dictionary ([`dict`]), the token, structure and depth
//! mutators ([`mutate`]), the invariants ([`oracle`]), and the loop that
//! ties them together ([`Engine`]), used by `tests/fuzz_smoke.rs` in-process
//! and by `examples/rapid_fuzz.rs` with worker processes.
//!
//! It is a grammar-aware blind fuzzer with diagnostic-shape feedback: an
//! input joins the corpus when it shows a diagnostic shape or a parse
//! outcome not seen before. It does not measure code coverage.

// Shared by a test file and an example, each of which uses only part of it.
#![allow(dead_code)]

pub mod dict;
pub mod mutate;
pub mod oracle;
pub mod seeds;

use std::sync::Arc;
use std::time::Duration;

use fuzzkit::ddmin::{Budget, ddmin};
use fuzzkit::guard::{Outcome, run_guarded};
use fuzzkit::rng::SplitMix64;

use mutate::Donors;
use oracle::{Novelty, NoveltySet};

/// The most inputs the corpus holds; past it a new input replaces a random
/// one that is not a seed.
pub const MAX_CORPUS: usize = 20_000;

/// The number of RobotWare targets inputs rotate through
/// ([`oracle::TARGET_NAMES`]).
pub const TARGETS: u8 = 3;

/// One input the engine hands out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// The text.
    pub text: String,
    /// The target's tag ([`oracle::Targets::get`]).
    pub tag: u8,
    /// Where it came from: a seed's name, `empty`, or `mutated` followed by
    /// the mutations applied.
    pub origin: String,
}

/// The fuzzing loop's state: the corpus, the random numbers and what was
/// seen. It makes inputs and learns from their verdicts; who runs them (a
/// guarded thread, a worker process) is the caller's choice.
pub struct Engine {
    rng: SplitMix64,
    corpus: Vec<String>,
    seed_count: usize,
    dict: Vec<String>,
    donors: Donors,
    novelty: NoveltySet,
    /// Inputs to hand out before any mutation: the empty input, then every
    /// seed once per target.
    queue: Vec<Input>,
    issued: u64,
}

impl Engine {
    /// An engine starting from `seed` with `seeds` as its corpus.
    pub fn new(seed: u64, seeds: &[seeds::Seed]) -> Self {
        let mut queue = vec![Input {
            text: String::new(),
            tag: 0,
            origin: "empty".to_owned(),
        }];
        for s in seeds {
            for tag in 0..TARGETS {
                queue.push(Input {
                    text: s.text.clone(),
                    tag,
                    origin: s.name.clone(),
                });
            }
        }
        // Handed out from the back.
        queue.reverse();
        Self {
            rng: SplitMix64::new(seed),
            corpus: seeds.iter().map(|s| s.text.clone()).collect(),
            seed_count: seeds.len(),
            dict: dict::dictionary(),
            donors: Donors::from_texts(seeds.iter().map(|s| s.text.as_str())),
            novelty: NoveltySet::default(),
            queue,
            issued: 0,
        }
    }

    /// An engine like [`Engine::new`] that hands out only the empty input
    /// before it starts mutating: for runs that check the seeds elsewhere
    /// and want every input to be a mutation.
    pub fn mutations_only(seed: u64, seeds: &[seeds::Seed]) -> Self {
        let mut engine = Self::new(seed, seeds);
        engine.queue.retain(|i| i.origin == "empty");
        engine
    }

    /// The next input: the starting inputs first, then mutations of random
    /// corpus entries, the target rotating per input.
    pub fn next_input(&mut self) -> Input {
        self.issued += 1;
        if let Some(input) = self.queue.pop() {
            return input;
        }
        let tag = (self.issued % u64::from(TARGETS)) as u8;
        let base = self
            .rng
            .pick(&self.corpus)
            .cloned()
            .unwrap_or_else(String::new);
        let (text, applied) = mutate::mutate(&mut self.rng, &base, &self.dict, &self.donors);
        Input {
            text,
            tag,
            origin: format!("mutated: {}", applied.join(", ")),
        }
    }

    /// Record what a clean input showed (in-process runs); true when it was
    /// new, and the input then joins the corpus.
    pub fn learn(&mut self, input: &Input, novelty: &Novelty) -> bool {
        let new = self.novelty.observe(novelty);
        if new {
            self.keep(input.text.clone());
        }
        new
    }

    /// Add an input to the corpus (a worker found it new).
    pub fn keep(&mut self, text: String) {
        if self.corpus.len() < MAX_CORPUS {
            self.corpus.push(text);
        } else if self.corpus.len() > self.seed_count {
            let i = self.seed_count + self.rng.index(self.corpus.len() - self.seed_count);
            if let Some(slot) = self.corpus.get_mut(i) {
                *slot = text;
            }
        }
    }

    /// The number of inputs in the corpus.
    pub fn corpus_len(&self) -> usize {
        self.corpus.len()
    }

    /// The number of different features seen (in-process runs).
    pub fn features_seen(&self) -> usize {
        self.novelty.len()
    }
}

/// How the in-process runner checks one input: the oracle, or a stand-in in
/// tests.
pub type Check = Arc<dyn Fn(&str, u8) -> Result<Novelty, oracle::Failure> + Send + Sync>;

/// The real oracle as a [`Check`].
///
/// # Errors
/// When the targets cannot be built.
pub fn oracle_check() -> Result<Check, String> {
    let targets = oracle::Targets::new()?;
    Ok(Arc::new(move |text, tag| targets.run(text, tag)))
}

/// A failure found by a run: the input and its failure record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crash {
    /// The input.
    pub input: Input,
    /// The failure record: an invariant's record, `panic: <message>`,
    /// `hang` or `died: <how>`.
    pub record: String,
}

impl Crash {
    /// The crash's signature ([`oracle::signature`]).
    pub fn signature(&self) -> String {
        oracle::signature(&self.record)
    }
}

/// Run one input in-process on a guarded thread: `Ok` with what it showed,
/// or the failure record (an invariant, a panic, a time-out).
pub fn run_guarded_once(
    check: &Check,
    text: &str,
    tag: u8,
    timeout: Duration,
) -> Result<Novelty, String> {
    let check = Arc::clone(check);
    let owned = text.to_owned();
    match run_guarded(move || check(&owned, tag), timeout) {
        Outcome::Done(Ok(novelty)) => Ok(novelty),
        Outcome::Done(Err(failure)) => Err(failure.record()),
        Outcome::Panicked(message) => Err(format!("panic: {message}")),
        Outcome::TimedOut => Err("hang".to_owned()),
        Outcome::NotStarted(why) => Err(format!("not run: {why}")),
    }
}

/// What an in-process run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunStats {
    /// Inputs run.
    pub execs: u64,
    /// Inputs in the corpus at the end.
    pub corpus: usize,
    /// The longest input run, in bytes.
    pub max_len: usize,
}

/// Run `iterations` inputs from `engine` in-process with `check`, each on a
/// guarded thread; stops at the first failure.
///
/// # Errors
/// The first crash, with its input.
pub fn run_in_process(
    engine: &mut Engine,
    check: &Check,
    iterations: u64,
    timeout: Duration,
) -> Result<RunStats, Box<Crash>> {
    let mut max_len = 0;
    for _ in 0..iterations {
        let input = engine.next_input();
        max_len = max_len.max(input.text.len());
        match run_guarded_once(check, &input.text, input.tag, timeout) {
            Ok(novelty) => {
                engine.learn(&input, &novelty);
            }
            Err(record) => return Err(Box::new(Crash { input, record })),
        }
    }
    Ok(RunStats {
        execs: iterations,
        corpus: engine.corpus_len(),
        max_len,
    })
}

/// Shrink `input`, which fails with `signature`, while `fails_with` still
/// reports that signature: delta debugging over lines, then tokens, then
/// characters (characters rather than bytes, so every candidate stays text).
pub fn minimize(
    input: &str,
    signature: &str,
    budget: Budget,
    mut fails_with: impl FnMut(&str) -> Option<String>,
) -> String {
    let mut still_fails = |candidate: &str| {
        fails_with(candidate).is_some_and(|record| oracle::signature(&record) == signature)
    };
    let mut current = input.to_owned();
    // The empty input is never tried by ddmin.
    if !current.is_empty() && still_fails("") {
        return String::new();
    }
    let lines: Vec<String> = current.split_inclusive('\n').map(str::to_owned).collect();
    current = ddmin(lines, budget, |c| still_fails(&c.concat())).concat();
    let tokens: Vec<String> = mutate::token_texts(&current)
        .into_iter()
        .map(str::to_owned)
        .collect();
    current = ddmin(tokens, budget, |c| still_fails(&c.concat())).concat();
    let chars: Vec<char> = current.chars().collect();
    ddmin(chars, budget, |c| {
        still_fails(&c.iter().collect::<String>())
    })
    .into_iter()
    .collect()
}
