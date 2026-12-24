# ENG-2f: the scan of the engine's number formats cannot be fooled, and the close hold knows the TPWrite number

## Changelog

Internal: the close hold of the golden files gives the number that ends a `TPWrite: ` log line one unit of its sixth significant digit, and compares a whole number against a number with a point in a printed line as numbers; the test that scans the virtual controller's sources for rounded number formats now fails where it would skip code, reports precisions it cannot read, ignores comments, and accepts only the formats the close hold really gives slack to.

## User guide

Nothing user-facing.

## Decisions and assumptions

Entry for docs/decisions.md (package ENG-2f, 2026-12-24). Source: the brief, docs/plan/eng-2.md section ENG-2f; lead notes L28, L32 and L36; the seven findings of the second reading of 2026-12-24, each reproduced again here by a test that fails without its fix (below).

- **The TPWrite number in the close hold** (`crates/fuzzkit/src/golden.rs`, `tpwrite_unit`, used by `rounding_slack` and `close_line`). The `\Num` value that ends a `TPWrite: ` line is printed by the engine's `fmt_rapid_num` to six significant digits with a precision worked out at run time (no `{:.N}` in the source shows it), and as a whole number from 100 000 on or within 0.000005 of a whole number. The close hold gives that number one unit of its sixth significant digit (one unit of its last digit, 1, from 100 000 on): `10^(min(digits before the point, 6) - 6)`. The rule follows the engine's `fmt_rapid_num`, whose reading of the manual is the existing assumption A-M4-U21; the two change together. No new `// ASSUMPTION:` was added.
- **Two whole numbers there may differ by that one unit and no more** (`within_one_unit`): `123456` against `123457` agree, `123456` against `123458` do not. When they differ by more, the message names the unit they were given: `123456 and 123458 are TPWrite numbers 2 apart, more than one unit of their last digit (1)`, and below 100 000, where a whole number stands for six significant digits, `2 and 3 are TPWrite numbers 1 apart, more than one unit of their sixth significant digit (1e-5)`. They are not given the general `CLOSE_ABS + CLOSE_REL` tolerance on top, because with it `123456` against `123458` would agree (0.1 % of 123 456 is 123), and the brief requires that pair to differ. The one existing rounded whole number (`wrist centre 30 mm from axis 1`) keeps its old comparison unchanged.
- **A whole number against a number with a point, in a printed line** (the error line and the log): compared as numbers with the general tolerance plus the slack of that piece (`fmt_num` prints 3.0 as `3` and 3.0 plus two last bits in full; `fmt_rapid_num` prints `2` and `2.00001` either side of an edge). In a line of numbers printed in full (`cycle_time_s`, `final_joints`, counts, the summaries) the pair is still different text.
- **What the close hold cannot tell apart:** the log does not show whether the digits that end a `TPWrite: ` line came from `\Num` or from the end of the program's own string (`TPWrite "count 5"`), so both get the one unit. This is looser than before only for that last number, and only by one unit of its sixth significant digit.
- **The scan** (`crates/virtual-controller/tests/golden_rules.rs`). (3) A placeholder's opening brace is the last one before its closing brace, so a code brace earlier on the line no longer cuts the text before it. (4) Any spec with a point and a precision is a fixed-place format, a fill character before an alignment among it (a space too: `{: >8.2}` is read as two places; whitespace anywhere else in a spec is a struct literal such as `Point { x: a.b, y: 0.5 }`, not a format); a precision that is not plain digits after plain flags and width (`.2e`, `.2?`, `.*`, `.p$`, `.1$`, a width taken from an argument `w$.2`), and a placeholder whose closing brace is not on its line (split by a string continuation wherever the split falls: right after the brace `{\`, inside the name `{x\`, after the colon `{:\`), are reported as unknown, never dropped. A literal brace (`{{\`) opens nothing; only the last brace of a run of odd length opens a placeholder. (5) Lines whose text starts with `//` (`//`, `///`, `//!`) are not scanned. (6) `known` is narrowed to what `rounding_slack` gives slack to: three places before ` s`; two places with `+` before ` s`; one place before `°` or in a chain `(.., .., ..) mm` of one-place placeholders; no place in `wrist centre N mm from axis 1`; and three formats named by file and by the trimmed text of their line (`exec.rs`: `let magnitude = format!("{deg:.1}");`, whose `°` follows a few lines below, and `format!("{n:.0}")` in `fmt_num`; `rapid_sys.rs`: `format!("{:.0}", n.round())` in `fmt_rapid_num`). (7) The test fails when the scan would skip engine code: an entry of `src` that is not a `.rs` file (a folder of modules among them), a first-column line after a file's stop that is not blank, a comment, an attribute, a closing bracket or the item directly under `#[cfg(test)]`, and any `#[cfg(` line that names `test` as a word without being exactly `#[cfg(test)]` (for example `#[cfg(any(test, ..))]`, `#[cfg(not(test))]`, `#[cfg(test)] mod tests {`).
- **A consequence of (7) to know about:** a first-column line inside a test module (a line of a multi-line string literal at the margin) fails the test too, since the scan cannot tell it from code; no file of `src` has one today. The test shows this case (`the_scan_fails_where_it_would_skip_engine_code`).
- **The scan reads a folder the test names** (`scan_folder`) or one file's text (`scan_text`); the scan's own tests give it strings, and the one test that needs a folder (a sub-folder in `src`) makes it under the system's temporary folder and removes it. Nothing is ever written under `crates/virtual-controller/src`.
- **The count:** the brief and the review speak of 47 formats; that count is from before M4-c4 (commit a76945e) added three (`machine.rs` twice, `exec.rs` once). On today's sources the old scan, run unchanged on this commit's base, finds 50 (`ZZOLD 50`, a temporary print, removed), and the new scan finds the same 50 (exec.rs 29, machine.rs 4, rapid_sys.rs 17), none unknown, no problem reported. After the review fixes (fill character, split anywhere) the count was taken again the same way: 50 (29, 4, 17), none unknown.
- Nothing that `tests/common/golden.rs` re-exports was renamed or reshaped; `tpwrite_unit` and `within_one_unit` are private to `fuzzkit::golden`. No public item changed.

## Progress

Done:

- `crates/fuzzkit/src/golden.rs`: `tpwrite_unit`, `within_one_unit`, the TPWrite branch of `rounding_slack`, the whole-against-point arms of `close_line` (printed lines only), the module comment and the comment of `rounding_slack`.
- `crates/virtual-controller/tests/golden_rules.rs`: the scan rewritten as `scan_folder` / `scan_file` / `scan_line` with a `Format` record (file, trimmed line, places, text before and after) and a `Scan` with its problems; `known` and `KNOWN_LINES`; the existing test asserts in addition that the scan reports no problem. Every assertion the file made before is still there and passes.
- After the review: the fill character before an alignment and the split anywhere in the scan; the message of `within_one_unit` names the unit; the tests `a_precision_the_scan_cannot_read_is_reported_not_dropped` and `a_tpwrite_number_at_a_rounding_edge_agrees` hold them.
- Seven new tests: `a_tpwrite_number_at_a_rounding_edge_agrees`, `a_whole_number_against_one_with_a_point_is_a_number_in_a_printed_line`, `a_code_brace_before_a_placeholder_is_not_its_own`, `a_precision_the_scan_cannot_read_is_reported_not_dropped`, `a_comment_is_not_code`, `only_the_formats_the_close_hold_gives_slack_to_are_known`, `the_scan_fails_where_it_would_skip_engine_code`. `golden_rules` went from 17 to 24 tests.

Each defect's test fails without its fix (each fix taken out with the editor, `cargo test -p virtual-controller --test golden_rules` run, the fix put back; the final diff holds none of these edits):

1. TPWrite unit off (`tpwrite_unit` returns `None`): `test result: FAILED. 23 passed; 1 failed`, `a_tpwrite_number_at_a_rounding_edge_agrees` (`TPWrite: x=123456` and `TPWrite: x=123457` should agree).
2. Whole-against-point arms off: `test result: FAILED. 22 passed; 2 failed`, `a_whole_number_against_one_with_a_point_is_a_number_in_a_printed_line` (`WaitTime 3 s` against `WaitTime 3.0000000000000004 s`) and `a_tpwrite_number_at_a_rounding_edge_agrees` (`x=2` against `x=2.00001`).
3. The first brace of the line taken as the placeholder's: `23 passed; 1 failed`, `a_code_brace_before_a_placeholder_is_not_its_own`.
4. Unreadable precisions dropped: `23 passed; 1 failed`, `a_precision_the_scan_cannot_read_is_reported_not_dropped` (at `{:.2e}`); split placeholders alone dropped: the same test fails at `"n {:\`.
5. Comment lines scanned: `23 passed; 1 failed`, `a_comment_is_not_code`.
6. The old, broader rules of `known` put back: `23 passed; 1 failed`, `only_the_formats_the_close_hold_gives_slack_to_are_known` (`let s = format!("{v:.1}");` should not be known).
7. Each of the three skip checks off on its own (a folder entry passes, code after the stop passes, another `#[cfg(` spelling passes): `23 passed; 1 failed` each time, `the_scan_fails_where_it_would_skip_engine_code`.

The review of this package found three more; each fix taken out with the editor and put back the same way:

8. A space as the fill character (`{: >8.2}`) dropped the format silently: `test result: FAILED. 23 passed; 1 failed`, `a_precision_the_scan_cannot_read_is_reported_not_dropped` (places `[3, 3, 3, 2, 4294967295]` against `[3, 3, 3, 2, 2, 1]`: `{: >8.2}` gone, `{:*^9.1}` unreadable).
9. A placeholder split right after its brace or inside its name (`"t {\` then `:.2} s"`) was not seen: `23 passed; 1 failed`, the same test, at `let j = format!("t {\` (0 formats found, 1 wanted).
10. The message for two TPWrite whole numbers too far apart said "more than one unit of their last digit" also for `2` against `3`, which differ by exactly one: `23 passed; 1 failed`, `a_tpwrite_number_at_a_rounding_edge_agrees`.

After the first seven mutation runs, `cargo clean -p fuzzkit -p virtual-controller` (debug and release) was run before the runs below, so no mutated build could be reused. After the last three, every mutated file was put back before the runs after the review fixes (cargo builds a changed file again), and `golden_rules.rs` was changed once more (`run % 2 == 0` to `run.is_multiple_of(2)`, for clippy; the same rule) after the mutation runs and before those runs.

Nothing moved, on the development PC (the machine that wrote the files), nothing blessed (`OPENSTATION_BLESS` never set; `git status` shows no golden file changed):

- Exact hold: `OPENSTATION_GOLDEN_EXACT=1 cargo test -p fuzzkit -p virtual-controller -p kine`: every suite ok, among them `test result: ok. 54 passed; 0 failed` (fuzzkit unit), `test result: ok. 155 passed; 0 failed` (virtual controller unit tests, `exec.rs` golden runs), `test result: ok. 24 passed; 0 failed` (`golden_rules`), `test result: ok. 175 passed; 0 failed` (kine unit).
- Close hold, optimized build: `cargo test --release -p virtual-controller -p kine` with `OPENSTATION_GOLDEN_DEVIATIONS` set to a scratch file: 17 suites `ok`, none failed. The 215 deviation lines are identical as sets before and after (94 of them `same`). The widest line:
  - before: `2.521e-2	exec/a_move_near_the_shoulder_singularity_logs_its_note#1	cycle_time_s: 2.62236353	2.622363537803407	2.622480070367187`
  - after: `2.521e-2	exec/a_move_near_the_shoulder_singularity_logs_its_note#1	cycle_time_s: 2.62236353	2.622363537803407	2.622480070367187`
- After the review fixes, both runs again: exact hold `OPENSTATION_GOLDEN_EXACT=1 cargo test -p fuzzkit -p virtual-controller -p kine` every suite ok (`54 passed`, `155 passed`, `24 passed`, `175 passed` among them); release close hold with a fresh deviations file, 215 lines, the same set as the run just before the review fixes, the widest line unchanged: `2.521e-2	exec/a_move_near_the_shoulder_singularity_logs_its_note#1	cycle_time_s: 2.62236353	2.622363537803407	2.622480070367187`.

Lints: `cargo clippy -p fuzzkit -p virtual-controller --all-targets -- -D warnings` clean; `cargo fmt --all --check` clean.

Stubbed: nothing.

[UNVERIFIED]: Linux and macOS (CI at integration). No golden file holds a TPWrite number at a rounding edge or a whole number against one with a point today, so the new slack changes no comparison of today's files on any system (the release run above shows that for this PC).

How to run: `cargo test -p virtual-controller --test golden_rules` (the scan and the rules of the holds); `OPENSTATION_GOLDEN_EXACT=1 cargo test -p virtual-controller` on the machine that wrote the files; `cargo test --release -p virtual-controller` for the close hold.

## Boxes

None.

## Roadmap rows

None.
