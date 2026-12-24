//! Helpers shared by this crate's unit tests.

#![allow(clippy::panic)]

use std::path::Path;

/// Whether this run rewrites golden files: `OPENSTATION_BLESS=1`, the
/// repository's convention (docs/testing.md).
fn blessing() -> bool {
    std::env::var_os("OPENSTATION_BLESS").is_some_and(|v| v == "1")
}

/// The first line where `got` (the file) and `want` (what the code
/// writes) differ, numbered from 1, or `None` when they are equal.
fn first_difference(got: &str, want: &str) -> Option<String> {
    if got == want {
        return None;
    }
    let (mut g, mut w) = (got.lines(), want.lines());
    let mut n = 0_usize;
    loop {
        n += 1;
        match (g.next(), w.next()) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => {
                return Some(format!(
                    "line {n}: the file has\n  {a}\nthe code writes\n  {b}"
                ));
            }
            (Some(a), None) => {
                return Some(format!("line {n}: the file goes on with\n  {a}"));
            }
            (None, Some(b)) => {
                return Some(format!("line {n}: the file ends; the code writes\n  {b}"));
            }
            // Equal lines, different line ends or a last newline.
            (None, None) => return Some(format!("after line {}: the line ends differ", n - 1)),
        }
    }
}

/// Write `text` to `path` when blessing (`OPENSTATION_BLESS=1`); otherwise
/// compare the committed file with it (Windows line ends read as `\n`)
/// and fail at the first line that differs.
///
/// # Panics
/// When the file is missing or differs from `text` (a test failure).
pub(crate) fn compare_or_bless(path: &Path, text: &str) {
    if blessing() {
        if let Err(e) = std::fs::write(path, text) {
            panic!("{}: cannot write the golden file: {e}", path.display());
        }
        return;
    }
    let got = match std::fs::read_to_string(path) {
        Ok(t) => t.replace("\r\n", "\n"),
        Err(e) => panic!(
            "{}: cannot read the golden file: {e}\n(rerun with OPENSTATION_BLESS=1 to create it)",
            path.display()
        ),
    };
    if let Some(difference) = first_difference(&got, text) {
        panic!(
            "{} is stale: {difference}\n(rerun with OPENSTATION_BLESS=1 after a deliberate change)",
            path.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::first_difference;

    #[test]
    fn the_first_differing_line_is_named() {
        assert_eq!(first_difference("a\nb\n", "a\nb\n"), None);
        let d = first_difference("a\nb\nc\n", "a\nB\nc\n").unwrap_or_default();
        assert!(
            d.starts_with("line 2:") && d.contains("  b") && d.contains("  B"),
            "{d}"
        );
        let d = first_difference("a\n", "a\nb\n").unwrap_or_default();
        assert!(d.starts_with("line 2: the file ends"), "{d}");
        let d = first_difference("a\nb\n", "a\n").unwrap_or_default();
        assert!(d.starts_with("line 2: the file goes on"), "{d}");
        let d = first_difference("a", "a\n").unwrap_or_default();
        assert!(d.contains("line ends differ"), "{d}");
    }
}
