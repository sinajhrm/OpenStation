# The north-star demos as files

The two demos of [docs/north-star.md](../../docs/north-star.md), as stations, programs and hand-written expectations that tests and scripts run headless.

**Everything here is synthetic.** Every name, signal, dimension, tool value and timing is invented for the project; nothing comes from a real cell. The cells' behaviour in particular is a simulation convention: in PlasmaCut-01 the arc answers 0.3 s after `doTorchOn` becomes 1 and drops 0.05 s after it becomes 0; in PickAndPlace-01 the feeder brings a part 1.5 s after `doFeedReq` becomes 1, the photo-eye `diPartPresent` loses it 0.4 s after the gripper closes, and a stray object crosses the beam 0.8 s to 0.9 s after the grip. The tool data (`tTorch`: 400 mm long, 4 kg; `tGripper`: 120 mm, 0.8 kg) are plausible, not measured. The torch cuts on the CAD edge with no kerf offset, so "on the hole edge" is literal. The robots are from OpenStation's catalogue of verified robots (IRB 4600-40/2.55 and IRB 1200-7/0.7); no robot figure is invented here.

## What is here

```
plasmacut-01/PlasmaCut01.mod    the program, written by hand (the authoritative text)
plasmacut-01/station.ostation   the station, written by samples::plasmacut_01()
plasmacut-01/bare.ostation      the same without program, tool or work object (samples::plasmacut_01_bare())
plasmacut-01/expected.json      what a run must show, written by hand, never blessed
plasmacut-01/run.oscmd          the headless run as a script
plasmacut-01/golden/run.log     the run's canonical execution log, blessed
plasmacut-01/golden/report.json the run's report (cycle time, final joints, I/O trace, error), blessed
plasmacut-01/variants/arc-retry.{ostation,oscmd,expected.json}  failure injection: hole 3's arc answers late once
plasmacut-01/variants/arc-fails.{ostation,oscmd,expected.json}  failure injection: hole 3's arc never answers
pickandplace-01/PickPlace01.mod    the program, written by hand (the authoritative text)
pickandplace-01/station.ostation   the station, written by samples::pickandplace_01()
pickandplace-01/bare.ostation      the same without program or work objects, with New station's default tool (samples::pickandplace_01_bare())
pickandplace-01/expected.json      what a run must show, written by hand, never blessed
pickandplace-01/run.oscmd          the headless run as a script
pickandplace-01/golden/run.log     the run's canonical execution log, blessed
pickandplace-01/golden/report.json the run's report, blessed
```

The stations are built by `crates/openstation-app/src/samples.rs` through the engine commands a user types (`station.new`, `robot.joints`, `shape`, `rename`, `import`, `place`, `io.signal.add`, `io.react`, `rapid.write`, `program.runs from=code`). The tests `northstar_station_files_match_their_builders`, `northstar_variant_station_files_match_their_builders` and `northstar_pickandplace_station_files_match_their_builders` (`crates/openstation-app/tests/northstar.rs`) keep the committed files equal to what the builders save; the last also builds PickAndPlace-01 twice and checks that both builds save the same bytes.

## The two failure variants

Each variant is the complete station with other scripted inputs for the arc (`samples::plasmacut_01_variant`); everything else is the nominal station's. The k-th time `doTorchOn` becomes 1 is the k-th strike: holes 1, 2 and 3 strike first, second and third; a strike again from `TorchOn`'s error handler comes next.

- **`arc-retry`**: the arc answers strikes 1, 2 and from 4 on (`io.react ... nth=1`, `nth=2`, `from=4`). Hole 3's strike gets no arc: the `WaitDI` times out after 2 s with `ERR_WAIT_MAXTIME`, the handler switches the torch off, waits 0.5 s, strikes again (strike 4) and `RETRY` runs the `WaitDI` again, which the arc answers 0.3 s later. Hole 4 is strike 5. 18 I/O events; the robot stands still in the handler, so the cycle is the nominal one plus 2.0 s + 0.5 s.
- **`arc-fails`**: the arc answers strikes 1 and 2 only (`nth=1`, `nth=2`). Hole 3 times out, the handler strikes again, `RETRY`, times out again, and its code-less `RAISE` reaches `Hole3` and `main`, which have no handler: the run stops with `ERR_WAIT_MAXTIME`. The last I/O event is the handler's `Reset doTorchOn`. The script runs `simulate allow_failure=true`, so it goes on to `sim.expect`, which checks that error.

In both, the arc still drops 0.05 s after the torch is switched off; a `Reset` while `diArcOk` is already 0 changes nothing and records nothing.

## Run it

From the repository root:

```
openstation-app --script e2e/northstar/plasmacut-01/run.oscmd
```

It opens the station, runs it (the log and a JSON report go to `target/northstar/`) and checks the run with `sim.expect`. Exit code 0: every expectation holds; otherwise every finding is printed, one per line. The variants run the same way: `variants/arc-retry.oscmd` and `variants/arc-fails.oscmd`, and so does the second demo: `openstation-app --script e2e/northstar/pickandplace-01/run.oscmd`. The same in the tests: `cargo test -p openstation-app --test northstar`.

## Write the station files and the golden files again

Only for an intended change, with a note in the commit, one test at a time:

```
OPENSTATION_BLESS=1 cargo test -p openstation-app --test northstar -- --exact northstar_station_files_match_their_builders
OPENSTATION_BLESS=1 cargo test -p openstation-app --test northstar -- --exact northstar_variant_station_files_match_their_builders
OPENSTATION_BLESS=1 cargo test -p openstation-app --test northstar -- --exact sc_m4_01_plasmacut_runs_headless_with_every_assertion
OPENSTATION_BLESS=1 cargo test -p openstation-app --test northstar -- --exact northstar_pickandplace_station_files_match_their_builders
OPENSTATION_BLESS=1 cargo test -p openstation-app --test northstar -- --exact sc_m4_04_pickandplace_runs_headless_with_every_assertion
```

The station files hold tessellated meshes (PlasmaCut-01's plate, PickAndPlace-01's photo-eye cylinder), whose coordinates come from the platform's sine and cosine. On another system the test passes with a printed note when only mesh coordinates differ, within 1e-4 mm; everything else (circles, poses, targets, code, signals) must be equal byte for byte.

The golden log and report (`golden/`) follow the rule of every golden run in the workspace (`crates/fuzzkit/src/golden.rs`): character for character on the machine that wrote them, in a debug build; on every other machine and build, text and whole numbers as they are and other numbers within 0.002 plus 0.1 % (a time in the log, a joint or a time in the report). They are blessed only on the machine that wrote them, in a debug build. The golden report leaves out the log's hash, which cannot be held closely; it holds every number with its point or exponent. Two runs compared in one test (after two fresh opens, in this process and in a separate one) agree byte for byte on every system.

## The numbers of `plasmacut-01/expected.json`

- **Layout.** The robot stands at the world origin. The table's top is at z = 700, its corner at world (1200, -400). The work object `wobjTable` is on that corner; the plate's corner is at world (1450, -100, 700), which is (250, 300, 0) in `wobjTable`. The holes' centres are at (310, 355), (400, 350), (490, 355) and (400, 450) in `wobjTable`, on the plate's top face (z = 10), so every pierce target is a whole number of millimetres in world and equals its CAD hole centre exactly.
- **`io`.** Per hole: `doTorchOn` 1 (program), `diArcOk` 1 (rule, 0.3 s later), `doTorchOn` 0 (program), `diArcOk` 0 (rule, 0.05 s later); 16 events.
- **`final`.** The run ends on `pH4App`, the last hole's approach point, in the configuration the program writes for it, `[0, 0, 2, 0]`. The program's configurations are those of OpenStation's own reach walk of the station (`plasmacut_confs_equal_the_reach_check_walk`).
- **`cycle.lower_bound_s` = 14.0047 s**: the time the moves need at their programmed TCP speed, plus the waits, rounded down. Per hole: 60 mm down to the pierce point at v200 (0.3 s), the 15 mm lead-in at vCut, 40 mm/s (0.375 s), two half circles of radius 15 mm at vCut (2 x 15 pi / 40 = 2.3562 s), 60 mm back up at v500 (0.12 s): 3.15119 s; four holes 12.60478 s; the waits for the arc 4 x (0.3 + 0.05) = 1.4 s; together 14.004778 s. Joint moves count 0.
- **`cycle.nominal_s` = 15.770688 s**: the cycle time of the first verified run (package M4-d2, the engine of commit `e48f0ee`, in `measured_with`), to the microsecond the log prints. The run must stay within 2 % of it; a change of more than 2 % edits this file with a note in docs/decisions.md, never a bless.
- **The variants' cycle bounds.** `arc-retry`: the nominal bound plus the 2 s timeout and the 0.5 s re-strike delay, 16.504778 s, written 16.5047; nominal 18.270688 s (the nominal run plus 2.5 s). `arc-fails`: holes 1 and 2 (2 x 3.15119 s), the 60 mm down to hole 3's pierce point at v200 (0.3 s), the arc's waits of holes 1 and 2 (2 x 0.35 s) and hole 3's two timeouts with the re-strike delay between them (2 + 0.5 + 2 s): 11.802389 s, written 11.8023; the run stops at 13.156821 s.
- **`rims`.** Every sample of the two `MoveC` of a cut, its tool centre point computed from the joints, lies within 0.01 mm of the hole's top edge (radius 15 mm) and its plane; a least-squares circle through them has the hole's centre and radius within 0.01 mm; the cut sweeps at least 359.9 deg and starts and ends on the lead-in target. 0.01 mm is about five times what the planner's linear steps on the arc can leave (docs/decisions.md, package M4-d1b).

## The numbers of `pickandplace-01/expected.json`

- **Layout.** The IRB 1200-7/0.7 stands at the world origin, start joints 0, 0, 0, 0, 30, 0 degrees. The bench's top is at z = 100, its corner at world (250, -400). The pick nest and the place nest (100 x 100 x 20 mm) stand on it with their corners at world (350, -250) and (350, 200), their tops at z = 120, where the work objects `wobjPick` and `wobjPlace` are. The photo-eye (a cylinder, radius 10 mm, 40 mm high) stands on the bench beside the pick nest at (470, -200), drawn only. The gripper picks at world (400, -200, 120) and places at (410, 240, 120), 80 mm below the approach points; every target is within 500 mm of axis 1, and the reach check of the station reaches all six moves as planned. The program's configurations (`[-1, 0, 1, 0]` at the pick, `[0, 0, 2, 0]` at the place) are those of OpenStation's own reach walk of the station (`pickandplace_confs_equal_the_reach_check_walk`).
- **`io`.** 9 events: `doGripper` 0 (the program's `Reset doGripper` at the start, recorded although the gripper was already open: a program's write is always recorded), `doFeedReq` 1, `diPartPresent` 1 (rule, 1.5 s later), `doFeedReq` 0, `doGripper` 1 (the grip), `diPartPresent` 0 (rule, 0.4 s after the grip: the part leaves the beam), `diPartPresent` 1 and 0 (rules, 0.8 s and 0.9 s after the grip: the stray object), `doGripper` 0 (the release at the place).
- **The error path and the interrupt.** The wait for the part allows 1 s and the part comes 1.5 s after the request, so the first wait always times out once with `ERR_WAIT_MAXTIME`; the handler writes `No part yet, waiting again, try 1` and `RETRY` runs the `WaitDI` again, which the part ends 0.5 s later. `trSensor` is delivered twice: when the part arrives (the program expects it, so the TRAP writes nothing) and when the stray object crosses the beam while the robot carries the part (the TRAP writes `Unexpected sensor signal, count 1`). `log.exactly` counts each of these lines.
- **`final`.** The run ends on `pPlaceApp`, the place's approach point, in the configuration the program writes for it, `[0, 0, 2, 0]`.
- **`cycle.lower_bound_s` = 3.7 s**: the four linear moves of 80 mm at v200 (4 x 0.4 s), the wait for the part (1.5 s after the request: the timeout and the wait again together), the two `WaitTime 0.3`. Joint moves count 0.
- **`cycle.nominal_s` = 4.704044 s**: the cycle time of the first verified run (package M4-d3, the engine of commit `e424184`, in `measured_with`), to the microsecond the log prints. The run must stay within 2 % of it; a change of more than 2 % edits this file with a note in docs/decisions.md, never a bless.
- **Speed.** The I/O order is the same at 25, 50, 75 and 100 % speed (`pickandplace_io_order_is_the_same_at_25_50_75_100_percent`): the cell's delays and the waits do not scale, the moves do, and the stray object always crosses the beam during the transfer (at 100 % the place sequence reaches its release about 1.57 s after the grip, later at lower speed).
