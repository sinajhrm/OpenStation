//! Developer tool: run the RAPID toolchain over real module files.
//!
//! ```text
//! cargo run --release -p rapid-core --example rapid_check -- \
//!     [--robotware <version> [--option <name>]...] <file.mod|file.sys>...
//! ```
//!
//! `--robotware 6.10.01` checks against that target RobotWare (ADR-009);
//! each `--option` names an installed RobotWare option as the controller
//! lists it ("623-1 Multitasking"). Without `--robotware` the files are
//! checked for "any RobotWare", the union of the manuals on file.
//!
//! For each file it parses, checks and lowers the module, then formats it and
//! verifies that formatting is idempotent and preserves the lowered IR
//! (compared with source spans removed). It prints the target and what can
//! be verified for it, every diagnostic as `file:line:col: severity:
//! message`, then one summary line per file and a total. Exit status: 0 when
//! no file has an error diagnostic or a failed format check, 1 otherwise, 2
//! on a usage error.
//!
//! Files are read as data only. A file that is not valid UTF-8 is decoded
//! byte-for-byte as ISO-8859-1 so that it can still be checked, and its
//! summary line says so.

// CLI output is this example's user interface (same rule as openstation-app).
#![allow(clippy::print_stdout)]

use rapid_core::diag::{LineIndex, Severity};
use rapid_core::target::Target;
use rapid_core::{check, format, lower, parser};
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str =
    "usage: rapid_check [--robotware <version> [--option <name>]...] <file.mod|file.sys>...";

/// The command line: an optional target and the files to check.
struct Args {
    target: Option<Target>,
    paths: Vec<OsString>,
}

fn parse_args(mut raw: impl Iterator<Item = OsString>) -> Result<Args, String> {
    let mut version: Option<String> = None;
    let mut options: Vec<String> = Vec::new();
    let mut paths = Vec::new();
    while let Some(arg) = raw.next() {
        if arg == "--robotware" || arg == "--option" {
            let value = raw
                .next()
                .and_then(|v| v.into_string().ok())
                .ok_or_else(|| format!("{} needs a value", arg.to_string_lossy()))?;
            if arg == "--robotware" {
                version = Some(value);
            } else {
                options.push(value);
            }
        } else {
            paths.push(arg);
        }
    }
    let target = match version {
        Some(text) => {
            let target = Target::parse(&text).map_err(|e| e.to_string())?;
            Some(if options.is_empty() {
                target
            } else {
                target.with_options(options)
            })
        }
        None if !options.is_empty() => return Err("--option needs --robotware".to_owned()),
        None => None,
    };
    if paths.is_empty() {
        return Err("no files given".to_owned());
    }
    Ok(Args { target, paths })
}

/// What checking one file found.
struct FileReport {
    /// Error diagnostics (and unreadable files).
    errors: usize,
    /// Warning diagnostics.
    warnings: usize,
    /// Formatting is idempotent and does not change the lowered IR.
    format_ok: bool,
}

fn main() -> ExitCode {
    let Args { target, paths } = match parse_args(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(problem) => {
            println!("rapid_check: {problem}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match &target {
        Some(t) => {
            println!("target: {t}");
            for note in t.notes() {
                println!("  {note}");
            }
        }
        None => println!(
            "target: any RobotWare (the union of the manuals on file; choose one with \
             --robotware)"
        ),
    }
    let (mut errors, mut warnings, mut format_failures) = (0, 0, 0);
    for path in &paths {
        let report = check_file(Path::new(path), target.as_ref());
        errors += report.errors;
        warnings += report.warnings;
        if !report.format_ok {
            format_failures += 1;
        }
    }
    println!(
        "TOTAL files={} errors={errors} warnings={warnings} format_failures={format_failures}",
        paths.len()
    );
    if errors == 0 && format_failures == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn check_file(path: &Path, target: Option<&Target>) -> FileReport {
    let parse = |text: &str| match target {
        Some(t) => parser::parse_module_for(text, t),
        None => parser::parse_module(text),
    };
    let reformat = |text: &str| match target {
        Some(t) => format::format_source_for(text, t),
        None => format::format_source(text),
    };
    let name = path.display().to_string();
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            println!("{name}: error: cannot read the file: {e}");
            return FileReport {
                errors: 1,
                warnings: 0,
                format_ok: true,
            };
        }
    };
    let (source, latin1) = match String::from_utf8(bytes) {
        Ok(s) => (s, false),
        Err(e) => (
            e.into_bytes().iter().map(|&b| char::from(b)).collect(),
            true,
        ),
    };

    let started = Instant::now();
    let parsed = parse(&source);
    let parse_ms = started.elapsed().as_secs_f64() * 1e3;
    let mut diagnostics = parsed.diagnostics.clone();
    let mut lowered = None;
    if let Some(module) = &parsed.module {
        diagnostics.extend(match target {
            Some(t) => check::check_module_for(module, t),
            None => check::check_module(module),
        });
        let outcome = lower::lower_module(module);
        diagnostics.extend(outcome.diagnostics);
        lowered = outcome.module;
    }
    let index = LineIndex::new(&source);
    for d in &diagnostics {
        println!("{}", d.render(&name, &source, &index));
    }
    let errors = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    let warnings = diagnostics.len() - errors;

    let formatted = reformat(&source);
    let idempotent = reformat(&formatted) == formatted;
    // `None` when the original did not lower, so there is no IR to compare.
    let same_ir = lowered.as_ref().map(|original| {
        parse(&formatted)
            .module
            .as_ref()
            .and_then(|m| lower::lower_module(m).module)
            .is_some_and(|again| {
                without_spans(&format!("{original:?}")) == without_spans(&format!("{again:?}"))
            })
    });
    let format_ok = idempotent && same_ir != Some(false);
    let format_status = match (idempotent, same_ir) {
        (false, _) => "NOT idempotent",
        (true, Some(false)) => "CHANGES the IR",
        (true, Some(true)) => "idempotent, same IR",
        (true, None) => "idempotent (no IR to compare)",
    };
    println!(
        "{name}: {} lines, parse {parse_ms:.1} ms, {errors} error(s), {warnings} warning(s), \
         lowering {}, format {format_status}{}",
        source.lines().count(),
        if lowered.is_some() { "ok" } else { "refused" },
        if latin1 {
            ", decoded as ISO-8859-1 (not UTF-8)"
        } else {
            ""
        },
    );
    FileReport {
        errors,
        warnings,
        format_ok,
    }
}

/// Remove every `Span { start: N, end: M }` (the derived `Debug` form of
/// `program_ir::ir::Span`) so two IRs lowered from differently laid-out
/// sources compare by structure alone.
fn without_spans(debug: &str) -> String {
    const SPAN: &str = "Span { start: ";
    let mut out = String::with_capacity(debug.len());
    let mut rest = debug;
    while let Some(i) = rest.find(SPAN) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match tail.find('}') {
            Some(j) => {
                out.push_str("Span");
                rest = &tail[j + 1..];
            }
            None => {
                out.push_str(tail);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}
