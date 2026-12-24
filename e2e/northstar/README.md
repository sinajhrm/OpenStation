# The north-star demos as files

The two demos of [docs/north-star.md](../../docs/north-star.md), as stations, programs and hand-written expectations that tests and scripts run headless.

**Everything here is synthetic.** Every name, signal, dimension, tool value and timing is invented for the project; nothing comes from a real cell. The cell's behaviour in particular is a simulation convention: the arc answers 0.3 s after `doTorchOn` becomes 1 and drops 0.05 s after it becomes 0. The tool data (`tTorch`: 400 mm long, 4 kg) are plausible, not measured. The torch cuts on the CAD edge with no kerf offset, so "on the hole edge" is literal.

## What is here

```
plasmacut-01/PlasmaCut01.mod    the program, written by hand (the authoritative text)
plasmacut-01/station.ostation   the station, written by samples::plasmacut_01()
plasmacut-01/bare.ostation      the same without program, tool or work object (samples::plasmacut_01_bare())
plasmacut-01/expected.json      what a run must show, written by hand, never blessed
plasmacut-01/run.oscmd          the headless run as a script
pickandplace-01/PickPlace01.mod the PickAndPlace-01 program (its station follows with package M4-d3)
```

The stations are built by `crates/openstation-app/src/samples.rs` through the engine commands a user types (`station.new`, `robot.joints`, `shape`, `rename`, `import`, `place`, `io.signal.add`, `io.react`, `rapid.write`, `program.runs from=code`). The test `northstar_station_files_match_their_builders` (`crates/openstation-app/tests/northstar.rs`) keeps the committed files equal to what the builders save.

## Run it

From the repository root:

```
openstation-app --script e2e/northstar/plasmacut-01/run.oscmd
```

It opens the station, runs it (the log and a JSON report go to `target/northstar/`) and checks the run with `sim.expect`. Exit code 0: every expectation holds; otherwise every finding is printed, one per line. The same in the tests: `cargo test -p openstation-app --test northstar`.

## Write the station files again

Only for an intended change, with a note in the commit:

```
OPENSTATION_BLESS=1 cargo test -p openstation-app --test northstar northstar_station_files_match_their_builders
```

The station files hold the plate's tessellated mesh, whose coordinates come from the platform's sine and cosine. On another system the test passes with a printed note when only mesh coordinates differ, within 1e-4 mm; everything else (circles, poses, targets, code, signals) must be equal byte for byte.

## The numbers of `plasmacut-01/expected.json`

- **Layout.** The robot stands at the world origin. The table's top is at z = 700, its corner at world (1200, -400). The work object `wobjTable` is on that corner; the plate's corner is at world (1450, -100, 700), which is (250, 300, 0) in `wobjTable`. The holes' centres are at (310, 355), (400, 350), (490, 355) and (400, 450) in `wobjTable`, on the plate's top face (z = 10), so every pierce target is a whole number of millimetres in world and equals its CAD hole centre exactly.
- **`io`.** Per hole: `doTorchOn` 1 (program), `diArcOk` 1 (rule, 0.3 s later), `doTorchOn` 0 (program), `diArcOk` 0 (rule, 0.05 s later); 16 events.
- **`final`.** The run ends on `pH4App`, the last hole's approach point, in the configuration the program writes for it, `[0, 0, 2, 0]`. The program's configurations are those of OpenStation's own reach walk of the station (`plasmacut_confs_equal_the_reach_check_walk`).
- **`cycle.lower_bound_s` = 14.0047 s**: the time the moves need at their programmed TCP speed, plus the waits, rounded down. Per hole: 60 mm down to the pierce point at v200 (0.3 s), the 15 mm lead-in at vCut, 40 mm/s (0.375 s), two half circles of radius 15 mm at vCut (2 x 15 pi / 40 = 2.3562 s), 60 mm back up at v500 (0.12 s): 3.15119 s; four holes 12.60478 s; the waits for the arc 4 x (0.3 + 0.05) = 1.4 s; together 14.004778 s. Joint moves count 0. There is no `nominal_s` yet: it is written with the first verified run and its commit (package M4-d2), and a change of more than 2 % edits this file with a note in docs/decisions.md, never a bless.
- **`rims`.** Every sample of the two `MoveC` of a cut, its tool centre point computed from the joints, lies within 0.01 mm of the hole's top edge (radius 15 mm) and its plane; a least-squares circle through them has the hole's centre and radius within 0.01 mm; the cut sweeps at least 359.9 deg and starts and ends on the lead-in target. 0.01 mm is about five times what the planner's linear steps on the arc can leave (docs/decisions.md, package M4-d1b).
