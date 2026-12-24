# SC-M1-01

```
SCENARIO SC-M1-01: Builtin arguments are checked against the RobotWare 6 manual
  GIVEN  a new demo station, its program for RobotWare 6.10.01
  WHEN   rapid.read gives its module text, its first "MoveL <target>, ..."
         line becomes "MoveL \ID:=11, <target>, ..." and rapid.write
         text=<that module> runs
  THEN   rapid.write fails; its message names the rule ("parameter order")
         and the manual page ("syntax p. 466", the page the generated
         signature table gives MoveL); rapid.read returns the unchanged
         program text and nothing was added to the undo history
  WHEN   the line is "MoveL <target> \ID:=11, ..." instead
  THEN   rapid.write succeeds and rapid.read shows that line

  GIVEN  the synthetic sample backup (RobotWare 6.10.01), opened with open
  WHEN   module Seams gets the same slip through rapid.write module=Seams
         text=<t> and program.check runs
  THEN   rapid.write's answer says "written" and the slipped line is kept;
         program.check reports "does not build" and its report has exactly
         one row, an error, containing "parameter order" and
         "syntax p. 466"
  WHEN   the line is "MoveL <target> \ID:=11, ..." instead
  THEN   program.check reports no row containing "syntax p."
  WHEN   the original text is written back
  THEN   program.check reports "builds"
  TAGS:  M1 rapid-check builtins
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m1_01_builtin_arguments_are_checked_against_the_manual`.

The rule and its page come from the RobotWare 6 instructions manual
(3HAC050917-001 rev AC, MoveL Syntax block p. 466: `\ID` follows
`ToPoint`), through rapid-core's generated signature table. Both sources go
through the same engine commands (`rapid.read`, `rapid.write`,
`program.check`) the Code tab and the command line use. The test uses only
in-memory state and a temp folder; no user settings and no OS secret store.

Both halves were seen to fail with the checker's builtin fallback switched
off in a scratch build: the station's `rapid.write` then took the slipped
text, and the backup's `program.check` then reported "builds".
