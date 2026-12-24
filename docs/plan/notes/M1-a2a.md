# M1-a2a - Generic fuzz engine in the dev-only `fuzzkit` crate

Package notes for the integrator (2026-12-23). Brief: `docs/plan/m1-toolchain.md`, section M1-a2a (and Approach 3, "fuzzkit (generic engine, M1-a2a)"). Decision D12 approved by the user on 2026-12-23: the main design (dev-only crate `crates/fuzzkit`, no dependencies), not the fallback.

Touched: new `crates/fuzzkit/` (`Cargo.toml`, `src/{lib,rng,bytes,ddmin,guard,pool,crash,cli}.rs`, `src/bin/fuzzkit-selftest.rs`, `tests/pool.rs`); `crates/rapid-core/Cargo.toml` (one `[dev-dependencies]` line: `fuzzkit = { path = "../fuzzkit" }`); `Cargo.lock` (the new package and rapid-core's dev-dependency on it, nothing else). The root `Cargo.toml` is unchanged: `members = ["crates/*"]` picks the crate up. No library code of rapid-core changed; no public item of any existing crate changed; no third-party crate added.

## Changelog

Internal (developer tooling). Under **Added**:

- New development-only crate `fuzzkit` (standard library only, `publish = false`, used only as a dev-dependency, so it never reaches the OpenStation program): the generic part of OpenStation's own fuzzers - reproducible random numbers (SplitMix64), byte and line mutators, delta-debugging minimiser (ddmin), guarded in-process runs (panic and time-out), a pool of worker processes that reports crashes, aborts and hangs, crash files, and the common command line and summary line. The RAPID fuzzer (M1-a2b) and the release malformed-input tests (REL-a3) build on it.

## User guide

Nothing user-facing. For the contributor notes (wherever "how to run the checks" lives), ready to paste:

> **fuzzkit.** `crates/fuzzkit` is the shared engine of OpenStation's fuzzers; it is a dev-dependency only. Its own tests: `cargo test -p fuzzkit`. A fuzzer built on it takes the common flags `--secs N` (default 60), `--seed N` (default from the clock; always printed so a run can be repeated), `--jobs N` (worker processes, default 2), `--timeout-ms N` (default 1000; an input that takes longer counts as a hang), `--out DIR` (crash files, default `target/<fuzzer name>`), `--max-crashes N` (default 1), `--replay FILE|DIR` (run saved inputs once each) and ends with one line `<name>: seed=<s> secs=<t> execs=<n> (<n/s>/s) jobs=<j> corpus=<c> crashes=<k> hangs=<h> max_len=<bytes>`. Exit codes: 0 nothing found, 1 a crash or hang found, 2 a usage or set-up error. A crash is saved as `crash-<what broke>-<hash>.<ext>` with a `.txt` description beside it.

## Decisions and assumptions

No `// ASSUMPTION:` was added; no RAPID, RWS, robot or provider fact is used. Entries for `docs/decisions.md`:

1. **ADR (next free number at integration; ADR-013 is the highest today, other lanes may allocate too): `fuzzkit`, a development-only crate - 2026-12-23.**

   > **Context.** M1's fuzz box needs a fuzzer that runs on stable Rust on the development PC (cargo-fuzz needs nightly and a C++ compiler, brief Facts 7-8), and the release's malformed-input tests (REL-a3: import and backup fuzzing) need the same generic machinery for other formats. Writing it twice, or copying it per crate, would let the copies drift.
   >
   > **Decision (D12, approved by the user 2026-12-23).** A workspace crate `crates/fuzzkit` holds the generic engine: `rng` (SplitMix64, seed from the command line or the clock), `bytes` (byte and line mutators, ISO-8859-1 fallback decoding as `rapid_check` does), `ddmin` (Zeller-Hildebrandt delta debugging with a candidate and time budget, default 400 candidates / 30 s), `guard` (`run_guarded`: a thread under `catch_unwind` with a time-out; never installs a process-wide panic hook), `pool` (parent/child worker processes over a length-prefixed framing on stdin/stdout; a worker that fails, dies or hangs is killed, waited for and restarted), `crash` (input plus `.txt` description, file name from a slug of the failure signature and FNV-1a 64 of the bytes), `cli` (common flags, summary line, exit codes 0/1/2). Format-specific parts stay with their format: the RAPID oracle, dictionary and token/structure mutators in `crates/rapid-core/tests/fuzz/` (M1-a2b).
   >
   > **Rules.** Standard library only, no third-party crate; `publish = false`; used only under `[dev-dependencies]`, so it is never linked into the shipped program; the pool runs only the `Command` its caller builds, so fuzzkit's `src/` has no `Command::new` (netguard's later source scan of shipped crates has nothing to find here, and fuzzkit opens no network connection). Its one binary, `fuzzkit-selftest`, is a fixture for the pool's own tests.
   >
   > **Rejected.** proptest as the engine (no time budget, no saved crash files, shrinking tied to strategies rather than bytes); the fallback (engine under `rapid-core/tests/fuzz/`, a copy per crate for REL-a3), declined in favour of one shared crate.

2. **Crate-map row for `docs/architecture.md`** (after `automation-api`, before `openstation-app`):

   `| fuzzkit | Development-only fuzz engine (RNG, byte and line mutators, ddmin, guarded runs, worker-process pool, crash files, common CLI); standard library only; used only as a dev-dependency, never in the shipped program (D12) |`

3. **Interface details beyond the brief** (additions, nothing in the brief removed or renamed):
   - `guard::Outcome` has a fourth variant `NotStarted(String)` for when the system refuses to start the thread (the brief lists `Done`, `Panicked`, `TimedOut`); and `guard::run_guarded_with_stack(f, timeout, stack_bytes)` beside `run_guarded`, for work that recurses deeply (the brief's risk note: checker, formatter and lowering run on the caller's stack).
   - `crash::save` writes `.mod` as the brief says; `crash::save_as(..., extension)` lets other formats (REL-a3) choose theirs. Saving the same failure on the same input twice writes the same two files.
   - `pool::serve` catches a panic in the work function and answers it as a failure record starting `panic: `, so a panicking worker shows up as `Verdict::Failed` with the message; an abort or a stack overflow still ends the process and shows up as `Verdict::Died`. The brief's test name ("failed or died") allows both; the test asserts the record when it is `Failed`.
   - `pool::Pool` has `run` (one input), `run_batch` (one input per worker at a time, verdicts in order), `shutdown`, `starts`, `live_workers`. Verdict and answer variants are named `Clean`/`Novel` (not `Ok`, to avoid confusion with `Result::Ok`). Framing frames are capped at 64 MiB (`pool::MAX_FRAME`); a longer length read from a stream is a broken stream, refused before allocating. An input longer than `MAX_FRAME` given to `run` or `run_batch` is an `io::ErrorKind::InvalidInput` error, checked before any worker is started or written to (a batch checks every input before sending any), so it is never reported as a dead worker and no healthy worker is stopped. Each worker has a writer thread beside its reader thread: the pool hands it the framed request and the time-out counts from that moment, so it covers the write as well as the answer, and a worker that never reads its input (stuck in its set-up, or a wrong worker command) is killed and reported as `Verdict::Hang` instead of blocking the pool in a pipe write. A failed write is reported as `Verdict::Died("it stopped reading input (...); ...")`. A time-out too large to add to the clock means no deadline (no overflow panic). The selftest worker takes `--stall` (sleep 60 s before reading) for the pool test of this.
   - `cli::parse` keeps arguments it does not know in `Options::extra`, in order, so a fuzzer can add its own flags (M1-a2b's test-only `--worker-sleep`). `--secs` defaults to 60 (the milestone's run length; the brief gives no default). `cli::replay_files` lists the files `--replay` names (one file, or the files of a folder sorted by name).
   - `bytes::apply` with `max_len` 0 applies nothing (so `mutate` honestly returns `None`); a growing mutation at the cap applies and the end is cut.
4. **Reference values used by tests** (generic algorithms, not domain facts): SplitMix64 with seed 0 gives `0xE220A8397B1DCDAF`, `0x6E789E6AA1B965F4`, `0x06C45D188009454F` (Vigna's public-domain reference `splitmix64.c`); FNV-1a 64 gives `0xcbf29ce484222325` for the empty input, `0xaf63dc4c8601ec8c` for `a`, `0x85944171f73967e8` for `foobar` (the FNV reference test values). Both implementations were written from the published constants and the tests matched on the first run.

## Progress

Done (all run this session, 2026-12-23, on the development PC, msvc target):

- `cargo test -p fuzzkit --offline --target x86_64-pc-windows-msvc`: exit 0.
  - unit tests: `test result: ok. 36 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.11s`
  - `tests\pool.rs` (against the real `fuzzkit-selftest` worker): `test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.07s` (after the review fixes; the two new tests are `pool_times_out_a_worker_that_never_reads_its_input`, 1 MiB input to a worker started with `--stall`, alone and in a batch beside an answering worker, and `pool_refuses_an_input_longer_than_a_frame_without_touching_workers`; before the fixes the first would block forever in the pool's pipe write and the second got `Died("it stopped reading input; ...")`)
- `cargo test -p rapid-core --offline --target x86_64-pc-windows-msvc` (its Cargo.toml changed): exit 0; library `test result: ok. 245 passed; 0 failed`, every integration and example test binary `test result: ok`.
- `cargo clippy -p fuzzkit --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: clean; the same for `-p rapid-core`: clean. Cross-target `cargo clippy -p fuzzkit --all-targets --offline --target x86_64-unknown-linux-gnu -- -D warnings` and `--target aarch64-apple-darwin`: clean (check only, nothing linked or run). `cargo fmt --all --check`: clean.
- The tests can fail (each break made temporarily and reverted before the commit): with the hang path answering clean, `pool_kills_a_sleeping_child_as_a_hang` failed (`left: [Clean, Clean]`, `right: [Hang, Clean]`); with the ddmin budget ignored, `ddmin_respects_its_budget` failed (`left: 498162`, `right: 10` candidates); without the final cut to `max_len`, `byte_mutations_respect_the_cap` failed (`2 bytes over the cap 1`).
- No worker left behind: after the runs (including the failing one, where the sleeping worker was left in the pool and the pool's drop had to kill it) no `fuzzkit-selftest` process was running.

Stubbed: no code. Left out: the quote of CI's `check` run of the pool tests on Linux and macOS, which needs a push (see [UNVERIFIED]). The truncation and hostile-number generators the brief assigns to REL-a3 are not here (by the brief).

[UNVERIFIED]:
- The pool tests on Linux and macOS (process kill and pipe behaviour there, including a blocked pipe write ending when the stalled worker is killed): they run in CI's `check` job on all three systems; quote the first run after merge (not possible before a push).
- Nothing uses fuzzkit yet: the RAPID fuzzer (M1-a2b) is the first user.

How to run: `cargo test -p fuzzkit --offline --target x86_64-pc-windows-msvc` on the development PC (plain `cargo test -p fuzzkit` elsewhere).

## Boxes

None claimed. This package prepares the fuzz box ("Fuzz targets run clean for 60 s."), which closes on M1-a2b and M1-a3.

## Roadmap rows

None (developer tooling, no feature-to-scenario row). The M1 row may note: generic fuzz engine in the dev-only crate `fuzzkit` (M1-a2a).
