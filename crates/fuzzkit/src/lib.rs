//! fuzzkit - the generic part of OpenStation's own fuzzers.
//!
//! A development-only crate (decision D12): it is used through
//! `[dev-dependencies]` by test files and examples, never by a shipped crate,
//! so none of it reaches the OpenStation program. It depends on the standard
//! library only.
//!
//! What a fuzzer built on it looks like:
//!
//! - [`cli`] reads the common flags (`--secs`, `--seed`, `--jobs`,
//!   `--timeout-ms`, `--out`, `--max-crashes`, `--replay`, `--worker`) and
//!   prints the common final line;
//! - [`rng`] gives reproducible random numbers from the printed seed;
//! - [`bytes`] mutates inputs at byte and line level (format-aware mutators
//!   live with each format, for example RAPID's in rapid-core's tests);
//! - [`guard`] runs one input on a thread, catching a panic and noticing a
//!   time-out;
//! - [`pool`] runs inputs in child processes of the fuzzer itself, so an
//!   abort, a stack overflow or an endless loop is reported instead of ending
//!   the run;
//! - [`ddmin`] shrinks a failing input while it keeps failing;
//! - [`crash`] writes the failing input and a description next to it;
//! - [`libfuzzer`] writes the dictionaries and seed folders of the cargo-fuzz
//!   workspaces that run in nightly CI, and checks the committed ones;
//! - [`oracle`] holds the format-free rule for error texts: a short
//!   sentence, never a debug print or a dump of the input.
//!
//! This is a blind fuzzer toolkit: nothing here measures code coverage.
//!
//! One module is a shared test helper that is not about fuzzing: [`golden`]
//! holds golden files of the virtual controller's runs, exactly on the
//! machine that wrote them and closely everywhere else, for every crate of
//! the workspace that keeps such files.

pub mod bytes;
pub mod cli;
pub mod crash;
pub mod ddmin;
pub mod golden;
pub mod guard;
pub mod libfuzzer;
pub mod oracle;
pub mod pool;
pub mod rng;
