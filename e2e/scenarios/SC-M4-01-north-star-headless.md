# SC-M4-01 — The north-star demos run headless and meet their expectations

**Milestone:** M4 (acceptance: "The north-star demo ([../../docs/north-star.md](../../docs/north-star.md)) runs headless in CI, asserting final joint state, complete I/O trace, and cycle time within tolerance.")
**Automation:** `crates/openstation-app/tests/northstar.rs`:
- `northstar_station_files_match_their_builders`, `northstar_builders_report_what_code_to_station_took`, `northstar_programs_check_clean_for_6_10_01`, `plasmacut_pierce_targets_are_cad_hole_centres_bit_for_bit`, `plasmacut_confs_equal_the_reach_check_walk`, `plasmacut_run_meets_its_expected_json` (package M4-d1b);
- `sc_m4_01_plasmacut_runs_headless_with_every_assertion`, `northstar_cli_log_equals_in_process_log`, `sc_m4_01_plasmacut_arc_retry_variant`, `sc_m4_01_plasmacut_arc_fails_variant`, `northstar_variant_station_files_match_their_builders` (package M4-d2);
- the checker itself: the unit tests `expect::tests::*` and `api::tests::sim_expect_without_a_run_fails` in `crates/openstation-app/src/`.
- PickAndPlace-01, the second demo: scenario SC-M4-04 (`e2e/scenarios/SC-M4-04-north-star-pickandplace-headless.md`, package M4-d3).
**Tags:** M4 north-star headless

## User goal
Open the demo station, run it without a window (in a test, or `openstation-app --script e2e/northstar/plasmacut-01/run.oscmd` from the repository root) and have every expectation of the north-star demo checked, with exit code 0 only when all of them hold.

## Scenario
```
SCENARIO SC-M4-01: PlasmaCut-01 runs headless and meets its expectations
  GIVEN  e2e/northstar/plasmacut-01/station.ostation (IRB 4600-40/2.55 at the
         world origin, RobotWare 6.10.01, start joints 0, 0, 0, 0, 30, 0 deg,
         cutting table, the STEP plate PlasmaPlate with four 30 mm holes, the
         program PlasmaCut01.mod run as written, signals doTorchOn and diArcOk,
         scripted inputs: the arc answers 0.3 s after doTorchOn becomes 1 and
         drops 0.05 s after it becomes 0)
  WHEN   it is opened and simulate runs headless (in a test, and as
         openstation-app --script e2e/northstar/plasmacut-01/run.oscmd, which
         ends with sim.expect path=e2e/northstar/plasmacut-01/expected.json)
  THEN   the program builds clean for 6.10.01; the run ends without an error;
         the 16 I/O events come in order (per hole: doTorchOn 1 by the program,
         diArcOk 1 by a rule 0.3 s later, doTorchOn 0, diArcOk 0 0.05 s later);
         the tool's centre point ends on pH4App within 0.001 mm and 0.001 deg in
         the configuration [0, 0, 2, 0] it is written with; the cycle time is at
         least 14.0047 s and within 2 % of the nominal 15.770688 s; the log
         holds the four cuts in order, a start, 24 moves with their durations,
         every signal change with its source, the end of every wait, the end
         with the cycle time, and no error line; each cut's tool centre point,
         computed from the joints, lies on its CAD hole edge within 0.01 mm (a
         fitted circle at the hole's centre and radius, a sweep of at least
         359.9 deg, starting and ending on the lead-in target); each pierce
         target equals its CAD hole centre bit for bit, tool axis straight
         down; the log and the report equal their golden files; two runs after
         fresh opens, and the separate process, give the same log and report
         byte for byte
  TAGS:  M4 north-star headless

SCENARIO SC-M4-01 (variant arc-retry): the arc answers late once
  GIVEN  e2e/northstar/plasmacut-01/variants/arc-retry.ostation (the station
         above; the arc answers strikes 1, 2 and from 4 on)
  WHEN   it is opened and simulate runs headless, then sim.expect with
         variants/arc-retry.expected.json (variants/arc-retry.oscmd)
  THEN   hole 3's wait times out with ERR_WAIT_MAXTIME, TorchOn's handler
         switches the torch off, strikes again 0.5 s later, RETRY runs the
         WaitDI again and the arc answers 0.3 s later; 18 I/O events; the run
         ends without an error on pH4App; the moves are the nominal run's and
         the robot stands still in the handler, so the cycle is the nominal
         one plus 2.5 s (within 1e-6 s)
  TAGS:  M4 north-star headless retry

SCENARIO SC-M4-01 (variant arc-fails): the arc never answers on hole 3
  GIVEN  e2e/northstar/plasmacut-01/variants/arc-fails.ostation (the arc
         answers strikes 1 and 2 only)
  WHEN   openstation-app --script e2e/northstar/plasmacut-01/variants/arc-fails.oscmd
         (simulate allow_failure=true, then sim.expect)
  THEN   hole 3 times out, RETRY once, times out again, the code-less RAISE
         stops the run with ERR_WAIT_MAXTIME; the I/O trace ends with
         doTorchOn 0; no cut of hole 3 and nothing of hole 4 ran; the script
         exits 0 because sim.expect expected that error
  TAGS:  M4 north-star headless error
```

## Status of each part
- **PlasmaCut-01, files and checks: built (M4-d1b).** The station files are what `samples::plasmacut_01()` and `plasmacut_01_bare()` save, through the engine commands a user types; `sim.expect` checks every key above.
- **PlasmaCut-01 complete: built (M4-d2).** The golden log and report (blessed on the development PC in a debug build), the nominal cycle time in `expected.json` (with the commit it was measured on), two runs after fresh opens byte for byte, the separate process (`--script` on a copy of `run.oscmd`) byte for byte, the variants `arc-retry` and `arc-fails` with their station files, scripts and expectations.
- **PickAndPlace-01: built (M4-d3), scenario SC-M4-04.** Its station, configurations from the reach walk, expectations, golden log and report and headless run; `PickPlace01.mod` checks clean for 6.10.01 on the IRB 1200 station and Code to Station takes 3 paths, 6 moves, 4 targets and 2 work objects from it.
- **In CI:** every test above runs in the `check` job on Windows, Linux and macOS; none skips on any of them (the separate process is the program Cargo builds for the tests). The station files hold the plate's tessellated mesh; on a system whose sine and cosine round differently the test passes with a printed note when only mesh coordinates differ (within 1e-4 mm). The golden log and report are held character for character on the machine that wrote them and within 0.002 plus 0.1 % of each number elsewhere (`fuzzkit::golden`); the final joints are within 1e-9 rad of the golden report's on every system. Until a CI run's output is quoted, the other two systems are [UNVERIFIED].

## What this scenario proves, and what it does not
- It proves the headless path a user or a script takes: open a station file, run it, check the run against hand-written expectations, with every check able to fail (each has a unit test with data that breaks it), and that a program's error path (timeout, handler, RETRY, RAISE) runs as written and is checked the same way.
- The cell's behaviour is invented: the arc's 0.3 s and 0.05 s, the tool data and the layout are simulation choices (docs/decisions.md, packages M4-d1b and M4-d2), not a measured cell. The torch cuts on the CAD edge with no kerf offset, so "on the hole edge" is literal.
- It does not check the window (M4-e1), the mock RWS server (M6-c2, SC-M6-03) or a backup round trip (M7-a6, SC-M7-19).
