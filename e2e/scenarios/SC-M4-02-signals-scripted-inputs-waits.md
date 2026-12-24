# SC-M4-02 — Scripted inputs answer outputs, a timed-out wait is handled and retried

**Milestone:** M4 (simulated I/O: the signal list, scripted inputs, `WaitDI \MaxTime`, the `ERR_*` table, `RETRY`)
**Automation:** `sc_m4_02_scripted_inputs_timeouts_and_retry` in `crates/openstation-app/tests/m4_signals.rs`.
- Golden traces in the same file: `golden_handshake`, `golden_timeout_retry`, `golden_pulses`, `golden_waituntil` (fixtures `crates/openstation-app/tests/fixtures/vc/*.mod` and `.trace`, held by the workspace's golden helper `fuzzkit::golden`).
- Unit tests: `io::tests::{io_model_round_trips_in_ostation, old_station_without_io_loads_and_saves_identical, io_section_does_not_change_the_version, io_section_passes_through_a_station_backup, eio_signals_are_read_only_rows, commands_act_on_every_listed_signal, io_signals_problems_lists_missing_and_wrong_type, station_list_refuses_unknown_names_backup_accepts_them, eio_initial_override_is_saved_and_used, undo_restores_the_io_model, hook_set_signal_sets_the_initial_value_and_probe_reads_it, hook_set_signal_on_an_unlisted_name_names_io_signal_add, rule_texts_and_ordinals_read_as_words}` and `api::iocmds::tests::signal_lists_take_names_patterns_and_all`.
**Tags:** M4 signals scripted-inputs waits err-table

## User goal
Describe the cell around the robot (which signals exist, and how the cell answers the program's outputs) so that a program with handshakes, time limits and error handlers runs in simulation as it would on the cell, including the failure path: the first try times out, the handler turns the torch off, waits and retries.

## Scenario
```
SCENARIO SC-M4-02: Scripted inputs answer outputs, a timed-out wait is handled and retried
  GIVEN  station.new robot=irb4600-40-2.55, then rapid.write text=<the module below>
  WHEN   io.signal.add names=doTorch type=do; io.signal.add names=diArcOk type=di;
         io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1 from=2;
         io.react when=doTorch becomes=0 after=0 signal=diArcOk value=0;
         the station's RAPID code is run with the station's I/O (see below)
  THEN   io_trace (t, name, value, source) is exactly, in order:
           0.0 doTorch 1 program            (1st time: no rule answers it)
           1.0 doTorch 0 program            (in the handler, after the timeout)
           1.5 doTorch 1 program            (2nd time)
           1.7 diArcOk 1 rule 1             (from=2)
           1.7 doTorch 0 program
           1.7 diArcOk 0 rule 2
           1.7 doTorch 1 program            (pass 2, 3rd time)
           1.9 diArcOk 1 rule 1
           1.9 doTorch 0 program
           1.9 diArcOk 0 rule 2
         (times within 1e-9 s; the diArcOk 0 rule at 1.0 makes no event: the value
         is already 0); the log contains "error ERR_WAIT_MAXTIME handled in main
         (t=1.000 s)"; the run ends clean with cycle time 1.9 s within 1e-9 s;
         io.trace lists the same ten changes and io.value reads diArcOk as 0 at
         1.8 s; a second run in a fresh AppAutomation gives the same execution log
         and trace byte for byte; save + open of the .ostation keeps the two
         signals and the two rules (io.rules lists them with the same numbers);
         a backup made by write_sample_backup, opened, with the module written into
         its MainModule (rapid.write module=MainModule; the backup's tool and work
         object declarations stay in it, its other modules use them), the same two
         io.react rules and simulate entry=main gives the same sequence, and no
         automatic answer (a rule drives diArcOk); with rule 1 deleted the second
         attempt times out too and the run ends with ERR_WAIT_MAXTIME
  TAGS:  M4 signals scripted-inputs waits err-table
```

The module:
```
MODULE MainModule
  VAR num nTry := 0;
  PROC main()
    FOR i FROM 1 TO 2 DO
      SetDO doTorch, 1;
      WaitDI diArcOk, 1 \MaxTime:=1;
      SetDO doTorch, 0;
    ENDFOR
  ERROR
    IF ERRNO = ERR_WAIT_MAXTIME AND nTry < 1 THEN
      nTry := nTry + 1;
      SetDO doTorch, 0;
      WaitTime 0.5;
      SetDO doTorch, 1;
      RETRY;
    ENDIF
    RAISE;
  ENDPROC
ENDMODULE
```

## One window for every source
The I/O model lives in the application state, so the window, the Command line, scripts, the MCP tools and the automation facade all read and change the same one through the `io.*` commands. Every run uses it: the station's Simulate and its RAPID tab's Run, an opened backup's runs from the window (Run tab, background and at once) and from the engine's `simulate`. A backup's signals are its EIO.cfg rows (their type is the backup's; only their start value can be set here) plus the rows the user adds; a station's are its own list. The automation facade's `SetSignal` sets the value a signal starts with in the next run (`io.signal.edit initial=`), and its `Signal` probe reads that value for a signal the last run never drove.

## What this scenario proves, and what it does not
- It proves that the app's I/O model reaches the virtual controller the same way for a station and for a backup: scripted reactions with an occurrence filter, a wait that times out into the error handler, a `RETRY` that restarts the wait with a new time limit, and a zero-delay reaction that lands before the next statement.
- The station half runs the station's RAPID code with the station's I/O, as the window's RAPID tab does (`program::simulate_source_with`); the engine's `simulate` on a station runs the code its paths generate, which cannot hold this program's loop and error handler. Running a station's own RAPID code through `simulate` comes with the code-run stations of package M4-d1a; the backup half goes through `simulate`.
- It does not prove a controller's timing: the virtual controller answers an input at its event time with no latency, and the `ERR_*` numbers are OpenStation's own (docs/decisions.md, assumptions of packages M4-a1 and M4-a2a).
- The golden traces go through the workspace's one golden helper (`fuzzkit::golden`, since package M4-b2): character for character on the machine that wrote them in a debug build, within its tolerance elsewhere. These four hold no move, so their times are sums of the numbers written in the programs and the rules; each test also checks every signal change at its exact time, as text from whole microseconds, which holds on every system.
