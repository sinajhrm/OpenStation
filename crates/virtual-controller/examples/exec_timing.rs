//! Times whole runs of the virtual controller on hand-built programs: the
//! measurement behind the engine's speed budget (a change to the
//! interpreter may cost at most 5 %), and the ratio of virtual time to
//! wall time of a headless run.
//!
//! ```text
//! cargo run --release -p virtual-controller --example exec_timing
//! cargo run --release -p virtual-controller --example exec_timing -- --runs 40 --passes 200000
//! ```
//!
//! For each of the seven main golden programs (`main_programs` in
//! `tests/common`) it runs `exec::execute` a few times to warm up, times
//! `--runs` more runs (default 20) and prints one line:
//!
//! ```text
//! exec_timing: program=zoned-chain runs=20 median=6.734ms min=5.235ms max=7.778ms instructions=24 virtual=5.895s virtual_per_wall=875
//! ```
//!
//! (A real line; its times are from a computer that was busy with other
//! builds. Lines now end with `log_records=` and `log_record_bytes=`: the
//! execution log's records and their own bytes, without the texts of the
//! event records.) `virtual_per_wall` is the virtual time of the run over the median
//! wall time; a program without motion or waits has none. The `logic-loop`
//! program runs `--passes` passes (default 100000, eight instructions
//! each), so its line shows the cost of one interpreted instruction
//! (`ns_per_instruction`). The last lines give the time to copy each
//! program and the robot model, which a run does once.
//!
//! It judges nothing and always exits with 0: compare two builds by
//! running both on the same computer under the same load.

// CLI output is this example's user interface (same rule as openstation-app).
#![allow(clippy::print_stdout)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::hint::black_box;
use std::time::Instant;

use kine::model::RobotModel;
use program_ir::ir::ModuleIr;
use virtual_controller::exec::{ExecOptions, execute};
use virtual_controller::execlog::LogRecord;

/// Runs thrown away before timing.
const WARM_UP: usize = 3;

/// Median, fastest and slowest of the timed runs, in milliseconds.
struct Stats {
    median: f64,
    min: f64,
    max: f64,
}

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

/// The value after `flag` on the command line, when it is a whole number
/// above zero.
fn arg(flag: &str) -> Option<usize> {
    let args: Vec<String> = std::env::args().collect();
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1)?.parse().ok().filter(|n| *n > 0)
}

fn time_program(
    name: &str,
    module: &ModuleIr,
    robot: &RobotModel,
    opts: &ExecOptions,
    runs: usize,
) {
    for _ in 0..WARM_UP {
        black_box(execute(black_box(module), robot, opts));
    }
    let mut samples = Vec::with_capacity(runs);
    let mut last = None;
    for _ in 0..runs {
        let started = Instant::now();
        let report = execute(black_box(module), robot, opts);
        samples.push(started.elapsed().as_secs_f64() * 1e3);
        last = Some(black_box(report));
    }
    let (Some(s), Some(report)) = (stats(&samples), last) else {
        println!("exec_timing: program={name} was not run");
        return;
    };
    let failed = report
        .error
        .as_ref()
        .map_or_else(String::new, |e| format!(" error=\"{}\"", e.message));
    #[allow(
        clippy::cast_precision_loss,
        reason = "an instruction count far below 2^52"
    )]
    let instructions = report.instructions as f64;
    let extra = if report.cycle_time_s > 0.0 {
        format!(
            "virtual={:.3}s virtual_per_wall={:.0}",
            report.cycle_time_s,
            report.cycle_time_s / (s.median * 1e-3)
        )
    } else {
        format!("ns_per_instruction={:.1}", s.median * 1e6 / instructions)
    };
    // The execution log's size: records and the bytes of the records
    // themselves (texts of event records come on top).
    let records = report.exec_log.len();
    let record_bytes = records * std::mem::size_of::<LogRecord>();
    println!(
        "exec_timing: program={name} runs={runs} median={:.3}ms min={:.3}ms max={:.3}ms \
         instructions={} {extra}{failed} log_records={records} log_record_bytes={record_bytes}",
        s.median, s.min, s.max, report.instructions
    );
}

fn time_copy(name: &str, module: &ModuleIr, robot: &RobotModel, runs: usize) {
    let mut samples = Vec::with_capacity(runs);
    for _ in 0..runs.max(50) {
        let started = Instant::now();
        let copy = (black_box(module).clone(), black_box(robot).clone());
        samples.push(started.elapsed().as_secs_f64() * 1e3);
        black_box(copy);
    }
    if let Some(s) = stats(&samples) {
        println!(
            "exec_timing: copy program={name} median={:.4}ms min={:.4}ms max={:.4}ms",
            s.median, s.min, s.max
        );
    }
}

fn main() {
    let runs = arg("--runs").unwrap_or(20);
    let passes = arg("--passes").unwrap_or(100_000);
    let robot = common::robot();
    println!(
        "exec_timing: build={}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    let mut programs = common::main_programs();
    #[allow(clippy::cast_precision_loss, reason = "a pass count far below 2^52")]
    let loop_module = common::logic_loop(passes as f64);
    for program in &mut programs {
        if program.name == "logic-loop" {
            program.module = loop_module.clone();
        }
    }
    for program in &programs {
        time_program(program.name, &program.module, &robot, &program.opts, runs);
    }
    for program in &programs {
        time_copy(program.name, &program.module, &robot, runs);
    }
}
