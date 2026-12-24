//! cargo-fuzz target `lex`: the lexer is total and lossless on any input
//! (invariant I1 of `tests/fuzz/oracle.rs`), for any RobotWare, 6.10.01 and
//! 8.3.

#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;
// Shared with the stable fuzzer; this target uses only part of it.
#[allow(dead_code)]
#[path = "../../tests/fuzz/oracle.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    common::check_every_target(data, oracle::run_lex);
});
