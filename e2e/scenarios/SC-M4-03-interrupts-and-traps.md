# SC-M4-03 — A sensor interrupt runs its TRAP during a move; ISleep and IDisable windows behave

**Milestone:** M4 (interrupts and `TRAP`s: `CONNECT`, `ISignalDI`, `ISleep`, `IWatch`, `IDisable`, `IEnable`, `INTNO`)
**Automation:** `sc_m4_03_sensor_trap_during_motion_and_disable_window` in `crates/openstation-app/tests/m4_signals.rs`.
- Golden traces in the same file: `golden_sensor_trap`, `golden_disable_window`, `golden_timer` (fixtures `crates/openstation-app/tests/fixtures/vc/{sensor_trap,disable_window,timer}.mod` and `.trace`, held by the workspace's golden helper `fuzzkit::golden`).
- Unit tests: `io::tests::{io_trace_lists_interrupts_that_waited_or_were_ignored, interrupt_instructions_are_signal_uses_for_station_and_backup, io_trace_lists_trap_routines_among_the_signal_changes}`.
- Window test: `io_tab_shows_trap_lines_and_interrupt_counts_for_station_and_backup` in `crates/openstation-app/tests/ui_headless.rs`.
**Tags:** M4 interrupts traps

## User goal
Simulate a program that reacts to a sensor with an interrupt: see the trap routine run at the moment the sensor fires, also while the robot is moving, and see that the program's ISleep and IDisable windows keep it from running when they should, in the I/O tab and in the engine's `io.trace`, for a station and for an opened controller backup alike.

## Scenario
```
SCENARIO SC-M4-03: A sensor interrupt runs its TRAP during a move; ISleep and IDisable windows behave
  GIVEN  station.new robot=irb4600-40-2.55; rapid.write text=<the module below>;
         io.signal.add names=diPhotoEye type=di; io.signal.add names=doLamp type=do;
         a first run with no rules (the station's RAPID code with the station's I/O),
         from whose report the test reads the MoveL's mark [m0, m1], the first
         WaitTime's start s0 and the second's d0
  WHEN   io.at t=(m0+m1)/2 signal=diPhotoEye value=1; io.at t=(m0+m1)/2+0.05 ... value=0;
         io.at t=s0+0.5 ... value=1; io.at t=s0+0.55 ... value=0;
         io.at t=d0+0.5 ... value=1; io.at t=d0+0.55 ... value=0; the code runs again
  THEN   report.traps has exactly 2 entries; the first starts at (m0+m1)/2 (1e-9 s),
         strictly inside [m0, m1], and the trace has "doLamp 1 program" at that time;
         the log record "interrupt 1 ignored: ISleep" follows the eye's input at
         s0+0.5, at the same microsecond, and no TRAP starts between s0 and s0+1;
         the record "interrupt 1 queued" follows the eye's input at d0+0.5; the
         second TRAP starts at d0+1 (the IEnable time, 1e-9 s), and its SetDO is in
         the trace at that time; the log has "TPWrite: eye 1" twice (INTNO = irEye
         = 1); the MoveL's mark and the cycle time equal the first run's (1e-9 s:
         the trap routines take no time); the trace's (name, value, source) is
           diPhotoEye 1 rule 1, doLamp 1 program, diPhotoEye 0 rule 2,
           diPhotoEye 1 rule 3, diPhotoEye 0 rule 4, diPhotoEye 1 rule 5,
           diPhotoEye 0 rule 6, doLamp 1 program;
         io.trace lists both trap routines, "interrupt 1 queued" and "interrupt 1
         ignored: ISleep", and its message counts 2 trap routine runs, 1 interrupt
         queued and 1 ignored; a second run of the same steps in a fresh
         AppAutomation gives the same execution log and trace byte for byte; the
         same module written into a write_sample_backup backup's MainModule, run
         with simulate entry=main from the all-zero pose (robot.home) before and
         after the six rules at the times of that backup's own first run, gives the
         same (name, value, source) sequence and the same TRAP placement relative to
         its own marks; diPhotoEye and doLamp are not in its EIO.cfg and are taken
         with one note each
  TAGS:  M4 interrupts traps
```

The module:
```
MODULE MainModule
  PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];
  TASK PERS wobjdata wTable:=[FALSE,TRUE,"",[[1300,-250,500],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];
  CONST robtarget pA:=[[100,100,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pB:=[[300,300,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  VAR intnum irEye;
  VAR num nTrap := 0;
  PROC main()
    MoveJ pA,v1000,fine,tTorch\WObj:=wTable;
    CONNECT irEye WITH trEye;
    ISignalDI diPhotoEye, 1, irEye;
    MoveL pB,v100,fine,tTorch\WObj:=wTable;
    ISleep irEye;
    WaitTime 1;
    IWatch irEye;
    IDisable;
    WaitTime 1;
    IEnable;
    WaitTime 0.5;
  ENDPROC
  TRAP trEye
    nTrap := nTrap + 1;
    SetDO doLamp, 1;
    TPWrite "eye "\Num:=INTNO;
  ENDTRAP
ENDMODULE
```

The tool, the work object and the two targets are copied from the sample backup and its tests (`crates/openstation-app/tests/controller_services.rs`), where the IRB 4600-40/2.55 reaches them; the station and the backup run the same text. For the joint move to pA the written configuration `[0,0,0,0]` has no in-limit solution in OpenStation's model, so the runs log the note that the nearest configuration was used; the scenario does not depend on it.

## One window for every source
The I/O tab's Last run card lists, in time order, the signal changes, the trap routines (with when they returned) and the interrupts that waited in the queue or were ignored while asleep, with a line that counts the last two; `io.trace` gives the same lines and counts. Both read the last run, whatever ran it: a station's RAPID tab, its Simulate, an opened backup's runs, the engine's `simulate`. The window test runs one program with one queued and one ignored interrupt in a station (the RAPID tab's Run button) and in an opened backup (`simulate`) and finds the same lines in both. `ISignalDI` and `ISignalDO` name their signal, so the signal table's "used by" and its type check list them for both sources.

## What this scenario proves, and what it does not
- It proves that interrupts reach their trap routines at the event's time during a move and during waits, that ISleep drops and IDisable queues them, that INTNO names the interrupt, that a trap routine takes no time from the program it interrupts, and that a station and a backup run the same program the same way.
- The station half runs the station's RAPID code with the station's I/O, as the window's RAPID tab does (`program::simulate_source_with`); the engine's `simulate` on a station runs the code its paths generate. Running a station's own RAPID code through `simulate` comes with the code-run stations of package M4-d1a; the backup half goes through `simulate`.
- It does not prove a controller's timing: the virtual controller answers an interrupt at its event time with no latency (the manual gives 2-30 ms), interrupt numbers are given 1, 2, 3 in the order of the CONNECTs, and the `ERR_*` numbers are OpenStation's own (docs/decisions.md, assumptions of packages M4-a1, M4-a2a and M4-b1a).
- Times are compared within 1e-9 s, and with a first run of the same test where a move is involved, so the scenario holds on every system. The golden trace `sensor_trap` holds a move and is held exactly only on the machine that wrote it (debug build); elsewhere within the golden helper's tolerance.
