//! What the three fuzz targets share: how the bytes become text, and how one
//! input is checked for every RobotWare target the fuzzer knows.

use std::thread;

use rapid_core::target::Target;

use crate::oracle::{Failure, TARGET_NAMES, Targets};

/// The stack of the thread each input runs on: the size of rapid-core's own
/// parse and stage threads and of `rapid_fuzz`'s workers. The oracle's
/// helpers (`strip_spans`, the syntax tree's derived `Clone` and
/// `PartialEq`) recurse once per nesting level on the caller's stack, and
/// the parser lets 512 levels through; on libFuzzer's main thread that
/// recursion would be reported as a rapid-core crash.
const STACK_BYTES: usize = 64 * 1024 * 1024;

/// Text from bytes the way OpenStation's tools read files they check: UTF-8
/// when the bytes are valid UTF-8, otherwise every byte as the ISO-8859-1
/// character of the same value. A copy of `fuzzkit::bytes::decode_lossy_latin1`,
/// so this workspace needs no other OpenStation crate.
pub fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// Check `data` with `stage` for every target of [`TARGET_NAMES`] (any
/// RobotWare, 6.10.01, 8.3), on a thread with a stack of [`STACK_BYTES`].
///
/// A broken invariant panics with the failure record. There is no
/// `catch_unwind` here: libfuzzer-sys's panic hook aborts the process on a
/// panic in any thread, and libFuzzer reports the abort as a crash and saves
/// the input. Should the hook ever let the thread end, the panic is resumed
/// on the calling thread, which libfuzzer-sys turns into an abort as well.
pub fn check_every_target<T: 'static>(
    data: &[u8],
    stage: fn(&str, Option<&Target>) -> Result<T, Failure>,
) {
    let text = decode(data);
    let spawned = thread::Builder::new()
        .name("rapid-core fuzz input".to_owned())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            let targets = match Targets::new() {
                Ok(t) => t,
                Err(e) => panic!("the fuzz targets cannot start: {e}"),
            };
            for (tag, _) in (0_u8..).zip(TARGET_NAMES) {
                if let Err(failure) = stage(&text, targets.get(tag)) {
                    panic!("{failure}");
                }
            }
        });
    match spawned {
        Ok(handle) => {
            if let Err(payload) = handle.join() {
                std::panic::resume_unwind(payload);
            }
        }
        Err(e) => panic!("cannot start the thread that checks the input: {e}"),
    }
}
