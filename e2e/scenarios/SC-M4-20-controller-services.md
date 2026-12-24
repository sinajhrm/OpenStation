# SC-M4-20 — Step, stop and the program pointer on the virtual controller

**Milestone:** M4 (execution services: load, start / stop / step, program pointer, motion pointer, speed override, variable watch, execution log)
**Automation:** `sc_m4_20_step_pause_and_pointers_on_the_virtual_controller` in `crates/openstation-app/tests/controller_services.rs`.
- The commands' rules in the same file: `controller_commands_refuse_without_a_program`, `controller_wait_is_refused_with_a_window`, `controller_commands_refused_on_a_trial_copy`, `controller_specs_have_their_kind`, `host_options_equal_simulate_options`, `simulate_honours_speed_for_station_runs`, `the_backup_window_and_the_station_window_use_the_same_controller_calls`, `report_log_and_probe_are_unchanged`, `the_program_pointer_goes_to_a_line_of_the_loaded_text`, `the_execution_log_is_listed_hashed_and_exported`.
- The controller behind the services trait: `crates/virtual-controller/tests/controller.rs` (`start_without_load_is_not_loaded`, `start_with_motors_off_is_invalid_state`, `step_back_is_unsupported`, `virtual_controller_runs_through_the_trait_object_alone`, `pace_manual_advances_only_on_request` and twelve more).
- The machine's services under it: `crates/virtual-controller/tests/services.rs` (`watch_returns_rapid_literals`, `watch_unknown_symbol_is_not_found`, `watch_locals_when_stopped`, `forever_cycle_restarts_main_until_cycle_stop`, `blocked_waitdi_is_reevaluated_on_resume` and the tests of package M4-c4).
**Tags:** M4 services step pointer override watch log

## User goal
Run a program on the virtual controller the way a pendant does: one step at a time into a called routine, see where the program pointer and the motion pointer are, watch a variable, stop the run in the middle of a path, change the speed override, let it run on to the end, and read a log that says what ran when.

## Scenario
```
SCENARIO SC-M4-20: Step, stop and the program pointer on the virtual controller
  GIVEN  a synthetic backup whose main calls PathA and PathB (three zoned MoveL and
         one fine MoveL each), adds 1 to the module VAR nCount after each call,
         sets a digital output, waits 0.5 s and goes home (one joint move)
  WHEN   controller.load; controller.start step=into (1st: PP on main's first
         line, the call PathA; 2nd: PP on PathA's first MoveL; 3rd: that MoveL ran,
         PP on PathA's second MoveL); controller.watch add=nCount;
         controller.start; controller.wait until=<a time inside PathB's chain>;
         controller.state; controller.speed pct=50; controller.start;
         controller.wait
  THEN   after each step the robot stands still (joints and virtual time equal at
         two later states) and the PP line is the one named above; after the 3rd
         step the MP is on PathA's first MoveL and nCount reads 0; at the wait
         inside PathB the controller is stopped at exactly that microsecond, the
         PP is on PathB's ENDPROC line (the fine MoveL played the whole chain, so
         the interpreter is past it) while the MP is on PathB's second MoveL, and
         nCount reads 1; the run ends with nCount 2; the canonical log equals,
         line for line and by SHA-256, that of a second headless run that sets
         50 % at the same microsecond after reaching it in two waits; one Control
         record names the change, at that microsecond, and up to it the log is
         the log of a run of the same steps at 100 %; PathB's moves, planned
         before the change, take what they take at 100 %, the move home planned
         after it takes longer, and the WaitTime record lasts 0.5 s in both
  TAGS:  M4 services step pointer override watch log
```

The main module of the synthetic backup (the sample backup of `write_sample_backup` with this file in its place; `GoHome` is in the sample's system module):
```
MODULE MainModule
  PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];
  TASK PERS wobjdata wTable:=[FALSE,TRUE,"",[[1300,-250,500],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];
  CONST robtarget pA1:=[[100,100,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  ... pA2 [300,100,50], pA3 [300,300,50], pA4 [100,300,50], pB1..pB4 the same at z 120 ...
  VAR num nCount := 0;
  PROC main()
    PathA;
    nCount := nCount + 1;
    PathB;
    nCount := nCount + 1;
    SetDO doTorch, 1;
    WaitTime 0.5;
    GoHome;
  ENDPROC
  PROC PathA()
    MoveL pA1,v200,z10,tTorch\WObj:=wTable;
    MoveL pA2,v200,z10,tTorch\WObj:=wTable;
    MoveL pA3,v200,z10,tTorch\WObj:=wTable;
    MoveL pA4,v200,fine,tTorch\WObj:=wTable;
  ENDPROC
  PROC PathB()
    ... the same four moves to pB1..pB4 ...
  ENDPROC
ENDMODULE
```

## One window for every source
The controller is one thing beside the station (`controller_host`), made at the first `controller.*` command. `controller.load` builds the open source, the station's program or the opened backup's task, with the options a plain run of the same source starts from, and from then on the same commands act on either. The window's Controller tab (package M4-c6) and a script use these commands and no others: `the_backup_window_and_the_station_window_use_the_same_controller_calls` runs the same calls in a station's window and in a backup's and gets the same answers, and each window's log is the headless log of the same source.

## What this scenario proves, and what it does not
- It proves the services end to end through the engine: a step goes into a call and stops on the next line; the program pointer runs ahead of the motion pointer inside a zoned chain; module data is read as a RAPID literal while the program is stopped and after it ended; a change of the speed override is one record of the log at the microsecond it was made, holds for the moves planned after it and leaves the planned ones alone; and the same actions at the same microseconds give the same bytes however the time between them was cut.
- The scenario's program goes home at its end. The brief's program ended with the wait, which left no move planned after the change of the override: every move of PathB is planned when its last move runs. The move home is that move.
- Without a window nothing runs between two commands: `controller.wait` lets the program run, and at the virtual time it names the program is stopped there, so that the next command acts at that microsecond. In a window the program runs against the clock and `controller.wait` is refused.
- "Equal logs" and "equal hashes" compare runs made in one test run on one machine. No number of a run is compared with stored digits.
- It does not prove a controller's behaviour. What a step is (the next source line), that stepped moves run as stop points, that a changed override leaves planned moves alone, and where the pointers stand between moves are OpenStation's choices (docs/decisions.md, assumptions of packages M4-c4 and M4-c5); none was checked against a controller or a RobotStudio virtual controller.
