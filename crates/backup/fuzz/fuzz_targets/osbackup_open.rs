//! cargo-fuzz target `osbackup_open`: `backup::osbackup::open` on any input
//! never panics or hangs, and every refusal names the station backup and a
//! byte offset in a short sentence (the oracle of
//! `tests/malformed_inputs/mod.rs`).
//!
//! It covers the strict tar reader too: `open` reads every input with
//! `backup::tar::TarArchive::parse_strict` first (canonical headers, zero
//! padding), then checks the end blocks, the manifest, every hash, the
//! description and the names.

#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;
#[path = "../../tests/malformed_inputs/mod.rs"]
mod malformed_inputs;

fuzz_target!(|data: &[u8]| {
    common::check(malformed_inputs::Target::Osbackup, data);
});
