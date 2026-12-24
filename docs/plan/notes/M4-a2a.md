# M4-a2a - signal matrix, scripted inputs, outputs, blocked waits and motion on the machine

Package notes for the integration step (brief: `docs/plan/m4-signals-interrupts.md`, section M4-a2a and Approach B, C, D, F, H; decisions of record D2, D3, D18; the lead note for this package).
Files changed: `crates/virtual-controller/src/io.rs` (new), `src/exec.rs`, `src/machine.rs`, `src/rapid_sys.rs`, `src/inspect.rs`, `src/lib.rs`, `tests/io.rs` (new), `tests/machine.rs` (two assertions, below), `tests/common/mod.rs` (the removed field), three golden files (below), and one line of `crates/openstation-app/src/imported.rs`.

## Changelog

- **Simulated I/O in the virtual controller.** A run now starts from a signal list (digital, analog and group inputs and outputs, with start values, analog limits and group widths) and from scripted inputs: "at 1.25 s set diReady to 1", or "0.2 s after doTorch becomes 1 set diArcOk to 1", for every time, only the n-th time or from the n-th time on. The I/O tab and the engine commands that edit them come with M4-a3.
- **More RAPID runs.** Programs may now use `SetDO` (with `\SDelay` and `\Sync`), `PulseDO` (with `\High` and `\PLength`), `SetAO`, `SetGO` (with `\SDelay`), `DInput`, `DOutput`, `AInput`, `AOutput`, `GInput`, `GOutput`, signals read directly in expressions (`IF diPart = 1 THEN`), `ErrWrite` and `Break`; before, a run stopped at them with "not available". A program that writes an input, or gives an instruction a signal of the wrong kind, stops with a message that names both kinds. `InvertDO` now marks the time it changed its signal, like `Set` and `Reset`.
- **Things happen at their own times, also while the robot moves.** A scripted input, a delayed output and the end of a pulse are applied at their exact virtual time, also in the middle of a move; a `WaitDI` / `WaitDO` ends at the instant of the change it waits for. Programs without any of this run exactly as before (to the last bit of every time and sample).
- **The I/O trace says where each change came from** (program, delayed output, pulse, scripted input with its number, automatic answer).
- The "would wait forever" error now says how to give the signal a value (a scripted input, or the automatic answer).

For the developers:
- `ExecOptions::simulated_input_s` is gone; `ExecOptions::io: virtual_controller::io::IoSetup` replaces it (`IoSetup::auto_answer_s` is the old value, A30). New public module `virtual_controller::io`: `SignalKind`, `SignalDef`, `UnknownSignals`, `Occurrence`, `Trigger`, `IoRule`, `IoSetup` (with `validate`), `IoSource`, `DEFAULT_GROUP_BITS`. `IoEvent` gains `source: IoSource` (`simulated` stays and equals `source.is_simulated()`). `inspect::Step::Call` gains `signal: Option<String>`.
- A wait and the robot finishing a path are blocked states of the routine activation; the clock moves only in the machine's time step (`Engine::poll`, `Engine::take_instant` in `machine.rs`).

## User guide

Section: Simulation (the paragraph on what a simulated run supports), ready to paste:

> **Signals in a simulated run.** A simulated program can set outputs with `Set`, `Reset`, `InvertDO`, `SetDO` (also `\SDelay` and `\Sync`), `PulseDO` (also `\High` and `\PLength`), `SetAO` and `SetGO`, read signals in expressions (`IF diPart = 1 THEN ...`) and with `DInput`, `DOutput`, `AInput`, `AOutput`, `GInput` and `GOutput`, and wait for a signal with `WaitDI` and `WaitDO`. A wait ends at the moment the signal changes. When nothing in the run can change the awaited signal, the run stops with "would wait forever"; a backup's run answers such waits after its response time (0.5 s unless changed), and the trace marks those values as simulated. `ErrWrite` messages appear in the log with their number (80001, 80002 with `\W`, 80003 with `\I`); `Break` is noted in the log and the run goes on. The options of `WaitDI` / `WaitDO` (`\MaxTime` and the others) are noted and not applied yet.

(The I/O tab, scripted inputs from the window and the `io.*` commands come with M4-a3; until then nothing new can be configured from the window.)

## Decisions and assumptions

Entries for `docs/decisions.md`. The brief's U-numbers get their A-numbers at integration; the code comments carry `A-M4-U2`, `A-M4-U5`, `A-M4-U6`, `A-M4-U7`, `A-M4-U13`, `A-M4-U14`, `A-M4-U20` (the scheme M4-a1 started with `A-M4-U1`) and one new `A-M4-a2a-1`.

**Assumptions (each with `// ASSUMPTION:` in the code):**

- **A-M4-U2 - a wait on a signal ends at the instant of the change** (`machine.rs`, `Engine::wait_over`). Source of the rule it reads: 3HAC050917-001 rev AC p. 1036, "The change is detected with an interrupt, which gives a fast response (not polled)". The delay is taken as 0 s. The same rule will hold for TRAPs (M4-b1a). Verify: controller log time stamps (M6).
- **A-M4-U5 - PulseDO without `\High` on a signal that is already 1** is the honest run error "PulseDO on a signal that is already 1 (name) needs \High here (the manual's figure is not modelled)" (`rapid_sys.rs`): the behaviour is only in figure xx0500002217 on p. 578, which has no text. A write (`Set`, `Reset`, `InvertDO`, `SetDO`, `SetAO`, `SetGO`) on a signal during a pulse cancels the pulse's end, and a second `PulseDO \High` replaces it (`exec.rs`, `Engine::program_write`, `Engine::pulse`); p. 577 Example 3 is ambiguous. Tests: `pulsedo_without_high_on_a_high_signal_is_an_honest_error`, `pulsedo_high_on_a_high_signal_ends_low`.
- **A-M4-U6 - `Set` / `Reset` do not cancel a delayed `SetDO`**: p. 709 names only "a new SetDO" (`Engine::program_write`). Test: `second_setdo_cancels_a_pending_delay` (its last case).
- **A-M4-U7 - the physical I/O delay is 0 s**: the "short delay" of p. 694 and `SetDO \Sync` (p. 708, "the program execution will wait until the signal is physically set") take no time; `\Sync` writes one note per run ("SetDO \Sync waits 0 s: ..."), `rapid_sys.rs`.
- **A-M4-U12 - signal start values from EIO.cfg** (`-Default`, analog limits, group widths): nothing reads EIO.cfg in this package (the app builds no signal list yet); the assumption is the app's, M4-a3a. Recorded here because the brief lists it for this package's decisions.
- **A-M4-U13 - signal values do not carry over between runs**: every run starts from the setup's start values (`machine.rs`, `Engine::begin`). M4-c4 revisits this for live runs (its S13).
- **A-M4-U14 - `Break` in a run without a window** logs `Break (t=... s)` and goes on (`rapid_sys.rs`); the window's services (M4-c4) stop there. Source of the instruction: Kernel p. 135, "The Break (breakpoint) procedure causes a temporary stop of program execution." Test: `errwrite_logs_its_number_and_break_goes_on`.
- **A-M4-U20 - a name outside a backup's signal list** is taken as a digital signal starting at 0, with one note per name and run: "signal X is not in the signal list: taken as a digital signal starting at 0" (`exec.rs`, `Engine::signal_named`). Only a list with `UnknownSignals::Refuse` (a station with its own list, M4-a3a) refuses such a name. Tests: `backup_mode_accepts_unknown_names_with_one_note`, `permissive_mode_accepts_any_name_once_noted`, `signal_list_rejects_unknown_names`.
- **A-M4-a2a-1 (new) - `SetGO` follows `SetDO`'s rule for a delayed change**: a later `SetGO` of the same signal cancels a delayed one that has not happened yet (`rapid_sys.rs`, `exec_setgo`). The manual states the rule for `SetDO` only (p. 709); `SetGO` (pp. 711-713) says nothing either way. Verify on a controller.
- **A30 (update)**: the automatic answer is now `IoSetup::auto_answer_s` (was `ExecOptions::simulated_input_s`) and an event of the queue at `start + answer time`; it answers every `WaitDI` / `WaitDO` whose signal no scripted input sets, as before. Two rules are new with the review of this package: (a) the answer belongs to its wait: it carries a token, like a delayed change and a pulse end, and the end of the wait clears it, so when something else ends the wait first (a delayed `SetDO`, the end of a pulse) the answer never writes the signal later (before the fix, `SetDO \SDelay:=0.1, doClamp, 1; WaitDO doClamp, 1; Reset doClamp;` ended with doClamp = 1, written by the answer at 0.5 s); (b) a wait for a value a digital signal does not hold (anything but 0 or 1, e.g. `WaitDI diA, 2`) gets no answer and one note per run ("the wait on diA for 2 gets no simulated answer: a digital signal is 0 or 1"); the wait then ends only if something else gives the value, else with "would wait forever". The run is not refused at such a wait: what a controller does with it is not stated in the sources (the dionum constant `edge` is 2, p. 1659), so only the simulated cell's own write is held back. The log lines are unchanged ("note: waits on inputs are answered by the simulated cell after its response time (A30)", "WaitSignal x = 1: simulated input after 0.3 s (t=...)").

Sources used for the instructions (all 3HAC050917-001 rev AC, quoted in the brief's Facts and in the code): SetDO pp. 708-709 (value 0 -> 0, any other -> 1; `\SDelay` max. 2000 s and ERR_ARGVALERR beyond; the cancel rule), PulseDO pp. 577-579 (0.2 s default, `\PLength` 0.001-2000 s, `\High`), SetAO pp. 698-699 (ERR_AO_LIM), SetGO pp. 711-713 (0 .. 2^n - 1, ERR_GO_LIM; 23 bits for a `num`, also SysPar p. 344 Number Of Bits default 23), DInput p. 1258, DOutput p. 1269, AInput p. 1153, AOutput p. 1157, GInput p. 1323, GOutput p. 1328, signals in value context p. 1759 (and predefined data winning over a signal of the same name), signal data types signaldi/signaldo (Set p. 694, InvertDO p. 286, WaitDI p. 1037), ErrWrite pp. 208-209 (80001/80002/80003), Default Value SysPar p. 330 (start value 0; allowed 0 or 1, analog min..max, group 0..2^size-1).

**Decisions of this package** (deviations from the brief marked; each the smallest that kept its intent):

1. **Motion as a blocked state, without touching the planners' arithmetic.** `flush_joints` / `flush_cartesian` start a path at `Engine::planned_end()` (the clock, or the end of a path played earlier in the same instruction) and write `Engine::motion_until = start + duration` instead of `clock += duration`; the step that played the path then puts the top activation in `WaitKind::Motion` until `motion_until` (one place, the end of `Engine::step_once`, which covers the flush micro-step, a move to a stop point, an instruction that fails after playing the queue, and a handler entered then). The program-end flush and a failed program wait for the robot in `Engine::poll_robot`, without an activation. With no event the time step sets the clock to exactly `start + duration`, the same `f64` as before (proved by the golden files, below).
2. **(deviation) The program counter during a wait for the robot.** After a flush micro-step it stays on the instruction that asked for the queue (as the brief says); after a move to a stop point it is already on the next instruction (the move has been executed; the next instruction waits for the robot). M4-c4's PP view reads it from there.
3. **(deviation) Hold samples.** The brief has `take_instant` push a hold sample at every instant. They are pushed by the end of a timed wait or a wait on a signal, exactly where and when the engine pushed them before (also the zero-length one), so the trajectory of every run without events is bit-identical. An instant inside a motion pushes nothing (the path's samples are there already).
4. **(deviation) Program writes stay in the trace when the value does not change.** The brief: "no event when the value is unchanged (edges only)". `Set` on a signal that is already 1 was always traced, and the golden files hold such writes; so every write an instruction makes is traced and logged, and only the scripted inputs that watch a signal react to edges only. Events (scripted inputs, automatic answers, delayed outputs, pulse ends) are traced only when they change the value (SC-M4-02's "makes no event: the value is already 0").
5. **(deviation) The "not in the signal list" note only when a list exists.** Without any list (old stations, every unit test, a backup before M4-a3a passes its EIO.cfg), every name is a signal and nothing is noted; otherwise every run that sets a signal would get a new note line.
6. **(deviation) The virtual-time limit at a wait.** A wait on a signal whose next event lies past the limit ends the run there with "virtual time limit exceeded" (the brief: every `n > max_virtual_s`). A timed wait or a path that ends past the limit still ends at its own time, and the next instruction reports the limit, as before (`a_wait_longer_than_the_observer_can_count_does_not_hold_the_run` pins that); but no event past the limit is applied on the way (`Engine::pump` takes events only up to `min(clock, max_virtual_s)`, and the time step does not stop at their instants: `Engine::{event_horizon, event_due, next_event}`). So scripted inputs that keep answering each other cannot fill the trace during a long wait (review finding: `WaitTime 20000` with a 0.05 s oscillator made 400 001 trace entries before the limit was reported; now about 12 000, all at or before 600 s). Test: `events_past_the_time_limit_do_not_flood_a_long_wait`. A change ordered for later than the limit is counted in the end-of-run note of decision 12, like one ordered for after the end of the run.
7. **(deviation) The stop flag and the progress cell at instants inside a wait only** (not at the instant that ends it): there the next instruction looks at both, as before (`stop_flag_still_stops` and `progress_still_reported` pin the instruction count and the progress values). A long wait woken by many events stays stoppable (`a_stop_during_a_long_wait_on_events_ends_it_there`).
8. **A wait writes its log line when it is over** (the brief's "completion records"). Before, the line was in the log from the start of the wait (with the end time in its text), so an observer saw it early. The end-of-run logs are unchanged; one mid-run assertion of `tests/machine.rs` changed with this (below).
9. **Record times.** A record without a time of its own is at `planned_end()`: for the notes an instruction writes after it played a path (a `MoveJ` target's configuration note after the queue was played) that is the path's end, where the old clock was; an event's records are at the clock (its own time, also inside a motion). Consequence for the execution log: an event applied while the robot moves is recorded after the move's record (written when the path was planned, stamped with the move's end), with an earlier time. **For M4-c4**: the execution log's times are no longer ascending once events happen during motion; "remove records with t_us > now_us" must filter, not cut at the first later record. The handled-error line "error ... handled in ... (t=...)" uses the same rule.
10. **(deviation) `WaitSignal` accepts a digital input or output.** The IR has one wait for `WaitDI` (signaldi) and `WaitDO` (signaldo) and D3 keeps the IR unchanged, so the engine cannot tell them apart; any other kind is refused.
11. **(deviation) The signal walk's shape.** `io::signal_names(module, is_signal_arg)` returns the lower-case identity with the name as first written (`BTreeMap`), and `is_signal_arg(callee, ArgAt)` takes `ArgAt::Positional(n)` or `ArgAt::Named(option)` so that `\TimeOutSignal`, `\TimeOutGOSignal` and `\UIActiveSignal` are found too (the brief's `Fn(&str, usize)` cannot name an option). It walks routine bodies, backward and undo handlers, error handlers and their filters, slot and data initializers, and every expression; inspect's walker covers only top-level instructions, so it was not reused.
12. **Output changes after the end of a run** (the end of a pulse ordered by the last instruction, a delayed `SetDO` beyond the end) are not applied; the run ends when the program and the robot have, and one note says how many changes are missing ("note: N output change(s) the program ordered for later ... are not in the trace"). Test: `output_changes_after_the_end_of_the_run_are_noted`.
13. **`ErrWrite` and `Break`** are built here (Approach F, which the brief assigns to M4-a2a; U14 is in this package's list). `Break` is spelled in RAPID text only for RobotWare 6 targets: rapid-core's checker reads BREAK as the RobotWare 7 loop statement for its default target, so the test inserts the instruction as IR.
14. **Speed.** The wait state is boxed (`Option<Box<Blocked>>` on an activation, `Step::Block(Box<Blocked>)`), and the machine's loop and `step_once` look at the event queue and the wait only through two compares when nothing is due (`Engine::step_ready` is the instruction path). Measured below.
15. **Golden files.** Three files change because the brief changes what a report holds; each diff was read line by line before it was blessed (`OPENSTATION_BLESS=1`, debug build, only these tests run):
    - `tests/golden/exec/an_unmet_wait_is_an_honest_error.txt`: the brief replaces the tail of the "would wait forever" message (two lines: the error and its log line).
    - `tests/golden/exec/io_trace_is_ordered_on_the_virtual_clock.txt`: the brief's "InvertDO pushes a mark (fix)": `marks: 2` -> `marks: 3`, one added line `0.5 to 0.5 (at 0..0)`. Nothing else.
    - `tests/golden/programs/waits-loop-and-joints.txt`: the same fix for the three `InvertDO` of the loop: `marks: 13` -> `marks: 16` and three added instant marks at 0.6385..., 0.8885..., 1.1385... (at 200..212). Nothing else.
    Before those two report changes were made, all 99 golden files matched unchanged with Motion, WaitTime and the automatic answer already running as blocked states and heap events (run saved by the author; `git diff --stat -- crates/virtual-controller/tests/golden` printed nothing then).
16. **Existing tests changed** (each by what the brief changes): `rapid_sys::tests::system_procedure_names` (`SetDO` is a system procedure now, and the new ones are listed); `tests/machine.rs::a_wait_longer_than_the_observer_can_count_does_not_hold_the_run` (while the wait runs the log ends with "program started: main"; decision 8); `tests/machine.rs::motion_marks_hold_the_moves_alone` (16 marks, the three `InvertDO` marks; decision 15); `inspect` tests (`Step::Call` has `signal`); `exec::tests::a_simulated_cell_answers_waits_after_its_response_time` and the program `waits-loop-and-joints` use `io.auto_answer_s` (same golden files).

**Public items changed** (the integrator builds the app first):
- Removed: `exec::ExecOptions::simulated_input_s`.
- Added: `exec::ExecOptions::io`, `exec::IoEvent::source`, `inspect::Step::Call::signal`, module `io` with the types listed in the changelog.
- `machine::Machine::clock_s` keeps its meaning ("the end of everything planned so far", now also a timed wait that has begun); `Machine::report` / `into_report` sort marks by start and the trace by time (a no-op for every run without events during motion).
- App: `crates/openstation-app/src/imported.rs`, in the `ExecOptions` literal of the backup run (`ImportedCell` sim job, the line `simulated_input_s: self.response_s,`): now `io: virtual_controller::io::IoSetup { auto_answer_s: self.response_s, ..virtual_controller::io::IoSetup::default() },`. A search of the whole repository for `simulated_input` finds no other code use (the matches left are the app's `simulated_inputs` statistics field, unrelated, and the plan briefs and `docs/decisions.md`). No app test names the removed field.

## Progress

**Done**

- `io.rs`: the setup types and `IoSetup::validate`; the run state `IoState` (signals by id, the When rules with their counts, the event queue ordered by time then scheduling order, tokens for delayed changes, pulse ends and automatic answers, the 10 000-events-per-instant guard); `signal_names` (the walk).
- `machine.rs`: `Activation::blocked`, `Blocked`, `WaitKind { Motion, Time, Signal }`, `Poll`, `Engine::{pump, poll, poll_robot, take_instant, settle_motion, finish_wait, step_ready}`; the machine loop takes instants only up to the observer's time; functions in expressions take their instants without an observer (S10 still holds); the I/O state is built and checked at the start of every run; marks and trace sorted in the report.
- `exec.rs`: `ExecOptions::io`, `IoEvent::source`, signal reads in expressions (after `ERRNO`, `LONG_JMP_ALL_ERR`, `sysdata` and `rapid_sys`; a misspelt name stays an unknown-name error), `signal_ref` (kinds, AliasIO data refused), `Set` / `Reset` / `InvertDO` with kind checks (InvertDO marks), `WaitDI` / `WaitDO` entry and completion without options, the automatic answer through the queue, the new "wait forever" tail, the signal functions, the module doc.
- `rapid_sys.rs`: `SetDO`, `PulseDO`, `SetAO`, `SetGO`, `ErrWrite`, `Break`, the signal data type names, the kind message, `is_signal_arg`, `signal_function`.
- `inspect.rs`: `Step::Call::signal`.

**Stubbed (honest)**

- Nothing of the brief's M4-a2a list is left out. By the brief's split, not here: the wait options (`\MaxTime`, `\TimeFlag`, `\ErrorNumber`, `\TimeOutSignal`, `\PollRate`, `\InPos` on `WaitDI` / `WaitDO`, still noted as "ignored (v1)") and `WaitUntil` (M4-a2b); interrupts (M4-b1a/b1b); the app's signal list from EIO.cfg, saving, the `io.*` commands, the golden traces in the app and SC-M4-02 (M4-a3a); the I/O tab (M4-a3b).

**[UNVERIFIED]**

- `openstation-app` was not built or tested in this lane. Its one changed line is above; it uses no other removed item. Backup runs keep the 0.5 s answer and pass no signal list, so their behaviour is unchanged except that programs with `SetDO`, `PulseDO`, `SetAO`, `SetGO`, the signal functions, `ErrWrite` or `Break` now run where they stopped before (station paths with free RAPID at hook points, `program.rs:94`, process templates with I/O hooks). The brief asks to re-run SC-M7-02 and compare backup cycle times before and after: the integrator's (the engine side is covered by the unchanged golden files).
- Linux and macOS: not run here (CI). The new tests compare runs of the same build with each other or assert times that are sums of short decimal numbers; they hold on any system. The golden-file test skips the comparison in an optimized build, as the M4-c2 files require.
- A-M4-U2, U5, U6, U7, U13, U14, U20, A-M4-a2a-1 against a controller or a RobotStudio VC (M6).

**Speed** (`examples/exec_timing.rs`, Windows x86-64; the base commit's example and this package's built in turn and run alternately; other work was running on this PC; medians of 20 runs per round, the most reliable figure is the minimum across rounds):

| Program (release) | base min / medians (ms) | this package min / medians (ms) |
|---|---|---|
| logic-loop (800 002 instructions, no I/O) | 125.6 / 130.9, 128.7, 132.4 | 131.9 / 139.4, 134.5 (two noisy rounds at 157) |
| zoned-chain (5.9 s of motion) | 4.69 / 5.12, 5.01, 4.80 | 4.63 / 4.94, 4.76 |
| zoned-chain-half-speed | 6.77 / 7.12, 7.07, 6.91 | 6.77 / 7.03, 6.85 |
| function-with-motion | 4.25 / 4.31, 4.29, 4.36 | 4.17 / 4.29, 4.31 |
| waits-loop-and-joints | 0.58 / 0.60, 0.58, 0.59 | 0.57 / 0.61, 0.58 |

Debug build (logic-loop with 20 000 passes, 10 runs a round): logic-loop 87.0, 89.0, 87.7 ms -> 95.1, 96.2, 96.0 ms (+9 %); calls-and-handlers (48 instructions) 0.088 -> 0.098 to 0.107 ms (the walk over the program and the I/O state, built once per run); zoned-chain 23.6, 23.6, 23.8 -> 23.8, 24.6, 24.2 ms; waits-loop-and-joints 3.19, 3.16, 3.10 -> 3.11, 3.29, 3.21 ms.

Reading: programs whose time goes into motion and waits run as fast as before. Pure logic costs about 5 to 8 % more in an optimized build (about 9 ns of the 157 ns an interpreted instruction took). The first version cost 21 %; boxing the wait state and checking the queue and the wait with two compares on the instruction path took it to this. A probe build without those two compares measured 133 ms against 135 ms, so the compares cost about 1.5 %; the rest is not one line (code layout of the larger step). The time step itself runs only when something is due or waits.

After the review fixes (the instruction path now asks `Engine::event_due`, the queue's head against `min(clock, max_virtual_s)`: one compare more), three release rounds of 20 runs: logic-loop min 133.6, 132.1, 135.1 ms (medians 143.3, 135.1, 144.8; other work was running); zoned-chain min 4.99, 5.02, 4.96 ms; waits-loop-and-joints min 0.606, 0.607, 0.612 ms. Within the noise of the figures above.

**Mutation checks run this session** (made with the editor, the tests run, taken back; the last full run below is after all of them):

1. The time step takes the next event instead of the earlier of the event and the wait's end: `motion_and_waittime_without_events_keep_the_m4_c2_goldens`, `input_during_a_motion_is_stamped_inside_the_motion`, `second_setdo_cancels_a_pending_delay`, `pulsedo_high_on_a_high_signal_ends_low` (tests/io.rs) and `machine::tests::blocked_wait_keeps_the_pc_on_the_wait_instruction` fail.
2. The automatic answer also for a signal a scripted input sets: `auto_answer_still_answers_undriven_inputs` fails.
3. An event's records at the end of the path instead of the clock: `input_during_a_motion_is_stamped_inside_the_motion` fails ("assertion failed: records[input].t_us < records[second_move].t_us").
4. `FromNth(n)` answering from n + 1: `nth_occurrence_rule_skips_the_others` and `io::tests::occurrences_count_from_one` fail.

After the review (same method):

5. The automatic answer applied whatever its token: `a_wait_ended_by_a_delayed_output_gets_no_late_answer` and `a_wait_ended_by_a_pulse_end_gets_no_late_answer` fail.
6. Events past the time limit taken again (the horizon moved out to `max_virtual_s * 1e9`): `events_past_the_time_limit_do_not_flood_a_long_wait` fails.
7. An answer also for the value 2: `a_wait_for_a_value_a_digital_signal_cannot_hold_gets_no_answer` fails.

**How to run** (from the repository root; quoted from this session's last run):

```
cargo test -p virtual-controller --offline --target x86_64-pc-windows-msvc --no-fail-fast
  unit tests (src\lib.rs):          test result: ok. 136 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.16s
  tests\corpus_motion_settings.rs:  test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
  tests\error_model.rs:             test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
  tests\execlog.rs:                 test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.61s
  tests\io.rs:                      test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s
  tests\machine.rs:                 test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.73s
cargo test --release -p virtual-controller --offline --target x86_64-pc-windows-msvc --no-fail-fast
  the same six: 136, 4, 7, 9, 36 and 14 passed (golden files are not compared in this build; run before the review fixes, which added four tests to tests\io.rs)
cargo clippy -p virtual-controller --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings
  Finished `dev` profile [unoptimized + debuginfo] target(s)   (no warnings; exit 0)
cargo fmt --all --check
  (no output, exit 0)
cargo run --release -p virtual-controller --example exec_timing
  exec_timing: program=logic-loop runs=20 median=134.476ms min=131.923ms max=140.255ms instructions=800002 ns_per_instruction=168.1 ...
```

New tests:
- `tests/io.rs` (from RAPID text through the frontend): the brief's `signal_list_rejects_unknown_names`, `permissive_mode_accepts_any_name_once_noted`, `program_cannot_write_an_input`, `di_reads_in_if_and_assignment`, `dinput_and_doutput_return_values`, `setdo_sdelay_changes_later_and_execution_continues`, `second_setdo_cancels_a_pending_delay`, `setdo_sdelay_over_2000_raises_err_argvalerr`, `pulsedo_default_length_is_0_2_s`, `pulsedo_high_on_a_high_signal_ends_low`, `pulsedo_without_high_on_a_high_signal_is_an_honest_error`, `setgo_outside_bits_raises_err_go_lim`, `setao_outside_limits_raises_err_ao_lim`, `at_rule_sets_an_input_at_its_time`, `when_rule_answers_an_output_after_its_delay`, `nth_occurrence_rule_skips_the_others`, `zero_delay_rule_loop_is_reported`, `waitdi_already_true_takes_no_time`, `waitdi_ends_at_the_input_event_time_not_polled`, `waitdi_forever_without_events_is_an_honest_error`, `auto_answer_still_answers_undriven_inputs`, `input_during_a_motion_is_stamped_inside_the_motion`, `marks_and_trace_are_sorted_by_time`, `same_setup_gives_byte_identical_log_and_trace`, `signal_read_before_any_signal_instruction_is_known`, `misspelt_variable_is_still_an_unknown_name_error`, `predefined_data_wins_over_a_signal_of_the_same_name`, `backup_mode_accepts_unknown_names_with_one_note`, `waitdo_is_still_auto_answered`, `aliasio_signal_variable_is_an_honest_error`, `motion_and_waittime_without_events_keep_the_m4_c2_goldens` (every golden program with a scripted input queued past its end, so every wait and path is ended by the time step choosing between the queue and its own end: the golden files to the last bit, and the same report as without it), `io_runs_are_identical_across_chunkings` (steps of 1 ms, 16 667 µs, 33 333 µs and irregular steps; same report and canonical execution log; nothing seen before its time); beyond the brief: `errwrite_logs_its_number_and_break_goes_on`, `output_changes_after_the_end_of_the_run_are_noted`, `a_stop_during_a_long_wait_on_events_ends_it_there`, `simulated_is_rule_or_answer`; from the review: `a_wait_ended_by_a_delayed_output_gets_no_late_answer` (also a second wait on the same signal, which the first wait's answer must not end, and the machine in 70 ms steps), `a_wait_ended_by_a_pulse_end_gets_no_late_answer`, `a_wait_for_a_value_a_digital_signal_cannot_hold_gets_no_answer`, `events_past_the_time_limit_do_not_flood_a_long_wait` (also the machine in 1000 s steps).
- `machine::tests::blocked_wait_keeps_the_pc_on_the_wait_instruction` (the stack's top activation during a timed wait and a wait on a signal: pc, span, kind, end; the planned end and the clock).
- `io::tests`: `validate_accepts_a_plain_setup_and_refuses_each_problem`, `occurrences_count_from_one`, `events_leave_the_queue_by_time_then_by_order`, `group_limits_follow_the_width`; `rapid_sys::tests::signal_arguments_and_functions`; `inspect::tests::calls_of_signal_procedures_name_their_signal`.
- `exec::tests::a_simulated_cell_answers_waits_after_its_response_time` is ported to `io.auto_answer_s` and gives the same golden file.

## Boxes

None. This package closes no acceptance box; it delivers part of the M4 scope lines "Simulated I/O: configurable signal matrix (digital/analog), settable from the UI and from test scripts" (the engine side; the UI and the commands are M4-a3) and "`WaitTime`; `WaitDI` handshake semantics", and is a precondition of M4 box 1 (closed by M4-d).

## Roadmap rows

None in this package (SC-M4-02 is M4-a3a's).
