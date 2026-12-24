//! cargo-fuzz target `import_gltf`: `station_model::import::import_bytes`
//! with `Format::Gltf` (JSON glTF and GLB: OpenStation's document checks,
//! then the gltf crate) never panics or hangs on any input, and every refusal
//! names the format (the oracle of `tests/malformed_inputs/mod.rs`).

#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;
#[path = "../../tests/malformed_inputs/mod.rs"]
mod malformed_inputs;

fuzz_target!(|data: &[u8]| {
    common::check(malformed_inputs::Target::Gltf, data);
});
