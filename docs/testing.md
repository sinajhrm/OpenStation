# Testing Protocol

**Read when:** writing or reviewing any test, defining a feature's done state, or ending a session with a red suite.
**Related:** [conventions.md](conventions.md) · [quality.md](quality.md) · [../e2e/scenarios/README.md](../e2e/scenarios/README.md)

"All features tested end-to-end" is a hard requirement of this project, not a wish. This file defines what that means.

## Test pyramid

- **Unit** — per crate; at least 85% line coverage on `rapid-core`, `kine`, `virtual-controller`, `backup` (cargo-llvm-cov in CI, gate from M2 onward).
- **Integration** — crate APIs, file I/O, mock RWS conversations, archive round-trips.
- **E2E** — drive the actual application through the M0 test-automation hook (see [architecture.md](architecture.md)); headless-capable; runs on all three OSes in CI.
- **Window** — what only the window does (menus, right-click menus, hover, the File menu, what the 3D view is handed to draw) is driven with `openstation_app::ui::testkit::Headless`: the real window, real egui events, no GPU and no native window (`crates/openstation-app/tests/ui_headless.rs`). Screenshots come after it, for what it cannot reach (pixels, native windows); a package that needs more adds a method to `Headless`, not a second harness.

## Property-based tests (proptest)

- Parser round-trips; IK/FK consistency; blended-path velocity continuity; formatter idempotence.

## Golden / regression fixtures

- Versioned fixtures: trajectories, execution logs, diagnostic snapshots.
- Regenerating a fixture requires an explicit opt-in for that run (`OPENSTATION_BLESS=1`) and a note in the change.
- kine's golden trajectories (`crates/kine/tests/golden/*.traj`): compare with `cargo test -p kine --test golden_trajectories`; after a deliberate change of the planners bless with `OPENSTATION_BLESS=1 cargo test -p kine --test golden_trajectories` (PowerShell: `$env:OPENSTATION_BLESS = '1'; cargo test -p kine --test golden_trajectories; Remove-Item Env:OPENSTATION_BLESS`), run again without it, and name every re-blessed case in the commit message and the CHANGELOG. Never bless from a CI result.

## Tests that must agree on every platform

CI runs the same tests on Windows, Linux and macOS, so a test may not depend on what one system does by chance. Two tests failed on Linux and macOS in the first CI run for this reason (fixed 2026-12-23): a Windows path was taken apart with `Path::file_name`, which does not split on a backslash on Linux and macOS; and an angle between two rotations was measured with an arc cosine, which cannot resolve differences below about 1e-8 rad and gives different last bits per platform (the test now takes 2 × atan2 of the vector part's length and the scalar part of the relative rotation quaternion). Split foreign path text by hand, and compare small angles and near-equal floats in a way that does not lean on the last bits.

## Running the checks

- **Parse speed.** `cargo run --release -p rapid-core --example parse_budget` prints `parse_budget: lines=<n> median=<ms> min=<ms> max=<ms> budget=100ms` and exits 1 when the median of 30 parses (after 5 warm-up parses) is 100 ms or more; a debug build refuses to judge (exit 2). To compare two versions of the parser: `cargo bench -p rapid-core --bench parse_bench -- --save-baseline base` on the old code, `cargo bench -p rapid-core --bench parse_bench -- --baseline base` on the new code, then `cargo run --release -p rapid-core --example bench_gate -- <target dir>/criterion`. It prints one `bench_gate:` line and exits 1 when the parser is at least 20 % slower with 95 % confidence; a missing, stale, duplicated or unrecognised comparison is exit 2, never a pass. CI runs all three in the job `bench` on pull requests and pushes to `main` (the gate rule is in [quality.md](quality.md)).
- **Line coverage (Windows).** `powershell -ExecutionPolicy Bypass -File scripts\coverage.ps1 -Crate rapid-core` builds the crate's tests with coverage into a build folder of its own (`%LOCALAPPDATA%\openstation-target-cov`, or `-TargetDir`), runs them, prints llvm-cov's table and the line `coverage: crate=<name> lines=<covered>/<total> <percent>% minimum=85% files=<n>`, and exits 1 below the minimum (`-Minimum`), 2 when nothing was measured. It needs `rustup component add llvm-tools-preview` once and says so when the tools are missing. `-Offline` passes `--offline` to cargo. It refuses to run while `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` is set.
- **fuzzkit.** `crates/fuzzkit` is the shared engine of OpenStation's fuzzers; it is a dev-dependency only. Its own tests: `cargo test -p fuzzkit`. A fuzzer built on it takes the common flags `--secs N` (default 60), `--seed N` (default from the clock; always printed so a run can be repeated), `--jobs N` (worker processes, default 2), `--timeout-ms N` (default 1000; an input that takes longer counts as a hang), `--out DIR` (crash files, default `target/<fuzzer name>`), `--max-crashes N` (default 1), `--replay FILE|DIR` (run saved inputs once each) and ends with one line `<name>: seed=<s> secs=<t> execs=<n> (<n/s>/s) jobs=<j> corpus=<c> crashes=<k> hangs=<h> max_len=<bytes>`. Exit codes: 0 nothing found, 1 a crash or hang found, 2 a usage or set-up error. A crash is saved as `crash-<what broke>-<hash>.<ext>` with a `.txt` description beside it.
- **RAPID fuzzer.** `cargo run --release -p rapid-core --example rapid_fuzz -- --secs 60` runs OpenStation's own RAPID fuzzer for 60 seconds with two worker processes (fuzzkit's common flags above). Each input goes through the lexer, parser, checker, formatter, lowering and task merge for any RobotWare, 6.10.01 and 8.3 in turn, and must keep six invariants (`crates/rapid-core/tests/fuzz/oracle.rs`): the tokens tile the input; no stage panics, aborts or hangs; every diagnostic points at real text, is not an internal error and renders as three lines; formatting keeps the parse (the round-trip property of `tests/format_roundtrip.rs`); IR that lowering gives passes `program_ir::validate`; the task merge maps back to the input. A crash is saved under `target/rapid_fuzz/` (input, shrunk input, and a `.txt` description with the seed and a replay command); once it is fixed, copy the shrunk input to `crates/rapid-core/tests/corpus/fuzz/` with a first line `! fuzz: I<n> <what broke>`. `cargo test -p rapid-core --test fuzz_smoke` runs 500 mutated inputs from seed 1 in-process (`FUZZ_SMOKE_ITERATIONS` sets another count) and replays that folder. It is a blind fuzzer with diagnostic-shape feedback, not a coverage-guided one. A debug build of the example judges correctly too, only slower (its workers run on a 64 MiB stack).
- **Nightly fuzzing.** `.github/workflows/nightly.yml` runs every night at 03:17 UTC and on demand (Actions > Nightly > Run workflow). Job `stable-fuzz` (Linux, Windows) runs `cargo run --release --locked -p rapid-core --example rapid_fuzz -- --secs 60 --jobs 2`; job `fuzz` (Linux, nightly Rust, cargo-fuzz 0.13.2) runs the cargo-fuzz targets `lex` (invariant I1), `parse` (I1, I2, I3, I5) and `roundtrip` (I1 to I6) of `crates/rapid-core/fuzz/` for 60 s each, from a scratch copy of the test corpus, with the dictionary `fuzz/dict/rapid.dict`, under AddressSanitizer and LeakSanitizer. A failure fails the job, and its inputs are printed in base64 into the job's log (decode with `base64 -d`, replay with `rapid_fuzz --replay <file>` or `cargo +nightly fuzz run --fuzz-dir "$PWD/fuzz" <target> <file>` from `crates/rapid-core`). The cargo-fuzz targets need nightly Rust and a C++ compiler and are not built by `cargo build` or `cargo test` at the root; `crates/rapid-core/fuzz/README.md` explains how to run them. After changing `tests/fuzz/dict.rs`, rewrite the libFuzzer dictionary with `OPENSTATION_BLESS=1 cargo test -p rapid-core --test fuzz_smoke dict_file_matches_the_dictionary`.
- **Nightly fuzzing of the part and backup readers.** The nightly `fuzz` job also runs the cargo-fuzz targets of `crates/station-model/fuzz/` (`import_step`, `import_sat`, `import_stl`, `import_obj`, `import_gltf`) and `crates/backup/fuzz/` (`irc5_from_tar`, which also covers the tar reader and the backup index, and `cfg_parse`), 60 s each with `-timeout=2`; `stable-fuzz` also runs `import_fuzz` (station-model) and `backup_fuzz` (backup) for 60 s each, on Linux. Each target sends one input through the reader and oracle of its crate's `tests/malformed_inputs/mod.rs`. Their seeds (`fuzz/seeds/<target>/`) and libFuzzer dictionaries (`fuzz/dict/<target>.dict`) are generated from that harness; `tests/fuzz_files.rs` fails when they drift (and when a fuzz target, the `targets:` of the crate's row in `nightly.yml`, or the fuzz workspace's lock file no longer agree), and `OPENSTATION_BLESS=1 cargo test -p station-model --test fuzz_files` (or `-p backup`) rewrites the seeds and dictionaries. Each fuzz folder's README says how to run a target where nightly Rust and a C++ compiler exist.
- **The parser frees what it allocates.** `cargo test -p rapid-core --test parse_no_leak` counts live heap allocations over 200 runs of parse, check and lowering (it is the only test in its binary, because the count is process-wide); `cargo test -p rapid-core --test parser_properties parser_source_declares_no_recursive_parser` fails when `src/parser.rs` declares a recursive parser and defines it later (the pattern that leaked).
- **File-reader fuzzers.** `cargo run --release -p station-model --example import_fuzz -- --secs 60 [--format step|part21|sat|stl|obj|gltf]` and `cargo run --release -p backup --example backup_fuzz -- --secs 60 [--format tar|irc5|cfg|backinfo]` fuzz the file readers with fuzzkit's common flags; crashes go to `--out` (default `target/<name>`), replay with `--replay <file or folder>`. `cargo test -p station-model --test malformed` and `cargo test -p backup --test malformed` run the malformed-input tests (truncations, mutations, hostile counts, "the error says where", and the saved regressions in `crates/station-model/tests/corpus/malformed/`).
- **Real-exporter STEP check.** `cargo test -p station-model nist -- --nocapture` reads two public NIST STEP parts from `e2e/external/` (see the README there for where to fetch them). Without the files it prints "NIST check did not run" and passes, so only the printed "NIST check ran on 2 of 2 files" line shows that the check ran. The files are not in the repository, so in CI this check does not run.
- **The licence rule.** `cargo test -p openstation-app --test licence_rule` checks every crate of the Windows, Linux and macOS builds against `packaging/licence-policy.txt` (see [conventions.md](conventions.md), Dependencies); `-- --nocapture` prints the crates reached per system and the side taken of each licence choice.

## E2E scenario format

All scenarios are uniform and live in `e2e/scenarios/` (naming and index: [../e2e/scenarios/README.md](../e2e/scenarios/README.md)):

```
SCENARIO <id>: <name>
  GIVEN  <initial station state / files>
  WHEN   <scripted user actions via the test hook>
  THEN   <assertions: poses, logs, signals, files, timings>
  TAGS:  <milestone> <feature>
```

## The rule that enforces the requirement

Every user-facing feature in the milestones must appear in at least one E2E scenario; each milestone adds its acceptance scenarios to the E2E suite. **A feature without an E2E test is not done.** Maintain the feature ↔ scenario-ID mapping in [roadmap.md](roadmap.md).

## Honesty rule (restated because it matters)

Run the tests, quote real output, and mark what you could not run as `[UNVERIFIED]` in [progress.md](progress.md). Never summarize failure as success. If the suite is red at session end, say so and leave the repo on the last green commit plus a failing-test branch.

## North-star regression

[The north-star demo](north-star.md) is a permanent E2E scenario from M4 onward. Any change that breaks it is a regression, whatever else it improves.
