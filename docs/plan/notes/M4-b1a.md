# M4-b1a - interrupt delivery as pushed activations

Package notes for the integration step (brief: `docs/plan/m4-signals-interrupts.md`, section M4-b1a and Approach C, D, G, H; Facts 1-11; decisions of record D2, D3; the lead note for this package).
Files changed: `crates/virtual-controller/src/interrupts.rs` (new), `src/machine.rs`, `src/exec.rs`, `src/rapid_sys.rs`, `src/io.rs`, `src/execlog.rs`, `src/lib.rs`, `tests/interrupts.rs` (new), `tests/corpus_motion_settings.rs` (one comment, one assertion). No other crate is touched. No golden file changed.

## Changelog

- **Interrupts and TRAP routines run.** `CONNECT` gives an interrupt variable a new number, `ISignalDI` / `ISignalDO` order it on a digital signal's edge (`low`, `high` or `edge`, with `\Single` / `\SingleSafe`), `ITimer` on a timer (once or every so many seconds) and `IDelete` erases it. When the interrupt comes, its TRAP routine runs at that very virtual time: before the next statement, or in the middle of a `WaitTime`, a wait on a signal or a move of the robot, after which the program goes on where it was. `INTNO` tells the TRAP which interrupt it answers. Before, a run noted "CONNECT noted, but interrupts never fire" and stopped at `ISignalDI` with "not available".
- While a TRAP runs, further interrupts wait in a queue (at most 30) and run one after the other when it returns. An error that leaves a TRAP, and any `RAISE` in a TRAP, stops the run ("reached the system error handler"), as on a controller. A TRAP that moves the robot while the robot is still on the path the TRAP interrupted stops the run with an honest "not supported" message; when the robot stands still, a TRAP may move it.
- The run report lists every TRAP that ran (`RunReport::traps`: interrupt number, routine, start and end), and the log has lines "TRAP trEye for interrupt 1 (t=...)", "TRAP trEye returned (t=...)" and "interrupt 1 queued (t=...)".

For the developers: new public type `exec::TrapRun`, new field `exec::RunReport::traps` (the app builds reports only with `..RunReport::default()`, searched), new variant `execlog::LogKind::Interrupt` (canonical word `interrupt`; the enum is `#[non_exhaustive]`). Nothing public is removed or changed. Crate-private: `machine::OnReturn::Trap`, `io::EventKind::Timer`, module `interrupts`, `Engine::{instruction_time, record_now, hold_sample}`.

## User guide

Section: Simulation (the paragraph on what a simulated run supports), ready to paste after the paragraph on waits:

> **Interrupts and TRAP routines.** A simulated program can connect interrupts with `CONNECT ... WITH <trap>`, order them with `ISignalDI` / `ISignalDO` (on the change of a digital signal to `low`, `high`, or both with `edge`; `\Single` for once only) or `ITimer` (after a time, once with `\Single`, otherwise again and again; at least 0.01 s once and 0.1 s repeated), and erase them with `IDelete`. The TRAP routine runs at the moment the interrupt comes, also while the program waits or the robot moves; the program then goes on where it was, and a wait keeps its own end. `INTNO` holds the number of the interrupt the TRAP answers. Interrupts that come while a TRAP runs wait (up to 30) and are answered in turn. An error in a TRAP that its own error handler does not recover, and any `RAISE` in a TRAP, stop the run. A TRAP may move the robot only when the robot stands still. The log shows each TRAP's start and return; interrupt numbers are 1, 2, 3, ... in the order of the `CONNECT`s of a run. Putting interrupts to sleep (`ISleep`, `IWatch`) and switching them off (`IDisable`, `IEnable`) come later.

## Decisions and assumptions

Entries for `docs/decisions.md`. The code comments carry `A-M4-U2`, `A-M4-U8`, `A-M4-U11`, `A-M4-U17` (the brief's U-numbers, the scheme M4-a1 started); `A-M4-U15` (A22 updated) is listed below because this package makes it observable, and its test follows in M4-b1b (`a22_copy_out_overwrites_a_trap_write_documented`); two readings and the decisions of this package are listed after them.

**Assumptions (each with `// ASSUMPTION:` in the code):**

- **A-M4-U2 (now for TRAPs too) - no response delay.** A TRAP routine starts at the very virtual time its interrupt is generated (`machine.rs`, `Engine::deliver`). Kernel 3HAC050946-001 rev L p. 115 gives "a delay of 2-30 ms between interrupt recognition and response, depending on what type of movement is being performed" without a rule. Verify: controller log time stamps (M6).
- **A-M4-U8 - interrupt numbers** are 1, 2, 3, ... in the order of the `CONNECT`s of a run, and a number freed by `IDelete` is not given out again (`exec.rs`, `Engine::connect_interrupt`; `interrupts.rs`, `Interrupts::connect`). Kernel p. 78 says only that CONNECT "allocates an interrupt number". Tests: `connect_writes_a_new_interrupt_number`, `idelete_then_reconnect_works` (the second connection is number 2).
- **A-M4-U11 - ordering an interrupt that is not connected, or one already ordered,** stops the run with the rule: "ISignalDI: the interrupt variable holds 0, which is no connected interrupt (CONNECT it to a TRAP first; ...)" and "ISignalDI: interrupt 1 is ordered already (the same interrupt variable cannot be used more than once without first deleting it with IDelete)" (`rapid_sys.rs`, `Engine::order_interrupt`). Instr 3HAC050917-001 rev AC pp. 322-326 states the rule ("The same variable for interrupt identity cannot be used more than once without first deleting it") but lists no error for it. Test: `isignaldi_twice_without_idelete_is_an_honest_error`.
- **A-M4-U15 - A22 becomes observable (update A22's text in `docs/decisions.md`; A22 itself is kept).** By-reference arguments stay copy-in/copy-out. A22 says true aliasing differs observably "only through interrupts or two parameters referencing the same object — neither exists in v1"; from this package on interrupts exist: a TRAP that writes module data the interrupted routine holds as a by-reference argument loses that write when the routine returns, because the copy-out (`machine.rs`, `return_from`, `OnReturn::Procedure`) writes the routine's copy back. Example, run once this session as a throw-away probe (not committed): `VAR num g := 1;`, main calls `p g;` with `PROC p(INOUT num v) WaitTime 1; ENDPROC`, a TRAP during the wait does `g := 5;` and prints `trap g 5`; after the call main prints `g 1`. What a controller does here is not known (no source; not verified). The suggested text for A22: "... observationally different through interrupts (a TRAP that writes data the interrupted routine holds by reference: the copy-out overwrites the TRAP's write; package M4-b1a) and through two parameters referencing the same object." The committed test that documents it is M4-b1b's (`a22_copy_out_overwrites_a_trap_write_documented`, by the brief's split). Verify: a controller or RobotStudio VC (M6).
- **A-M4-U17 - `IDelete` of an interrupt that is not connected** does nothing and writes one note per run, "IDelete of an interrupt that is not connected does nothing (no error is documented for it)" (`rapid_sys.rs`, `IDELETE_UNKNOWN_NOTE`); Instr p. 255 lists no error. Test: `idelete_of_an_unknown_interrupt_is_a_note`.

**Readings of the sources (no assumption, stated so a reviewer can check them):**

- **R1 - a `RAISE` in a TRAP routine goes to the system error handler even when the TRAP has its own error handler.** Instr p. 581: "If the RAISE instruction is present in a trap routine, the error is dealt with by the system's error handler." Kernel p. 98: "any propagation of an error from a trap routine is made to the system error handler." So the run stops at a `RAISE` executed in the TRAP routine itself; any other error (a division by zero in the TRAP, an error coming up from a procedure the TRAP calls) goes to the TRAP's own handler first, and only what leaves the TRAP stops the run. Tests: `raise_in_a_trap_reaches_the_system_error_handler`, `error_in_a_trap_reaches_the_system_error_handler` (main's handler is not asked), `trap_with_its_own_error_handler_recovers_inside_the_trap`.
- **R2 - interrupts at the end of the program are dropped.** CONNECT pp. 163-164: "Interrupts that come or have not been handled when program execution is stopped will be neglected." When the program ends (cleanly or with an error) the connections and the queue are dropped, so the timers and edges that come while the robot finishes its last path start nothing (`machine.rs`, `Machine::program_ended`). M4-b1b adds the note that says how many queued interrupts were dropped (its test `queued_interrupts_at_program_end_are_dropped_with_a_note`); `Interrupts::drop_all` already returns the count. Test here: `interrupts_after_the_program_ended_are_neglected`.

**Decisions of this package** (deviations from the brief marked; each the smallest that kept its intent):

1. **Where delivery happens.** The machine's step (`Engine::step_once`) and the observer loop (`Machine::advance_to_us`) look at the interrupt queue next to the event queue and the wait: `Engine::poll` answers "step now" when a TRAP may start (whatever the top activation waits for), and the step pushes the TRAP activation (`Engine::deliver`). That is the brief's "step 1 of the loop" at both delivery points (before every statement, and after every time step). It also runs on the stack of a function called inside an expression (the same `step_once`); a TRAP there runs before the function's next statement.
2. **What a TRAP may start on.** No TRAP starts while another runs (Kernel p. 116), and none while moves wait in the look-ahead queue: those moves are played first (the next step of the routine does that), and the TRAP then starts at the same clock with the robot on its path, as the brief says.
3. **(deviation) The interrupted wait after the return.** The brief: "the activation below gets `due = true`". Here the activation below is left as it is and the next step looks at its wait again, through the same test that ends any wait (`Engine::wait_over`): a wait on a signal ends at once when the signal now has the value (A-M4-U3: the condition first, then the deadline); a timed wait and the robot's path keep their end; a `WaitUntil` looks at its next poll instant (it is polled, Fact 18). Marking a timed wait or a motion wait `due` by hand would have ended it early (`finish_wait` ends those without a time check). Tests: `trap_is_a_pushed_activation_and_the_interrupted_wait_resumes` (both cases), `trap_runs_during_waittime_at_the_event_time`.
4. **(deviation) A TRAP during motion does not wait for the robot.** The step that ran an instruction used to put its activation in a motion wait whenever the robot's path ended later than the clock; a TRAP routine running while the robot moves would have waited for the robot after its first statement. Now the step waits for the robot only when it played a path itself (`motion_until` grew during the step). Without a TRAP this is the same rule (before any step the robot had arrived), which every golden file confirms unchanged.
5. **Hold samples** at the end of a wait are left out when the clock is before the last trajectory sample (a wait inside a TRAP that interrupted a move; `Engine::hold_sample`), so the trajectory's times never go back. Without a TRAP every wait ends at or after the last sample, so nothing changes (golden files).
6. **A full queue** (30, intnum p. 1688) ends the run at the next event or step: "interrupt queue full (30): interrupt 1 at t=3.200 s found no room (a TRAP runs too long, or interrupts come too fast)". The brief puts the limit in the generation step, which this package writes; M4-b1b's test `queue_overflow_at_30_is_reported` will pin the same code (this package's test is `a_full_interrupt_queue_ends_the_run`).
7. **A TRAP that ends with zoned moves still queued** (its last move has a zone, then its end or a `RETURN`) plays them as a step of the TRAP itself, like any flushing instruction (A28, flush before effect): the TRAP activation waits for the robot, and it returns, with its "TRAP ... returned" line and its `TrapRun::t_end`, when the robot has finished (`machine.rs`, `returns_from_trap` and the end of the body in `step_instruction`; `return_from` plays nothing). The interrupted routine then goes on at that time, whether it was interrupted between two statements or in a wait (a `WaitTime` that ended during the TRAP writes its line after the return, at the clock). The review of this package found the first version wrong here: the moves were played inside `return_from`, after the TRAP was popped, so only an activation interrupted between two statements got a motion wait; one interrupted in a `WaitTime` or `WaitDI` went on at its own deadline and its next `SetDO` came while the robot was still on the TRAP's path (and `t_end` and the "returned" line were stamped before the TRAP's move). Test: `trap_ending_on_a_zoned_move_returns_when_the_robot_has_finished` (a TRAP ending on `z50` by its end and by `RETURN`, interrupting a `WaitTime` and between two statements: main's next output at the TRAP's end in all four, the same TRAP duration, the log order move, return, (WaitTime line), `Set doX`). Mutation: the old code put back, the test fails ("the trap's move takes time"). Whether a controller lets the TRAP's last zone blend into the interrupted routine's next move is not modelled (the robot stops at the end of the TRAP's path).
8. **(deviation) Small shape changes:** the queue holds interrupt numbers only (the brief's `(u32, f64)`: the time was never read); `Interrupt` has no `var_name`, `asleep` or `safe` field yet (nothing in this package reads them; `\SingleSafe` is accepted and is a single interrupt; M4-b1b adds `safe` with `ISleep`); the timer token lives in `Source::Timer`; `TrapRun` is in `exec.rs` beside `IoEvent` (it is public; `interrupts.rs` stays crate-private); `OnReturn::Trap { run }` without the interrupt number (the report entry holds it).
9. **`intnum` defaults to 0** like `errnum` and `dionum` (`rapid_sys::num_alias`), from rapid-core's checker, which lists `intnum` as an alias of `num` (kernel §2.15).

**The times and order of a TRAP's records during a move** (the lead note's point; M4-c4 settles the rule for the execution log):

A record without a time of its own is stamped where its instruction is done (`Engine::instruction_time`): the end of what is planned, except inside a TRAP routine that runs while the robot is still on a path the TRAP did not plan, where it is the clock. So when an input at `mid` starts a TRAP during a `MoveAbsJ` from `m0` to `m1` (test `trap_records_during_a_motion_keep_execution_order_at_their_own_times`), the execution log holds, in this order:

| # | kind | time | text |
|---|---|---|---|
| 1 | exec | m0 | (the `MoveAbsJ jB` starts) |
| 2 | move | m1 | `MoveAbsJ jB: ...` (written when the path was planned) |
| 3 | io | mid | `Input diEye := 1 (rule 1, t=mid)` |
| 4 | interrupt | mid | `TRAP trEye for interrupt 1 (t=mid)` |
| 5 | exec | mid | (`SetDO doLamp, 1` in the TRAP) |
| 6 | io | mid | `Set doLamp := 1 (t=mid)` |
| 7 | exec | mid | (`TPWrite` in the TRAP) |
| 8 | print | mid | `TPWrite: lamp` |
| 9 | interrupt | mid | `TRAP trEye returned (t=mid)` |
| 10 | exec | m1 | (the next statement of main, when the robot has arrived) |

The times go back once, after record 2, and the text of every record names the same time as its stamp (the test checks both). Without the exception, records 6 and 8 would have been stamped at `m1` while their text says `mid`. The report log (`RunReport::log`), the I/O trace (sorted by time at the end of the run, as before) and the marks (sorted) are not affected. A TRAP that waits past the end of the move (`trap_waiting_past_the_motion_end_keeps_the_clock_monotonic`) keeps the clock, the trajectory and the marks monotonic; only the execution log's order-of-execution property puts the TRAP's earlier records after the move's record. For M4-c4: "remove records with t_us > now_us" must filter, not cut at the first later record (as M4-a2a already noted).

**Risks for the app (integrator):** backup and station programs with `CONNECT` / `ISignalDI` / `ITimer` / `IDelete` used to stop at the first interrupt instruction (or note CONNECT and go on); they now run on, and their TRAPs run when their signals change. A backup's TRAP on an input no scripted input drives never runs. `RunInsights` time-per-routine sums can count a TRAP's time inside a move twice (the brief's Risks); this package changes nothing in the app.

## Progress

**Done**

- `interrupts.rs`: the table of connected interrupts (numbers from 1, 100 at most), orders on a digital edge or a timer with `\Single`, the FIFO queue (30 at most, the overflow), generation from signal changes and timer events, `IDelete`, dropping everything at the program's end.
- `machine.rs`: `OnReturn::Trap`, delivery as a pushed activation (`Engine::{can_deliver, deliver}`, in `poll` and `step_once`, and the observer loop's fast path), return to the point of the interrupt with the TRAP's line, errors that never leave a TRAP (`Engine::pass_up` stops at a TRAP activation; a `RAISE` in a TRAP), the motion-in-TRAP guard, a TRAP's queued moves played as a step of the TRAP before it returns (review fix), the motion wait only for a step that played a path, the program's end dropping interrupts, `RunReport::traps`.
- `exec.rs`: CONNECT (`ERR_ALRDYCNT`, `ERR_INOMAX`), `INTNO`, edges from every signal change (`Engine::react`), timer events, `TrapRun` and `RunReport::traps`, record times inside a TRAP, hold samples, module doc.
- `rapid_sys.rs`: `ISignalDI`, `ISignalDO`, `ITimer`, `IDelete`, `INTNO`, the TRAP and interrupt messages and log lines; `intnum` as an alias of `num`.
- `execlog.rs`: `LogKind::Interrupt`.

**Stubbed (honest)**

- Nothing of the brief's M4-b1a list is left out. By the brief's split, not here: `ISleep`, `IWatch`, `IDisable`, `IEnable`, the note for interrupts dropped at the end, the not-yet list (`ISignalAI` and the other sampled interrupts still stop with the generic "procedure 'isignalai' is not available in the virtual controller yet") and the committed A22 test (M4-b1b; the A-M4-U15 entry above is written here); the app side (M4-a3a, M4-b2).

**[UNVERIFIED]**

- `openstation-app` was not built or tested in this lane (it is the only crate that depends on virtual-controller; nothing public it uses changed). Backup runs with interrupt instructions now run further (see Risks).
- Linux and macOS: not run here (CI). The new tests compare times that are sums of short decimals exactly, and times inside a move with values computed from the same run (`plain.marks`), so they hold on any system.
- A-M4-U2, U8, U11, U17 and readings R1, R2 against a controller or a RobotStudio VC (M6).

**Speed** (`examples/exec_timing.rs`, Windows x86-64, release; the base commit's example and this package's built and run alternately on this PC while other work was running; the most reliable figure is the minimum):

| Program (release) | base: min of each round (ms) | this package: min of each round (ms) |
|---|---|---|
| logic-loop (800 002 instructions, no interrupt) | 183.6, 139.8, 138.7, 134.4, 134.9, 131.5 | 150.6, 139.7, 135.5, 141.9, 135.5, 137.2 |
| zoned-chain | 7.48, 7.28, 4.84, 4.72, 4.87, 5.03 | 4.92, 4.88, 4.88, 4.83, 4.72, 4.63 |
| waits-loop-and-joints | 0.681, 0.897, 0.592, 0.592, 0.608, 0.611 | 0.660, 0.611, 0.608, 0.608, 0.604, 0.590 |
| function-with-motion | 4.44, 6.66, 4.20 | 4.30, 4.22, 4.21 |

(First three rounds 20 runs each, the last three 40 runs each, logic-loop, zoned-chain and waits-loop only; the first round of each was disturbed by other work.) Reading: what interrupt polling costs a program without interrupts is not measurable above this PC's noise. Medians of logic-loop overlap (base 136.5 to 146.1 ms, this package 139.5 to 148.6 ms in the 40-run rounds); the best minima differ by about 3 % (131.5 against 135.5 ms), inside the spread of either build's minima. The instruction path gained one compare (the interrupt queue's length, next to the event queue and the wait) and one load (the planned end before the step). Programs whose time goes into motion and waits are unchanged.

**Mutation checks run this session** (made with the editor, the tests of `tests/interrupts.rs` run, taken back; `git diff` read after the last one):

1. A TRAP may start while another runs: `interrupts_are_disabled_inside_a_trap_and_queued`, `a_full_interrupt_queue_ends_the_run` fail.
2. A step waits for the robot whatever path is planned (`>=` for `>`): `trap_runs_during_a_motion_and_stamps_its_io_there`, `trap_records_during_a_motion_keep_execution_order_at_their_own_times` fail.
3. Records inside a TRAP at the planned end (the exception switched off), together with 4 and 5: `trap_records_during_a_motion_keep_execution_order_at_their_own_times` fails.
4. A rising edge also on a fall: `isignaldi_fires_on_rising_edge_only`, `isignaldi_edge_fires_on_both_flanks`, `isignaldi_ignores_a_change_before_the_order`, `idelete_then_reconnect_works`, `interrupts_are_disabled_inside_a_trap_and_queued` fail.
5. A cyclic timer not set again (and a single one set again): `itimer_single_and_cyclic_timing`, `cyclic_timer_wait_ends_at_the_virtual_time_limit`, `a_full_interrupt_queue_ends_the_run` fail.
6. An error passed on from a TRAP to the activation below, together with 7 and 8: `error_in_a_trap_reaches_the_system_error_handler` fails.
7. Interrupts not dropped at the program's end: `interrupts_after_the_program_ended_are_neglected` fails. (Its first try hung: the overflow error was raised again at every look while the robot finished. The overflow is now reported once, `overflow.take()` in `Engine::pump`.)
8. Hold samples also before the last sample: `trap_runs_during_a_motion_and_stamps_its_io_there`, `trap_runs_are_identical_across_chunkings` fail.
9. A `RAISE` in a TRAP given to the TRAP's own handler: `raise_in_a_trap_reaches_the_system_error_handler` fails.
10. (review fix) A TRAP's queued moves played in `return_from` again, after the TRAP is popped (the first version): `trap_ending_on_a_zoned_move_returns_when_the_robot_has_finished` fails ("trap end \"\", interrupting a wait: true: the trap's move takes time").

The review fix touches only steps that end a routine or find moves queued (one more `matches!` on the activation's return kind at the end of a body, and an `||` evaluated only when moves are queued); the timing above was not run again after it.

**How to run** (from the repository root; quoted from the run after the review fix):

```
cargo test -p virtual-controller --offline --target x86_64-pc-windows-msvc --no-fail-fast
  unit tests (src\lib.rs):          test result: ok. 144 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.45s
  tests\corpus_motion_settings.rs:  test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s
  tests\error_model.rs:             test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
  tests\execlog.rs:                 test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.63s
  tests\golden_rules.rs:            test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
  tests\interrupts.rs:              test result: ok. 33 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
  tests\io.rs:                      test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.22s
  tests\machine.rs:                 test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.71s
  tests\waits.rs:                   test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
cargo clippy -p virtual-controller --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s)   (no warnings)
cargo fmt --all --check
  (no output, exit 0)
cargo run --release -p virtual-controller --example exec_timing -- --runs 40
  exec_timing: program=logic-loop runs=40 median=139.540ms min=137.172ms max=169.113ms instructions=800002 ns_per_instruction=174.4 ...
```

Every golden file of `tests/golden` matched unchanged, held exactly (this lane runs on the machine that wrote them; debug build): the comparisons run in the unit tests of `exec.rs`, in `tests\machine.rs` and in `tests\io.rs`, all above; `git status` shows no golden file changed and nothing was blessed.

New tests:
- `tests/interrupts.rs` (from RAPID text through the frontend): the brief's `connect_writes_a_new_interrupt_number`, `connect_twice_raises_err_alrdycnt`, `connect_101_raises_err_inomax` (also: room again after an IDelete), `isignaldi_fires_on_rising_edge_only`, `isignaldi_edge_fires_on_both_flanks` (also `low` and `high`), `isignaldi_ignores_a_change_before_the_order`, `isignaldi_single_fires_once` (also `\SingleSafe`), `isignaldo_fires_on_program_output_at_next_statement` (also the kind check), `trap_runs_during_waittime_at_the_event_time`, `trap_runs_during_a_motion_and_stamps_its_io_there`, `trap_runs_at_statement_entry_after_zero_time_output`, `interrupts_are_disabled_inside_a_trap_and_queued`, `idelete_then_reconnect_works`, `itimer_single_and_cyclic_timing` (also IDelete stops a timer), `intno_identifies_the_interrupt_in_a_shared_trap`, `error_in_a_trap_reaches_the_system_error_handler`, `move_in_a_trap_while_moving_is_an_honest_error` (also: a TRAP may move when the robot stands still), `idelete_of_an_unknown_interrupt_is_a_note`, `isignaldi_twice_without_idelete_is_an_honest_error` (also an unconnected variable), `connect_in_a_loop_raises_err_alrdycnt_the_second_time`, `trap_waiting_past_the_motion_end_keeps_the_clock_monotonic`, `trap_with_its_own_error_handler_recovers_inside_the_trap` (also an error from a procedure the TRAP calls), `cyclic_timer_wait_ends_at_the_virtual_time_limit`, `trap_is_a_pushed_activation_and_the_interrupted_wait_resumes` (call depth during and after; the input after and during the TRAP), `trap_runs_are_identical_across_chunkings` (steps of 1 ms, 16 667 µs, 33 333 µs and irregular; same report, TRAP list and canonical execution log; a second run identical); beyond the brief: `trap_records_during_a_motion_keep_execution_order_at_their_own_times` (the lead note's test), `raise_in_a_trap_reaches_the_system_error_handler`, `intno_before_any_interrupt_is_an_honest_error`, `isignaldi_trigger_value_is_low_high_or_edge`, `itimer_shorter_than_its_least_time_is_refused`, `interrupts_after_the_program_ended_are_neglected`, `a_full_interrupt_queue_ends_the_run`, `trap_ending_on_a_zoned_move_returns_when_the_robot_has_finished` (review fix, decision 7).
- `interrupts::tests` (6 unit tests: numbering, edges, orders, single and FIFO, deletion and timers, the full queue); `rapid_sys::tests::trap_and_interrupt_lines`; `rapid_sys::tests::system_procedure_names` and `errnum_and_dionum_are_num_aliases` extended.
- `tests/corpus_motion_settings.rs::corpus_38_whole_cell_demo_runs_past_its_settings` now also asserts that the run gets past `ISignalDI di_guard, 0, guard_int;` (it stops later, at a wait its handlers do not recover).

## Boxes

None. This package closes no acceptance box; it delivers the interrupt part of the M4 scope line "Interrupts and `TRAP`s; error handlers (`ERROR`, `RETRY`, `RAISE`); `WaitTime`; `WaitDI` handshake semantics" (the engine side; interrupt control is M4-b1b, the app and SC-M4-03 are M4-b2) and is a precondition of M4 box 1 (the north-star demo's TRAP, closed by M4-d).

## Roadmap rows

None in this package (SC-M4-03 is M4-b2's).
