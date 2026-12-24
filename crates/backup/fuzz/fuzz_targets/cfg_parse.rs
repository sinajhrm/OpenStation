//! cargo-fuzz target `cfg_parse`: `backup::cfg::CfgFile::parse` on the text
//! `backup::irc5::decode_text` gives for any input never panics or hangs (the
//! reader is lenient: it always returns a value; the oracle of
//! `tests/malformed_inputs/mod.rs`).

#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;
#[path = "../../tests/malformed_inputs/mod.rs"]
mod malformed_inputs;

fuzz_target!(|data: &[u8]| {
    common::check(malformed_inputs::Target::Cfg, data);
});
