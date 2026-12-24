//! cargo-fuzz target `irc5_from_tar`: `backup::irc5::Irc5Backup::from_tar_bytes`
//! on any input never panics or hangs, and every refusal names the format and
//! the entry or file at fault (the oracle of `tests/malformed_inputs/mod.rs`).
//!
//! It covers three readers in one target: `from_tar_bytes` parses the archive
//! with `backup::tar::TarArchive::parse` first and reads the backup index
//! (`BACKINFO/backinfo.txt`) with `BackInfo::parse`; on a backup that opens,
//! the harness then reads every file, the robot type and the index rewrite
//! the app does when it leaves a module out of an export.

#![no_main]

use libfuzzer_sys::fuzz_target;

mod common;
#[path = "../../tests/malformed_inputs/mod.rs"]
mod malformed_inputs;

fuzz_target!(|data: &[u8]| {
    common::check(malformed_inputs::Target::Irc5, data);
});
