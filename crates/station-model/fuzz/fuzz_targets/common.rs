//! What the five fuzz targets share: one input through one reader of the
//! malformed-input harness (`tests/malformed_inputs/mod.rs`), judged by that
//! harness's oracle.

use crate::malformed_inputs::Target;

/// Run `target`'s reader on `data`.
///
/// The oracle is the one the malformed-input test and the stable fuzzer
/// (`examples/import_fuzz.rs`) use: the input is read, or refused with a
/// sentence that names the format (and, for OpenStation's own STEP and SAT
/// readers, where), never an escaped dump of the file's text or a message
/// of more than a few hundred characters. A message that breaks that rule
/// panics with the oracle's
/// description. libfuzzer-sys's panic hook aborts the process on any panic,
/// so libFuzzer saves the input as a crash, whether the panic came from the
/// rule here or from the reader itself.
///
/// The input runs on libFuzzer's own thread. The app imports on threads with
/// a 2 MiB stack, which the stable fuzzer's workers copy; under the address
/// sanitizer stack frames are larger, so that limit is left to the stable
/// fuzzer and the malformed-input test.
pub fn check(target: Target, data: &[u8]) {
    if let Err(why) = target.run(data) {
        panic!("{} reader: {why}", target.name());
    }
}
