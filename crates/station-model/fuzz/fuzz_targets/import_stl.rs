//! cargo-fuzz target `import_stl`: `station_model::import::import_bytes`
//! with `Format::Stl` (ASCII and binary, through the stl_io crate) never
//! panics or hangs on any input, and every refusal names the format (the
//! oracle of `tests/malformed_inputs/mod.rs`).

#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;
#[path = "../../tests/malformed_inputs/mod.rs"]
mod malformed_inputs;

fuzz_target!(|data: &[u8]| {
    common::check(malformed_inputs::Target::Stl, data);
});
