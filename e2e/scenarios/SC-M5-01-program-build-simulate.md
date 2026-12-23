# SC-M5-01

```
SCENARIO SC-M5-01: The station program builds clean and simulates deterministically
  GIVEN  the demo station's three-row program (MoveJ Target_10 v1000 z50;
         MoveL Target_20 v500 z10; MoveC Target_30, Target_40 v500 fine)
  WHEN   build_program and simulate("main") run through the automation
         hook
  THEN   the build reports success with no diagnostics against RobotWare
         6.10.01; the run finishes with a positive virtual cycle time;
         the hook drives the station robot to the reported final joints;
         a second fresh application produces the byte-identical execution
         log and cycle time; the ExecutionLog probe serves that log
  TAGS:  M5 program-build simulate
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m5_01_build_and_simulate_are_deterministic`
(the Program panel's Simulate button runs the same
`program::build`/`program::simulate` pipeline; end-pose accuracy against
Target_40, the z10 fly-by blend into the arc, and the MoveC log line are
asserted in `crates/openstation-app/src/program.rs` tests).

Status (2026-12-04): verified locally on Windows; **[UNVERIFIED] in
CI** — no GitHub remote yet (deferred by the user).
