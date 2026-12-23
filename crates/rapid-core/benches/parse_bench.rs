//! Parse-budget benchmark (M1 acceptance; budget from docs/quality.md):
//! a 5,000-line RAPID module must parse in under 100 ms on CI hardware.
//!
//! Run: `cargo bench -p rapid-core --bench parse_bench`
//! The generated module (`benches/gen_module.rs`) is realistic in shape
//! (declarations, motion calls with switch arguments, control flow,
//! expressions) and parses with zero diagnostics — asserted before
//! measuring, so the benchmark can never silently measure the
//! error-recovery path instead.
//!
//! criterion measures and compares; it does not fail a run. Two examples
//! do: `parse_budget` (the 100 ms budget, its own timing) and `bench_gate`
//! (the 20 % regression gate, read from the comparison criterion wrote
//! after `-- --save-baseline <name>` on the old code and
//! `-- --baseline <name>` on the new).

#![allow(clippy::panic, missing_docs)]

mod gen_module;

use criterion::{Criterion, criterion_group, criterion_main};
use gen_module::generate_module;
use rapid_core::parser::parse_module;
use std::hint::black_box;

fn parse_benchmark(c: &mut Criterion) {
    let source = generate_module(5_000);
    let line_count = source.lines().count();
    assert!(
        line_count >= 5_000,
        "generated module has only {line_count} lines"
    );

    // The benchmark must measure the clean-parse path.
    let outcome = parse_module(&source);
    assert!(
        outcome.diagnostics.is_empty(),
        "generated module must parse clean, got: {:?}",
        outcome.diagnostics.first()
    );
    assert!(outcome.module.is_some());

    let mut group = c.benchmark_group("parse");
    group.sample_size(20);
    group.bench_function(format!("module_{line_count}_lines"), |b| {
        b.iter(|| parse_module(black_box(&source)));
    });
    group.finish();
}

criterion_group!(benches, parse_benchmark);
criterion_main!(benches);
