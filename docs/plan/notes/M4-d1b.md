# M4-d1b — north-star files, builders, expectations checker, sim.expect

Package of docs/plan/northstar.md (sections 1, 5, 6 and 8; work package M4-d1b). Base commit `a87b8f9` (M4-d1a on main).

## Changelog

### Added
- The north-star demo PlasmaCut-01 as files under `e2e/northstar/plasmacut-01/`: the program `PlasmaCut01.mod`, the station `station.ostation` (and `bare.ostation`, the same without program, tool or work object), the hand-written expectations `expected.json` and the headless script `run.oscmd`. The PickAndPlace-01 program `e2e/northstar/pickandplace-01/PickPlace01.mod` (its station follows with M4-d3). Everything in them is synthetic (`e2e/northstar/README.md`).
- `sim.expect path=<expected.json>`: checks the last run (a station's or an opened backup's) against an expectations file: the build for a RobotWare, the error (none, or one holding a text), the final pose on a target in its written configuration, the complete I/O trace in order with each change's source, the delays of scripted inputs, the cycle time's bounds, texts of the execution log in order / never / exactly n times, cuts lying on CAD hole edges (tool centre point from the joints), pierce targets on CAD hole centres bit for bit. It fails with every finding, one per line, so a script stops there; without a run it says to simulate first. An AI client is asked before it reads the file.
- `openstation-app --script e2e/northstar/plasmacut-01/run.oscmd` (from the repository root) runs PlasmaCut-01 headless and checks it; exit code 0 when every expectation holds.

## User guide

Section on the engine commands (after `simulate`), new entry:

> **`sim.expect path=<file>`** checks the last run against an expectations file and fails with every finding, one per line (so a script stops there). Run `simulate` first. The file is JSON with `"format": "openstation-expect"` and `"version": 1`; every other key is a check and is optional, and a key the format does not know is refused (a misspelt key never switches a check off):
> - `"robotware": "6.10.01"`: the program builds for this RobotWare with no diagnostic at all.
> - `"error": null`: the run ends without an error; `"error": "ERR_WAIT_MAXTIME"`: it ends with an error whose message holds the text.
> - `"final": {"at_target": "pH4App", "tol_mm": 0.001, "tol_deg": 0.001}`: the tool's centre point ends on that station target, in the configuration the target is written with.
> - `"io": [["doTorchOn", 1, "program"], ["diArcOk", 1, "rule"], ...]`: the complete list of signal changes in order (source `program`, `rule`, `answer`, `delayed`, `pulse` or `by hand`); `"rule_delays": true`: every change a scripted input made came its delay after a change that set it off (any earlier change of the watched signal to the awaited value, not only the latest); `false` checks nothing.
> - `"cycle": {"lower_bound_s": 14.0, "nominal_s": 15.8, "tol_rel": 0.02}`: the cycle time is at least the bound and within 2 % (or `tol_rel`) of the nominal time; either may be left out.
> - `"log": {"must_contain_in_order": [...], "must_not_contain": [...], "exactly": [["text", n]]}`: texts of the execution log in this order, texts it never holds, texts on exactly n lines.
> - `"rims": [{"part", "near_target", "moves", "start_target", "radius_mm", "tol_mm", "min_sweep_deg"}]`: a cut around a hole lies on the part's hole edge (station runs).
> - `"pierce": [{"target", "part"}]`: the target stands exactly on the centre of the part's hole edge, tool axis down.
>
> A check whose data the run does not have (a cut on an opened backup's run, a part that is not there) is a finding, never a pass. `e2e/northstar/plasmacut-01/expected.json` is a complete example.

Section on samples or examples (or after the scripting section), new paragraph:

> **The north-star demo.** `e2e/northstar/plasmacut-01/` holds the PlasmaCut-01 demo: open `station.ostation` to see it (a plate with four holes on a table, a torch, a program that runs as written with its I/O and error handler), or run `openstation-app --script e2e/northstar/plasmacut-01/run.oscmd` from the repository folder to run it without a window and check it with `sim.expect`. File > Open sample is a later package.

## Decisions and assumptions

Entries for docs/decisions.md:

**The north-star demos as files, and the expectations of a run (package M4-d1b), 2026-12-24.** North-star brief sections 1, 5, 6 and 8.

1. *Files and builders.* `e2e/northstar/plasmacut-01/{PlasmaCut01.mod, station.ostation, bare.ostation, expected.json, run.oscmd}`, `e2e/northstar/pickandplace-01/PickPlace01.mod`, `e2e/northstar/README.md`. `samples::plasmacut_01()` / `plasmacut_01_bare()` build the stations through `api::run` on a fresh `AppAutomation` with the commands a user types: `station.new name=PlasmaCut-01 table=false robot=irb4600-40-2.55 robotware=6.10.01`, `robot.joints deg=0,0,0,0,30,0`, `shape kind=box size=800,600,700 at=1200,-400,0`, `rename` to `CutTable`, `import` of the committed `e2e/samples/plasma-plate.step`, `rename` to `PlasmaPlate`, `place objects=PlasmaPlate at=1450,-100,700 frame=world`, `io.signal.add` (`doTorchOn` do, `diArcOk` di), two `io.react` (doTorchOn 1 → diArcOk 1 after 0.3 s; doTorchOn 0 → diArcOk 0 after 0.05 s); the full station adds `rapid.write text=<PlasmaCut01.mod>` and `program.runs from=code`. The station files are written with `archive::save_text` (format version 7, from M4-d1a's `program.runs`), blessed once with `OPENSTATION_BLESS=1` on the development PC (Windows, debug build).
2. *Deviations from the brief, each the smallest that keeps its intent.* (a) The table comes from `shape`, which makes a part (not a fixture) with its low corner at `at`: `at=1200,-400,0` gives the brief's geometry (top at z = 700, corner at world (1200, -400)). (b) `import` reads a file: the builder writes the STEP text it carries (`include_str!` of the committed sample, so the same bytes) to a folder of its own under the system's temporary folder, imports it (the part is named after the file, `plasma-plate`), renames it to `PlasmaPlate` and removes the copy; no path reaches the station file. (c) `samples::plasmacut_01_built()` / `plasmacut_01_bare_built()` also return what each command said (`Built { state, said }`), for the test of Code to Station's report. (d) `cycle.lower_bound_s` is 14.0047, not the brief's 14.0048: the bound is 14.004778 s and a lower bound is rounded down. (e) `expected.json` has no `nominal_s`: it is written with the first verified run and its commit by M4-d2 (as the brief's M4-d2 says); the checker accepts a bound alone, a nominal time alone or both, and refuses `nominal_s` of 0. (f) The format has three keys the brief's schema does not show: `log.exactly` (`[text, n]`: exactly n lines hold the text, for check 8, "exactly one interrupt delivery line", in M4-d3), `note` (top level) and `cycle.measured_with` (words for the reader). A key the format does not know is refused, so a misspelt key cannot switch a check off. `error` is `null` (no error) or a text the error's message must hold. (g) The record-by-record comparison of a canonical log was to be added to `fuzzkit::golden`; this package has no golden log (the goldens are M4-d2's) and the lead's note for it says not to edit the helper, so it is left for M4-d2 with the lead's decision. (h) The tolerant comparison of a station file on another system (N10) allows 1e-4 mm on the numbers under a mesh's `positions` only, as the brief says (the mesh is a member of the file's top-level `meshes`); `triangles` and `outline` hold vertex indices and `circles` the CAD's exact circles, so they stay exact. The test feeds the comparison a mesh coordinate moved by 1e-6 mm (no difference) and by 1e-3 mm (a difference), and a moved triangle index (a difference). (i) Code to Station keeps the module's text but not its last line break; the test compares the text the station runs with the module without trailing white space. (j) One test more than the brief lists: `plasmacut_run_meets_its_expected_json` (open, simulate, `sim.expect` in-process; and the same file against a run without the arc's rules fails on the error, the final pose, the second I/O event and the first cut), so the checker is held to the committed run in CI from now on. (k) `i18n.rs` is not changed: `sim.expect` has no window text, and engine commands write their sentences inline, as every other command does.
3. *The checker* (`expect.rs`). `Expectations::from_json` / `load` / `only` / `checks`; `RunFacts` (neutral run facts: entry, error, final joints, I/O with source word and rule number, cycle time, canonical log text, motion = trajectory and timed instructions with their text); `RunFacts::from_app` from the last run (an opened backup's run has no motion facts: its instructions live in several modules); `check(facts, state, exp) -> Vec<Finding>`. The final check computes the tool's centre point as base ∘ `fk::flange_pose(joints)` ∘ tframe, compares position and the angle between orientations, and the configuration `ik::conf_data(final joints)` with the one the station writes for the target (`program::written_target_confs`; for a code-run station Code to Station has pinned the code's own where they differ). The hole of a target: among the part's exact circles in world, those within 1 mm of the target in world XY, the highest (the top rim). The rim check takes the trajectory samples inside each named move's timed mark (the mark whose instruction text starts with the move's words), computes the tool's centre point from the joints, and checks every sample's distance from the edge's radius and plane, a least-squares (Kasa) circle's centre and radius, the unwrapped sweep and the first and last sample against the start target, each within the stated tolerance. The pierce check compares the target's world translation with the hole's centre as `[f64; 3]`, exactly (whole millimetres, no math-library call), and the tool's Z against world -Z within 1e-12.
4. *`sim.expect path=`* (`CmdKind::File`, `edits: false`): no run → "there is no run to check: simulate first …" (before the file is read); a file that cannot be read or used is named with the reason; a file with no check is refused; a run that meets it says which checks ran; otherwise the command fails with "the run of main does not meet <file>: n finding(s)" and one finding per line ("what: expected …, got …").

`// ASSUMPTION:` entries added (the brief's N1-N10; the integrator gives them numbers):

- **A-NS1** (N1): the PlasmaCut-01 cell's arc-on 0.3 s and arc-off 0.05 s are invented simulation timings (`samples.rs`).
- **A-NS2** (N2): the tool data of `tTorch` (400 mm, 4 kg, centre of gravity at 180 mm) and `tGripper` (120 mm, 0.8 kg) are plausible invented values; only the structure of `tooldata` is the manual's (`samples.rs`).
- **A-NS3** (N3): no kerf compensation; the torch cuts on the CAD edge (`samples.rs`).
- **A-NS4** (N5): the cycle-time tolerance of 2 % is the project's choice (`expect.rs`, `DEFAULT_CYCLE_TOL_REL`).
- **A-NS5** (N10): another system's sine and cosine move a mesh coordinate of the plate by far less than 1e-4 mm (`tests/northstar.rs`, `MESH_TOL_MM`). Settled by the first CI run on Linux and macOS: the test passes with the note "mesh rounding differs on this platform" when only mesh coordinates (`positions`) differ, within 1e-4 mm, and fails on any other difference.
- N4 (PickAndPlace-01's reach on the IRB 1200), N7 (override mid-run), N8 (real-time pacing) and N9 (which IRB 1200) belong to M4-d3 and M4-e and are not used here; N6 is settled (Fact 14, asserted by `northstar_builders_report_what_code_to_station_took`).

RAPID used: only what the brief's drafts use (Facts 9, 12): the two modules are the brief's text, PlasmaCut01's 24 robtargets written out in the brief's order and values, both checked clean for RobotWare 6.10.01 by the RW6 catalog the checker uses (`northstar_programs_check_clean_for_6_10_01`). PlasmaCut01's configurations (`[-1, 0, 1, 0]` for holes 1 to 3, `[0, 0, 2, 0]` for hole 4) equal OpenStation's own reach walk of the station (`plasmacut_confs_equal_the_reach_check_walk`: nothing pinned by Code to Station, the generated text writes the same 24 configurations, the reach check is clean). PickPlace01's `[0, 0, 0, 0]` are placeholders until M4-d3 takes them from its station's walk.

## Progress

Done: everything in the package's list. `crates/openstation-app/src/samples.rs` (new: the builders, the two module texts), `crates/openstation-app/src/expect.rs` (new: the format, the facts, the checks, the command's core), `api/commands.rs` (`sim.expect`, one block at the end of the list and its handler), `lib.rs` (two module lines in a block of their own, two doc lines), `api.rs` (one test at the end of its tests), `agent.rs` (`sim.expect` in its tests' list of File commands), `tests/northstar.rs` (new), the files under `e2e/northstar/`, `e2e/scenarios/SC-M4-01-north-star-headless.md`.

Tests added: `expect::tests::{every_check_reports_a_finding, rule_delays_pair_each_change_with_its_cause, rule_delays_false_is_no_check, io_order_extra_and_missing_events, tcp_edge_fit_detects_a_wrong_radius, tcp_edge_fit_detects_a_wrong_centre, cycle_time_bounds, missing_part_is_a_finding, absent_keys_skip_their_checks, present_key_without_data_is_a_finding, the_file_is_read_strictly, the_log_check_finds_order_absence_and_counts}`, `api::tests::sim_expect_without_a_run_fails`, and in `tests/northstar.rs`: `northstar_station_files_match_their_builders`, `northstar_builders_report_what_code_to_station_took`, `northstar_programs_check_clean_for_6_10_01`, `plasmacut_pierce_targets_are_cad_hole_centres_bit_for_bit`, `plasmacut_confs_equal_the_reach_check_walk`, `plasmacut_run_meets_its_expected_json`.

Shown to fail: with the per-sample radius check made 100 times looser, `tcp_edge_fit_detects_a_wrong_radius` failed; with `pH4App`'s configuration in `PlasmaCut01.mod` changed from `[0, 0, 2, 0]` to `[0, 0, 1, 0]`, `plasmacut_confs_equal_the_reach_check_walk` and `northstar_station_files_match_their_builders` failed ("test result: FAILED. 4 passed; 2 failed"). Both put back. Each check of `expect.rs` has data that breaks it in `every_check_reports_a_finding`; a scripted input at the wrong delay is a finding in `rule_delays_pair_each_change_with_its_cause`. After the review: with the mesh test of the station-file comparison put back to the first version's `place.starts_with("meshes[")` (which never matched, so the N10 fallback never ran), `northstar_station_files_match_their_builders` failed with `Some(".meshes[0].positions[0]: 0.0 against 1e-6")`; put back.

The committed run meets every check today: `simulate` printed `ran main: 15.8 s of robot time; no collision in 738 positions (0.01 s)` and its canonical log ends `15.770688 107 end main PlasmaCut01:32:5 program ended: cycle time 15.771 s`; `sim.expect` printed `the run of main meets e2e/northstar/plasmacut-01/expected.json: robotware, error, final, io, rule_delays, cycle, log, rims, pierce (9 check(s))`.

Station files: blessed once on the development PC (Windows, debug build), `station.ostation` 55 421 bytes, `bare.ostation` 35 582 bytes; no path, name or machine detail in them (scanned). [UNVERIFIED]: their bytes on Linux and macOS (N10): the first CI run settles it; the test passes there either byte for byte or with the printed mesh-rounding note, and any other difference fails.

Window: nothing is painted and no window path runs a command's parts itself; `sim.expect` runs through `api::run` from the Command line like every command, so lead note L36's order test and the window test of `tests/diagnostics.rs` do not apply. No screenshot is needed.

Golden files: none added or blessed (the north-star goldens are M4-d2's). The virtual controller is not changed.

How to run (verified in this lane, debug program, from the repository root):

```
openstation-app --exec "open path=e2e/northstar/plasmacut-01/station.ostation; simulate log=<scratch>/pc.log report=<scratch>/pc.json; sim.expect path=e2e/northstar/plasmacut-01/expected.json"
```

printed the two lines quoted above and exit code 0 (`run.oscmd` is the same with its outputs under `target/northstar/`). Tests: `cargo test -p openstation-app --test northstar`.

Result lines (this lane, Windows, debug, `OPENSTATION_GOLDEN_EXACT=1`, `cargo test -p openstation-app`; the run after the review's fixes gave the same counts on every line but `src\lib.rs`, 644 with the two new tests; the other lines' durations are the first run's):

```
unittests src\lib.rs          test result: ok. 644 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.17s
unittests src\main.rs         test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tests\api_engine.rs           test result: ok. 49 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.95s
tests\assistant_chat.rs       test result: ok. 43 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.99s
tests\batch_rename.rs         test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.60s
tests\collision.rs            test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.35s
tests\controller_services.rs  test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.92s
tests\crash_hook.rs           test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.35s
tests\delete_paste_plate.rs   test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.86s
tests\diagnostics.rs          test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.35s
tests\e2e_scenarios.rs        test result: ok. 49 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.62s
tests\headless_view.rs        test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.14s
tests\licence_rule.rs         test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.89s
tests\lines_measure.rs        test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
tests\local_api_stop.rs       test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.78s
tests\m4_signals.rs           test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.69s
tests\malformed_files.rs      test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.14s
tests\mcp_station.rs          test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.20s
tests\multi_rename_pattern.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
tests\network_off.rs          test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.28s
tests\network_sites.rs        test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.08s
tests\northstar.rs            test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s
tests\script_output.rs        test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.38s
tests\source_mode.rs          test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 18.88s
tests\system_https.rs         test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.98s
tests\ui_headless.rs          test result: ok. 52 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 33.70s
tests\windows_imports.rs      test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s
Doc-tests openstation_app     test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s
```

The first full run found the two tests of `agent.rs` that hold the list of File commands (`the_file_commands_are_the_ones_that_always_ask`, `tools_are_described_as_before_commands_declared_a_kind`): `sim.expect` is added to that list (`FILE_COMMANDS`, a test constant), and the run above is after that change. No other crate is changed.

`cargo clippy -p openstation-app --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: no warning; `cargo fmt --all --check`: clean.

## Boxes

None. The M4 box "The north-star demo runs headless in CI, asserting final joint state, complete I/O trace, and cycle time within tolerance." needs M4-d2 (golden log, nominal cycle time, the repeat after fresh opens and in a separate process, the variants), M4-d3 (PickAndPlace-01) and a CI run's output.

## Roadmap rows

Feature-to-scenario table: "North-star demos as files (PlasmaCut-01 station, program, expectations, script; PickAndPlace-01 program); `sim.expect` | SC-M4-01 (`tests/northstar.rs`; first part, M4-d1b; the complete headless run M4-d2, PickAndPlace-01 M4-d3)".
