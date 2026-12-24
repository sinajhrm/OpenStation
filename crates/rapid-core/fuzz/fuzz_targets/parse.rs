//! cargo-fuzz target `parse`: lexing, parsing, checking and lowering any
//! input return, every diagnostic points at real text and is well formed,
//! and lowered IR is sound (invariants I1, I2, I3 and I5 of
//! `tests/fuzz/oracle.rs`), for any RobotWare, 6.10.01 and 8.3.

#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;
// Shared with the stable fuzzer; this target uses only part of it.
#[allow(dead_code)]
#[path = "../../tests/fuzz/oracle.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    common::check_every_target(data, oracle::run_parse);
});
