//! Run the whole backup loop on a controller backup, headless, and print a
//! summary that names nothing from the program (counts, times, and
//! diagnostics with quoted names masked) — safe to share from a private
//! cell.
//!
//! ```text
//! cargo run -p openstation-app --example cell_report -- <backup folder or .tar> [--edit-check]
//! ```
//!
//! `--edit-check` also shifts every target of the first routine with moves
//! by +1 mm in Z, exports the result to a scratch folder, reads it back and
//! checks that exactly the edited modules changed, then deletes the scratch
//! copy.
//!
//! `--conf-analysis` compares, for every target, the programmed `robconf`
//! with the configurations the kinematic model finds for that pose, and
//! prints which `confdata` components disagree (aggregate counts only):
//! evidence for or against assumption A17.
//!
//! `--auto-conf` runs auto-configure on every routine with moves (seed: all
//! axes at 0) and prints how many targets each kind of proposal has, how
//! many are pre-selected, blocked or skipped (aggregate counts only).

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use glam::DVec3;
use openstation_app::imported::{ImportedCell, Reach, ReachSummary, RunSettings};
use program_ir::ir::MotionKind;
use rapid_core::diag::Severity;

/// Replace every `'quoted'` run with `'…'`.
fn mask(message: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in message.chars() {
        if c == '\'' {
            if inside {
                out.push_str("…'");
            } else {
                out.push('\'');
            }
            inside = !inside;
        } else if !inside {
            out.push(c);
        }
    }
    out
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.iter().find(|a| !a.starts_with("--")) else {
        eprintln!("usage: cell_report <backup folder or .tar> [--edit-check]");
        return ExitCode::from(2);
    };
    let edit_check = args.iter().any(|a| a == "--edit-check");
    let conf_analysis = args.iter().any(|a| a == "--conf-analysis");
    let auto_conf = args.iter().any(|a| a == "--auto-conf");
    match run(Path::new(path), edit_check, conf_analysis, auto_conf) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &Path, edit_check: bool, conf_analysis: bool, auto_conf: bool) -> Result<(), String> {
    let started = Instant::now();
    let mut cell = ImportedCell::open(path).map_err(|e| e.to_string())?;
    println!(
        "import: {:.2} s — task {} ({} module(s)), RobotWare {}, robot modeled: {}",
        started.elapsed().as_secs_f64(),
        if cell.task_name.eq_ignore_ascii_case("T_ROB1") {
            "T_ROB1"
        } else {
            "(other)"
        },
        cell.modules.len(),
        cell.robotware.as_deref().unwrap_or("?"),
        cell.robot_modeled
    );
    println!("notes: {}", cell.notes.len());
    let b = &cell.build;
    let warnings = b
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .count();
    println!(
        "build: clean={} errors={} warnings={}",
        b.is_clean(),
        b.errors(),
        warnings
    );
    for d in b.diagnostics.iter().take(5) {
        println!(
            "  {} at module #{} line {}: {}",
            d.severity,
            d.at.map_or(0, |a| a.module),
            d.at.map_or(0, |a| a.line),
            mask(&d.message)
        );
    }
    let used = b.targets.iter().filter(|t| t.uses > 0).count();
    let placed = b.targets.iter().filter(|t| t.world.is_some()).count();
    let editable = b.targets.iter().filter(|t| t.editable).count();
    let mixed = b.targets.iter().filter(|t| t.mixed_frames).count();
    println!(
        "targets: {} declared, {used} used, {placed} placed, {editable} editable, {mixed} with mixed work objects",
        b.targets.len()
    );
    let count = |k: MotionKind| b.moves.iter().filter(|m| m.kind == k).count();
    println!(
        "moves: {} (MoveJ {}, MoveL {}, MoveC {}, MoveAbsJ {}); {} with a known destination",
        b.moves.len(),
        count(MotionKind::Joint),
        count(MotionKind::Linear),
        count(MotionKind::Circular),
        count(MotionKind::JointAbsolute),
        b.moves.iter().filter(|m| m.to.is_some()).count()
    );
    println!(
        "work objects: {} ({} editable); tools: {}; routines: {} ({} runnable); build notes: {}",
        b.frames.len(),
        b.frames.iter().filter(|f| f.editable).count(),
        b.tools.len(),
        b.routines.len(),
        b.routines.iter().filter(|r| r.runnable).count(),
        b.notes.len()
    );

    let t0 = Instant::now();
    match cell.preflight() {
        Ok(reach) => {
            let s = ReachSummary::of(&reach);
            println!(
                "preflight ({:.2} s): exact {} / other wrist {} / other arm {} / unreachable {} / unknown {}",
                t0.elapsed().as_secs_f64(),
                s.exact,
                s.other_wrist,
                s.other_arm,
                s.unreachable,
                s.unknown
            );
            let decided = reach.iter().filter(|r| **r != Reach::Unknown).count();
            if decided > 0 {
                #[allow(clippy::cast_precision_loss)]
                let pct = 100.0 * s.exact as f64 / decided as f64;
                println!("  programmed configuration reproduced for {pct:.1} % of decided targets");
            }
        }
        Err(e) => println!("preflight: {e}"),
    }

    if b.routine_by_name("main").is_some() {
        let t1 = Instant::now();
        match cell.simulate(&RunSettings::default()) {
            Ok(report) => {
                let wall = t1.elapsed().as_secs_f64();
                let insights = cell.insights.as_ref();
                println!(
                    "simulate main: {} in {wall:.1} s wall — cycle {:.1} s, {} instructions, {} trajectory samples",
                    if report.error.is_none() {
                        "clean"
                    } else {
                        "FAILED"
                    },
                    report.cycle_time_s,
                    report.instructions,
                    report.trajectory.len()
                );
                if let Some(e) = &report.error {
                    println!(
                        "  error at module #{} line {}: {}",
                        insights.and_then(|i| i.error_at).map_or(0, |a| a.module),
                        insights.and_then(|i| i.error_at).map_or(0, |a| a.line),
                        mask(&e.message)
                    );
                }
                if let Some(i) = insights {
                    let s = &i.stats;
                    println!(
                        "  moves {}, TCP path {:.1} m, waits {:.1} s, simulated inputs {}, routines timed {}",
                        s.moves,
                        s.path_mm / 1000.0,
                        s.wait_s,
                        s.simulated_inputs,
                        s.routines.len()
                    );
                    for (n, sig) in s.signals.iter().enumerate() {
                        println!(
                            "  output #{}: on {}×, {:.1} s, {:.2} m of path while on",
                            n + 1,
                            sig.switched_on,
                            sig.on_s,
                            sig.on_path_mm / 1000.0
                        );
                    }
                }
                let notes = report.log.iter().filter(|l| l.starts_with("note")).count();
                println!("  log: {} line(s), {notes} note(s)", report.log.len());
                for l in report.log.iter().filter(|l| l.starts_with("note")).take(6) {
                    println!("    {}", mask(l));
                }
            }
            Err(e) => println!("simulate main: {e}"),
        }
    }

    if conf_analysis {
        analyse_conf(&cell);
    }
    if auto_conf {
        analyse_auto_conf(&cell);
    }
    if edit_check {
        edit_roundtrip(&mut cell)?;
    }
    Ok(())
}

/// Auto-configure on every routine with moves: what it would propose,
/// counted over the whole task (no names).
fn analyse_auto_conf(cell: &ImportedCell) {
    use openstation_app::imported::{AutoBlock, AutoSkip, ConfChange};
    use std::collections::BTreeMap;
    let started = Instant::now();
    let (mut routines, mut followed, mut as_programmed) = (0usize, 0usize, 0usize);
    let mut to_targets = 0usize;
    let (mut joint_moves, mut joint_mismatch) = (0usize, 0usize);
    let mut rows: BTreeMap<String, usize> = BTreeMap::new();
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    for (ri, r) in cell.build.routines.iter().enumerate() {
        if r.moves.is_empty() {
            continue;
        }
        let plan = match cell.auto_configure(ri, &[0.0; 6]) {
            Ok(p) => p,
            Err(e) => {
                println!("auto-conf: {}", mask(&e.to_string()));
                return;
            }
        };
        routines += 1;
        followed += plan.followed;
        to_targets += plan.to_targets;
        as_programmed += plan.as_programmed;
        joint_moves += plan.joint_moves;
        joint_mismatch += plan.joint_mismatch;
        for row in &plan.rows {
            let change = match row.change {
                ConfChange::Arm => "arm (cfx)",
                ConfChange::Axis1 => "axis-1 quadrant (cf1)",
                ConfChange::Wrist => "wrist quadrants only (cf4/cf6)",
                ConfChange::Unreadable => "written conf not whole numbers",
            };
            let why = match row.blocked {
                Some(AutoBlock::ArrivesDifferently) => "blocked: arrives differently",
                Some(AutoBlock::JointDestination) => "blocked: also a MoveJ destination",
                Some(AutoBlock::NotLiteral) => "blocked: not a literal",
                None if row.suggested => "suggested",
                None if !row.programmed_possible => {
                    "listed: model cannot stand in the written conf"
                }
                None if row.shared => "listed: shared with other routines",
                None => "listed: wrist only",
            };
            *rows.entry(format!("{change} / {why}")).or_default() += 1;
        }
        for (_, s) in &plan.skipped {
            let s = match s {
                AutoSkip::Unknown => "destination or tool known only at run time",
                AutoSkip::StationaryTool => "stationary tool",
                AutoSkip::OutOfReach => "path leaves reach",
                AutoSkip::NoStart => "no known start",
            };
            *skipped.entry(s.to_owned()).or_default() += 1;
        }
    }
    println!(
        "auto-conf: {routines} routine(s), {followed} MoveL/MoveC followed, {to_targets} to \
         declared targets, {as_programmed} arrive as written; {joint_moves} MoveJ, {joint_mismatch} whose written conf the model \
         cannot match exactly; {:.2} s",
        started.elapsed().as_secs_f64()
    );
    for (k, n) in &rows {
        println!("  proposal {k}: {n}");
    }
    for (k, n) in &skipped {
        println!("  skipped, {k}: {n}");
    }
}

/// Which components of the programmed configuration the model's nearest
/// solution disagrees with, counted over all targets.
fn analyse_conf(cell: &ImportedCell) {
    use kine::ik::{self, ConfData};
    use std::collections::BTreeMap;
    let b = &cell.build;
    let mut by_diff: BTreeMap<String, usize> = BTreeMap::new();
    let mut programmed_cfx: BTreeMap<i32, (usize, usize)> = BTreeMap::new();
    // For cf1 disagreements: programmed minus model quadrant, and how far
    // the model's axis 1 is from a quadrant boundary (degrees, bucketed).
    let mut cf1_delta: BTreeMap<i32, usize> = BTreeMap::new();
    let mut cf1_margin: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut no_solution = 0usize;
    for t in &b.targets {
        let (Some(world), Some(tool)) = (t.world, t.tool.and_then(|i| b.tools.get(i))) else {
            continue;
        };
        let flange = cell
            .base
            .inverse()
            .compose(world.compose(tool.tframe.inverse()));
        #[allow(clippy::cast_possible_truncation)]
        let want = ConfData {
            cf1: t.robconf[0] as i32,
            cf4: t.robconf[1] as i32,
            cf6: t.robconf[2] as i32,
            cfx: t.robconf[3] as i32,
        };
        let Ok(all) = ik::solve_flange_seeded(cell.robot(), &flange, Some(&[0.0; 6])) else {
            continue;
        };
        if all.solutions.is_empty() {
            no_solution += 1;
            continue;
        }
        // The solution agreeing with the most components; report what it
        // still disagrees with.
        let diff_of = |c: &ConfData| -> Vec<&'static str> {
            let mut d = Vec::new();
            if c.cf1 != want.cf1 {
                d.push("cf1");
            }
            if (c.cfx ^ want.cfx) & 1 != 0 {
                d.push("cfx bit 1 (axis 5 sign)");
            }
            if (c.cfx ^ want.cfx) & 2 != 0 {
                d.push("cfx bit 2 (elbow)");
            }
            if (c.cfx ^ want.cfx) & 4 != 0 {
                d.push("cfx bit 4 (behind axis 1)");
            }
            if c.cf4 != want.cf4 || c.cf6 != want.cf6 {
                d.push("cf4/cf6");
            }
            d
        };
        let best_solution = all.solutions.iter().min_by_key(|s| diff_of(&s.conf).len());
        let best = best_solution.map(|s| diff_of(&s.conf)).unwrap_or_default();
        if let Some(s) = best_solution
            && best.contains(&"cf1")
        {
            *cf1_delta.entry(want.cf1 - s.conf.cf1).or_insert(0) += 1;
            let deg = s.joints[0].to_degrees();
            let margin = (deg - (deg / 90.0).round() * 90.0).abs();
            let bucket = match margin {
                m if m < 1.0 => "< 1°",
                m if m < 5.0 => "1–5°",
                m if m < 15.0 => "5–15°",
                _ => "≥ 15°",
            };
            *cf1_margin.entry(bucket).or_insert(0) += 1;
        }
        let entry = programmed_cfx.entry(want.cfx).or_insert((0, 0));
        if best.is_empty() {
            entry.0 += 1;
        } else {
            entry.1 += 1;
        }
        let key = if best.is_empty() {
            "(exact)".to_owned()
        } else {
            best.join(" + ")
        };
        *by_diff.entry(key).or_insert(0) += 1;
    }
    println!("conf analysis: {no_solution} target(s) without any in-limit solution");
    for (k, n) in &by_diff {
        println!("  best solution differs in {k}: {n}");
    }
    for (cfx, (ok, bad)) in &programmed_cfx {
        println!("  programmed cfx {cfx}: {ok} reproduced, {bad} not");
    }
    for (d, n) in &cf1_delta {
        println!("  cf1 programmed − model = {d:+}: {n}");
    }
    for (bucket, n) in &cf1_margin {
        println!("  cf1 disagreement with model axis 1 {bucket} from a quadrant boundary: {n}");
    }
}

fn edit_roundtrip(cell: &mut ImportedCell) -> Result<(), String> {
    let b = &cell.build;
    let Some(routine) = b.routines.iter().find(|r| !r.moves.is_empty()) else {
        return Err("no routine with moves".to_owned());
    };
    let mut targets: Vec<usize> = b.moves[routine.moves.clone()]
        .iter()
        .flat_map(|m| [m.target, m.via])
        .flatten()
        .collect();
    targets.sort_unstable();
    targets.dedup();
    let shifted = cell
        .offset_targets(&targets, DVec3::new(0.0, 0.0, 1.0), true)
        .map_err(|e| e.to_string())?;
    let changed: Vec<String> = cell
        .modules
        .iter()
        .filter(|m| m.is_changed())
        .map(|m| m.path.clone())
        .collect();
    println!(
        "edit: shifted {shifted} target(s) by +1 mm Z; {} module(s) changed; build clean={}",
        changed.len(),
        cell.build.is_clean()
    );
    let scratch: PathBuf =
        std::env::temp_dir().join(format!("openstation-cell-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let result = (|| -> Result<(), String> {
        let tar = cell
            .origin
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tar"));
        let dest = scratch.join(if tar { "edited.tar" } else { "edited" });
        let out = cell.export(&dest).map_err(|e| e.to_string())?;
        println!(
            "export: {} files, {} changed (expected {}), report {} lines",
            out.files,
            out.changed.len(),
            changed.len(),
            out.report.lines().count()
        );
        let again = ImportedCell::open(&dest).map_err(|e| e.to_string())?;
        let moved = targets
            .iter()
            .filter_map(|&i| {
                let before = cell.build.targets.get(i)?;
                let after = again.build.targets.get(i)?;
                Some((after.local.translation - before.local.translation).length() < 1e-6)
            })
            .filter(|same| *same)
            .count();
        println!(
            "re-import: build clean={}, {moved}/{} edited targets read back with the new values",
            again.build.is_clean(),
            targets.len()
        );
        if out.changed.len() != changed.len() || moved != targets.len() {
            return Err("the exported backup does not match the edit".to_owned());
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    result
}
