# SC-M3-11

```
SCENARIO SC-M3-11: A large reorientation starts at the reorientation zone
  GIVEN  the demo station, and rapid.write text=<module> with three
         declared robtargets in wobj0 and a path
           MoveJ P1, v1000, fine, tool0;
           MoveL P2, v100, z50, tool0;
           MoveL P3, v100, fine, tool0;
         where P1 -> P2 is 400 mm along y with the tool pointing down and
         no reorientation, and P2 -> P3 is 400 mm up turning the tool 30
         deg about its own z (each target checked with the IK)
  AND    Code to Station keeps that path as the station's program, with
         its speed and zone data as written
  WHEN   simulate runs
  THEN   the run ends without an error and P2's log line carries ", fly-by"
  AND    on the line P1 -> P2, from the start of the move to P2, every
         trajectory sample whose TCP is 77 mm or more from P2 has P1's
         orientation within 1e-6 deg
  AND    the first sample 50 to 70 mm from P2 has turned more than 1e-3 deg
  AND    the run ends on P3 within 0.01 mm with P3's orientation
  TAGS:  M3 motion zonedata reorientation station
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m3_11_reorientation_starts_at_the_zone`.

Sizes from zonedata (3HAC050917-001 rev AC §3.102, pp. 1822-1826): z50 is
50 mm for the TCP, 75 mm (`pzone_ori`) and 7.5 deg (`zone_ori`) for the
reorientation. On the way in the move does not turn the tool, so the zone
is `pzone_ori` = 75 mm; on the way out it is min(75 mm, 7.5/30 of
400 mm) = 75 mm. How the tool turns inside the zone is OpenStation's model
(A-M3-3 in docs/decisions.md); that it does not turn before the zone's
edge follows from the manual's zone sizes.

The station writes its program with six decimals; the tool-down
orientation [0, 0, 1, 0] is exact there, so P1's orientation in the run is
the one the test compares with. Angles are read from the vector part of
the relative quaternion, which resolves the 1e-6 deg bound (an
arc-cosine does not). The test reads the trajectory the station run keeps
(`AppAutomation::last_sim`), 20 ms samples, one every 2 mm at v100.

The scenario was seen to fail with the reorientation zone switched off in
a scratch build (the zone made as large as the TCP zone): the sample at
68.5 mm then had turned 1.3e-14 deg.
