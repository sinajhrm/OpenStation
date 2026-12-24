# SC-M3-10

```
SCENARIO SC-M3-10: A short near-singular stretch slows only itself
  GIVEN  the synthetic sample backup, opened with open, and a routine
         added to its module Seams with rapid.write:
           MoveAbsJ to the start (fine), then three MoveLs at v1000 with
           one tool orientation: A (600 mm along y, z10), B (200 mm along
           x, z10) and C (600 mm along y, fine)
         where B passes the flange pose of the posture
         [-0.5, 0, -0.2, 2.6, 0.5 deg, 0.2] (axis 5 at 0.5 deg) at its
         middle and every target is checked with the IK in the
         configuration the run passes it in; from B's start to its end
         axes 1, 4 and 6 turn less than 170 deg and cfx stays (the ConfL\On
         rule lets the linear move B go, although axes 4 and 6 turn about
         164 deg through the singularity and B's ends lie in different
         cf4/cf6 quadrants)
  WHEN   simulate entry=<routine> runs
  THEN   the run ends without an error
  AND    B's log line carries "held back by joint speed +" and the lines
         of A and C carry no "held back"
  AND    no log line carries "joint-speed limited x"
  AND    the lines of A and B carry ", fly-by" (one blended chain)
  AND    in the middle 80 % of A's time and of C's time (from the run's
         marks) the TCP speed reaches 1000 mm/s within 1 %
  AND    in the middle 80 % of B's time the TCP runs slower than 990 mm/s
  AND    the smallest |axis 5| over the joint samples inside B's time is
         0.5 deg or less (the run really passes near the wrist
         singularity)
  TAGS:  M3 motion planner singularity backup
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m3_10_near_singular_stretch_slows_only_itself`.

The chain is the one M3-c1 chose for this scenario (docs/decisions.md,
"Planner limits", the near-singular test chain): of the chains it tried,
only some have the axis-speed cap on B alone, and this is one of them.
Targets are written in world coordinates through the backup's robot base.
The TCP speed is the backup run's trace speed (`RunInsights::tcp_speed`,
20 ms samples). Everything goes through the engine commands `open`,
`rapid.read`, `rapid.write`, `program.check` and `simulate` that the
window and the command line use; the test uses a temp folder only.

The scenario was seen to fail with the local axis-speed cap switched off
in a scratch build (the planner then slows the whole chain by one factor,
as it did before M3-c1): A's log line then read
"MoveL pM310A: 6.330 s (t=7.729 s), fly-by, held back by joint speed
+5.67 s". A run of this scenario on the code before M3-c1 was not
recorded.
