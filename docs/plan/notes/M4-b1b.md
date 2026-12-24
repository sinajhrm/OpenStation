# M4-b1b - interrupt control: sleep, watch, disable, limits, not-yet list

Package notes for the integration step (brief: `docs/plan/m4-signals-interrupts.md`, section M4-b1b and Approach G; Facts 2, 6, 7, 8, 10, 11, 12; decisions of record D2, D3; the lead note for this package).
Files changed: `crates/virtual-controller/src/interrupts.rs`, `src/rapid_sys.rs`, `src/machine.rs`, `src/exec.rs` (the module doc, the log lines of generated interrupts, one message in `signal_ref`), `src/lib.rs` (status), `tests/interrupts.rs`. No other crate is touched. No golden file changed.

## Changelog

- **Interrupts can be put to sleep and switched off.** `ISleep` puts one interrupt to sleep: what it generates is thrown away (the log says "interrupt 1 ignored: ISleep (t=...)") until `IWatch` wakes it. A `\SingleSafe` interrupt cannot be put to sleep (`ERR_INOISSAFE`), and `ISleep` / `IWatch` on an interrupt that is not connected and ordered raise `ERR_UNKINO`. `IDisable` holds every interrupt that comes in the queue ("interrupt 1 queued (t=...)"), and `IEnable` lets their TRAP routines run one after the other, first in first out, before the next statement. Before, these instructions stopped a run with "not available".
- The queue holds 30 interrupts; one more ends the run with "interrupt queue full (30) ...", also while interrupts are disabled. Interrupts still waiting when the program ends are dropped, and the log says how many.
- `ISignalAI`, `ISignalAO`, `ISignalGI`, `ISignalGO`, `IError`, `IPers` and `IVarValue` now stop a run with a clear "is not supported yet" message that says which interrupt instructions do run, and an interrupt or I/O instruction on a signal passed as a routine parameter says that this is not supported yet (it used to blame AliasIO).

For the developers: nothing public is added, removed or changed. Crate-private: `interrupts::{SleepError, Generated}`, `Interrupt::{safe, asleep}`, `Interrupts::{enabled, sleep, watch}`, `Interrupts::order` takes `safe`, `on_change` and `TimerFired::generated` report a `Generated`, `rapid_sys::SysProc::{ISleep, IWatch, IDisable, IEnable, NotYet}`, `rapid_sys::{interrupt_asleep_line, interrupts_dropped_note, interrupt_not_yet, param_signal_not_yet}`.

## User guide

Section: Simulation (the paragraph on what a simulated run supports), ready to paste after the paragraph on interrupts and TRAP routines (M4-b1a), replacing its last sentence ("Putting interrupts to sleep ... come later."):

> **Sleeping and disabled interrupts.** `ISleep <interrupt>` puts one interrupt to sleep: what it generates while it sleeps is thrown away, and the log says so ("interrupt 1 ignored: ISleep"). `IWatch <interrupt>` wakes it; what came while it slept stays thrown away. An interrupt ordered with `\SingleSafe` cannot be put to sleep (error `ERR_INOISSAFE`), and putting to sleep or waking an interrupt that is not connected and ordered gives `ERR_UNKINO`; both can be handled in an error handler. `IDisable` keeps every interrupt that comes waiting in the queue ("interrupt 1 queued"); `IEnable` lets their TRAP routines run in the order the interrupts came, before the next statement. `IEnable` does not wake an interrupt put to sleep with `ISleep`. Interrupts are on when a run starts. The queue holds 30 interrupts; one more stops the run. Interrupts still waiting when the program ends are dropped, with a note in the log. Not supported yet (the run stops with a message that says so): `ISignalAI`, `ISignalAO`, `ISignalGI`, `ISignalGO`, `IError`, `IPers`, `IVarValue`, a signal passed to a routine as a parameter, and error recovery with long jump (`LONG_JMP_ALL_ERR`).

## Decisions and assumptions

Entries for `docs/decisions.md`. The code comments carry `A-M4-U10`, `A-M4-U18` (the brief's U-numbers, the scheme M4-a1 started) and the package's own `A-M4-b1b-1`, `A-M4-b1b-2`; `A-M4-U15` (A22) gets its committed test here, as M4-b1a's notes announced.

**Assumptions (each with `// ASSUMPTION:` in the code):**

- **A-M4-U10 - occurrences already queued when `ISleep` runs stay queued** and start their TRAP routine; only what is generated while the interrupt sleeps is discarded (`rapid_sys.rs`, `exec_isleep_iwatch`; `interrupts.rs`, `Interrupts::sleep` leaves the queue alone). Instr 3HAC050917-001 rev AC p. 334 covers only the latter: "Any generated interrupts of the specified type are discarded without any trap execution until the interrupt has been re-activated by means of the instruction IWatch." Tests: `queued_items_survive_isleep`, unit test `a_sleeping_interrupt_is_discarded_and_wakes_with_watch`. Verify: a controller or a RobotStudio VC (M6).
- **A-M4-U18 - `ISleep` / `IWatch` on an interrupt that is connected but not ordered** (no `ISignalDI`, `ISignalDO` or `ITimer` yet) raise `ERR_UNKINO`, reading the sentence "Interrupts which have neither been ordered nor enabled are not permitted." on Instr p. 335 as part of the ERR_UNKINO row ("The interrupt number is unknown.") (`rapid_sys.rs`, `exec_isleep_iwatch`; `interrupts.rs`, `Interrupts::ordered_mut`). Tests: `isleep_on_a_connected_unordered_interrupt_raises_err_unkino`, unit test `sleep_needs_an_ordered_interrupt_that_is_not_safe`.
- **A-M4-b1b-1 - a single interrupt on a signal whose occurrence is discarded while it sleeps can still come once after `IWatch`**: the discarded occurrence does not use up `\Single`'s "once at the most" (`interrupts.rs`, `Interrupts::generate`). This holds for interrupts ordered on a signal (`ISignalDI`, `ISignalDO`) only: a single timer (`ITimer \Single`) runs out once and starts no next run-out (`Interrupts::on_timer`), so a single timer whose run-out falls while it sleeps never comes. The manual says only that such interrupts "are discarded without any trap execution" (ISleep, Instr p. 334) and that with `\Single` "the interrupt occurs once at the most" (ISignalDI pp. 322-324). Tests: unit tests `a_single_interrupt_discarded_while_asleep_can_still_come_once`, `a_single_timer_that_runs_out_while_asleep_never_comes`, and the last part of `isleep_discards_and_iwatch_resumes`. Verify: a controller (M6).
- **A-M4-b1b-2 - a trap routine's return leaves the `IDisable` / `IEnable` flag as the program set it**: an `IDisable` inside a TRAP stays in force after the return, until an `IEnable` (`rapid_sys.rs`, the `IDisable` / `IEnable` arm; `machine.rs`, `trap_ended` does not touch the flag). The manuals say nothing of a trap's return permitting interrupts again. Test: `idisable_inside_a_trap_stays_in_force_after_the_return`. Verify: a controller (M6).
- **A-M4-U15 - A22 is observable (text for A22 as in M4-b1a's notes).** The committed test is `a22_copy_out_overwrites_a_trap_write_documented`: main passes module data `g` (1) as an `INOUT` argument to a routine that waits 1 s; a TRAP during the wait sets `g := 5` and prints it; the routine then prints its own copy `v 1`, and after the return main prints `g 1` (the copy-out wrote the routine's copy back over the TRAP's write). What a controller does is not known. The exec.rs module doc now names this under the copy-in / copy-out boundary.

**The not-yet list** (honest fatal errors, for `docs/decisions.md` next to the ADR on RAPID I/O and interrupt instructions; each test-pinned):

- `ISignalAI` (catalogue p. 308): "ISignalAI is not supported yet (the analog input is sampled, and the manual gives no sample period); the virtual controller orders interrupts with ISignalDI, ISignalDO and ITimer". Source of the reason: Instr p. 310, "At the interrupt subscription time if specified DeltaValue = 0 and after the interrupt subscription time, the signal is sampled."; no sample period on pp. 308-317 (Fact 12).
- `ISignalAO` (p. 318), `ISignalGI` (p. 328), `ISignalGO` (p. 331), `IError` (p. 258), `IPers` (p. 302), `IVarValue` (p. 339; option "Optical Tracking" in the catalogue): "<name> is not supported yet; the virtual controller orders interrupts with ISignalDI, ISignalDO and ITimer". Their semantics were not researched for the brief, so the message states no reason. (The page numbers are the catalogue's, `rapid-core/src/target/rw6_catalog.rs`.) Before, they ended with the generic "procedure 'isignalai' is not available in the virtual controller yet". Test: `isignalai_is_an_honest_not_yet_error` (all seven).
- A signal passed to a routine as a parameter and used in an interrupt or I/O instruction there: "ISignalDI: a signal passed as a routine parameter is not supported yet (name the signal itself in the instruction)" (`exec.rs`, `signal_ref`; also a signal passed on through a conditional wait option, `rapid_sys.rs`, `given_signal`). Before, the message blamed AliasIO. A signal passed to a `VAR` / `INOUT` parameter fails earlier, at the call, with the existing "'diEye' cannot be written or passed by reference (predefined or unknown data)". Test: `isignaldi_on_a_signal_parameter_is_an_honest_not_yet_error`.
- Error recovery with long jump: reading `LONG_JMP_ALL_ERR` anywhere is "error recovery with long jump (LONG_JMP_ALL_ERR) is not supported yet" (since M4-a1); a `RAISE` in a TRAP reaches the system error handler (M4-b1a, reading R1), so no long jump from a TRAP to a recovery point at normal level is possible.
- Pre-existing difference, not fixed (the brief's Risks): the engine searches error handlers routine by routine up the call chain (activation by activation since M4-c2), so an intermediate routine whose handler has no filter catches an error before an error recovery point higher up; the kernel's long-jump search (Kernel 3HAC050946-001 rev L p. 100: "The raised error number is search, starting at calling routine's error handler and to the top of the current call chain. If there is an error recovery point with the raise error number, at any routine in the chain, the program execution continues in that routine's error handler.") looks for a recovery point with that number first. Programs relying on long jump through catch-all handlers behave differently. The exec.rs module doc states it.

**Decisions of this package** (deviations from the brief marked; each the smallest that kept its intent):

1. **Where the rules live.** `interrupts.rs` (neutral) gains `enabled` (permitted when a run starts: Instr p. 256 "IEnable is active by default", p. 257 "Interrupts are always permitted when a program is started from the beginning"), per interrupt `safe` (`\SingleSafe`) and `asleep`, `sleep` / `watch` with `SleepError::{Unknown, Safe}`, and generation that reports `Generated::{Queued, Asleep, Nothing}`. `rapid_sys.rs` spells `ISleep`, `IWatch`, `IDisable`, `IEnable`, the log line "interrupt {n} ignored: ISleep (t=...)" (the brief's wording, also SC-M4-03's), the drop note and the not-yet messages. A queued interrupt is logged "interrupt {n} queued (t=...)" when a TRAP runs (M4-b1a) or interrupts are disabled.
2. **Delivery while disabled.** `IDisable` sets the flag; no TRAP starts while it is off (`Interrupts::deliverable`, `next_deliverable`). After `IEnable` the queued TRAPs start at the entry of the next statement, first in first out (Instr p. 256; Kernel p. 115), one after the other at the same clock. An `IEnable` inside a TRAP permits interrupts, but the next TRAP still waits for the running one to return (Kernel p. 116; `in_trap` is checked apart from `enabled`; test: `ienable_inside_a_trap_does_not_start_the_next_trap_before_the_return`). An `IDisable` inside a TRAP stays in force after the return (A-M4-b1b-2).
3. **(deviation, speed) The cheap look before every instruction.** `Interrupts::waiting()`, which sends the machine's step to its slower path, is now "an interrupt waits while interrupts are permitted, or one did not fit in the full queue". Interrupts held by `IDisable` cost a pure-logic instruction nothing until `IEnable`, and a full queue is still found at the next statement when a program output (not an event) filled it (test: the second half of `queue_overflow_at_30_is_reported`; mutation 3 below).
4. **(deviation) Order of the checks at generation.** The brief lists "skip if asleep, or single and fired". Here a single interrupt that already came is passed over first, silently; then a sleeping one is discarded with its log line. So the log says "ignored: ISleep" only for an occurrence that would otherwise have been generated.
5. **Queue limit.** The limit and its message were written by M4-b1a; this package pins them for the disabled case (`queue_overflow_at_30_is_reported`: `IDisable` and a cyclic `ITimer 0.1`, the 31st occurrence at 3.1 s ends the run, 30 "queued" lines, no TRAP).
6. **The drop note** is written when the program ends (`machine.rs`, `Machine::program_ended`, from the count `Interrupts::drop_all` returns), before "program ended" or the error line, only when something was queued: "note: 2 interrupt(s) still waiting for their TRAP when the program ended were dropped (t=1.000 s; interrupts not handled when execution stops are neglected)". Source: CONNECT, Instr pp. 163-164, "Interrupts that come or have not been handled when program execution is stopped will be neglected." Programs without queued interrupts at the end write nothing new (every golden file unchanged).
7. **The not-yet instructions** are `SysProc::NotYet(name)` in `rapid_sys::sys_proc`, so `exec.rs`'s dispatch is untouched; the run stops before any argument is evaluated.

## Progress

**Done**

- `ISleep`, `IWatch` (`ERR_UNKINO`, `ERR_INOISSAFE`), `IDisable`, `IEnable`; `\SingleSafe` interrupts are safe; log lines for discarded and queued interrupts; the queue limit pinned for the disabled case; queued interrupts dropped at the program's end with a note; the not-yet list (`ISignalAI`, `ISignalAO`, `ISignalGI`, `ISignalGO`, `IError`, `IPers`, `IVarValue`, a signal as a routine parameter); the committed A22 test; the exec.rs module doc and lib.rs status.

**Stubbed (honest)**

- Nothing of the brief's M4-b1b list is left out. Not here by the brief's split: the app side (I/O tab, `io.*` commands, M4-a3a / M4-a3b), interrupts end to end with SC-M4-03 (M4-b2).

**[UNVERIFIED]**

- `openstation-app` was not built or tested in this lane (it is the only crate that depends on virtual-controller; nothing public changed). Backup and station programs with `ISleep`, `IWatch`, `IDisable` or `IEnable` used to stop at that instruction; they now run on.
- Linux and macOS: not run here (CI). The new tests compare times that are literals or sums of short decimals; the one sum of timer periods (0.4 + 0.4 + 0.4) is compared within 1e-9 s, stated in the test; times inside a move are compared with values from the same run.
- A-M4-U10, A-M4-U18, A-M4-b1b-1, A-M4-b1b-2 and A-M4-U15 against a controller or a RobotStudio VC (M6).

**Speed** (`examples/exec_timing.rs`, Windows x86-64, release, 20 runs, this package only; no base build was timed in this session): logic-loop median 137.973 ms, min 135.252 ms (M4-b1a's notes quote median 139.540 ms, min 137.172 ms for 40 runs on the same PC); waits-loop-and-joints median 0.640 ms; zoned-chain median 5.114 ms. Reading: no change above this PC's noise; the per-instruction look reads one more flag (`enabled`) and the overflow slot.

**Mutation checks run this session** (made with the editor, `tests/interrupts.rs` (and the unit tests for 3) run, taken back; `git diff` read after the last one):

1. Delivery ignores `IDisable` (`enabled` left out of `deliverable` and `next_deliverable`): `idisable_holds_timer_interrupts_too`, `idisable_queues_and_ienable_delivers_fifo`, `interrupt_control_runs_are_identical_across_chunkings`, `queue_overflow_at_30_is_reported`, `queued_interrupts_at_program_end_are_dropped_with_a_note`, `queued_items_survive_isleep` fail.
2. A sleeping interrupt generated anyway: `isleep_discards_and_iwatch_resumes`, `interrupt_control_runs_are_identical_across_chunkings`, `queued_items_survive_isleep`, `isleep_on_a_safe_interrupt_raises_err_inoissafe` fail.
3. The overflow left out of `waiting()` and the drop note switched off: unit test `a_full_queue_keeps_its_thirty_and_reports_the_next`, and `interrupt_control_runs_are_identical_across_chunkings`, `queued_interrupts_at_program_end_are_dropped_with_a_note`, `queue_overflow_at_30_is_reported` fail.
4. `\SingleSafe` not safe: `isleep_on_a_safe_interrupt_raises_err_inoissafe` fails.
5. (review fix) A trap's return sets `enabled = true` (`machine.rs`, `trap_ended`): `idisable_inside_a_trap_stays_in_force_after_the_return` fails.
6. (review fix) `enabled` and `in_trap` folded into one flag (a trap's start disables, its return enables, `deliverable` and `next_deliverable` check only `enabled`): `ienable_inside_a_trap_does_not_start_the_next_trap_before_the_return` and `idisable_inside_a_trap_stays_in_force_after_the_return` fail.

**How to run** (from the repository root; quoted from this session's last run):

```
cargo test -p virtual-controller --offline --target x86_64-pc-windows-msvc --no-fail-fast
  unit tests (src\lib.rs):          test result: ok. 149 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.35s
  tests\corpus_motion_settings.rs:  test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
  tests\error_model.rs:             test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
  tests\execlog.rs:                 test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.93s
  tests\golden_rules.rs:            test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
  tests\interrupts.rs:              test result: ok. 48 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
  tests\io.rs:                      test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s
  tests\machine.rs:                 test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.07s
  tests\waits.rs:                   test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
cargo clippy -p virtual-controller --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s)   (no warnings)
cargo fmt --all --check
  (no output, exit 0)
```

Every golden file of `tests/golden` matched unchanged, held exactly (this lane runs on the machine that wrote them; debug build); `git status` shows no golden file changed and nothing was blessed.

New tests:
- `tests/interrupts.rs` (from RAPID text through the frontend): the brief's `idisable_queues_and_ienable_delivers_fifo`, `isleep_discards_and_iwatch_resumes` (also a cyclic timer that keeps counting while asleep), `isleep_on_a_safe_interrupt_raises_err_inoissafe` (handled, unhandled, and a plain `\Single` that can sleep), `iwatch_unknown_raises_err_unkino` (never connected, deleted; unhandled), `isleep_on_a_connected_unordered_interrupt_raises_err_unkino`, `queue_overflow_at_30_is_reported` (from timer events and from program outputs), `queued_interrupts_at_program_end_are_dropped_with_a_note`, `a22_copy_out_overwrites_a_trap_write_documented`, `isignalai_is_an_honest_not_yet_error` (all seven of the list), `queued_items_survive_isleep` (also: `IEnable` does not wake a sleeping interrupt); beyond the brief: `idisable_holds_timer_interrupts_too`, `isignaldi_on_a_signal_parameter_is_an_honest_not_yet_error`, `interrupt_control_runs_are_identical_across_chunkings` (steps of 1 ms, 16 667 µs, 33 333 µs and irregular; same report, TRAP list and canonical execution log); after the review: `ienable_inside_a_trap_does_not_start_the_next_trap_before_the_return`, `idisable_inside_a_trap_stays_in_force_after_the_return`, and a single timer asleep at its run-out in `isleep_discards_and_iwatch_resumes`.
- `interrupts::tests` (5 new unit tests: disabled interrupts queue and wait, sleep and watch, a single interrupt discarded while asleep, a single timer that runs out while asleep, the errors of sleep); the existing ones adapted to the new shapes; `rapid_sys::tests::system_procedure_names` and `trap_and_interrupt_lines` extended.

## Boxes

None. This package closes no acceptance box; it completes the engine side of the interrupt part of the M4 scope line "Interrupts and `TRAP`s; error handlers (`ERROR`, `RETRY`, `RAISE`); `WaitTime`; `WaitDI` handshake semantics" (the app and SC-M4-03 are M4-b2) and is a precondition of M4 box 1 (the north-star demo's TRAP with ISleep / IWatch around the expected detection, closed by M4-d).

## Roadmap rows

None in this package (SC-M4-03 is M4-b2's).
