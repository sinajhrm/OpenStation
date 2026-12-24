# SC-M3-12

```
SCENARIO SC-M3-12: Motion settings change the run
  GIVEN  the synthetic sample backup, opened with open, and two routines
         added to its module Seams with rapid.write:
           Sc_M3_12_AccSet:  MoveJ pStart, v1000, fine, tool0;
                             AccSet 50, 100;
                             MoveL pA, v1000\T:=5, fine, tool0;
                             MoveL pB, v1000\V:=300, fine, tool0;
           Sc_M3_12_Default: the same without the AccSet line
         where pStart -> pA and pA -> pB are straight 500 mm moves with
         the tool pointing down (each target checked with the IK)
  WHEN   simulate entry=Sc_M3_12_Default, then simulate
         entry=Sc_M3_12_AccSet, then simulate entry=Sc_M3_12_Default run
         (a run starts where the robot stands, so the last two start at
         the same place)
  THEN   every run ends without an error and no log line says an
         argument or a setting "is ignored" or is "not available"
  AND    in every run the timed move takes from 5.0 s to 5.2 s
  AND    in every run the \V move's TCP speed in the middle half of its
         time is 300 mm/s within 1 %
  AND    after AccSet 50 the \V move takes 0.01 s to 0.03 s longer than
         without it (its ramps at 7 500 instead of 15 000 mm/s2: 0.02 s),
         the timed move takes longer too, and the MoveJ before AccSet
         takes the same time
  AND    the run after the AccSet run moves exactly as the run before it
         (the settings are back at their defaults when a run starts)
  TAGS:  M3 motion accset speed backup
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m3_12_motion_settings_change_the_run`.

What the manual says (3HAC050917-001 rev AC): AccSet p. 27 ("Acceleration
and deceleration as a percentage of the normal values"), p. 28 (it applies
to the next movement instructions; defaults when a program starts from the
beginning); MoveL p. 463 (`\V` replaces the TCP speed of the speed data;
`\T` gives the total time, and from or to a stop point "the actual movement
time will be larger than the programmed time"). The normal acceleration is
OpenStation's planning value, 15 000 mm/s2 for the TCP (A24), and what
AccSet scales is A-M3-4 (docs/decisions.md).

These instructions run only in a backup's (or a module's) code: a station's
program is generated from its paths, and Code to Station keeps moves,
targets, work objects and the tool, not AccSet, `\V` or `\T`.

Durations are compared as the f64 start and end times of the run's marks
(`RunInsights::marks`), not the three-decimal log text. Measured when this
scenario was written: the timed move 5.0100 s (default) and 5.0138 s
(AccSet 50); the `\V` move 1.6867 s and 1.7067 s.

The scenario was seen to fail in scratch builds: with AccSet's factor held
at 1 ("the \V move took 0.0000 s longer after AccSet 50"), and with `\V`
and `\T` read but not applied ("AccSet: the timed move took 0.6333 s").
