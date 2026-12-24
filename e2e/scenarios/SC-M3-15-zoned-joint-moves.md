# SC-M3-15

```
SCENARIO SC-M3-15: Zoned joint moves fly by
  GIVEN  the synthetic sample backup, opened with open, with three
         robtargets pM315A, pM315B, pM315C at three postures of the
         IRB 4600-40/2.55 (flange chords 497 mm and 370 mm, large wrist
         turns; each target checked with the IK) and five routines added to
         its module Seams with rapid.write:
           Sc_M3_15_Zone:    MoveJ pM315A, v1000, fine, tool0;
                             MoveJ pM315B, v1000, z50, tool0;
                             MoveJ pM315C, v1000, fine, tool0;
           Sc_M3_15_Fine:    the same with fine at pM315B
           Sc_M3_15_Mixed:   the same as Zone with MoveL to pM315C
           Sc_M3_15_Zone200, Sc_M3_15_Fine200: Zone and Fine at v200
  WHEN   simulate entry=<routine> runs for each of them
  THEN   every run ends without an error
  AND    with the zone the TCP stays more than 10 mm (0.2 x 50 mm) and less
         than 50 mm from pM315B after leaving pM315A, and the log line of
         the move to pM315B ends with ", fly-by"
  AND    with the stop point the TCP reaches pM315B within 0.5 mm and the
         log line says no fly-by
  AND    with the stop points each of the two moves takes longer than its
         straight line at 1000 mm/s plus 0.01 s (the axes set the time)
  AND    from leaving pM315A to standing at pM315C the zoned run is more
         than 0.01 s shorter than the run with the stop point
  AND    at v200 the zone still keeps the TCP 10 mm to 50 mm from pM315B,
         and both runs take the two straight lines over 200 mm/s, within
         1e-6 s (the speed data sets the time; the zone saves none)
  AND    the mixed run reaches pM315B within 0.5 mm, its log carries the
         note "a zone between a joint move and a linear or circular move
         runs as a stop point (OpenStation does not blend mixed corners)"
         once, and no run of joint moves alone carries it
  AND    the same program in the demo station (rapid.write text=<module>,
         Code to Station keeps plain MoveJ with predefined data, then
         simulate): the zoned run flies by P2 (10 mm to 50 mm off, ", fly-by"),
         the run with the stop point reaches it within 0.5 mm, the zoned run
         is more than 0.01 s shorter, and both agree with the backup's runs
         within 1 mm and 1 ms
  TAGS:  M3 motion zone movej station backup
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m3_15_zoned_joint_moves_fly_by`.

The corner between two zoned joint moves is OpenStation's model (A-M3-12 in
docs/decisions.md): the axes blend from one move into the next inside the
zone at constant axis acceleration. ABB's own corner path for joint moves is
not on file, so the shape and the time saved stay [UNVERIFIED] against a
controller. A zone between a joint move and a linear or circular move is not
blended; it runs as a stop point with the note above.

Why these postures: a zone shortens the cycle only where the axes, not the
speed data, set the time of the moves. With large wrist turns the axes take
longer than the straight line at 1000 mm/s, so flying by saves time; at
v200 the speed data stretches every move to its straight line over the
speed, and the zone rounds the corner at the same cycle time. The scenario
asserts both. The postures were found and checked for M3-c6 and are in
docs/decisions.md (package M3-c6's notes for later packages, and package
M3-c9).

Times are compared from the start of the move to pM315B to the end of the
move to pM315C, from the run's marks: a backup run starts where the robot
stands, so the first move's time depends on the run before it. The closest
approach is read from the 20 ms trace after leaving pM315A.

Measured when this scenario was written (Windows): closest to pM315B
15.70 mm (zone), 0.0000 mm (stop point and mixed), 15.65 mm (zone at v200);
from pM315A to pM315C 1.1483 s with the zone, 1.1875 s with the stop point,
4.338625 s with both at v200; the station gave the same values.

The scenario was seen to fail in scratch builds: with the virtual controller
treating every joint zone as a stop point ("zone: closest 0.000 mm"), and
with the mixed-corner note taken out (the count of notes 0 instead of 1).
