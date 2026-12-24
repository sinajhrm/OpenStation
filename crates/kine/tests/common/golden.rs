//! Golden files for kine's tests: compare a test's output with a committed
//! file, or rewrite the file when the run opts in.
//!
//! The repository's convention (docs/testing.md, plan decision D18):
//! regenerating a fixture is an explicit choice for one run, made with the
//! environment variable `OPENSTATION_BLESS=1`, and the change says why.
//! CI never sets it, so CI only compares.
//!
//! Golden text is UTF-8 with LF line endings. Reading accepts CRLF as
//! well (`str::lines`), so a checkout that converted the line endings
//! still compares.

use std::fs;
use std::path::Path;

/// One line of the golden file against the same line of the new output:
/// `(line number from 1, golden line, actual line)`, `Err` with the reason
/// when they differ.
pub type SameLine<'a> = &'a dyn Fn(usize, &str, &str) -> Result<(), String>;

/// True when this run rewrites golden files (`OPENSTATION_BLESS=1`).
pub fn blessing() -> bool {
    std::env::var_os("OPENSTATION_BLESS").is_some_and(|v| v == "1")
}

/// Writes `text` when `OPENSTATION_BLESS=1`, otherwise compares it with
/// the file line by line; the first differing line is reported.
pub fn compare_or_bless(path: &Path, text: &str) -> Result<(), String> {
    compare_or_bless_impl(path, text, blessing(), &exact_line)
}

/// Same, with a per-line comparison (golden line, actual line) for
/// tolerance-based files. `same_line` is called for every pair of lines
/// the two texts have in common, also after the first difference, so a
/// comparator can gather figures over the whole file; the error names
/// the first differing line only.
pub fn compare_or_bless_with(path: &Path, text: &str, same_line: SameLine) -> Result<(), String> {
    compare_or_bless_impl(path, text, blessing(), same_line)
}

/// Lines must be equal, character for character.
pub fn exact_line(_line: usize, golden: &str, actual: &str) -> Result<(), String> {
    if golden == actual {
        Ok(())
    } else {
        Err("the text differs".to_owned())
    }
}

/// The work of [`compare_or_bless`] and [`compare_or_bless_with`], with
/// the choice to bless as a parameter, so the helper's own tests never
/// touch the process environment.
#[allow(
    clippy::print_stdout,
    reason = "a blessed file is named in the test output"
)]
pub fn compare_or_bless_impl(
    path: &Path,
    text: &str,
    bless: bool,
    same_line: SameLine,
) -> Result<(), String> {
    if bless {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)
                .map_err(|e| format!("cannot create the folder {}: {e}", folder.display()))?;
        }
        fs::write(path, text.replace("\r\n", "\n"))
            .map_err(|e| format!("cannot write the golden file {}: {e}", path.display()))?;
        println!("blessed {}", path.display());
        return Ok(());
    }
    let golden = match fs::read_to_string(path) {
        Ok(golden) => golden,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "no golden file {}; bless with OPENSTATION_BLESS=1 (see docs/testing.md)",
                path.display()
            ));
        }
        Err(e) => {
            return Err(format!(
                "cannot read the golden file {}: {e}",
                path.display()
            ));
        }
    };
    let golden_lines: Vec<&str> = golden.lines().collect();
    let actual_lines: Vec<&str> = text.lines().collect();
    let mut first: Option<String> = None;
    for (i, (g, a)) in golden_lines.iter().zip(&actual_lines).enumerate() {
        // `same_line` runs for every line; only the first difference is
        // kept.
        if let Err(reason) = same_line(i + 1, g, a)
            && first.is_none()
        {
            first = Some(format!(
                "{}:{}: expected `{g}` got `{a}` ({reason})",
                path.display(),
                i + 1
            ));
        }
    }
    if golden_lines.len() == actual_lines.len() {
        return first.map_or(Ok(()), Err);
    }
    let counts = format!(
        "the golden file has {} lines, the output {}",
        golden_lines.len(),
        actual_lines.len()
    );
    if let Some(message) = first {
        // An earlier line already differs; name the counts as well.
        return Err(format!("{message}; {counts}"));
    }
    // Every common line agrees: the first line past the shorter text is
    // the first difference.
    let line = golden_lines.len().min(actual_lines.len()) + 1;
    let shown = |lines: &[&str]| {
        lines
            .get(line - 1)
            .map_or_else(|| "(nothing)".to_owned(), |l| format!("`{l}`"))
    };
    Err(format!(
        "{}:{line}: expected {} got {} ({counts})",
        path.display(),
        shown(&golden_lines),
        shown(&actual_lines)
    ))
}
