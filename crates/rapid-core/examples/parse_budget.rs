//! The hard check of the M1 parse budget (docs/quality.md): a 5,000-line
//! RAPID module parses in under 100 ms.
//!
//! ```text
//! cargo run --release -p rapid-core --example parse_budget
//! ```
//!
//! It generates the same module as the criterion benchmark
//! (`benches/gen_module.rs`), checks that it parses with no diagnostic,
//! parses it 5 times to warm up, times 30 more parses and prints one line:
//!
//! ```text
//! parse_budget: lines=5023 median=24.80ms min=22.10ms max=31.00ms budget=100ms
//! ```
//!
//! Exit status: 0 when the median is under the budget, 1 when it is not, 2
//! when nothing was judged (a debug build, or the generated module is not
//! what the budget is about). It takes its own times and reads none of
//! criterion's files, so it runs the same way on a developer's computer and
//! in CI's `bench` job.

// CLI output is this example's user interface (same rule as openstation-app).
#![allow(clippy::print_stdout)]

#[path = "../benches/gen_module.rs"]
mod gen_module;

use rapid_core::diag::LineIndex;
use rapid_core::parser::parse_module;
use std::hint::black_box;
use std::process::ExitCode;
use std::time::Instant;

/// The budget is stated for a module of this many lines.
const MIN_LINES: usize = 5_000;
/// The budget itself, in milliseconds (docs/quality.md).
const BUDGET_MS: f64 = 100.0;
/// Parses thrown away before timing (caches, allocator, branch predictors).
const WARM_UP: usize = 5;
/// Parses timed.
const SAMPLES: usize = 30;

/// Median, fastest and slowest of the timed parses, in milliseconds.
#[derive(Debug, PartialEq)]
struct Stats {
    median: f64,
    min: f64,
    max: f64,
}

/// Summarise the timed parses; `None` when there are none.
fn stats(samples: &[f64]) -> Option<Stats> {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let (min, max) = (*sorted.first()?, *sorted.last()?);
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        *sorted.get(mid)?
    } else {
        (*sorted.get(mid - 1)? + *sorted.get(mid)?) / 2.0
    };
    Some(Stats { median, min, max })
}

/// The budget is "under 100 ms": a median of exactly the budget fails.
fn within_budget(median_ms: f64) -> bool {
    median_ms < BUDGET_MS
}

/// The one line CI quotes.
fn report_line(lines: usize, stats: &Stats) -> String {
    format!(
        "parse_budget: lines={lines} median={:.2}ms min={:.2}ms max={:.2}ms budget={BUDGET_MS:.0}ms",
        stats.median, stats.min, stats.max
    )
}

/// The module to time, or why it cannot stand for the budget: it must have
/// the budget's size and parse clean, so the error-recovery path is never
/// what gets timed.
fn budget_module() -> Result<String, String> {
    let source = gen_module::generate_module(MIN_LINES);
    let lines = source.lines().count();
    if lines < MIN_LINES {
        return Err(format!(
            "the generated module has {lines} lines, the budget is for {MIN_LINES}; \
             fix benches/gen_module.rs"
        ));
    }
    let outcome = parse_module(&source);
    if let Some(first) = outcome.diagnostics.first() {
        return Err(format!(
            "the generated module must parse clean but reports {} problem(s); fix \
             benches/gen_module.rs. The first:\n{}",
            outcome.diagnostics.len(),
            first.render("gen_module", &source, &LineIndex::new(&source))
        ));
    }
    if outcome.module.is_none() {
        return Err(
            "the parser returned no module for the generated text; fix benches/gen_module.rs"
                .to_owned(),
        );
    }
    Ok(source)
}

fn main() -> ExitCode {
    let source = match budget_module() {
        Ok(source) => source,
        Err(problem) => {
            println!("parse_budget: not judged - {problem}");
            return ExitCode::from(2);
        }
    };
    if cfg!(debug_assertions) {
        println!("parse_budget: debug build - run with --release");
        return ExitCode::from(2);
    }

    for _ in 0..WARM_UP {
        black_box(parse_module(black_box(&source)));
    }
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        black_box(parse_module(black_box(&source)));
        samples.push(started.elapsed().as_secs_f64() * 1e3);
    }
    let Some(stats) = stats(&samples) else {
        println!("parse_budget: not judged - no parse was timed");
        return ExitCode::from(2);
    };

    println!("{}", report_line(source.lines().count(), &stats));
    if within_budget(stats.median) {
        ExitCode::SUCCESS
    } else {
        println!(
            "parse_budget: OVER BUDGET - the median parse took {:.2} ms; the budget is under \
             {BUDGET_MS:.0} ms (docs/quality.md)",
            stats.median
        );
        ExitCode::FAILURE
    }
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_generated_module_stands_for_the_budget() {
        // The same precondition the run checks, in debug on every CI system:
        // a generator that drifts fails here, not only in the bench job.
        let source = budget_module().unwrap_or_else(|problem| panic!("{problem}"));
        assert!(source.lines().count() >= MIN_LINES);
        assert!(source.starts_with("MODULE "));
    }

    #[test]
    fn median_min_and_max_of_an_odd_count() {
        assert_eq!(
            stats(&[30.0, 10.0, 20.0]),
            Some(Stats {
                median: 20.0,
                min: 10.0,
                max: 30.0
            })
        );
    }

    #[test]
    fn median_of_an_even_count_is_the_mean_of_the_middle_two() {
        // One slow outlier must not move the median past the middle pair.
        assert_eq!(
            stats(&[40.0, 10.0, 500.0, 20.0]),
            Some(Stats {
                median: 30.0,
                min: 10.0,
                max: 500.0
            })
        );
        assert_eq!(stats(&[]), None);
    }

    #[test]
    fn the_budget_is_strictly_under_100_ms() {
        assert!(within_budget(99.99));
        assert!(!within_budget(100.0));
        assert!(!within_budget(250.0));
    }

    #[test]
    fn the_report_line_has_the_documented_form() {
        let line = report_line(
            5023,
            &Stats {
                median: 24.8,
                min: 22.1,
                max: 31.0,
            },
        );
        assert_eq!(
            line,
            "parse_budget: lines=5023 median=24.80ms min=22.10ms max=31.00ms budget=100ms"
        );
    }
}
