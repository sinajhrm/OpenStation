//! cargo-fuzz target `import_step`: `station_model::import::import_bytes`
//! with `Format::Step` (the Part 21 parser, the B-rep reader and the
//! tessellation) never panics or hangs on any input, and every refusal names
//! the format and where (the oracle of `tests/malformed_inputs/mod.rs`).

#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;
#[path = "../../tests/malformed_inputs/mod.rs"]
mod malformed_inputs;

fuzz_target!(|data: &[u8]| {
    common::check(malformed_inputs::Target::Step, data);
});
