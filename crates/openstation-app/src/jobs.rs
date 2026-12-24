//! Progress of work done on another thread: how far it is, what it is
//! doing, and a request to stop. The window shows it as a progress bar;
//! the work reads [`Progress::cancelled`] between its steps.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Shared between the work and the window.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicUsize,
    total: AtomicUsize,
    phase: Mutex<String>,
    cancel: AtomicBool,
}

impl Progress {
    /// Nothing done yet, nothing known.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The work has `total` steps (0: unknown).
    pub fn set_total(&self, total: usize) {
        self.total.store(total, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
    }

    /// `done` steps are done.
    pub fn set_done(&self, done: usize) {
        self.done.store(done, Ordering::Relaxed);
    }

    /// What it is doing now (`Building the program`); the steps start
    /// over as unknown.
    pub fn set_phase(&self, phase: &str) {
        if let Ok(mut p) = self.phase.lock() {
            phase.clone_into(&mut p);
        }
        self.set_total(0);
    }

    /// What it is doing now.
    #[must_use]
    pub fn phase(&self) -> String {
        self.phase.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// How far, 0–1; `None` while the number of steps is unknown.
    #[must_use]
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return None;
        }
        let done = self.done.load(Ordering::Relaxed).min(total);
        #[allow(clippy::cast_precision_loss, reason = "a progress bar")]
        Some(done as f32 / total as f32)
    }

    /// Ask the work to stop at its next step.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Stopping was asked for.
    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The flag [`Progress::cancel`] sets, for work that reads a plain
    /// stop flag (a collision sweep).
    #[must_use]
    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }
}

/// `f` over every item, on all cores (results in the items' order). Few
/// items or one core: on this thread. Work that panics on another thread
/// is done again here, so a result is always returned.
pub fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let n = items.len();
    let cores = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(n);
    if cores <= 1 {
        return items.iter().map(&f).collect();
    }
    let chunk = n.div_ceil(cores);
    std::thread::scope(|s| {
        let f = &f;
        let work: Vec<(&[T], _)> = items
            .chunks(chunk)
            .map(|c| (c, s.spawn(move || c.iter().map(f).collect::<Vec<R>>())))
            .collect();
        let mut out = Vec::with_capacity(n);
        for (c, handle) in work {
            match handle.join() {
                Ok(v) => out.extend(v),
                Err(_) => out.extend(c.iter().map(f)),
            }
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn par_map_keeps_the_order_on_every_core() {
        let items: Vec<u64> = (0..1003).collect();
        let squares = par_map(&items, |x| x * x);
        assert_eq!(squares.len(), items.len());
        assert!(squares.iter().zip(&items).all(|(s, x)| *s == x * x));
        assert!(par_map(&[] as &[u64], |x| *x).is_empty());
    }
    #[test]
    fn progress_counts_names_its_phase_and_can_be_cancelled() {
        let p = Progress::new();
        assert_eq!(p.fraction(), None);
        p.set_total(4);
        p.set_done(1);
        assert_eq!(p.fraction(), Some(0.25));
        p.set_done(9);
        assert_eq!(p.fraction(), Some(1.0));
        p.set_phase("Building");
        assert_eq!(p.phase(), "Building");
        assert_eq!(p.fraction(), None);
        assert!(!p.cancelled());
        p.cancel();
        assert!(p.cancelled());
    }
}
