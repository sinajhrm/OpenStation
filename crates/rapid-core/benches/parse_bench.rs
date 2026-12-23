//! Parse-budget benchmark (M1 acceptance; budget from docs/quality.md):
//! a 5,000-line RAPID module must parse in under 100 ms on CI hardware.
//!
//! Run: `cargo bench -p rapid-core --target x86_64-pc-windows-msvc`
//! The generated module is realistic in shape (declarations, motion calls
//! with switch arguments, control flow, expressions) and parses with zero
//! diagnostics — asserted before measuring, so the benchmark can never
//! silently measure the error-recovery path instead.

#![allow(clippy::panic, missing_docs)]

use criterion::{Criterion, criterion_group, criterion_main};
use rapid_core::parser::parse_module;
use std::fmt::Write as _;
use std::hint::black_box;

/// Deterministically generate a module of at least `min_lines` source lines.
fn generate_module(min_lines: usize) -> String {
    let mut src = String::with_capacity(min_lines * 40);
    src.push_str("MODULE GeneratedBench\n");
    src.push_str("    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];\n");
    src.push_str("    PERS wobjdata fixture1 := [FALSE, TRUE, \"\", [[800, 0, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];\n");
    src.push_str("    VAR num total := 0;\n");

    let mut i = 0;
    while src.lines().count() < min_lines.saturating_sub(2) {
        i += 1;
        let _ = write!(
            src,
            "    CONST robtarget p{i} := [[{x}, {y}, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];\n\
                 PROC cycle{i}(num count, \\switch fast, \\num speed_override)\n\
                     VAR num k := 0;\n\
                     MoveJ p{i}, v1000, z50, gripper \\WObj:=fixture1;\n\
                     FOR idx FROM 1 TO count DO\n\
                         IF idx MOD 2 = 0 THEN\n\
                             MoveL p{i}, v500 \\T:=4, fine, gripper \\WObj:=fixture1;\n\
                             total := total + idx * 2 - 1;\n\
                         ELSEIF idx > 10 THEN\n\
                             GOTO done{i};\n\
                         ENDIF\n\
                         WHILE k < idx DO\n\
                             k := k + 1;\n\
                         ENDWHILE\n\
                         TEST idx\n\
                         CASE 1, 2:\n\
                             total := total + Abs(-idx);\n\
                         DEFAULT:\n\
                             WaitTime 0.01;\n\
                         ENDTEST\n\
                     ENDFOR\n\
                     done{i}:\n\
                     TPWrite \"cycle done\" \\Num:=total;\n\
                 ERROR\n\
                     RAISE;\n\
                 ENDPROC\n",
            x = 600 + (i % 50),
            y = (i % 200) - 100,
        );
    }
    src.push_str("ENDMODULE\n");
    src
}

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
