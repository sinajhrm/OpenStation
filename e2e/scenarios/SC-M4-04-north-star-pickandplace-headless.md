# SC-M4-04 — PickAndPlace-01 runs headless: timeout, RETRY and an interrupt's TRAP

**Milestone:** M4 (acceptance: "The north-star demo ([../../docs/north-star.md](../../docs/north-star.md)) runs headless in CI, asserting final joint state, complete I/O trace, and cycle time within tolerance."; together with SC-M4-01, which runs PlasmaCut-01)
**Automation:** `crates/openstation-app/tests/northstar.rs` (package M4-d3):
- `sc_m4_04_pickandplace_runs_headless_with_every_assertion` (checks 1 to 5 and 8 of the north-star brief, the golden log and report, the repeats);
- `pickandplace_io_order_is_the_same_at_25_50_75_100_percent`;
- `northstar_pickandplace_station_files_match_their_builders`, `pickandplace_confs_equal_the_reach_check_walk`;
- the checker itself: the unit tests `expect::tests::*` in `crates/openstation-app/src/`.
**Tags:** M4 north-star headless trap retry

## User goal
Open the second north-star demo, a pick and place on a small robot, run it without a window (in a test, or `openstation-app --script e2e/northstar/pickandplace-01/run.oscmd` from the repository root) and have its program's error path and its interrupt checked along with the pose, the I/O trace and the cycle time, with exit code 0 only when every expectation holds.

## Scenario
```
SCENARIO SC-M4-04: PickAndPlace-01 runs headless and meets its expectations
  GIVEN  e2e/northstar/pickandplace-01/station.ostation (IRB 1200-7/0.7 of the
         catalogue of verified robots at the world origin, RobotWare 6.10.01,
         start joints 0, 0, 0, 0, 30, 0 deg, a bench with a pick nest and a
         place nest, a photo-eye drawn beside the pick nest, the program
         PickPlace01.mod run as written with the gripper tGripper and the work
         objects wobjPick and wobjPlace, signals doGripper, doFeedReq and
         diPartPresent, scripted inputs: the part comes 1.5 s after doFeedReq
         becomes 1, leaves the beam 0.4 s after doGripper becomes 1, and a
         stray object crosses the beam 0.8 s to 0.9 s after it)
  WHEN   it is opened and simulate runs headless (in a test, and as
         openstation-app --script e2e/northstar/pickandplace-01/run.oscmd,
         which ends with sim.expect path=e2e/northstar/pickandplace-01/expected.json)
  THEN   the reach check reaches all six moves as planned; the program builds
         clean for 6.10.01; the first WaitDI times out once with
         ERR_WAIT_MAXTIME, the handler writes "No part yet, waiting again,
         try 1", one RETRY runs the WaitDI again and the part comes 0.5 s
         into it; the gripper closes; trSensor is delivered twice and exactly
         one delivery writes "Unexpected sensor signal, count 1", in the TRAP,
         during the transfer (after the lift to pPickApp has begun, before
         the MoveL to pPlace, while the robot moves on its MoveJ to
         pPlaceApp), at the time the stray object crosses the beam; the run
         ends without an error; the 9 I/O events come in order with exact
         delays (doGripper 0, doFeedReq 1, diPartPresent 1 by a rule 1.5 s
         later, doFeedReq 0, doGripper 1, diPartPresent 0, 1 and 0 by rules
         0.4, 0.8 and 0.9 s after the grip, doGripper 0); the tool's centre
         point ends on pPlaceApp within 0.001 mm and 0.001 deg in the
         configuration [0, 0, 2, 0] it is written with; the cycle time is at
         least 3.7 s and within 2 % of the nominal 4.704044 s; the log and the
         report equal their golden files; two runs after fresh opens, and the
         separate process, give the same log and report byte for byte
  TAGS:  M4 north-star headless trap retry

SCENARIO SC-M4-04 (speed): the I/O order does not depend on the speed
  GIVEN  the same station
  WHEN   it is opened and simulated at 100, 75, 50 and 25 % speed
  THEN   at every speed the build, the end on pPlaceApp, the 9 I/O events in
         order with their rules' delays and the log's texts and counts hold;
         every move and the cycle take longer the lower the speed; the stray
         object always crosses the beam during the transfer
  TAGS:  M4 north-star headless override
```

## Status of each part
- **Built (M4-d3).** The station and the bare station are what `samples::pickandplace_01()` and `pickandplace_01_bare()` save, through the engine commands a user types; two builds save the same bytes. The program's configurations are the reach walk's. The golden log and report were blessed on the development PC in a debug build; `expected.json` holds the nominal cycle time with the commit it was measured on.
- **In CI:** every test above runs in the `check` job on Windows, Linux and macOS; none skips. The station file holds the photo-eye's tessellated cylinder; on a system whose sine and cosine round differently the test passes with a printed note when only mesh coordinates differ (within 1e-4 mm). The golden log and report are held character for character on the machine that wrote them and within 0.002 plus 0.1 % of each number elsewhere (`fuzzkit::golden`); the final joints are within 1e-9 rad of the golden report's on every system. Until a CI run's output is quoted, the other two systems are [UNVERIFIED].

## What this scenario proves, and what it does not
- It proves the headless path for a program with an error handler, RETRY and an interrupt with a TRAP delivered during a move, on the IRB 1200 of the catalogue: open, run, check against hand-written expectations, with every check able to fail.
- The cell's behaviour is invented: the feeder's 1.5 s, the photo-eye's 0.4 s, the stray object's 0.8 s to 0.9 s, the tool data and the layout are simulation choices (docs/decisions.md, packages M4-d1b and M4-d3), not a measured cell.
- It does not check the window (M4-e1, SC-M4-05), the mock RWS server (M6-c2, SC-M6-03) or a backup round trip (M7-a6, SC-M7-19).
