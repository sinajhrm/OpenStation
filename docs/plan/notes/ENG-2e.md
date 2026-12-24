# ENG-2e: the shared part of the golden-file helper moves to `fuzzkit::golden`

## Changelog

Internal: the rules by which the virtual controller's golden files are held (exactly on the machine that wrote them, closely elsewhere), the record of that machine and blessing now live in `fuzzkit::golden`, so the app's golden traces can use the same helper; the virtual controller's tests are unchanged.

## User guide

Nothing user-facing.

## Decisions and assumptions

Entry for docs/decisions.md (package ENG-2e, 2026-12-24):

- **Where the golden-file helper lives.** The part of `crates/virtual-controller/tests/common/golden.rs` that does not know `RunReport` moved to `crates/fuzzkit/src/golden.rs` (`fuzzkit::golden`): the fingerprint of the floating-point library (`Fingerprint`, `math_fingerprint`), the machine record (`machine_record_path`, `machine_record`, `read_record`, `recorded_math`, `record_math`, the last three at a path the caller gives), which hold applies (`Hold`, `hold`, `decide_hold`, `may_bless`, `ready_to_bless`, `blessing`, `pinned_build`, the variables `OPENSTATION_BLESS`, `OPENSTATION_GOLDEN_EXACT`, `OPENSTATION_GOLDEN_DEVIATIONS` as `DEVIATIONS_FILE`), the exact difference (`golden_difference`), the close comparison (`CLOSE_ABS`, `CLOSE_REL`, `Deviation`, `Closeness`, `closeness`, `close_difference`, with the trace headers and `rounding_slack`), the deviation line and file (`deviation_line`), and `held_difference`, `difference_under`, `compare_or_bless`, `compare`, `write_golden`, `read_golden`. The module comment (the two holds, blessing, moving the files) moved with it. Source: the brief, docs/plan/eng-2.md section ENG-2e; lead notes L20, L28 and L32.
- **What stays in the virtual controller.** `tests/common/golden.rs` keeps `golden_dir`, `report_text` (with the trace summary), `assert_same_report`, and the runs of the unit tests (`NOT_PINNED`, `current_test`, `check_unit_run`, `assert_every_golden_run_is_made`, `runs_made`, `test_outcomes`, `missing_runs`). It re-exports every other name it had (`pub use fuzzkit::golden::{...}`), so the `#[path]` include in `src/exec.rs`, every file under `tests/` and `tests/golden_rules.rs` compile without a change. Its module comment is now short and names `fuzzkit::golden` as the full rule. `tests/golden_rules.rs` stays in the virtual controller: its scan reads that crate's sources.
- **One record for the workspace.** `crates/virtual-controller/tests/golden/machine.txt` stays where it is and is the record for every golden file `fuzzkit::golden` holds, in any crate. `fuzzkit::golden::machine_record_path()` finds it from fuzzkit's own folder (`CARGO_MANIFEST_DIR` of `crates/fuzzkit`, its parent, then `virtual-controller/tests/golden/machine.txt`), so it is the same path from every crate of the workspace; `machine_record()` returns it when the file is there and otherwise a message that names the path looked at, where the record belongs, that without it every golden file is held closely, and that a blessing run in a debug build writes it.
- **The fingerprint and the build kind are now fuzzkit's.** `math_fingerprint()` and `pinned_build()` (`cfg!(debug_assertions)`) are compiled in fuzzkit, in the profile of the test that links it. The workspace sets no per-package profile (root `Cargo.toml` and `.cargo/config.toml` have none), so a debug test build compiles fuzzkit as a debug build too, and the fingerprint is the one recorded: the exact hold below passed with `OPENSTATION_GOLDEN_EXACT=1`, which fails at once when the fingerprint or the build kind differs. A per-package profile override for fuzzkit (or for the engine) would break this and must not be added without moving the files.
- **Messages that named the old file** (`decide_hold`'s and `may_bless`'s refusals, the comment `record_math` writes into a new record) now name `crates/fuzzkit/src/golden.rs`. The committed `machine.txt` is not rewritten (nothing was blessed); its comment still says `tests/common/golden.rs`, whose module comment points on to `fuzzkit::golden`.
- **Test-only edge** (lead note L20): `virtual-controller` → `fuzzkit` under `[dev-dependencies]` only; fuzzkit takes no dependency (standard library only). Rows for the crate map of docs/architecture.md: fuzzkit "also holds `golden`, the golden-file holds shared by every crate that keeps golden logs of the virtual controller"; virtual-controller's dev-dependencies "rapid-core (corpus tests), fuzzkit (golden-file holds)".
- No `// ASSUMPTION:` was added; no domain fact is used.

Left for the integrator (not in this package's files, on purpose):

- `tests/golden_rules.rs` still says "teach `rounding_slack` in tests/common/golden.rs" in one failure message and names `tests/common/golden.rs` in its module comment. The lead note asked for no edits to the test files beyond what the move needs, and another lane is adding tests beside it; `rounding_slack` is now in `crates/fuzzkit/src/golden.rs`. A one-line wording change at integration, or in M4-b2.
- `.github/workflows/ci.yml` line 67 names `crates/virtual-controller/tests/common/golden.rs` for the deviations file; still true through the re-export, could name `fuzzkit::golden`.
- `docs/plan/README.md` working rule 11 says the virtual controller's golden files have their own rule in "the module comment of `crates/virtual-controller/tests/common/golden.rs`". That comment is now a short pointer; the full rule is the module comment of `crates/fuzzkit/src/golden.rs` (`fuzzkit::golden`). The rule should name that file (the helper's names stay reachable through `tests/common/golden.rs`, so "use that helper" still holds).
- `.claude/workflows/openstation-wave.js` line 48, the runner's rule on numbers, says the same ("the module comment of crates/virtual-controller/tests/common/golden.rs ... do not edit it"). It should point at `crates/fuzzkit/src/golden.rs` for the rule. Both are the lead's texts and outside this package's files, so they are left as they are.

## Progress

Done:

- `crates/fuzzkit/src/golden.rs` (new), `crates/fuzzkit/src/lib.rs` (`pub mod golden`), `crates/virtual-controller/tests/common/golden.rs` (keeps the report part, re-exports the rest), `crates/virtual-controller/Cargo.toml` (`fuzzkit` under `[dev-dependencies]`), `Cargo.lock`, `docs/testing.md` (the golden-file bullet names `fuzzkit::golden`). `src/exec.rs`, `src/machine.rs` and every test file are untouched.
- New unit tests in fuzzkit, only for what `golden_rules.rs` cannot reach: `the_record_of_the_workspace_is_the_virtual_controllers` (the path from fuzzkit, not from the virtual controller, ends in `crates/virtual-controller/tests/golden/machine.txt`, `machine_record()` finds it, the committed record names a machine), `a_missing_record_says_where_it_belongs`, `a_record_is_read_and_written_where_the_caller_says` (folder made, a record without a fingerprint or with a bad one says why, CRLF and spaces read as before), `a_golden_file_is_written_with_lf_in_a_folder_made_for_it`. fuzzkit's unit tests went from 50 to 54; the virtual controller's test counts are unchanged (150 unit, 4 + 7 + 9 + 17 + 50 + 40 + 18 + 19 integration).

Nothing moved, shown on the development PC (the machine that wrote the files), nothing blessed (`OPENSTATION_BLESS` unset throughout, `git status` shows no golden file changed):

- Exact hold, before and after, `OPENSTATION_GOLDEN_EXACT=1 cargo test -p virtual-controller` (after: with `-p fuzzkit`): every suite `ok`, e.g. `test result: ok. 150 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` (unit tests of `exec.rs`) and `test result: ok. 17 passed; 0 failed; ...` (`golden_rules`); the deviations file held 215 lines before and 215 after, all of them `same`.
- Close hold, optimized build, `cargo test --release -p virtual-controller -p kine` with `OPENSTATION_GOLDEN_DEVIATIONS` set to a scratch file: every suite `ok`, before and after. The 215 deviation lines are identical as sets before and after; the widest, before and after:
  - before: `2.521e-2	exec/a_move_near_the_shoulder_singularity_logs_its_note#1	cycle_time_s: 2.62236353	2.622363537803407	2.622480070367187`
  - after: `2.521e-2	exec/a_move_near_the_shoulder_singularity_logs_its_note#1	cycle_time_s: 2.62236353	2.622363537803407	2.622480070367187`

The moved code can fail a test (each mutation made in `crates/fuzzkit/src/golden.rs`, run, and put back; the diff holds none of them):

- `CLOSE_ABS` widened from `2e-3` to `2e-2`: `cargo test -p virtual-controller --test golden_rules` ended `test result: FAILED. 10 passed; 7 failed`, the failing tests `a_number_printed_in_full_is_held_in_the_log_as_everywhere`, `a_line_of_the_deviations_file_is_what_the_ci_step_reads`, `a_number_the_engine_rounded_may_differ_by_one_of_its_last_place`, `a_number_beyond_the_tolerance_differs`, `a_report_text_holds_the_summary_of_each_trace`, `the_exact_hold_sees_a_last_bit_and_the_close_hold_does_not`, `the_most_different_number_of_a_run_is_found`.
- The blessing guard skipped (`if !debug_build && false` in `may_bless`): `test result: FAILED. 16 passed; 1 failed`, the failing test `only_the_machine_that_wrote_the_files_may_bless_in_a_debug_build` (panicked at `tests/golden_rules.rs:433`).
- The record's folder misspelt (`virtual_controller`): `cargo test -p fuzzkit --lib golden` failed `golden::tests::the_record_of_the_workspace_is_the_virtual_controllers`.
- After these steps the build folder can keep a mutated fuzzkit: on the review fix's first re-run, `golden_rules` failed 10 tests with "within 0.002 + 0.1 of their size" in its messages, while `crates/fuzzkit/src/golden.rs` held `CLOSE_REL = 1e-3` and `git status` showed no source change. After `cargo clean -p fuzzkit -p virtual-controller` every suite passed again. Clean those two packages after a mutation step before you trust a run.

Lints: `cargo clippy -p fuzzkit -p virtual-controller --all-targets -- -D warnings` clean, `cargo fmt --all --check` clean.

Stubbed: nothing.

[UNVERIFIED]: Linux and macOS (CI runs them at integration: the close hold there should report the same widest deviations as the last green CI run, since no compared text changed). The app's golden traces do not exist yet (M4-a3a, M4-b2), so `fuzzkit::golden` from the app is shown only by fuzzkit's own test, which is another crate than the virtual controller.

How to run:

- `cargo test -p virtual-controller` (with `OPENSTATION_GOLDEN_EXACT=1` on the machine that wrote the files) and `cargo test -p fuzzkit`.
- `cargo test --release -p virtual-controller` for the close hold; `OPENSTATION_GOLDEN_DEVIATIONS=<file>` notes one line per compared run.

## Boxes

None.

## Roadmap rows

None.
