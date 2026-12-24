//! The RAPID pipeline gives back every allocation it makes (M1-a7).
//!
//! The nightly fuzz job's LeakSanitizer found the parser losing about 1.9 KB
//! in eight allocations on every call: its grammar held itself alive through
//! a strong reference cycle, so it was never freed (docs/decisions.md,
//! package M1-a7). This binary counts live heap allocations with a global
//! allocator that hands every call on to the system allocator, runs parse,
//! check and lowering on a corpus file many times, and fails when the count
//! grows with the number of runs.
//!
//! It is a test binary of its own, with this one test in it, because the
//! counter is process-wide: the parse runs on a thread of its own (the
//! parser's large fixed stack), so a per-thread count would miss it, and a
//! second test running beside this one would disturb the count.

// The counting allocator is the one place in this crate that needs `unsafe`:
// implementing `GlobalAlloc` is an unsafe trait, and handing a call on to the
// system allocator is an unsafe call. Each block carries its `SAFETY:` note.
#![allow(unsafe_code)]
#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

mod common;

use common::{check, corpus_files, parse, targets};
use rapid_core::lower::lower_module;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

/// Allocations made and not yet freed, over the whole process.
static LIVE: AtomicIsize = AtomicIsize::new(0);

/// The system allocator, with a count of live allocations.
struct Counting;

// SAFETY: every method hands its arguments on unchanged to `System`, which
// upholds `GlobalAlloc`'s contract; the only extra work is an atomic counter
// update, which neither allocates nor unwinds.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller upholds `alloc`'s contract (a non-zero size
        // layout); the same layout goes to the system allocator.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(1, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(1, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller guarantees `ptr` came from this allocator (so
        // from `System`, which made every block) with this `layout`.
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller upholds `realloc`'s contract for a block that
        // `System` made. Moving a block neither adds nor frees one, so the
        // count stays as it is (on failure the old block stays live).
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn live() -> isize {
    LIVE.load(Ordering::SeqCst)
}

/// Parse, check and lower `source` once for each of `targets`, dropping
/// everything it produced.
fn run_pipeline(source: &str, targets: &[Option<rapid_core::target::Target>]) {
    for target in targets {
        let target = target.as_ref();
        let parsed = parse(source, target);
        if let Some(module) = parsed.module.as_ref() {
            let diagnostics = check(module, target);
            let lowered = lower_module(module);
            drop((diagnostics, lowered));
        }
        drop(parsed);
    }
}

#[test]
fn parse_check_and_lowering_free_what_they_allocate() {
    const RUNS: isize = 200;
    // The largest valid corpus file: a whole cell, with function calls in
    // expressions, so the call-argument grammar is exercised too.
    let (path, source) = corpus_files("valid")
        .into_iter()
        .find(|(p, _)| p.ends_with("38-whole-cell-demo.mod"))
        .expect("corpus file 38-whole-cell-demo.mod");
    let targets = targets(&path, &source);
    assert!(
        parse(&source, None).diagnostics.is_empty(),
        "{} must parse clean, or the test would not run the whole pipeline",
        path.display()
    );

    // Warm-up: whatever is made once and kept on purpose (lazily built
    // tables, the first thread's bookkeeping) is made here.
    run_pipeline(&source, &targets);
    run_pipeline(&source, &targets);

    let before = live();
    run_pipeline(&source, &targets);
    let after_one = live();
    for _ in 0..RUNS {
        run_pipeline(&source, &targets);
    }
    let after_many = live();

    let grown = after_many - after_one;
    assert_eq!(
        after_many,
        after_one,
        "{grown} allocation(s) stayed alive over {RUNS} more runs of parse, check and lowering \
         (about {} per run; one run left {} behind): something the pipeline builds is never \
         freed",
        grown / RUNS,
        after_one - before
    );
}
