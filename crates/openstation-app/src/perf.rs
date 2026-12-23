//! Frame timing, for finding what makes the window slow
//! (`--perf-log FILE`). Off unless switched on: then every named part of a
//! frame is timed, and each frame slower than [`SLOW_FRAME`] is written
//! to the file with its slowest parts. Long edits are timed the same way
//! ([`span`] works on any thread; only the window's thread writes frames).

use std::cell::RefCell;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A frame slower than this is written to the log.
pub const SLOW_FRAME: Duration = Duration::from_millis(12);

static ON: AtomicBool = AtomicBool::new(false);
static LOG: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

thread_local! {
    static SPANS: RefCell<Vec<(&'static str, Duration)>> = const { RefCell::new(Vec::new()) };
}

/// Switch timing on, writing to `path` (created or emptied).
///
/// # Errors
/// The file cannot be created.
pub fn start(path: &std::path::Path) -> std::io::Result<()> {
    let file = std::fs::File::create(path)?;
    let _ = LOG.set(Mutex::new(file));
    ON.store(true, Ordering::Relaxed);
    Ok(())
}

/// Timing is on.
#[must_use]
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Times a named part until dropped (nothing when timing is off).
#[must_use = "the part is timed until the guard is dropped"]
pub struct Span {
    name: &'static str,
    start: Option<Instant>,
}

/// Time the part `name` until the guard is dropped.
pub fn span(name: &'static str) -> Span {
    Span {
        name,
        start: on().then(Instant::now),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            let took = start.elapsed();
            SPANS.with(|s| s.borrow_mut().push((self.name, took)));
        }
    }
}

/// Write one line to the log (when timing is on).
pub fn note(line: &str) {
    if !on() {
        return;
    }
    if let Some(log) = LOG.get()
        && let Ok(mut f) = log.lock()
    {
        let _ = writeln!(f, "{line}");
    }
}

/// End of a frame that took `total`: a slow one is written with its parts
/// (summed by name, slowest first); the parts are cleared either way.
pub fn frame_end(frame: u64, total: Duration) {
    if !on() {
        return;
    }
    let spans = SPANS.with(|s| std::mem::take(&mut *s.borrow_mut()));
    if total < SLOW_FRAME {
        return;
    }
    let mut sums: Vec<(&'static str, Duration)> = Vec::new();
    for (name, d) in spans {
        match sums.iter_mut().find(|(n, _)| *n == name) {
            Some((_, sum)) => *sum += d,
            None => sums.push((name, d)),
        }
    }
    sums.sort_by_key(|s| std::cmp::Reverse(s.1));
    let parts: Vec<String> = sums
        .iter()
        .filter(|(_, d)| *d >= Duration::from_micros(500))
        .map(|(n, d)| format!("{n} {:.1}", d.as_secs_f64() * 1000.0))
        .collect();
    note(&format!(
        "frame {frame}: {:.1} ms | {}",
        total.as_secs_f64() * 1000.0,
        parts.join(", ")
    ));
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn spans_cost_nothing_and_record_nothing_when_off() {
        assert!(!on() || LOG.get().is_some());
        let s = span("x");
        assert!(s.start.is_none() || on());
        drop(s);
        frame_end(1, Duration::from_millis(1));
    }
}
