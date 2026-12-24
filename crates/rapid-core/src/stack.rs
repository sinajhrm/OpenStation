//! Running a stage of the toolchain on a thread with a large stack.
//!
//! The checker and lowering walk the syntax tree recursively, one level of
//! Rust frames per level of RAPID nesting. The parser accepts nesting up to
//! [`crate::parser::MAX_NESTING_DEPTH`] levels, and in an unoptimised build
//! lowering such a tree needs more than the 2 MiB a spawned thread gets by
//! default (found by the RAPID fuzzer, M1-a2b). So, like the parse itself
//! (`parser.rs`), these stages run on a scoped thread with a fixed large
//! stack, and their callers' stacks no longer matter. The cost is one
//! thread start per call.

/// Stack size for a stage thread: the parser's, which holds the deepest
/// nesting the parser lets through with a wide margin.
const STAGE_STACK_BYTES: usize = 64 * 1024 * 1024;

/// Run `f` on a scoped thread named `name` with a large stack and return its
/// result; `None` when `f` panicked (a bug, which the caller reports as an
/// internal error). When the system refuses a new thread, `f` runs on the
/// current thread instead.
pub(crate) fn on_big_stack<R: Send, F: Fn() -> R + Sync>(name: &str, f: F) -> Option<R> {
    std::thread::scope(|scope| {
        let builder = std::thread::Builder::new()
            .name(name.to_owned())
            .stack_size(STAGE_STACK_BYTES);
        match builder.spawn_scoped(scope, &f) {
            // Joined here, so a panic ends up in the `Err`, not in `scope`.
            Ok(handle) => handle.join().ok(),
            Err(_) => Some(f()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_the_result() {
        assert_eq!(on_big_stack("t", || 6 * 7), Some(42));
    }

    #[test]
    fn a_panic_becomes_none() {
        #[allow(clippy::panic, reason = "the behaviour under test")]
        let out: Option<u8> = on_big_stack("t", || panic!("planted"));
        assert_eq!(out, None);
    }

    #[test]
    fn deep_recursion_fits() {
        fn depth(n: u32) -> u32 {
            let buf = std::hint::black_box([n as u8; 512]);
            if n == 0 {
                u32::from(buf[0])
            } else {
                1 + depth(n - 1)
            }
        }
        // About 20 000 frames of at least 512 bytes: over 10 MB, far more
        // than a default thread stack.
        assert_eq!(on_big_stack("t", || depth(20_000)), Some(20_000));
    }
}
