# SC-M3-13

```
SCENARIO SC-M3-13: Singularities are reported per move
  GIVEN  the demo station, and rapid.write text=<module> with eight
         declared robtargets in wobj0 and a path of four MoveLs at v500
         (z10, fine at the end), each after a MoveJ to its start:
           A  600 mm along y, the tool down, far from every singularity
           B  200 mm along x through the posture with axis 5 at 0.5 deg
              (the near-singular recipe), P's orientation throughout
           C  600 mm along y, higher, the tool down, far from all
           D  200 mm along y with the tool down, the wrist centre 30 mm
              from the axis-1 line at its middle
         (every target worked out from joint angles or walked to with the
         IK, and checked with ik::solve_with_conf)
  WHEN   simulate runs
  THEN   the run ends without an error, with one closest approach per
         MoveL: A and C more than 5 deg from the wrist and elbow
         singularities and more than 200 mm from the shoulder one; B within
         0.5 deg of the wrist singularity; D's wrist centre 30 mm (to
         30.5 mm, the samples) from axis 1
  WHEN   motion.singularities runs
  THEN   it lists exactly B (wrist) and D (shoulder), in time order, each
         with its time and closest value, and says "2 of 4 linear or
         circular moves came near a singularity in the last run (limits:
         wrist 2°, shoulder 50 mm, elbow 2°)"
  AND    the run log has one singularity note for B and one for D, none
         for A or C
  WHEN   motion.singularities wrist=0.25 runs
  THEN   B is listed only if its wrist minimum is under 0.25 deg (read
         from the run), D always
  AND    the same program as a routine of the synthetic backup (open, the
         routine added to the module Seams with rapid.write, simulate
         entry=Sc_M3_13): the backup keeps the run's closest approaches
         with its insights, B and D come as close as in the station, and
         motion.singularities lists the same two moves with the same
         summary
  AND    after an edit of the backup motion.singularities still lists them
         and says the backup changed since the run
  AND    in the window, the station's Run tab and the backup's Run tab both
         show Closest approaches with the shoulder row, "Moves near a
         singularity: 2 of 4 (wrist 2°, shoulder 50 mm, elbow 2°)" and a
         row for B and for D
  TAGS:  M3 motion singularity station backup window
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m3_13_singularities_reported_per_move`
(engine, station and backup) and
`crates/openstation-app/tests/ui_headless.rs::sc_m3_13_closest_approaches_in_both_run_tabs`
(the window, both Run tabs, through `ui::testkit::Headless`). The program
is `crates/openstation-app/tests/common/singular_moves.rs`, shared by both
and by the engine tests in `tests/api_engine.rs`.

The distances (axis 5 from 0 or 180 deg, the wrist centre from the axis-1
line, the elbow from straight or folded flat) and the limits (2 deg,
50 mm, 2 deg) are OpenStation's choices (A-M3-6 in docs/decisions.md), not
ABB's; ABB's own definitions of its singular areas are in the RAPID
Overview manual, which is not on file. Joint moves are not reported:
interpolating the axes passes a singular posture without trouble.

Each far move is reached with a joint move, so it never starts where a
near move ends (the move after a near-singular one can otherwise come
within 2 deg of the wrist singularity in its first millimetres).

The shoulder minimum is read from the samples (20 ms apart, at most 10 mm
apart at v500), so it lies between 30 mm and sqrt(30² + 5²) = 30.41 mm;
it read 30.01 mm when this was written (the move is held back by joint
speed near the middle, so its samples are dense there). B's wrist minimum
read 0.43 deg, so `wrist=0.25` lists only D.

The scenario was seen to fail with the station's section taken out of its
Run tab (the window check: "Closest approaches" not drawn) and with the
backup's insights keeping no closest approaches (the engine scenario: the
backup's list empty; the window check: the backup's header not drawn).
