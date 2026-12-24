# M4-a2b - the options of the waits and WaitUntil

Package notes for the integration step (brief: `docs/plan/m4-signals-interrupts.md`, section M4-a2b and Approach C, D; Facts 17, 18, 20; decisions of record D2, D3; the lead note for this package).
Files changed: `crates/virtual-controller/src/io.rs` (`WaitOpts`), `src/machine.rs` (the wait on a condition, poll instants, what running out of time does), `src/exec.rs` (WaitDI / WaitDO read their options; `WaitUntil` dispatch; WaitTime `\InPos`; module doc), `src/rapid_sys.rs` (the option names and rules, `WaitUntil`, the log lines), `src/lib.rs` (status text), `tests/waits.rs` (new). No other crate is touched; no golden file changed; no public item changed.

## Changelog

- **Waits can time out.** `WaitDI`, `WaitDO` and `WaitUntil` take `\MaxTime`: when the time runs out, the run raises `ERR_WAIT_MAXTIME` for the routine's error handler (a `RETRY` begins the wait again with a fresh `\MaxTime`), or, with `\TimeFlag`, sets the flag TRUE and goes on, or, with `\ErrorNumber`, puts `ERR_WAIT_MAXTIME` in the variable and goes on. `\TimeOutSignal` (and `\TimeOutGOSignal` with `\TimeOutGOValue`) is set to 0 when the wait begins and to 1 (the value) when it times out. Conditional arguments (`\MaxTime?maxT`) follow the calling routine's optional parameter.
- **`WaitUntil` runs.** It looks at its condition at once, then every `\PollRate` (0.1 s by default, at least 0.004 s) and once more at its deadline, so it ends at the first poll instant at or after the change (a `WaitDI` ends at the change itself). An error inside the condition goes to the error handler. Before, a run stopped at `WaitUntil` with "not available".
- The FlexPendant display options of the waits (`\Visualize`, `\Header`, `\Message`, ...) are noted once in the log and do nothing else; `WaitTime \InPos` and `WaitUntil \InPos` are no longer noted as ignored (the robot stands still at every wait already).

For the developers: nothing public changed. `Blocked` gains `opts: io::WaitOpts`, `WaitKind` gains `Until { t0, period, polls }`, `machine::TimeoutAction` is new (all crate-private).

## User guide

Section: Simulation (the paragraph on what a simulated run supports; it replaces the last sentence of M4-a2a's paragraph, "The options of `WaitDI` / `WaitDO` ... are noted and not applied yet."), ready to paste:

> **Waiting with a time limit.** `WaitDI`, `WaitDO` and `WaitUntil` accept `\MaxTime`. When the time runs out, the routine's error handler gets `ERR_WAIT_MAXTIME` (use `RETRY` to wait again, `TRYNEXT` to go on); with `\TimeFlag:=flag` the flag becomes TRUE instead and the program goes on, and with `\ErrorNumber:=err` the variable receives `ERR_WAIT_MAXTIME` (it is 0 when the wait ended in time). `\TimeOutSignal:=doX` sets `doX` to 0 when the wait begins and to 1 when it times out. `WaitUntil` checks its condition at once and then every 0.1 s (or every `\PollRate`, at least 0.004 s), so it ends at the first check after the condition became true. The FlexPendant message options (`\Visualize` and the others) are not shown. A wait whose signal the simulated cell answers automatically (a backup's response time, 0.5 s unless changed) times out first when its `\MaxTime` is shorter than the response time.

## Decisions and assumptions

Entries for `docs/decisions.md`. The code comments carry `A-M4-U3`, `A-M4-U9`, `A-M4-U19` (the brief's U-numbers, the scheme M4-a1 started) and two new ones, `A-M4-a2b-1` and `A-M4-a2b-2`.

**Assumptions (each with `// ASSUMPTION:` in the code):**

- **A-M4-U3 - a wait's deadline is fixed when it begins** (its start plus `\MaxTime`) and nothing during the wait moves it (`rapid_sys.rs`, `Engine::wait_deadline`). It matters once TRAPs run during waits (M4-b1a): a trap does not stop the wait's clock; after the trap the wait ends if its time is up (a wait on a signal looks at the value first). Not stated in the manuals.
- **A-M4-U9 - `\TimeFlag` is set FALSE when the condition is met in time**, also when it holds at once (`machine.rs`, `Engine::wait_met`; `rapid_sys.rs`, `Engine::wait_met_now`). The manual states only TRUE on a time-out (Instr p. 1037). It is not written at all when `\ErrorNumber` is given (Fact 17, the Note on p. 1037) or when `\MaxTime` is missing (p. 1037, "ignored if the MaxTime argument is not included"). Tests: `waitdi_timeflag_true_on_timeout_no_error`, `waitdi_errornumber_wins_over_timeflag`, `timeflag_without_maxtime_is_ignored`.
- **A-M4-U19 - `\UIActiveSignal` is not driven**: it is "set to 1 when the visualization message box is activated on the FlexPendant" (Instr p. 1039) and the message box is not simulated. One note per run covers every display option (`rapid_sys.rs`, `DISPLAY_NOTE`). Test: `display_options_are_noted_once_and_inpos_holds`.
- **A-M4-a2b-1 (new) - the group output of `\TimeOutGOSignal` is set to 0 when the wait begins, like `\TimeOutSignal`, and `\TimeOutGOValue` is checked then** (`rapid_sys.rs`, `Engine::begin_wait`): a value the group cannot hold (0 .. 2^bits - 1) is `ERR_GO_LIM` before any waiting, written into `\ErrorNumber` when there is one (p. 1039 lists ERR_GO_LIM among the constants `\ErrorNumber` can hold), else raised for the error handler. The brief: "apply like TimeOutSignal on a GO"; when a controller checks the value is not stated. Test: `timeout_group_signal_takes_its_value_and_its_limits`.
- **A-M4-a2b-2 (new) - `\TimeOutGOSignal` and `\TimeOutGOValue` must be given together**; one without the other ends the run with "WaitDI/WaitDO takes \TimeOutGOSignal and \TimeOutGOValue together" (`rapid_sys.rs`, `Engine::wait_options`). The manual describes them as a pair (p. 1039) without saying what one alone does. Same test.

Sources used (all 3HAC050917-001 rev AC, quoted in the brief's Facts 17, 18 and 20 and in the code): WaitDI pp. 1036-1041 and WaitDO pp. 1042-1047 (`\MaxTime` and ERR_WAIT_MAXTIME; `\TimeFlag` and its rules; `\ErrorNumber` "set to 0 by the system", its constants; `\TimeOutSignal` 0 on entry and 1 on time-out, "can only be used if the argument MaxTime is used"; the display options); WaitUntil pp. 1082-1089 (the syntax with `\InPos` and `\PollRate`, "first check the condition at once", default 0.1 s, minimum 0.004 s, "checked again every 100 ms", errors in the condition "can not be handled with use of the ErrorNumber optional argument"); errnum p. 1672 (ERR_WAIT_MAXTIME covers WaitDI, WaitDO and WaitUntil). The version gating of `\ErrorNumber` / `\TimeOutSignal` stays in rapid-core (`target.rs`); the virtual controller does no version check, as the brief says.

**Decisions of this package** (deviations from the brief marked; each the smallest that kept its intent):

1. **(deviation) `WaitOpts` has no `in_pos`.** `\InPos` is read and accepted as a switch, and nothing is kept: every wait plays the motion queue and waits for the robot before it runs (A28), so "the robot ... must have reached the stop point" always holds (the test checks that a `WaitUntil \InPos` after a move runs at the move's end). `WaitTime \InPos` is no longer noted as ignored, for the same reason; any other `WaitTime` option keeps its "ignored (v1)" note.
2. **(deviation) `WaitKind::Until { t0, period, polls }`**: `polls` is the brief's `k` (instants passed); the next look is at `t0 + (polls + 1) * period`, computed from the count each time (`machine.rs`, `poll_instant`; a test shows 101 periods land on `101.0 * 0.1`, not on the sum of 101 times 0.1). After a look the count covers every instant at or before the clock (`polls_passed`), so a later clock jump (a trap, M4-b1a) cannot make the wait look back. The condition is re-read from the instruction at the activation's pc (`rapid_sys::waituntil_condition`), as the brief says; `finish_wait` now takes the module for that.
3. **Everything that fails at the end of a wait is the wait instruction's error**: the time-out error, an error in the `WaitUntil` condition, a failed write of `\TimeFlag` / `\ErrorNumber`. It is carried to the activation's next step (the mechanism a failed call already uses), which runs the usual handler search with the pc on the wait; a `RETRY` therefore begins the wait again (new options, new deadline) and the retry counter counts it like any RETRY.
4. **A `WaitUntil` that would look again only after the run's time limit ends the run there** ("virtual time limit exceeded"), like a wait on a signal whose next event lies past the limit; otherwise a condition that never comes true would be polled for ever without an instruction to count. The stop flag and the progress cell are looked at on every look that finds the condition false (a long `WaitUntil` stays stoppable; test `a_stop_during_a_long_waituntil_ends_it_at_a_poll_instant`).
5. **At the deadline the value comes first**: a change at the very instant of a wait's deadline is in time (WaitDI; `WaitUntil` evaluates its condition once more at the deadline, Fact 18). Test: `waitdi_maxtime_raises_err_wait_maxtime` (the input at 0.5 s with `\MaxTime:=0.5`), `waituntil_pollrate_and_maxtime` (the deadline between two poll instants). A `WaitDI` / `WaitDO` looked at again before its deadline with the value still wrong (what M4-b1a does when a TRAP returns into it, A-M4-U3) goes on waiting, as a `WaitUntil` does; it does not finish as met (fixed after review; `finish_wait` also counts a clock or deadline that is not a number as time up, as `wait_over` does, so such a look cannot repeat for ever). Test: `machine::tests::blocked_wait_keeps_the_pc_on_the_wait_instruction` (marks the wait due by hand, as a returning trap will).
6. **The variables of `\TimeFlag` and `\ErrorNumber` are written in the activation's frame when the wait ends**; a conditional one (`\TimeFlag?flag`) writes the routine's optional parameter, which goes back to the caller on return (copy-out, A22). An index in such a variable (`\TimeFlag:=flags{i}`) is evaluated when it is written, not when the wait began. A name that is not a variable of the program is refused when the wait begins.
7. **Options are read once, when the wait begins**; one given twice ends the run ("... is given twice"); an option the instruction does not have ends it naming what it takes (`\PollRate` on WaitDI: "WaitDI/WaitDO has no argument \PollRate"). `\TimeFlag` without `\MaxTime` writes one note per run. `\MaxTime` negative or not a number, `\PollRate` below 0.004 s, `\TimeOutSignal` without `\MaxTime`: honest run errors before anything happens.
8. **Log lines.** A time-out: `WaitSignal diReady = 1: timed out after 0.5 s, error ERR_WAIT_MAXTIME (t=0.500 s)` (or `, \TimeFlag := TRUE`, or `, ERR_WAIT_MAXTIME in \ErrorNumber`); `WaitUntil: timed out after ...` likewise; a `WaitUntil` that ended in time: `WaitUntil: 0.300 s (t=0.300 s)` (none when the condition held at once, as for a WaitDI). The time-out signal's changes are ordinary program writes (traced, with their `Set` lines). The existing `WaitSignal ...` lines are unchanged (now built from one label function).
9. **For M4-a3a (observation, not changed here):** a name read only inside a `WaitUntil` condition is a signal when the signal list or a scripted input names it (M4-a2a's pre-scan rule, which keeps a misspelt variable an "unknown name" error). In a station without a signal list, `WaitUntil diX = 1` with `diX` named nowhere else therefore stops with "unknown name 'diX'"; a backup gets its names from EIO.cfg once M4-a3a passes that list.

**Risk for backups (integrator):** a backup's `WaitDI x, 1 \MaxTime:=t` with `t` below the response time (0.5 s) now times out where the automatic answer used to end it; with a handler that is the program's own recovery, without one the run ends with "unhandled error ERR_WAIT_MAXTIME". `WaitUntil` in a backup now runs (or stops at an unknown name, point 9) instead of stopping with "not available". No app test names `WaitUntil` or `\MaxTime` (searched).

## Progress

**Done**

- The option parser for WaitDI / WaitDO / WaitUntil with conditional arguments (`rapid_sys.rs`, `Engine::wait_options`), `\MaxTime` deadlines, `\TimeFlag`, `\ErrorNumber`, `\TimeOutSignal`, `\TimeOutGOSignal` / `\TimeOutGOValue`, the display options noted once, `\InPos`.
- `WaitUntil`: entry (condition at once), poll instants `t0 + k * period`, the look at the deadline, condition errors to the handler, the time limit and the stop flag while polling.
- What running out of time does (`machine.rs`, `Engine::wait_timed_out`): hold sample and mark, the time-out outputs, `\ErrorNumber` / `\TimeFlag` / `Fault::WaitTimeout` (`ERR_WAIT_MAXTIME`); the automatic answer of a timed-out wait never comes.

**Stubbed (honest)**

- Nothing of the brief's M4-a2b list is left out. Not here by the brief's split: interrupts and TRAPs during waits (M4-b1a/b1b; A-M4-U3 is written for them), the app's signal list, the `io.*` commands, SC-M4-02 and the golden traces (M4-a3a).

**[UNVERIFIED]**

- `openstation-app` was not built or tested in this lane (it is the only crate that depends on virtual-controller; no public item changed). The backup E2E (SC-M7-02) has no `\MaxTime`; the integrator's run settles it.
- Linux and macOS: not run here (CI). The new tests assert times that are sums or products of short decimals, exactly where the arithmetic is exact and to 1e-9 s elsewhere; the chunking test compares runs of one build.
- A-M4-U3, U9, U19, A-M4-a2b-1, A-M4-a2b-2 against a controller or a RobotStudio VC (M6).
- Speed: not measured with `examples/exec_timing.rs` in this package. The instruction path (`Engine::step_ready`) is unchanged except one string compare per call of a system procedure (`is_waituntil`); the wait state stays boxed.

**Mutation checks run this session** (made with the editor, the tests run, taken back; the full run below is after all of them):

1. The time-out goes on instead of raising: `waitdi_maxtime_raises_err_wait_maxtime`, `retry_after_a_timeout_restarts_the_wait_with_a_new_deadline`, `conditional_maxtime_follows_the_callers_optional_parameter`, `auto_answer_slower_than_maxtime_times_out`, `timed_out_wait_is_identical_across_chunkings` fail (with mutations 2 and 3 at the same time; 2 and 3 were then checked alone).
2. No stop-flag look when a `WaitUntil` re-arms: `a_stop_during_a_long_waituntil_ends_it_at_a_poll_instant` fails.
3. The deadline before the value (a change at the deadline counted as late): `waitdi_maxtime_raises_err_wait_maxtime` fails (alone).
4. `\TimeFlag` kept when `\ErrorNumber` is given: `waitdi_errornumber_wins_over_timeflag` fails (alone).
5. (after review) A WaitDI looked at before its deadline counted as met while its value is wrong (the old `... < 1e-9 || !time_up`): `machine::tests::blocked_wait_keeps_the_pc_on_the_wait_instruction` fails (the wait is gone, the pc moved on).

**How to run** (from the repository root; quoted from this session's last run):

```
cargo test -p virtual-controller --offline --target x86_64-pc-windows-msvc --no-fail-fast
  unit tests (src\lib.rs):          test result: ok. 137 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.30s
  tests\corpus_motion_settings.rs:  test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
  tests\error_model.rs:             test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
  tests\execlog.rs:                 test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.61s
  tests\io.rs:                      test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s
  tests\machine.rs:                 test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.70s
  tests\waits.rs:                   test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
cargo clippy -p virtual-controller --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s)   (no warnings; exit 0)
cargo fmt --all --check
  (no output, exit 0)
```

Every golden file of `tests/golden` matched unchanged (the comparisons run in the unit tests of `exec.rs`, in `tests\machine.rs` and in `tests\io.rs`'s `motion_and_waittime_without_events_keep_the_m4_c2_goldens`, all above; `git status` shows no golden file changed).

New tests:
- `tests/waits.rs` (from RAPID text through the frontend): the brief's `waitdi_maxtime_raises_err_wait_maxtime`, `waitdi_timeflag_true_on_timeout_no_error`, `waitdi_errornumber_wins_over_timeflag`, `waitdi_timeoutsignal_set_on_timeout`, `waituntil_polls_every_0_1_s_by_default`, `waituntil_pollrate_and_maxtime`, `auto_answer_slower_than_maxtime_times_out`, `timeoutsignal_without_maxtime_is_refused`, `timeflag_without_maxtime_is_ignored`, `conditional_maxtime_follows_the_callers_optional_parameter` (also a conditional `\TimeFlag?flag` written back to the caller), `waituntil_errornumber_gets_err_wait_maxtime`, `pollrate_below_0_004_is_refused`, `waituntil_cond_error_goes_to_the_handler_not_errornumber` (the condition fails at its first poll, inside a function), `retry_after_a_timeout_restarts_the_wait_with_a_new_deadline` (also the retry limit: five time-outs, ERR_EXCRTYMAX into the same handler, the run stops), `timed_out_wait_is_identical_across_chunkings` (steps of 1 ms, 16 667 µs, 33 333 µs and irregular steps; same report, trace and canonical execution log); beyond the brief: `timeout_group_signal_takes_its_value_and_its_limits`, `a_waituntil_that_polls_forever_ends_at_the_time_limit`, `a_stop_during_a_long_waituntil_ends_it_at_a_poll_instant`, `display_options_are_noted_once_and_inpos_holds`.
- `machine::tests::poll_instants_are_counted_and_never_skipped_back`; `machine::tests::blocked_wait_keeps_the_pc_on_the_wait_instruction` gains the check that a wait looked at again too early goes on.

## Boxes

None. This package closes no acceptance box; it delivers part of the M4 scope line "Interrupts and `TRAP`s; error handlers (`ERROR`, `RETRY`, `RAISE`); `WaitTime`; `WaitDI` handshake semantics" (the time-outs a handler retries) and is a precondition of M4 box 1 (the north-star demo's `WaitDI ... \MaxTime` with a RETRY handler, closed by M4-d).

## Roadmap rows

None in this package (SC-M4-02, which uses `\MaxTime` and the retry, is M4-a3a's).
