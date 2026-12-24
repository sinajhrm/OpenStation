# M4 signals, scripted inputs, waits, the ERR table, interrupts and TRAPs - brief

**Packages:** M4-a, M4-b (refined below into M4-a1, M4-a2a, M4-a2b, M4-a3a, M4-a3b, M4-b1a, M4-b1b, M4-b2; in the decisions' serial order "M4-a2" means M4-a2a then M4-a2b, and "M4-b1" means M4-b1a then M4-b1b) - **Closes:** no acceptance box on its own; it delivers the M4 scope lines "Simulated I/O: configurable signal matrix (digital/analog), settable from the UI and from test scripts, watchable in a signal panel" and "Interrupts and `TRAP`s; error handlers (`ERROR`, `RETRY`, `RAISE`); `WaitTime`; `WaitDI` handshake semantics", and it is a precondition of box 1 "The north-star demo ... runs headless in CI, asserting final joint state, complete I/O trace, and cycle time within tolerance" (closed by M4-d) - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 34 facts confirmed (every quoted sentence was found on the cited page of the same PDFs, re-extracted page by page), 4 corrected or completed (Facts 15, 16, 17, 18: page range, missing manual sentences that change the design), 0 moved to unverified; 7 facts added (35-41); 9 code facts added to "What exists" and 1 wrong code reference fixed (archive.rs); 4 assumptions added (U17-U20), U4/U12/U16 reworded with their evidence; design changes marked **[2nd pass]** below (backups keep accepting unknown signal names, auto-answer keeps answering WaitDO, predefined data wins over signal names, signal names are pre-scanned, `LONG_JMP_ALL_ERR` is not numbered, `StationOp::SetSignal` is implemented, golden traces live in the app's tests, both E2E scenarios made exact).

**Reconciled with the plan 2026-12-23:** waits and TRAPs are re-designed onto M4-c2's resumable machine (a wait is a `Blocked` state of an activation, a TRAP is a pushed activation, no nested `run_routine`, no waiting Rust loop) in the decided `exec.rs` order (M4-a1 before the machine, M4-a2 and M4-b1 after M4-c2 and M4-c3), the RAPID spelling moves into `rapid_sys.rs` with neutral `io.rs`/`interrupts.rs`/`faults.rs` and an ADR (D3), the oversized packages are split so every core package stays core-only, and the I/O commands, Spec kinds, bless helper, CI coverage and public-repository rules follow the decisions of record.

Sources used: `crates/virtual-controller/src/*` (all of `exec.rs`), `crates/program-ir/src/ir.rs`, `crates/rapid-core/src/{lower.rs,check.rs,target.rs,target/rw6_catalog.rs}`, the app's I/O code, `docs/decisions.md` A18-A34, `docs/plan/m4-services.md` (the resumable machine, M4-c2; the execution log, M4-c3; "Reconciliation with M4-a / M4-b"), and local copies of the official ABB PDFs fetched in an earlier session: kernel 3HAC050946-001 rev L (RW 6.16.03), instructions 3HAC050917-001 rev AC (RW 6.16.04), system parameters 3HAC050948-001 rev AD. In all three PDFs the printed page number equals the PDF page index (checked: kernel "8 Interrupts" is printed p. 115 on PDF page 115; instructions "3.27 errnum" printed p. 1665 on PDF page 1665). The `rw6_catalog.rs` page numbers are these printed pages. The instructions manual's library link is recorded in `docs/plan/m3-tests-motion.md:95` (https://library.e.abb.com/public/c74d669abbda47debfa11262540152d6/3HAC050917%20TRM%20RAPID%20RW%206-en.pdf, signed, may expire; library entry https://library.abb.com/r?cid=9AAC182831). The kernel and system-parameter PDFs have no recorded URL; the same revisions were used.

## What exists

Line numbers below are those of 2026-12-23. M3-c1..c4, M3-c6, M4-a1, M4-c2 and M4-c3 edit `exec.rs` before M4-a2a starts (D2), so find code by function name, not by line.

Virtual controller (`crates/virtual-controller/src/exec.rs`, one-shot `execute()`, single virtual clock `Engine::clock`):

- `ExecOptions` (exec.rs:54-86): entry, budgets, `sample_dt`, `speed_override`, `base_pose`, `start_joints`, `simulated_input_s: Option<f64>` (A30, exec.rs:71-78), `stop`, `progress_ms`. No signal list, no scripted inputs.
- Signals are a `HashMap<String, f64>` keyed by lowercase name (exec.rs:363). Any name is accepted; unknown signals read as 0. There is no signal type, no initial value, no range.
- Flush rule (exec.rs:681-695): every instruction except Assign/Jump/JumpIfNot/Return/Motion/RETRY/TRYNEXT/CONNECT/call-to-module-routine flushes the look-ahead motion queue first (A28).
- `SetSignal` (Set/Reset, exec.rs:732-745): evaluates value (bool or num), `drive_signal` (exec.rs:1433-1446) writes the map, pushes `IoEvent{simulated:false}`, logs `Set {name} := {v} (t=..)`, pushes an instant mark.
- `InvertSignal` (exec.rs:746-756): inverts the map value; no mark is pushed (inconsistent with Set).
- `WaitSignal` (WaitDI/WaitDO, exec.rs:757-827): every `\Name` extra (including `\MaxTime`, `\TimeFlag`) is ignored with a one-time note (exec.rs:767-771). If the value already holds it continues; else, if `simulated_input_s` is `Some(d)`, the clock jumps by `d`, the signal is set to the awaited value and logged as a simulated input (exec.rs:779-814); else the run ends with the fatal "would wait forever" error (exec.rs:816-825).
- `WaitTime` (exec.rs:828-855): `\InPos` ignored with a note; clock += s; pushes a hold sample; logs.
- `RAISE` (exec.rs:856-866): no 1..90 range check. RETRY/TRYNEXT (exec.rs:867-868). EXIT logs and stops (exec.rs:869-872).
- `CONNECT` (`InstrKind::BindInterrupt`, exec.rs:873-879): logs the note "CONNECT noted, but interrupts never fire in this run"; the intnum variable is not written. Calling a TRAP is refused (exec.rs:898-903). No interrupt ever fires.
- Error handling in `run_routine` (exec.rs:563-661): a `Flow::Raised` looks for the routine's handler, checks the `ERROR (...)` filter (exec.rs:635-650), sets `ERRNO`, runs the handler; RETRY goes back to the failed pc, with a limit of 64 retries per handler run (exec.rs:603-606); falling off the handler end is fatal (kernel §7.1, correct). A `Raised` that happens while already in the handler is passed up to the caller (exec.rs:623-628), which is right for a code-less `RAISE` but wrong for any other error inside a handler (see Facts 13).
- External procedures (exec.rs:1003-1043): only `TPWrite` and `Stop`. `TPWrite` inserts a space before a `\Num` value (exec.rs:1023-1027); the manual's example has none (Fact 30). Every other procedure (SetDO, PulseDO, WaitUntil, ISignalDI, ITimer, IDelete, ...) is the fatal "procedure 'x' is not available in the virtual controller yet".
- Reads of external names (exec.rs:1584-1634): `ERRNO` (error if never set), else `sysdata::lookup`, else "unknown name". A signal name in an expression (`IF di1 = 1`) is therefore an error today. `sysdata.rs` has speeds, zones, `fine`, `tool0`, `wobj0`; no `ERR_*`, no `high/low/edge`, no `INTNO`.
- Built-in functions (exec.rs:2113-2189): `Abs`, `Offs`, `Present` only; no `DInput`/`DOutput`.
- Faults (division by zero exec.rs:2049-2057 and 2075-2077, bad index exec.rs:1500-1505, missing optional parameter exec.rs:1645-1649, function without RETURN exec.rs:1941) are fatal `RunError`s, never `ERRNO` errors (A19).
- Motion: `flush_motion` plans the whole queued path, appends all samples, then `self.clock += plan.duration` (exec.rs:1264-1279); `play_joint_move` likewise (exec.rs:1384-1407). Nothing can happen "during" a motion.
- `RunReport` (exec.rs:167-186): log, `io_trace: Vec<IoEvent>`, cycle time, final joints, trajectory, TCP trace, instruction count, marks, error. `IoEvent` (exec.rs:130-140) has `t, name, value, simulated`.
- Tests: `io_trace_is_ordered_on_the_virtual_clock`, `an_unmet_wait_is_an_honest_error`, `a_simulated_cell_answers_waits_after_its_response_time` (exec.rs:2610-2705), handler tests (exec.rs:3034-3133).
- `inspect.rs:85-120` outline steps `SetSignal`, `WaitSignal`, `WaitTime`, `Call{name}`; collection at inspect.rs:310-339 (SetDO etc. appear only as `Call` without their signal). The app matches `Step::Call { name, .. }` (imported.rs:1805, imported/delete.rs:120), so adding a field there does not break it.
- **[2nd pass]** `signal_name` (exec.rs:2206-2217) accepts only a projection-free `Load` of an `External` name. A signal declared in RAPID as data (`VAR signaldo x;` connected with `AliasIO`) is module data, so today every signal instruction on it fails with "the signal must be a configured signal name". This brief keeps that, with a clearer message (Approach F).
- **[2nd pass]** `ArgIr` has three variants (ir.rs:451-476): `Positional`, `Named { name, value: Option<ExprIr>, span }` and `Conditional { name, param, span }` (`\Name ? param`). The current wait code ignores `Conditional`; the new option parser must resolve it (present only when the caller's optional parameter is present).
- **[2nd pass]** The flush list at exec.rs:681-695 also skips `SkipFailed` (TRYNEXT); every `CallProcedure External` (TPWrite, and later SetDO, WaitUntil, ISignalDI ...) flushes the motion queue, so `WaitUntil \InPos` and `IDelete` after a move always see a standing robot.
- **[2nd pass]** The module doc comment (exec.rs:25-33) lists the v1 boundaries "runtime faults end the run ... an unmet WaitDI/WaitDO is an error ... interrupts never fire"; it must be rewritten with these packages.
- `ExecOptions` literals: imported.rs:3034-3047 is a **full** struct literal without `..ExecOptions::default()`, so every new `ExecOptions` field breaks the app's build unless that literal is touched; program.rs:1188-1195 and the exec.rs tests (exec.rs:2688, 2991, 3014) use `..ExecOptions::default()`.

What exists when M4-a2a starts (planned by `docs/plan/m4-services.md`, landed before it per D2; check the merged code, the names below are that brief's):

- `crates/virtual-controller/src/machine.rs` (M4-c2): `Machine { core: Engine, stack: Vec<Activation>, state, now_us, .. }`, `Activation { frame, in_handler, pc, failed_pc, errno, depth, on_return }`, `OnReturn { Entry, Procedure { writebacks, call_span } }`, `step_once` (one IR instruction of the top activation, the activation popped while it runs), the flush micro-step (`Progress::Flushed`), `run_nested` (functions in expressions run to completion on the same stack), `advance_to_us(t_us)` / `advance_to_end()`; `execute()` = `Machine::new(..).advance_to_end()` + report. Error unwinding goes activation by activation. M4-c2 keeps M4-a1's engine-level retry counter in `core` (see Approach E).
- `crates/virtual-controller/src/execlog.rs` (M4-c3): `LogKind { Start, Exec, Move, Io, Wait, Print, Note, Control, Error, End }`, `Engine::record(kind, span, text)` replacing every `log.push` (it appends to `RunReport::log` and to `RunReport::exec_log`), canonical text with integer-microsecond times.
- Golden fixtures of the pre-machine engine under `crates/virtual-controller/tests/golden/` (M4-c2), blessed with `OPENSTATION_BLESS=1`.

IR and frontend:

- `program-ir/src/ir.rs:333-360`: `SetSignal{signal,value}`, `InvertSignal{signal}`, `WaitSignal{signal,expected,extras}`, `WaitTime{seconds,extras}`; ir.rs:392-398 `BindInterrupt{interrupt: Place, handler: Callee}`; ir.rs:200 `RoutineKindIr::EventHandler` (TRAP). ADR-006: unrecognised and brand-specific instructions lower to `CallProcedure{callee: External(name), args}` (ir.rs:322-329).
- `rapid-core/src/lower.rs:921-925`: `Set`/`Reset`/`InvertDO` lower to SetSignal/InvertSignal (no optional args allowed, lower.rs:1100-1112), `WaitDI`/`WaitDO` to WaitSignal with extras (lower.rs:1137-1161), `WaitTime` to WaitTime (lower.rs:1165-1180). Everything else (`SetDO`, `PulseDO`, `SetAO`, `SetGO`, `WaitUntil`, `ISignalDI`, `ITimer`, `IDelete`, `ISleep`, `IWatch`, `IDisable`, `IEnable`, `ResetRetryCount`, `ErrWrite`, `Break`) lowers to `CallProcedure External` with positional/`Named`/switch args (lower.rs:926-929). `CONNECT` lowers to BindInterrupt (lower.rs:602-622); `TRAP` to EventHandler (lower.rs:186).
- `rapid-core/src/check.rs`: alias types `errnum`, `intnum`, `dionum` (check.rs:103-134); CONNECT needs a TRAP after WITH (check.rs:1383-1397) and a num/intnum module variable or VAR/INOUT parameter (check.rs:1653); a TRAP cannot be called (check.rs:1778-1782). Undeclared names (signals, `ERR_*`) are not errors (A9).
- `rapid-core/src/target.rs:1090-1107`: `WaitUntil \ErrorNumber` and `\TimeOutSignal|\TimeOutGOSignal|\TimeOutGOValue` on WaitUntil/WaitDI/WaitDO/... exist only from RW 6.14. `rw6_catalog.rs` already has rows (with pages) for every instruction this brief needs: Set 694, Reset 613, SetDO 708, SetAO 698, SetGO 711, PulseDO 577, InvertDO 286, WaitDI 1036, WaitDO 1042, WaitTime 1080, WaitUntil 1082, DInput 1258, DOutput 1269, CONNECT 163, ISignalDI 322, ISignalDO 325, ISignalAI 308, ITimer 336, IDelete 255, IDisable 256, IEnable 257, ISleep 334, IWatch 342, ErrWrite 208, TPWrite 884, Stop 819, EXIT 211, Break 53, RETRY 624, ResetRetryCount 620, intnum 1687, errnum 1665. **No catalogue rows are missing.**

App:

- `imported.rs:51` `DEFAULT_RESPONSE_S = 0.5`; `imported.rs:1141` `ImportedCell::response_s: Option<f64>` feeds `simulated_input_s` (imported.rs:3034-3047).
- `imported.rs:395-442` `SignalKind {Di,Do,Ai,Ao,Gi,Go,Other}` and `expected_by` (A34); `imported.rs:444-495` `IoConfig::parse` reads `EIO_SIGNAL` `-Name`, `-SignalType`, `-Device` from `SYSPAR/EIO.cfg`; `imported.rs:497-524` `SignalUse`, `IoIssue`.
- `imported.rs:3146-3200`: output on-time statistics from the trace (uses `IoEvent::simulated`).
- `program.rs:1188-1195`: station runs use `ExecOptions::default()` plus base/start/stop/progress (no I/O at all).
- `ui/cell.rs:2238-2370`: the I/O tab, **backup only**: EIO.cfg signals, the program's signal instructions, problems, value at the playback time. `ui/controller.rs:171-176`: the Controller ribbon's I/O button works only when a backup is open. Station mode has no I/O tab (breaks the same-window rule once signals exist).
- Engine: `api/commands.rs:726-731` `simulate entry=` is the only run command; no `io.*` command exists.
- `hook.rs:350`: `StationOp::SetSignal` returns "signal forcing ... M4" unsupported; `automation-api/src/lib.rs:94-100,117-118` define `SetSignal` and `Probe::Signal`. `hook.rs:118-130` copies `RunReport::io_trace` into the automation report (`(t, name, SignalValue)`); `hook.rs:503-518` answers `Probe::Signal` from the last run's trace.
- **[2nd pass]** The synthetic backup `write_sample_backup` (imported.rs:4221-4320) writes a `SYSPAR/EIO.cfg` with `doTorch` (DO), `diArcOk` (DI) and `doBeacon` (DO) (imported.rs:4310-4316) and a routine with `Set doTorch; WaitDI diArcOk,1; ... Reset doTorch;` (imported.rs:4297-4301). E2E SC-M7-02 (`tests/e2e_scenarios.rs:950-961`) asserts its torch trace is `[true, false]`; this must keep passing (the 0.5 s auto-answer still answers `diArcOk`).
- **[2nd pass]** Engine commands that the E2E tests need already exist: `station.new`, `rapid.write text= [module=]` ("Replace a backup module's RAPID (built at once), or make RAPID the station's program", api/commands.rs:1086-1094), `simulate entry=` (api/commands.rs:726-731, implemented at :3026-3038). Parameter kinds are in `api.rs:338-363` (`Number`, `Integer`, `Bool`, `Text`, `Vec3`, `Choice`, `Targets`, `Paths`, `Moves`, `Objects`, `Frame`, `File`); there is no kind for a list of signal names.
- **[2nd pass]** `.ostation` (archive.rs) is written with the project's own `Json` type (`jsonio`), version 4 (archive.rs:44). Optional additive fields that an older build passes over already exist: `work_frame`, `measures`, `measure_frame` (archive.rs:454-477); this is the pattern for `io`.
- **[2nd pass]** Station paths may carry free RAPID instructions at hook points, e.g. `SetDO doWeld, 1;` (program.rs:94, edgepath.rs:221). Today such a station program stops with "procedure 'setdo' is not available"; after M4-a2a it runs.
- No integration test file in `crates/openstation-app/tests/` has a shared golden helper; the bless pattern is inline in `station-model/src/step/mod.rs:1638-1652`.

## What is missing

M4-a (signals, scripted inputs, waits, ERR table):
- A typed signal matrix (DI/DO/AI/AO/GI/GO, initial value, analog min/max, group bits) for stations and backups (backups: from EIO.cfg), saved with the station.
- Signals readable in expressions and through `DInput`/`DOutput`/`AInput`/`AOutput`/`GInput`/`GOutput`.
- `SetDO` (`\SDelay`, `\Sync`), `PulseDO` (`\High`, `\PLength`), `SetAO`, `SetGO`; type checks (an input cannot be written).
- Scripted inputs: timed events and reactions to signal changes ("0.2 s after doTorchOn becomes 1 set diArcOk to 1"), with an occurrence filter to provoke a failure on the n-th time; settable from the window and from test scripts (engine commands); saved in `.ostation`.
- An event-driven virtual clock so that inputs, delayed outputs, pulse ends and timers happen at their own times, also while the robot moves.
- `WaitDI`/`WaitDO` `\MaxTime`, `\TimeFlag`, `\ErrorNumber`, `\TimeOutSignal`; `WaitUntil` with `\MaxTime`, `\TimeFlag`, `\PollRate`, `\InPos`; timeouts raise `ERR_WAIT_MAXTIME`.
- The `ERR_*` constants (A19): names from the manuals; runtime faults raise the matching `ERRNO`; RAISE range check (`ERR_ILLRAISE`); the retry limit is 4 with `ResetRetryCount`; an error inside a handler goes to the system error handler.
- Station-mode I/O tab with the same layout as the backup one; engine commands for all of it; E2E.

M4-b (interrupts and TRAPs):
- CONNECT allocates an interrupt number and writes the intnum variable; `ISignalDI`, `ISignalDO`, `ITimer` (with `\Single`, `\SingleSafe`), `IDelete`, `ISleep`, `IWatch`, `IDisable`, `IEnable`, `INTNO`.
- Delivery at the kernel's response points, including during waits and during motion, FIFO queue while disabled, trap execution with interrupts disabled, return to the point of interruption, errors from a trap to the system error handler.
- Honest "not yet" errors for `ISignalAI`, `ISignalAO`, `ISignalGI`, `ISignalGO`, `IError`, `IPers`, `IVarValue`, long jumps out of a TRAP, moves inside a TRAP while the robot is still on its path.
- Golden traces and E2E.

## Facts

Kernel = 3HAC050946-001 rev L; Instr = 3HAC050917-001 rev AC; SysPar = 3HAC050948-001 rev AD. Quotes are verbatim from the extracted PDF text.

1. When a trap may run - Kernel p. 115 - "the response in the form of calling the corresponding trap routine can only take place at specific program positions, namely: • at the entry of next (after interrupt recognition) statement (of any type). • after the last statement of a statement list. • any time during the execution of a waiting routine (for example WaitTime)." and "This normally results in a delay of 2-30 ms between interrupt recognition and response, depending on what type of movement is being performed at the time of the interrupt."
2. Queue and disable - Kernel p. 116 - "If interrupts are disabled any interrupt that occurs is queued and raised first when interrupts are enabled again. Note that the interrupt queue may contain more than one waiting interrupt. Queued interrupts are raised in fifo order (first in, first out). Interrupts are always disabled during the evaluation of a trap routine".
3. Trap return - Kernel p. 117 - "a trap routine can be terminated using the return statement ... or by reaching the end (endtrap or error) of the trap routine. The execution continues at the point of the interrupt." and Kernel p. 73 "The execution of a return statement in a trap ... routine resumes execution at the point of the interrupt."
4. INTNO - Kernel p. 117 - "The predefined (readonly) variable INTNO contains the interrupt number and can be used by a trap routine to identify the interrupt." Kernel p. 137 table: "most recent interrupt intnum variable INTNO" (read only).
5. Errors from a trap - Kernel p. 98 - "Since a trap routine can only be called by the system (as a response to an interrupt), any propagation of an error from a trap routine is made to the system error handler." Instr p. 581 (RAISE): "If the RAISE instruction is present in a trap routine, the error is dealt with by the system's error handler."
6. CONNECT - Kernel p. 78 - "The connect statement allocates an interrupt number, assigns it to a variable or parameter (connect target) and connects it to a trap routine." and "An allocated interrupt number cannot be 'disconnected' or connected with another trap routine." Instr p. 163-164: errors `ERR_ALRDYCNT` "The interrupt variable is already connected to a trap routine.", `ERR_CNTNOTVAR`, `ERR_INOMAX` "No more interrupt numbers are available."; "All interrupts in a task are cancelled when program pointer is set to main for that task and must be reconnected."; "Interrupts that come or have not been handled when program execution is stopped will be neglected."
7. Limits - Instr p. 1688 (intnum) - "The maximum number of active variables of type intnum at any one time (between CONNECT and IDelete) is limited to 100. The maximum number of interrupts, in the queue for execution of trap routine at any one time, is limited to 30."
8. ISignalDI / ISignalDO - Instr pp. 322-326 - syntax `ISignalDI [\Single] | [\SingleSafe] Signal TriggValue Interrupt`; "If the argument Single is set, the interrupt occurs once at the most."; "A safe interrupt cannot be put in sleep with instruction ISleep."; "The signal is edge-triggered upon changeover to 0 or 1. TriggValue 2 or symbolic value edge can be used for generation of interrupts on both positive flank (0 -> 1) and negative flank (1 -> 0)."; "If the signal changes to the specified value before the interrupt is ordered no interrupt occurs."; "The same variable for interrupt identity cannot be used more than once without first deleting it." ISignalDO has the same text for a `signaldo`.
9. ITimer - Instr pp. 336-337 - `ITimer [\Single] | [\SingleSafe] Time Interrupt`; "If Single or SingleSafe is set this time may not be less than 0.01 seconds. The corresponding time for cyclical interrupts is 0.1 seconds."; "If the interrupt occurs cyclically a new computation of time is started from when the interrupt occurs."
10. IDelete / ISleep / IWatch - Instr p. 255: "The definition of the interrupt is completely erased. To define it again it must first be re-connected to the trap routine." p. 334: ISleep "Any generated interrupts of the specified type are discarded without any trap execution until the interrupt has been re-activated by means of the instruction IWatch."; errors `ERR_UNKINO` "The interrupt number is unknown." and `ERR_INOISSAFE` "If trying to deactivate a safe interrupt temporarily with ISleep." p. 342: IWatch "Interrupts generated during the time the ISleep instruction was in effect are ignored." (error `ERR_UNKINO`).
11. IDisable / IEnable - Instr p. 256: "Interrupts that occur during the time in which an IDisable instruction is in effect are placed in a queue. When interrupts are permitted once more, then the interrupt(s) immediately begin generating, executed in 'first in - first out' order in the queue." and "IEnable is automatically set ... when starting program execution from the beginning". p. 257: "Interrupts disabled by the ISleep instruction are not affected by the IEnable instruction."
12. ISignalAI is sample based - Instr p. 310 - "At the interrupt subscription time if specified DeltaValue = 0 and after the interrupt subscription time, the signal is sampled." The sample period is not given on pp. 308-317.
13. Errors inside a handler - Kernel p. 98 - "It is not possible to recover from or respond to errors that occur within an error handler or backward handler. Such errors are always propagated to the system error handler."
14. RAISE range - Kernel p. 74 - "The error number ... must represent an integer value ... in the range from 1 to 90. A raise statement including an error number must not appear in the error handler of a routine." Instr p. 580: "It is also possible to book an error number outside the range 1-90 with the instruction BookErrNo." Error `ERR_ILLRAISE` "Error number in RAISE is out of range." (p. 581).
15. Retry limit - Instr p. 624 (RETRY) - "If the maximum number of retries (4 retries) is exceeded then the program execution stops with an error message." and "If the error was created using a RAISE instruction then program execution cannot be restarted with a RETRY instruction. Then the instruction TRYNEXT should be used." Instr p. 620: "For every RETRY made from an error handler an internal system counter will check that the maximum number of retries, specified in the configuration, isn't exceeded. Executing the instruction ResetRetryCount will reset the counter"; "The internal system retry counter is reset before trying the next instruction (even if this is done by the system at TRYNEXT)." Instr p. 1667 (errnum table): `ERR_EXCRTYMAX` "Maximum number of retries exceeded. RAISE or TRYNEXT can be used to handle this error." **[2nd pass, completed]** Instr p. 624 also says: "The maximum number of retries can be configured in System Parameters (type General RAPID)." SysPar p. 150: General Rapid's `Name` "defines the ID of the actions listed below. The parameter Value defines the value for the instance", and the list includes "NoOfRetry on page 156". SysPar p. 156 (NoOfRetry): "specifies the number of times the routine with a recoverable error is called before the error is reported as fatal and execution is stopped"; allowed values "An integer value between 0 and 1000." The default value is not printed on p. 156; 4 comes from Instr p. 624.
16. The ERR names - Instr pp. 1665-1672 (section 3.27 errnum; **[2nd pass]** re-counted: 182 distinct `ERR_` names on those pages, identical to the list in Approach E) give names and causes **but no numeric values**. Kernel p. 137 gives the kernel subset, also without values, and says "For a list of all errors, both kernel errors and RAPID errors, see Technical reference manual - RAPID Instructions, Functions and Data types." Kernel p. 101 names the predefined constant `LONG_JMP_ALL_ERR`. The full list is in Approach, section E.
17. WaitDI - Instr pp. 1036-1041 - arguments `WaitDI Signal Value [\MaxTime] [\TimeFlag] [\Visualize] ... [\ErrorNumber] [\TimeOutSignal] [\TimeOutGOSignal] [\TimeOutGOValue]`; `\MaxTime`: "If this time runs out before the condition is met and the TimeFlag argument or ErrorNumber argument is not used then the error handler can be called with the error code ERR_WAIT_MAXTIME. If there is no error handler then the execution will be stopped."; `\TimeFlag`: "The output parameter that contains the value TRUE if the maximum permitted waiting time runs out before the condition is met. If this parameter is included in the instruction then it is not considered to be an error if the maximum time runs out. This argument is ignored if the MaxTime argument is not included"; "If both TimeFlag and ErrorNumber are used, then the TimeFlag is ignored. The boolean variable is not set if the instruction times out." (p. 1037, a Note under `\TimeFlag`); `\ErrorNumber` (p. 1039) also lists "The constants ERR_GO_LIM, ERR_NO_ALIASIO_DEF, ERR_NORUNUNIT, ERR_SIG_NOT_VALID, and ERR_WAIT_MAXTIME can be used to select the reason."; `\TimeOutSignal`, `\TimeOutGOSignal`: "This argument can only be used if the argument MaxTime is used." (p. 1039); `\UIActiveSignal` (p. 1039): "set to 1 when the visualization message box is activated on the FlexPendant"; `\ErrorNumber`: "A variable (before used it is set to 0 by the system) that will hold the error constant if the instruction ends before the signal has the desired value. If this optional variable is omitted then the error handler will be executed."; `\TimeOutSignal`: "the signal is set to 0 when entering the Wait instruction. It is set to 1 if the instruction times out after waiting."; Program execution: "If the value of the signal is correct, when the instruction is executed, then the program simply continues with the following instruction. If the signal value is not correct then the robot enters a waiting state and when the signal changes to the correct value, the program continues. The change is detected with an interrupt, which gives a fast response (not polled)." and "By default, the robot can wait forever". WaitDO (pp. 1042-1047) has the same arguments and text for a `signaldo`.
18. WaitUntil - Instr pp. 1082-1089 - `WaitUntil [\InPos] Cond [\MaxTime] [\TimeFlag] [\PollRate] ...`; `\PollRate`: "WaitUntil first check the condition at once, and if not TRUE, then after the specified time until TRUE. Min. polling rate value 0.004 s. If this argument is not used then the default polling rate is set to 0.1 s."; `\MaxTime`: "If this time runs out before the condition is set then the error handler will be called, if there is one, with the error code ERR_WAIT_MAXTIME."; `\InPos`: "the robot and external axes must have reached the stop point (ToPoint of current move instruction) before the execution can continue." **[2nd pass]** The full WaitUntil syntax on p. 1082 also has `[\Visualize] [\Header] [\Message] | [\MsgArray] [\Wrap] [\Icon] [\Image] [\VisualizeTime] [\UIActiveSignal] [\ErrorNumber] [\TimeOutSignal] [\TimeOutGOSignal] [\TimeOutGOValue]`, with the same `\ErrorNumber` and `\TimeOutSignal` text as WaitDI (pp. 1084-1085). p. 1085: "If the programmed condition is not met on execution of a WaitUntil instruction then condition is checked again every 100 ms (or according value specified in argument Pollrate)." and "If using signals in the Cond argument and you get any error when reading signal values, these errors must be handled in an error handler. It can not be handled with use of the ErrorNumber optional argument."
19. WaitTime - Instr p. 1080 - "Program execution temporarily stops for the given amount of time. Interrupt handling and other similar functions, nevertheless, are still active." "Min. value 0 s. Max. value no limit. Resolution 0.001 s." `\InPos`: "the robot and external axes must have come to a standstill before the waiting time starts to be counted."
20. ERR_WAIT_MAXTIME meaning - Instr p. 1672 - "Time-out when executing a WaitDI, WaitDO, WaitAI, WaitAO, WaitGI, WaitGO, WaitUntil, WaitSensor or WaitWObj instruction."
21. Set / Reset / InvertDO data types - Instr p. 694: `Set Signal`, "Data type: signaldo"; "There is a short delay before the signal physically gets its new value." p. 613 Reset likewise; p. 286 InvertDO "Data type: signaldo", "(0 -> 1 and 1 -> 0)". WaitDI's Signal is `signaldi` (p. 1037), WaitDO's is `signaldo` (p. 1043). (This verifies the data types A34 assumed.)
22. SetDO - Instr pp. 708-709 - `SetDO [ \SDelay ]|[ \Sync ] Signal Value`; `\SDelay`: "Delays the change for the amount of time given in seconds (max. 2000s). Program execution continues directly with the next instruction."; `\Sync`: "the program execution will wait until the signal is physically set to the specified value."; Value table "0 -> 0, Any value except 0 -> 1"; error `ERR_ARGVALERR` "The value for the SDelay argument exceeds the maximum value allowed (2000 s)."; Limitation: "If a SetDO with a \SDelay argument is followed by a new SetDO on the same signal, with or without \SDelay argument, then the first SetDO will be cancelled if the second SetDO is executed before the delay time of the first SetDO have expired."
23. SetGO - Instr pp. 711-713 - `SetGO [ \SDelay ] Signal Value | Dvalue`; "A num datatype can hold the value for a group of 23 signals or less."; permitted values `0 .. 2^n - 1` for n signals; error `ERR_GO_LIM` "The programmed Value or Dvalue argument ... is outside limits."
24. SetAO - Instr pp. 698-699 - "The programmed value is scaled (in accordance with the system parameters) before it is sent on the physical channel."; error `ERR_AO_LIM` "The programmed Value argument for the specified analog output signal Signal is outside limits."
25. PulseDO - Instr pp. 577-579 - `PulseDO [ \High ] [ \PLength ] Signal`; `\High`: "Specifies that the signal value should always be set to high (value 1) when the instruction is executed independently of its current state."; `\PLength`: "The length of the pulse in seconds (0.001 - 2000 s). If the argument is omitted a 0.2 second pulse is generated."; "The next instruction after PulseDO is executed directly after the pulse starts." The behaviour without `\High` on a signal that is already 1 is only in figure xx0500002217, which has no text (also checked in 3HAC16581-1 rev J, same figure).
26. Signals in expressions - Instr p. 1759 (signalxx) - "Variables of the type signalxi contain a reference to a signal as well as the possibility to retrieve the value directly in the program, if used in value context." with examples `IF di1 = 1`, `IF gi1 = 5`, `IF ai1 > 5.2`, `current_value := di1;`; "if other data with the same name is defined then these signals cannot be used." Instr p. 1269 (DOutput) shows `IF DOutput(do2) = 1 THEN ...` next to `IF do2 = 1 THEN ...` with "If the current value of the signal do2 is equal to 1". DInput p. 1258 returns "The current value of the signal (0 or 1)."; AInput p. 1153 returns the scaled "current value of the signal".
27. dionum constants - Instr p. 1659 - "CONST dionum low:=0; CONST dionum high:=1; CONST dionum edge:=2;" and "Edge can be used together with the interrupt instructions ISignalDI and ISignalDO."
28. Default value of a signal - SysPar p. 330 - "The parameter Default Value specifies the I/O signal default value." ... "is used for initializing the I/O signal"; allowed "0 or 1" (digital), "Minimum Logical Value to Maximum Logical Value" (analog), "0 to 2 size-1" (group); "The default value is 0."
29. Cross connections exist - SysPar pp. 225-232 - "Whenever the outcome of the condition formed by the actor I/O signals is altered the Resultant I/O signal will take the same value as that outcome."; operators "AND", "OR"; "Invert Actor 1 ... specifies whether the inverted value". Operator precedence for mixed AND/OR is not given there (it points to "Application manual - Controller software IRC5", not on file).
30. TPWrite - Instr pp. 884-885 - example `TPWrite "No of produced parts="\Num:=reg1;` gives "No of produced parts=5" (no space); "its value is first converted to a text string before it is added to the first string"; "The value is converted to a string with standard RAPID format. This means, in principle, 6 significant digits. If the decimal part is less than 0.000005 or greater than 0.999995 then the number is rounded to an integer."
31. ErrWrite - Instr pp. 208-209 - `ErrWrite [ \W ] | [\I] Header Reason [ \RL2] [ \RL3] [ \RL4]`; "ErrWrite generates the program error no. 80001 for an error, no. 80002 for a warning (\W), and no. 80003 for an information message (\I)."
32. Stop / EXIT / Break - Instr p. 819: Stop "Any movement performed at the time will be finished before the Stop instruction is ready." and "Program execution can then be restarted from the next instruction." Instr p. 211: EXIT "Program restart will then be blocked, that is the program can only be restarted from the first instruction of the main routine." Kernel p. 135: "The Break (breakpoint) procedure causes a temporary stop of program execution."
33. errnum basics - Instr p. 1665 - "This particular type of error can be detected in the error handler by specifying an error number (within the range 1-90 or booked with instruction BookErrNo)". Instr p. 51 (BookErrNo): "The new error variable must be declared with an initial value of -1".
34. User-raised numbers - Kernel p. 98 - "Error numbers in the range from 1 to 90 may be used."

Added by the second pass (same PDFs, opened this session):

35. Group width default - SysPar p. 344 (Number Of Bits) - "The parameter Number Of Bits specifies the number of bits used for simulated group I/O signals." "The default value is 23." "Allowed values 1 to 32." SysPar p. 330 gives the group default range as "0 to 2 size-1 (size = number of bits in the Device Mapping parameter or in the Number Of Bits parameter for simulated group signals)". Instr p. 713 (SetGO): "Maximum number of signals that can be used for a group is 23 if argument Value is used and 32 if argument Dvalue is used." So `bits: None` means 23 and `bits` is limited to 1..=32.
36. CONNECT target - Kernel p. 78 - "The connect target must have num (or alias for num) type and must be (or represent) a module variable (not a routine variable)." and "The same connect target may not be associated with the same trap routine more than once. This means that the same connect statement may not be executed more than once". Instr p. 163: "All interrupts in a task are cancelled when program pointer is set to main for that task and must be reconnected."
37. IDelete - Instr p. 255 - "It is recommended to preceed IDelete with a stop point. Otherwise the interrupt will be deactivated before the end point of the movement path is reached." and interrupts are erased automatically when "the program is restarted from the beginning". No error is listed for IDelete on an unknown interrupt.
38. ISleep errors - Instr p. 335 - the ERR_UNKINO row reads "The interrupt number is unknown." followed by "Interrupts which have neither been ordered nor enabled are not permitted." (row layout in the extracted text; whether the second sentence belongs to ERR_UNKINO is a reading, see U18).
39. IEnable defaults - Instr p. 256 - "IEnable is active by default. IEnable is automatically set ... when starting program execution from the beginning ... after executing one cycle (passing main) or executing ExitCycle." Instr p. 257: "Interrupts are always permitted when a program is started from the beginning."
40. Long jump - Kernel p. 100 - "The raised error number is search, starting at calling routine's error handler and to the top of the current call chain. If there is an error recovery point with the raise error number, at any routine in the chain, the program execution continues in that routine's error handler." The example on the same page has `RAISE 56;` in routine2, whose handler re-raises with `RAISE;`, caught by `ERROR (56) RETRY;` in main: a RETRY in a caller after a RAISE-created error re-executes the call. Kernel p. 101: "By using the predefined constant LONG_JMP_ALL_ERR it is possible to catch all kinds of errors at the error recovery point." (a filter word, not an error number) and "The numbers of retries are not set to zero at the error recovery point after a long jump."
41. SetDO value and Sync - Instr p. 709 - "If neither of the arguments \SDelay or \Sync are used then the signal will be set as fast as possible, and the next instruction will be executed at once without waiting for the signal to be physically set." Example 2 on p. 708 (`SetDO weld, off;`) uses `off`, which is NOT among the predefined dionum constants (Fact 27 lists only low, high, edge); do not add `on`/`off` to the predefined data.

## Assumptions / unverified

Number them with the next free `A4x` numbers in `docs/decisions.md` at implementation time (A40 is the last one today; other packages may take numbers first). Mark each in code with `// ASSUMPTION: A4x`.

- **U1 - ERR numeric values.** ABB's numeric values of `ERR_*` are not in any manual on file (Fact 16). OpenStation assigns its own fixed values: `1001 + index` in the table order of Approach E, written out literally in the table (never computed, so a later insertion cannot renumber). Programs that compare `ERRNO = ERR_X` behave as on a controller; programs that print or store the number see OpenStation's number. Verify: read the values from a real controller over RWS (M6) or the event log of a RobotStudio VC; then replace the table.
- **U2 - Trap latency.** Kernel gives "2-30 ms" (Fact 1) without a rule. OpenStation responds with 0 s latency at the event time (deterministic). Verify: controller log timestamps (M6).
- **U3 - Wait deadlines across a trap.** A trap that runs during `WaitTime`/`WaitDI \MaxTime` does not stop the wait's clock: the deadline stays `start + T`; after the trap returns the wait ends if the deadline has passed (WaitTime) or times out unless the condition now holds (WaitDI checks the condition first). Not stated in the manuals.
- **U4 - Retry counter reset.** The manual says the counter resets at ResetRetryCount and "before trying the next instruction (even if this is done by the system at TRYNEXT)" (Fact 15). OpenStation reads "before trying the next instruction" as: the counter resets whenever execution moves past the instruction that failed (it completed after a RETRY, or TRYNEXT skipped it), and at run start; otherwise a loop that retries once per pass would stop after four passes. Not reset by a long jump (Fact 40; long jump is not modelled anyway). When the limit is exceeded, the failing instruction raises `ERR_EXCRTYMAX` into the same handler (errnum table); if that handler RETRYs again, or falls off its end, execution stops (RETRY page). This reconciles the two texts; verify on a controller.
- **U5 - PulseDO without `\High` on a signal that is already 1.** Only in a figure without text (Fact 25). OpenStation reports an honest run error "PulseDO on a signal that is already 1 needs \High here (the manual's figure is not modelled)" until someone reads figure xx0500002217 on Instr p. 578. A second PulseDO or a SetDO/Set/Reset on the same signal during a pulse cancels the pending pulse end (unverified; Instr p. 577 Example 3 is ambiguous).
- **U6 - Set/Reset cancel a delayed SetDO.** The manual names only "a new SetDO" (Fact 22). OpenStation cancels a pending `\SDelay` change only on SetDO, as written.
- **U7 - Physical I/O delay.** "short delay" (Fact 21) and `\Sync` (Fact 22) are modelled as 0 s.
- **U8 - intnum values.** CONNECT allocates 1, 2, 3, ... in execution order per run (Fact 6 gives no scheme).
- **U9 - `\TimeFlag` when the condition is met.** Set to FALSE (the manual only states TRUE on timeout, Fact 17). With `\ErrorNumber` also present, the flag is not written (Fact 17).
- **U10 - Interrupt events already queued when ISleep runs** stay queued; only events generated while asleep are discarded (Fact 10 covers only the latter).
- **U11 - ISignalDI/DO/ITimer on an intnum that is not connected, or ordered twice without IDelete.** No error is documented; OpenStation ends the run with an honest fatal error naming the rule (Fact 8 limitation).
- **U12 - Signal defaults from EIO.cfg.** The `-Default` attribute name is unverified (A33 is still open: the EIO.cfg syntax section is not on file). **[2nd pass]** SysPar rev AD cannot settle it: its revision table (p. 28) says for RW 6.10.01 "Cfg name removed from entire manual." The same applies to `-MinLog`/`-MaxLog` (analog limits) and the group width (`-DeviceMap`, `-NumberOfBits`?): none of these attribute spellings is verified. Read `-Default` if present, else 0 (Fact 28); leave analog min/max and group bits unset for EIO.cfg rows (no `ERR_AO_LIM`/`ERR_GO_LIM` beyond the 23-bit num limit) until the spellings are verified from an older SysPar revision that still prints Cfg names, or from a RobotStudio-exported EIO.cfg.
- **U13 - Signal values do not persist between runs.** Each `execute()` starts from the matrix's initial values (headless determinism). A controller keeps outputs between cycles; M4-c4 (PP moves and cycles keep signal values, its assumption S13) revisits this for live runs.
- **U14 - Break** in a headless run logs `Break (t=..)` and continues; the window's execution services (M4-c4) stop there (`StopReason::Instruction`).
- **U15 - A22 becomes observable.** By-reference arguments are copy-in/copy-out; a trap that writes module data that is also passed by reference to the interrupted routine is overwritten on return. Keep A22, update its text, and add a unit test that documents the behaviour.
- **U16 - RETRY after a user RAISE**: the manual says RETRY "cannot" restart a RAISE (Fact 15) without saying what happens. A RETRY in a *caller* after the error was propagated re-executes the call and is legal (kernel example, Fact 40). A RETRY in the routine that executed `RAISE n` re-executes the RAISE; OpenStation lets that happen, so it hits the retry limit (U4) and stops with `ERR_EXCRTYMAX` handling. Verify on a controller.
- **U17 - IDelete on an interrupt that is not connected** (never connected, or already deleted): no error is documented (Fact 37); OpenStation does nothing and logs a note once per run.
- **U18 - ISleep/IWatch on an interrupt that is connected but not ordered** (no ISignalDI/DO/ITimer yet) raise `ERR_UNKINO`, reading the second sentence of the p. 335 row as belonging to ERR_UNKINO (Fact 38).
- **U19 - `\UIActiveSignal`** is a FlexPendant visualization side effect (Fact 17); visualization is not simulated, so the signal is not driven. Logged once per run.
- **U20 - Unknown signal names in backups** **[2nd pass]**: a backup's program may name signals that OpenStation did not read from EIO.cfg (A33 lines that could not be read, cross-connected or alias signals, signals defined in another cfg). A controller would refuse to link an undefined name, but refusing here would stop backups that run today. Backups therefore accept a name missing from EIO.cfg as a digital signal starting at 0, with one note per name per run; the I/O tab already lists it as "missing" (A34 check). Only a station's own non-empty list is strict.

## Approach

### A. Where the code goes (decided, D3)

Decided by the project lead (D3): I/O, wait and interrupt instructions stay on the virtual-controller side; no `program-ir` change now. ADR-006 already routes brand-specific instructions through `CallProcedure External(name)`, and the VC already resolves RAPID names (`TPWrite`, `Stop`, `Offs`, `v1000`, `tool0`) in `exec.rs`/`sysdata.rs`. This brief keeps that precedent but isolates it: a neutral core in new VC modules, and **all new RAPID spelling in one file**.

New files in `crates/virtual-controller/src/`:
- `faults.rs` (M4-a1) - the neutral `Fault` enum (no RAPID names).
- `rapid_sys.rs` (M4-a1, extended by M4-a2a/a2b/b1a/b1b) - every RAPID name this work adds: dispatch of the RAPID system procedures and functions by lowercase name (moves `tpwrite`/`stop` out of `exec.rs`; adds the new ones), the `ERR_*` table and the `Fault` -> `ERR_*` mapping, the dionum constants `high`/`low`/`edge`, the wait option names (`MaxTime`, `TimeFlag`, ...), and the list of procedures/functions whose first argument is a signal (for the pre-scan, Section B). `sysdata.rs` stays as it is (existing ADR-006 debt, named in the ADR); `read_place` asks `rapid_sys` for the new predefined names after `sysdata`.
- `io.rs` (M4-a2a) - the signal matrix, scripted inputs, the event heap (neutral: no RAPID names).
- `interrupts.rs` (M4-b1a) - interrupt table, subscriptions, queue (neutral).
- `machine.rs` (exists after M4-c2) gains the blocked wait states (M4-a2a) and the trap activation (M4-b1a). `exec.rs` keeps evaluation, places, motion planning and values.

ADR (append to `docs/decisions.md` with the next free number in M4-a1, before the first RAPID name enters `rapid_sys.rs`):

> ## ADR-0NN: RAPID I/O, wait, error and interrupt instructions are interpreted inside the virtual controller - 2026-12-NN
> Status: accepted (decision of record D3, 2026-12-23)
> Context: architecture.md says the interpreter consumes IR only and that later frontends must be addable without touching it. M4 needs SetDO, PulseDO, SetAO, SetGO, WaitUntil, DInput/DOutput/AInput/AOutput/GInput/GOutput, ISignalDI/ISignalDO, ITimer, IDelete, ISleep, IWatch, IDisable, IEnable, ResetRetryCount, BookErrNo, ErrWrite, Break, the `ERR_*` constants and `INTNO`. ADR-006 already lowers brand-specific instructions to `CallProcedure External(name)` and lets the VC resolve a few RAPID names.
> Decision: `program-ir` is unchanged. The VC interprets these instructions as RAPID system procedures and functions. Their neutral semantics live in `io.rs` (signals, scripted inputs, events), `interrupts.rs` and `faults.rs`; every RAPID spelling added by M4 lives in `rapid_sys.rs`. `sysdata.rs` keeps its existing RAPID names (ADR-006 debt).
> Neutral IR kinds a second frontend would need (to add when one starts; `rapid_sys.rs` then maps onto them): `SetSignal { signal, value, delay: Option<Expr>, wait_physical: bool }` (generalising today's SetSignal), `PulseSignal { signal, length: Option<Expr>, force_high: bool }`, `ReadSignal { signal }` (value context), `WaitCondition { cond: Expr, max_time: Option<Expr>, poll: Option<Expr>, on_timeout: TimeoutAction { Raise, Flag(Place), Code(Place) }, timeout_signal: Option<SignalRef> }` (also covering WaitSignal's options), `Interrupt(InterruptOp)` with ops `Connect { var, handler }`, `OnSignal { signal, edge: Rising|Falling|Both, once, safe, var }`, `Timer { period, once, safe, var }`, `Delete`, `Sleep`, `Watch`, `DisableAll`, `EnableAll`, an `ErrorCode(Fault)` constant expression, `ResetRetries`, `ReserveErrorNumber { var }`.
> Consequences: the interpreter has RAPID knowledge in one file plus `sysdata.rs`; a second frontend costs one IR change plus moving `rapid_sys.rs`'s dispatch onto the kinds above. No new crate, no new dependency.

### B. The signal matrix and scripted inputs (`io.rs`)

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalKind { Di, Do, Ai, Ao, Gi, Go }
impl SignalKind { pub fn is_input(self) -> bool; pub fn is_digital(self) -> bool; }

#[derive(Clone, Debug, PartialEq)]
pub struct SignalDef {
    pub name: String,          // as configured; compared without case
    pub kind: SignalKind,
    pub initial: f64,          // SysPar p. 330: default 0
    pub min: Option<f64>,      // analog logical limits (AnalogLimit fault)
    pub max: Option<f64>,
    pub bits: Option<u8>,      // group width 1..=32 (GroupLimit fault); None = 23 (Facts 23, 35)
}

/// What a name that is not in `signals` means. [2nd pass]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnknownSignals {
    /// A digital signal starting at 0, one note per name per run (backups, U20;
    /// stations without a list).
    #[default]
    Accept,
    /// Fatal "signal X is not in the signal list" (a station with its own list).
    Refuse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occurrence { Every, Nth(u32), FromNth(u32) }   // 1-based

#[derive(Clone, Debug, PartialEq)]
pub enum Trigger {
    At { t: f64 },                                        // absolute virtual time
    When { signal: String, becomes: f64, after_s: f64, occurrence: Occurrence },
}

#[derive(Clone, Debug, PartialEq)]
pub struct IoRule { pub id: u32, pub trigger: Trigger, pub signal: String, pub value: f64 }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IoSetup {
    pub signals: Vec<SignalDef>,
    pub rules: Vec<IoRule>,
    pub unknown: UnknownSignals,
    pub auto_answer_s: Option<f64>,   // A30 fallback, replaces ExecOptions::simulated_input_s
}
impl IoSetup { pub fn validate(&self) -> Result<(), String>; }  // NaN/infinite values, negative times, bits outside 1..=32, min > max, duplicate names (case-insensitive), Nth(0)/FromNth(0), a rule on an unknown signal when unknown == Refuse, a rule that sets a signal listed as an output
```

`ExecOptions` gains `pub max_retries: u32` (M4-a1, default 4, Fact 15) and `pub io: IoSetup` (M4-a2a); `simulated_input_s` is removed in M4-a2a and its users (`imported.rs:3042`, the exec.rs tests, M4-c4's planned test `pp_move_rolls_back_a_future_simulated_input` if it is written before) move to `io.auto_answer_s`. M4-a1 also turns the full literal at `imported.rs:3034` into one ending in `..ExecOptions::default()`, so later fields (M4-c3's, M4-a2a's) do not touch the app again; M4-a2a's only app edit is `simulated_input_s: self.response_s` -> `io: IoSetup { auto_answer_s: self.response_s, ..IoSetup::default() }`.

Runtime state (private to the crate, owned by `Engine` so the machine's `core` holds it):

```rust
pub(crate) enum EventKind {
    Input { signal: String, value: f64, rule: u32 },        // scripted
    Answer { signal: String, value: f64 },                  // A30 auto-answer
    DelayedSet { signal: String, value: f64, token: u64 },  // SetDO/SetGO \SDelay
    PulseEnd { signal: String, value: f64, token: u64 },
    Timer { intno: u32, token: u64 },                       // ITimer (M4-b1a)
}
pub(crate) struct Event { pub t: f64, pub seq: u64, pub kind: EventKind }
// Ordered by (t.total_cmp, seq) in a BinaryHeap<Reverse<..>>: same inputs, same order.
pub(crate) struct IoState {
    values: HashMap<String, (usize /*def index or usize::MAX*/, f64)>, // lowercase key
    defs: Vec<SignalDef>, permissive: bool,
    heap: BinaryHeap<Reverse<EventOrd>>, seq: u64,
    pending_delay: HashMap<String, u64>, // signal -> token of the live SetDO \SDelay
    pending_pulse: HashMap<String, u64>,
    rule_counts: Vec<u32>,               // occurrences seen per When rule
}
```

Rules:
- **[2nd pass]** `permissive` = `unknown == Accept`. The app sets `Refuse` only for a station whose own list is non-empty; backups always use `Accept` (U20), and a station without a list uses `Accept` (old stations, quick tests). Accepted unknown names are digital signals starting at 0 with one note per name per run ("signal X is not in the signal list: taken as a digital signal starting at 0"). With `Refuse`, a name not in the list is the fatal "signal X is not in the signal list" (a controller refuses to link it).
- **[2nd pass] Which external names are signals** must not depend on execution order (a program may read `IF di1 = 1` before any instruction names `di1`). At run start (`Machine::new`), collect the signal names: every configured name, every rule's signals, and every name in a signal position anywhere in the module IR: the `signal` of `SetSignal`/`InvertSignal`/`WaitSignal`, and the first positional argument of the external procedures `SetDO`, `PulseDO`, `SetAO`, `SetGO`, `ISignalDI`, `ISignalDO`, of the functions `DInput`, `DOutput`, `AInput`, `AOutput`, `GInput`, `GOutput`, and the values of the `\TimeOutSignal`/`\TimeOutGOSignal`/`\UIActiveSignal` options, when that argument is a projection-free `Load` of an `External` name. Walk routine bodies, error handlers and expressions recursively (`inspect.rs` already walks bodies; reuse its walker). The neutral walker is `fn signal_names(module: &ModuleIr, is_signal_arg: impl Fn(&str, usize) -> bool) -> BTreeSet<String>` in `io.rs`; the RAPID list of procedure/function/option names above is `rapid_sys::is_signal_arg`. Only these names read as signals in value context; any other unknown external name keeps today's "unknown name" error (a misspelt variable must not silently read 0).
- Writing an input (DI/AI/GI) from the program is a fatal type error naming the instruction and the verified data type (Fact 21-24). Reading an output in value context is allowed (Fact 26, DOutput example).
- Every change of value (program, delayed set, pulse end, scripted input, answer) goes through one function `IoState::change(&mut self, name, value, source, t) -> Option<Change>`; no event when the value is unchanged (edges only, Fact 8). The engine then: pushes the `IoEvent`, records the log line with `Engine::record(LogKind::Io, ..)` (M4-c3), evaluates `When` rules whose `signal` matches and `becomes == value` (increment the count, schedule `Input` at `t + after_s` when the occurrence matches), and (M4-b1a) asks `interrupts` for edge matches.
- Zero-delay loops between rules are capped: more than 10 000 events at one instant is the fatal "scripted inputs loop at t=..".
- `At` rules are pushed at run start. Rules never set outputs (validate refuses).

### C. Virtual time on the resumable machine (`machine.rs`, D2)

Order of record (D2): M3-c1, M3-c2, M3-c3, M3-c4, M3-c6, **M4-a1**, M4-c2, M4-c3, **M4-a2 (a2a, a2b)**, **M4-b1 (b1a, b1b)**, M4-c4. M4-a1 is written on today's recursive interpreter (its rules are then captured by M4-c2's golden fixtures). Everything below is written on M4-c2's machine and uses M4-c3's `Engine::record`.

Two rules replace the first-pass design:
1. **No waiting Rust loop and no nested trap call.** A wait or a running robot is a `Blocked` state of an activation; a TRAP is a pushed activation (Section G). Virtual time moves while the program waits in exactly one place, `Machine::take_instant`.
2. **Anything that needs a frame runs in `step_once`** of the blocked activation: writing `\TimeFlag`/`\ErrorNumber`, evaluating a `WaitUntil` condition, raising `ERR_WAIT_MAXTIME` into the activation's handler. The time step only moves the clock, applies events and marks the wait `due`.

```rust
// machine.rs (M4-a2a adds `blocked` and these types; M4-b1a adds OnReturn::Trap)
struct Activation { /* M4-c2 fields */, blocked: Option<Blocked> }

pub(crate) struct Blocked {
    kind: WaitKind,
    since: f64,      // core.clock when the wait began
    deadline: f64,   // absolute virtual seconds; f64::INFINITY when there is none
    opts: WaitOpts,  // options parsed at entry (Section D)
    due: bool,       // set by the time step; step_once finishes or re-arms the wait
}
pub(crate) enum WaitKind {
    Motion,                                // robot finishing a flushed path; deadline = motion_until
    Time,                                  // WaitTime; deadline = since + s
    Signal { sig: SigId, want: f64 },      // WaitDI / WaitDO; woken by an applied event
    Until { t0: f64, period: f64, k: u64 },// WaitUntil; polled at t0 + k * period (k counted, never accumulated)
}
```

Deadlines are `f64` seconds like `core.clock` (m4-services' sketch writes `deadline_us`; only the observer works in integer microseconds, the interpreter's clock is `f64`). While an activation is blocked its `pc` stays on the wait instruction (or on the instruction that asked for the flush), so `step_once` re-reads the instruction (for `WaitUntil`, its `Cond`) from `pc`.

**The machine loop** (replaces the body of M4-c2's loop in `advance_to_us` and `run_nested`; `target` is the observer time, `f64::INFINITY` for `advance_to_end` and for `run_nested`):
1. `pump()`: apply every heap event with `t <= core.clock` in `(t, seq)` order (zero-delay outputs may have scheduled 0-delay inputs or ISignalDO edges); then (M4-b1a) if an interrupt is deliverable, push its trap activation and loop.
2. If the top activation is blocked and not `due`: `n = next_instant()` = min(heap head time, the top wait's wake time: `deadline` for Motion/Time/Signal, min(`t0 + (k+1)*period`, `deadline`) for Until).
   - No `n` (a Signal wait without deadline and an empty heap; a cyclic `ITimer` keeps the heap non-empty): the honest "would wait forever" error.
   - `n > target`: return; the observer waits, `core.clock` is unchanged. `n` never depends on `target`, so results are identical for every chunking (M4-c2's `advance_in_chunks_gives_identical_results` property).
   - `n > opts.max_virtual_s`: the virtual-time budget error (same text as `budget`, exec.rs:472-505), so a wait woken only by a cyclic `ITimer` ends honestly.
   - Else `take_instant(n)`: `core.clock = max(core.clock, n)` (never back: a trap that waited past a motion's end leaves `clock > motion_until`); push a hold sample (`TrajSample` with the current joints) only when `core.clock` is later than the last trajectory sample (keeps the trajectory monotonic); apply heap events with `t <= core.clock`; set `due` when Motion/Time and `clock >= deadline`, Signal and (the awaited value holds or `clock >= deadline`), Until and (`clock` equals the next poll instant, then `k += 1`, or `clock >= deadline`); check `opts.stop` and write `progress_ms` (long waits stay stoppable). Loop.
3. Else `step_once` exactly as M4-c2 (with its `core.clock > target` gating for non-blocked instructions). `step_once` on a blocked activation with `due` finishes or re-arms the wait (Section D) and does not execute the next instruction in the same call.

**Motion.** M4-c2's flush micro-step and `play_joint_move` append their samples exactly as now, set `core.joints` to the end and `core.motion_until = start + duration`, and set the flushing activation's `blocked = Some(Blocked { kind: Motion, deadline: motion_until, .. })` **instead of** `clock += duration`. With no events the time step moves the clock to exactly the same `f64` (`start + duration`), so M4-c2's golden fixtures and every existing test stay unchanged. With events, inputs, delayed sets, pulse ends, timers and (M4-b1a) traps happen at their own times while the robot keeps moving (Fact 1: response "any time during ... a waiting routine"; a move to its point is waited for), and their I/O is stamped at that time. The program-end flush (`OnReturn::Entry`) blocks the same way before `program ended`. A motion instruction executed above a trap activation while `core.clock < core.motion_until` is the fatal "a move inside a TRAP while the robot is still on its path is not supported (StorePath/RestoPath)" (M4-b1a). A trap that runs when the robot stands still may move.

**Delivery points** (M4-b1a; Fact 1): step 1 of the loop runs before every `step_once` of a non-blocked activation (the entry of the next statement; the entry of a pc past the body end is "after the last statement of a statement list") and after every `take_instant` (any time during a wait or a motion). Delivery is skipped while `core.pending` (the look-ahead queue) is non-empty; those interrupts are delivered at the first point after the flush, which is the same clock value because zero-time instructions do not move the clock.

At the end of the run (report building): stable-sort `marks` by `t_start` (a flush pushes the marks of a whole chain before a trap's marks; `RunInsights::mark_at` at imported.rs:1013 needs sorted marks) and `io_trace` by `t` (already in time order by construction; a test asserts it). The exec log (M4-c3) stays in execution order, numbered by position. Interrupts still queued at the end are dropped with a note (Fact 6 "neglected").

### D. Waits (Facts 17-20)

Common wait options parsed from `extras` by name (case-insensitive): `MaxTime` (num, s), `TimeFlag` (place of a bool VAR), `ErrorNumber` (place of errnum), `TimeOutSignal` (DO name), `PollRate` (WaitUntil only, min 0.004, default 0.1), `InPos` (switch). `Visualize`, `Header`, `Message`, `MsgArray`, `Wrap`, `Icon`, `Image`, `VisualizeTime`, `UIActiveSignal` are FlexPendant display options: one note per run "WaitDI \Visualize ... are display options and are not simulated", no other effect (`UIActiveSignal` is not driven, U19). `TimeOutGOSignal/Value`: apply like TimeOutSignal on a GO (value outside 0..2^bits-1 raises `ERR_GO_LIM`, Fact 17's ErrorNumber list).

**[2nd pass] Option parser.** One function for every wait, in `rapid_sys.rs` (it knows the option names): `fn wait_options(core: &mut Engine, op: &str, extras: &[ArgIr], frame: &mut Frame) -> Result<WaitOpts, Flow>` with the neutral `struct WaitOpts { max_time: Option<f64>, time_flag: Option<Place>, error_number: Option<Place>, timeout_signal: Option<SigId>, timeout_go: Option<(SigId, f64)>, poll_rate: Option<f64>, in_pos: bool }` (in `io.rs`). `ArgIr::Named { value: Some(ExprIr::Load { place }) }` gives the `Place` for `TimeFlag`/`ErrorNumber` (written through `write_place` in the activation's frame when the wait ends); `ArgIr::Conditional { name, param }` counts only when the caller's optional parameter `param` is present, and then uses its value (or its place, for `TimeFlag`/`ErrorNumber`). Rules from the manual: `TimeFlag` without `MaxTime` is ignored (Fact 17); `TimeOutSignal`/`TimeOutGOSignal` without `MaxTime` is the fatal "\TimeOutSignal needs \MaxTime" (Fact 17, "can only be used if the argument MaxTime is used"); `MaxTime` negative or not finite is fatal; `PollRate < 0.004` is fatal (Fact 18 minimum). The same parser serves `WaitUntil` (its `Cond` is the first positional argument). Version gating stays in rapid-core: `target.rs:1090-1107` marks `\TimeOutSignal|\TimeOutGOSignal|\TimeOutGOValue` on WaitUntil/WaitDI/WaitDO/... and `\ErrorNumber` on **WaitUntil only** as RW 6.14+ (`Target::optional_argument`, an error for older targets, test `optional_arguments` at target.rs:1584); `WaitDI`/`WaitDO \ErrorNumber` has no row and builds for every RW 6 target. The VC does no version check.

Each wait has an **entry** (the first `step_once` on the instruction) and a **completion** (`step_once` on the same activation once the time step marked it `due`):

- **WaitDI/WaitDO** (`InstrKind::WaitSignal`). Entry: parse options; if `TimeOutSignal` given, set it 0; if `ErrorNumber` given, set it 0. If the value holds, continue (no time, `pc + 1`). Else schedule the auto-answer (below) and set `blocked = Signal { sig, want }` with `deadline = clock + MaxTime` (or infinity). Completion: if the value holds, record `LogKind::Wait` `WaitDI {sig} = {v}: {dt:.3} s (t=..)`, set TimeFlag FALSE (U9; not written when `ErrorNumber` is given), clear `blocked`, `pc + 1`. Else (deadline reached): TimeOutSignal := 1; then `ErrorNumber` given: write `ERR_WAIT_MAXTIME`, continue; else `TimeFlag` given: write TRUE, continue; else raise `Fault::WaitTimeout` (`ERR_WAIT_MAXTIME`) at the wait as a handler-recoverable error (a RETRY runs the entry again, with a new deadline).
- **Auto-answer (A30)** still applies, **[2nd pass]** exactly to the waits it answers today: any `WaitDI` **or `WaitDO`** whose signal is not the target of any rule (exec.rs:779-814 answers both; backups rely on it, keep SC-M7-02 green); `WaitUntil` is never auto-answered (its condition is arbitrary). The entry schedules one `Answer` event at `clock + auto_answer_s` (so `\MaxTime` shorter than the answer time times out, which lets tests reach the handler).
- **Forever check**: step 2 of the machine loop (no deadline, empty heap). Keep today's text at exec.rs:816-825, but **[2nd pass]** replace its tail "(scripted inputs land in a later M4 step)" with a pointer to the I/O tab and `io.react`/`io.at`; the test `an_unmet_wait_is_an_honest_error` checks the new tail. This changes one M4-c2 golden fixture if it holds that run: rebless that file with `OPENSTATION_BLESS=1` and say so in the commit message (D18).
- **WaitUntil** (`CallProcedure External("waituntil")`). Entry: parse options, set TimeOutSignal/ErrorNumber to 0, evaluate `Cond` in the activation's frame; true: continue. Else `blocked = Until { t0: clock, period: PollRate or 0.1, k: 0 }` with the deadline. Completion at a poll instant: evaluate `Cond` again (it may call user functions through `run_nested`); true: done (record the wait line, TimeFlag FALSE); false and before the deadline: `due = false` (re-armed for `t0 + (k+1)*period`). At the deadline the condition is evaluated once more; false: timeout handling as for WaitDI, including `\ErrorNumber`, `\TimeFlag`, `\TimeOutSignal` (Fact 18). An error while evaluating `Cond` is raised in this activation (its error handler), never written into `\ErrorNumber` (Fact 18, p. 1085). `\InPos`: the queue is flushed before any wait already (A28), so it holds; keep a note-free pass.
- **WaitTime**: `\InPos` is satisfied by the flush; entry sets `blocked = Time` with `deadline = clock + s` (absolute, U3); completion records today's `WaitTime` line with the same text and time stamp as today (exec.rs:852-853) and the hold sample, so the old `RunReport::log` does not change.
- **Motion** (Section C): completion clears `blocked` without a log line (the `Move` records were written at the flush); the next `step_once` executes the instruction that asked for the flush.
- Difference that matters for cycle times: WaitDI ends exactly at the input's event time (Fact 17 "not polled"); WaitUntil ends at the first poll instant at or after it (Fact 18).
- A trap pushed on top of a blocked activation does not touch its `Blocked`; when the trap returns, the activation below gets `due = true` so its wait is re-checked at once (WaitDI checks the condition first, then the deadline: U3).

### E. Errors and the ERR table (A19 upgrade; M4-a1, on the recursive interpreter)

`faults.rs` (neutral):

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault { DivisionByZero, NotInteger, IndexOutOfBounds, ArgumentNotPresent,
                 FunctionWithoutReturn, IllegalRaise, WaitTimeout, RetryLimit, ArgumentValue,
                 AnalogLimit, GroupLimit, InterruptAlreadyConnected, NoMoreInterrupts,
                 UnknownInterrupt, InterruptIsSafe }
```

`rapid_sys.rs` (RAPID spelling):

```rust
pub(crate) const ERR_TABLE: &[(&str, f64)];                 // full list, literal numbers (U1)
pub(crate) fn err_name(f: Fault) -> &'static str;           // Fault::DivisionByZero -> "ERR_DIVZERO"
pub(crate) fn errno_of(lower_name: &str) -> Option<f64>;    // used by read_place
pub(crate) fn name_of(n: f64) -> Option<&'static str>;      // for log lines
```

Mapping: DivisionByZero ERR_DIVZERO, NotInteger ERR_NOTINTVAL, IndexOutOfBounds ERR_OUTOFBND, ArgumentNotPresent ERR_NOTPRES, FunctionWithoutReturn ERR_FNCNORET, IllegalRaise ERR_ILLRAISE, WaitTimeout ERR_WAIT_MAXTIME, RetryLimit ERR_EXCRTYMAX, ArgumentValue ERR_ARGVALERR, AnalogLimit ERR_AO_LIM, GroupLimit ERR_GO_LIM, InterruptAlreadyConnected ERR_ALRDYCNT, NoMoreInterrupts ERR_INOMAX, UnknownInterrupt ERR_UNKINO, InterruptIsSafe ERR_INOISSAFE.

`ERR_TABLE` = the 182 names of Instr pp. 1665-1672 in this order, numbered 1001.., then the kernel-only name `ERR_MAXINTVAL` (Kernel p. 137) as 1183. **[2nd pass]** `LONG_JMP_ALL_ERR` is **not** given a number: it is a filter word that catches "all kinds of errors at the error recovery point" (Fact 40), and a numbered constant would silently make `ERROR (LONG_JMP_ALL_ERR)` catch nothing. Long jump is not modelled; reading `LONG_JMP_ALL_ERR` anywhere (including a handler filter) is the fatal "error recovery with long jump (LONG_JMP_ALL_ERR) is not supported yet". The list (the `| kernel only` and `| constant` tails are not table rows except `ERR_MAXINTVAL`):

ERR_ACC_TOO_LOW ERR_ACTIV_PROF ERR_ALIASCAM_DEF ERR_ALIASIO_DEF ERR_ALIASIO_TYPE ERR_ALRDY_MOVING ERR_ALRDYCNT ERR_AO_LIM ERR_ARGDUPCND ERR_ARGNAME ERR_ARGNOTPER ERR_ARGNOTVAR ERR_ARGVALERR ERR_AXIS_ACT ERR_AXIS_IND ERR_AXIS_MOVING ERR_AXIS_PAR ERR_BUSSTATE ERR_BWDLIMIT ERR_CALC_DIVZERO ERR_CALC_NEG ERR_CALC_OVERFLOW ERR_CALLPROC ERR_CAM_BUSY ERR_CAM_COM_TIMEOUT ERR_CAM_GET_MISMATCH ERR_CAM_MAXTIME ERR_CAM_NO_MORE_DATA ERR_CAM_NO_PROGMODE ERR_CAM_NO_RUNMODE ERR_CAM_NOT_ON_NETWORK ERR_CAM_SET_MISMATCH ERR_CFG_ILL_DOMAIN ERR_CFG_ILLTYPE ERR_CFG_INTERNAL ERR_CFG_LIMIT ERR_CFG_NOTFND ERR_CFG_OUTOFBOUNDS ERR_CFG_WRITEFILE ERR_CNTNOTVAR ERR_CNV_CONNECT ERR_CNV_DROPPED ERR_CNV_NOT_ACT ERR_CNV_OBJ_LOST ERR_COLL_STOP ERR_COMM_INIT ERR_CONC_MAX ERR_DEV_MAXTIME ERR_DIPLAG_LIM ERR_DIVZERO ERR_EXCRTYMAX ERR_EXECPHR ERR_FILEACC ERR_FILEEXIST ERR_FILEOPEN ERR_FILNOTFND ERR_FIT_NOT_PLANE ERR_FIT_NUMPOINTS ERR_FIT_POINTS_IN_LINE ERR_FIT_POINTS_NOT_LINE ERR_FIT_POINTS_TOO_CLOSE ERR_FIT_TOO_FEW_POINTS ERR_FIT_TOO_MANY_POINTS ERR_FNCNORET ERR_FRAME ERR_GO_LIM ERR_ILLDIM ERR_ILLQUAT ERR_ILLRAISE ERR_INDCNV_ORDER ERR_INOISSAFE ERR_INOMAX ERR_INT_MAXVAL ERR_INT_NOTVAL ERR_INVDIM ERR_IODISABLE ERR_IOENABLE ERR_IOERROR ERR_LINKREF ERR_LOADED ERR_LOADID_FATAL ERR_LOADID_RETRY ERR_LOADNO_INUSE ERR_LOADNO_NOUSE ERR_MOD_NOT_LOADED ERR_MODULE ERR_NAME_INVALID ERR_NO_ALIASIO_DEF ERR_NO_SGUN ERR_NORUNUNIT ERR_NOT_MOVETASK ERR_NOTARR ERR_NOTEQDIM ERR_NOTINTVAL ERR_NOTPRES ERR_NOTSAVED ERR_NUM_LIMIT ERR_ORIENT_VALUE ERR_OUTOFBND ERR_OUTSIDE_REACH ERR_OVERFLOW ERR_PATH ERR_PATH_STOP ERR_PATHDIST ERR_PERSSUPSEARCH ERR_PID_MOVESTOP ERR_PID_RAISE_PP ERR_PRGMEMFULL ERR_PROCSIGNAL_OFF ERR_PROGSTOP ERR_RANYBIN_CHK ERR_RANYBIN_EOF ERR_RCVDATA ERR_REFUNKDAT ERR_REFUNKFUN ERR_REFUNKPRC ERR_REFUNKTRP ERR_RMQ_DIM ERR_RMQ_FULL ERR_RMQ_INVALID ERR_RMQ_INVMSG ERR_RMQ_MSGSIZE ERR_RMQ_NAME ERR_RMQ_NOMSG ERR_RMQ_TIMEOUT ERR_RMQ_VALUE ERR_ROBLIMIT ERR_SC_WRITE ERR_SGUN_ESTOP ERR_SGUN_MOTOFF ERR_SGUN_NEGVAL ERR_SGUN_NOTACT ERR_SGUN_NOTINIT ERR_SGUN_NOTOPEN ERR_SGUN_NOTSYNC ERR_SIG_NOT_VALID ERR_SIGSUPSEARCH ERR_SOCK_ADDR_INUSE ERR_SOCK_ADDR_INVALID ERR_SOCK_CLOSED ERR_SOCK_EXEC_LEVEL ERR_SOCK_IS_BOUND ERR_SOCK_IS_CONN ERR_SOCK_NET_UNREACH ERR_SOCK_NOT_BOUND ERR_SOCK_NOT_CONN ERR_SOCK_TIMEOUT ERR_SOCK_UNSPEC ERR_SPEED_REFRESH_LIM ERR_SPEEDLIM_VALUE ERR_STARTMOVE ERR_STORE_PROF ERR_STRTOOLNG ERR_SYM_ACCESS ERR_SYMBOL_TYPE ERR_SYNCMOVEOFF ERR_SYNCMOVEON ERR_SYNTAX ERR_TASKNAME ERR_TP_DIBREAK ERR_TP_DOBREAK ERR_TP_MAXTIME ERR_TP_NO_CLIENT ERR_TRUSTLEVEL ERR_TXTNOEXIST ERR_UDPUC_COMM ERR_UI_BUTTONS ERR_UI_ICON ERR_UI_INITVALUE ERR_UI_MAXMIN ERR_UI_NOTINT ERR_UISHOW_FATAL ERR_UISHOW_FULL ERR_UNIT_PAR ERR_UNKINO ERR_UNKPROC ERR_UNLOAD ERR_USE_PROF ERR_WAIT_MAXTIME ERR_WAITSYNCTASK ERR_WHLSEARCH ERR_WOBJ_MOVING | kernel only: ERR_MAXINTVAL | constant: LONG_JMP_ALL_ERR

(The extraction of p. 1672 prints `ERR_UISHOW_FULL` twice because a description mentions it; it is one name. A unit test asserts no duplicates and 182 + 1 names, numbers 1001..=1183, and that `LONG_JMP_ALL_ERR` is absent.)

Fault sites that become handler-recoverable (`Flow::Raised { errno: Some(n), span }`, `n = errno_of(err_name(fault))`), each with the kernel/instr meaning: `/`, DIV, MOD by zero -> ERR_DIVZERO ("division by zero"); DIV/MOD non-integer -> ERR_NOTINTVAL ("not integer value"); array index out of range -> ERR_OUTOFBND; optional parameter not present -> ERR_NOTPRES; function ended without RETURN -> ERR_FNCNORET; `RAISE n` outside 1..90 and not booked -> ERR_ILLRAISE; wait timeouts -> ERR_WAIT_MAXTIME (M4-a2b); SetDO/SetGO `\SDelay` > 2000 -> ERR_ARGVALERR; SetAO outside min/max -> ERR_AO_LIM; SetGO outside 0..2^bits-1 -> ERR_GO_LIM (M4-a2a); interrupt errors per Facts 6, 10 (M4-b1a/b1b). Everything else stays a fatal `RunError` (unreachable targets, unsupported instructions, type errors) because no ERR constant documents it.

Handler changes (M4-a1 writes them in `run_routine`; M4-c2's stack unwinding carries them unchanged, captured by its golden fixtures):
- A `Raised` while `in_handler` propagates to the caller only when the instruction was a code-less `RAISE` (Fact 14; recognisable today as `Flow::Raised { errno: None }`, exec.rs:856-865, since every other source carries `Some(n)`; propagate it as `errno` of the handled error, as exec.rs:624-627 already does); any other error in a handler is fatal "error {name} inside the error handler of {routine} reached the system error handler" (Fact 13).
- The retry counter moves to the engine (`Engine::retries`, so `core.retries` on the machine; it is an "internal system counter", Fact 15, not one per activation: M4-c2 must keep it there and not reintroduce the per-handler count), limit `opts.max_retries` (4); reset per U4. On overflow raise `ERR_EXCRTYMAX` at the failed instruction; if it is exceeded again while handling `ERR_EXCRTYMAX`, fatal "more than 4 RETRYs (ERR_EXCRTYMAX)".
- `ResetRetryCount` (rapid_sys) resets the counter.
- Log one line per handled error: `error {ERR name or number} handled in {routine} (t={:.3} s)` (the clock format every other log line uses). M4-a1 writes it with `log.push` like its neighbours; M4-c3 converts every `log.push` (grep, not only its list of fifteen) to `Engine::record`, this one as `LogKind::Error`. **[2nd pass]** The final "unhandled error N" message in `execute()` (exec.rs:196-202) and the "error N not recovered" message (exec.rs:576-588) print the ERR name when `name_of(n)` knows it (`unhandled error ERR_WAIT_MAXTIME`), else the number as today.
- `BookErrNo` (rapid_sys): the errnum variable must be -1 (Fact 33, else fatal); assign the next number from 20001 upward (OpenStation range, U1); `RAISE` accepts booked numbers.

Predefined names: `rapid_sys` answers `ERR_*` names (`errno_of`), `high`/`low`/`edge` (Fact 27) and the type names `errnum`/`dionum`. **[2nd pass]** `read_place` order for external names: `ERRNO`, `INTNO` (M4-b1a), `LONG_JMP_ALL_ERR` (fatal, above), `sysdata` (existing predefined data), `rapid_sys` predefined names, then the run's signal names (Section B pre-scan, M4-a2a), else today's "unknown name" error. Predefined data comes before signals because "if other data with the same name is defined then these signals cannot be used" (Fact 26); module data always wins (lowering resolves it before External). A signal named like predefined data (for example `high`) therefore cannot be read in value context; log one note per run when a configured signal name collides with a predefined name.

### F. Outputs (rapid_sys.rs, Facts 21-25; M4-a2a)

- Set/Reset/InvertDO (IR instructions): type check DO; InvertDO pushes a mark (fix).
- **[2nd pass]** Every signal argument goes through one resolver `fn signal_ref(&self, expr: &ExprIr, op: &str, want: SignalKind) -> Result<SigId, Flow>` replacing `signal_name`. A signal held in RAPID data (`VAR signaldo x;` + `AliasIO`, i.e. a `Load` of module data, a parameter or a slot) is the fatal "{op}: signals declared in RAPID (AliasIO) are not supported yet". `AliasIO` itself stays "not available" (catalogue row Instr p. 38 exists; its semantics were not researched for this brief).
- `SetDO [\SDelay|\Sync] sig, v`: v != 0 -> 1. Any SetDO on a signal cancels its pending delayed change (Fact 22, U6). `\SDelay`: check <= 2000, push `DelayedSet` at `clock + d`, log `SetDO {sig} := {v} in {d:.3} s (t=..)`; at the event log `Set {sig} := {v} (delayed, t=..)`. `\Sync`: as plain (U7).
- `PulseDO [\High] [\PLength] sig`: length default 0.2, range 0.001..2000 else fatal; signal 0 or `\High`: set 1 now, `PulseEnd` 0 at `clock + len` (`\High` on a signal already 1: no edge now, end at 0 after len); already 1 without `\High`: U5 error.
- `SetAO sig, v` (AO, ERR_AO_LIM against min/max); `SetGO [\SDelay] sig, Value|Dvalue` (GO, integer 0..2^bits-1 else ERR_GO_LIM).
- Functions: `DInput(di)`, `DOutput(do)`, `AInput(ai)`, `AOutput(ao)`, `GInput(gi)`, `GOutput(go)` return the current value; type-checked. (Pages: DInput 1258, DOutput 1269, AInput 1153; **[2nd pass, checked]** AOutput p. 1157 "AOutput is used to read the current value of an analog output signal", return "The current value of the signal", argument `signalao`; GInput p. 1323 and GOutput p. 1328 return "The current value of the signal (a positive integer)".)
- `ErrWrite [\W|\I] Header, Reason [\RL2..]`: log `ErrWrite {level 80001|80002|80003}: {Header}: {Reason} ...` (Fact 31). `Break`: U14. (`TPWrite`'s fix is M4-a1: no space before the option value; numbers with the 6-significant-digit rule, Fact 30, via a shared `fmt_rapid_num` in `rapid_sys.rs`.)
- `inspect.rs`: `Step::Call` gains `signal: Option<String>` (the first positional argument when it is a plain external load) so the app's signal uses include SetDO/PulseDO/SetAO/SetGO/ISignalDI/ISignalDO and their expected kinds.

### G. Interrupts (`interrupts.rs`, Facts 1-11; M4-b1a, M4-b1b) - on the machine

```rust
pub(crate) enum Source { Digital { signal: SigId, trigg: u8 /*0,1,2*/ }, Timer { period: f64 } }
pub(crate) struct Interrupt { pub id: u32, pub trap: usize, pub var_name: String,
    pub source: Option<Source>, pub single: bool, pub safe: bool,
    pub asleep: bool, pub fired: bool, pub timer_token: u64 }
pub(crate) struct Interrupts { next_id: u32, table: BTreeMap<u32, Interrupt>,
    queue: VecDeque<(u32, f64)>, pub enabled: bool, pub in_trap: u32, pub intno: Option<f64> }
// machine.rs: the trap frame
enum OnReturn { Entry, Procedure { .. }, Trap { intno: u32, run: usize /* index into RunReport::traps */ } }
```

`Interrupts` lives in `Engine` (`core.interrupts`). `in_trap` counts activations with `OnReturn::Trap` on the stack (0 or 1 in practice, since interrupts are disabled inside a trap).

- `CONNECT v WITH t` (BindInterrupt): if `v`'s current value is an id in the table -> ERR_ALRDYCNT; 100 active -> ERR_INOMAX; else allocate `next_id` (U8), write it into the place, store `trap` (resolve `Callee::Routine`; External -> fatal "TRAP x not found").
- `ISignalDI|ISignalDO [\Single|\SingleSafe] sig, trigg, v`: signal kind must match; `v` must hold a connected id (U11); `source` must be None (else U11 error). Edges are seen only from later changes (Fact 8).
- `ITimer [\Single|\SingleSafe] time, v`: min 0.01 single / 0.1 cyclic (fatal if smaller); push `Timer` at `clock + time`; on firing, cyclic re-push at `fire_t + period` (Fact 9, "from when the interrupt occurs").
- `IDelete v`: remove entry and its queued items, invalidate its timer token (U17 when unknown). `ISleep v`: ERR_UNKINO if unknown (and U18), ERR_INOISSAFE if safe, else asleep. `IWatch v`: ERR_UNKINO if unknown, else awake. `IDisable`/`IEnable`: flag.
- Generation (from `IoState::change` edges and `Timer` events, both applied inside `pump`/`take_instant`): skip if asleep (record `LogKind::Interrupt` `interrupt {id} ignored: ISleep (t=..)`), or single and fired; mark fired; push to queue (30 max, else fatal "interrupt queue full (30)"); if disabled or in a trap, record `interrupt {id} queued (t=..)`.
- **Delivery = a pushed activation.** In step 1 of the machine loop, while `enabled`, `in_trap == 0`, `core.pending` empty and the queue non-empty: pop FIFO; set `intno`; push `RunReport::traps` entry `TrapRun { intno, trap, t_start: clock, t_end: NaN }`; record `TRAP {name} for interrupt {id} (t=..)`; push `Activation { frame: the trap routine's fresh frame, pc: 0, on_return: OnReturn::Trap { intno, run }, blocked: None, .. }` **on top of** the interrupted activation, which keeps its own `pc` and its `Blocked` (a wait or a moving robot) untouched; `in_trap += 1`. The trap's statements then run through ordinary `step_once` calls at the event time. No `run_routine` call and no recursion: the depth limit (128) counts the trap activation like a call.
- **Return.** When `step_once` reaches `RETURN` or the end of a trap's body (Fact 3): pop; record `TRAP {name} returned (t=..)`; set `t_end`; `in_trap -= 1`; the activation below gets `due = true` if blocked (Section D). The next queued interrupt is delivered by the next loop iteration at the same instant (Fact 2, FIFO).
- **Errors.** M4-c2's activation-by-activation unwinding stops at an `OnReturn::Trap` activation: an error that the trap's own handler does not recover (or a `RAISE` inside the trap, Fact 5) is the fatal "error {name} in TRAP {trap} reached the system error handler"; a handler inside the trap that RETRYs or TRYNEXTs works normally. `Flow::Stop` ends the run.
- Motion inside a trap: allowed when the robot stands still; fatal while `core.clock < core.motion_until` (Section C).
- `INTNO` reads `intno` (fatal "INTNO read before any interrupt" when None).
- `RunReport` gains `traps: Vec<TrapRun { intno: u32, trap: String, t_start: f64, t_end: f64 }>`.
- Not yet (honest fatal errors, listed in decisions): ISignalAI/AO/GI/GO (Fact 12: sample period unknown), IError, IPers, IVarValue, ISignalDI on a signal passed as a routine parameter, RAISE long jump from a trap to a normal-level recovery point.

### H. Determinism

Inputs are only `ModuleIr` + `ExecOptions` (+ robot). The heap orders by (time, sequence); sequence numbers come from execution order; rule ids are fixed; no clock, randomness or hash-order iteration reaches the log (use `BTreeMap` or sorted vectors where order is observable). The machine adds a second property: **the run does not depend on how the observer advances** (Section C, step 2). Tests: the same run twice gives byte-identical canonical log (M4-c3) and trace text, and M4-c2's chunking test is repeated on programs with scripted inputs, timeouts and traps (`io_runs_are_identical_across_chunkings`, `trap_runs_are_identical_across_chunkings`). Golden fixtures (app tests, below) lock the RAPID-to-trace path.

### I. App side

- `crates/openstation-app/src/io.rs` (new): `IoModel { signals: Vec<SignalDef>, rules: Vec<IoRule>, answer_s: Option<f64>, next_rule: u32, initial_overrides: BTreeMap<String, f64> }` in `AppState`; `fn setup_for_run(&self, cell: Option<&ImportedCell>) -> IoSetup` merges EIO.cfg signals (backup, read-only rows, `-Default` per U12, `initial_overrides` applied) with the model's own signals and rules; backups default `answer_s = Some(DEFAULT_RESPONSE_S)` as today, stations `None`. The signal names are also what M5's palette offers for `signaldi`/`signaldo` fields in a station (`docs/plan/m5-visual.md` expects a station signal list from M4-a).
- `.ostation`: optional additive `"io": { "signals": [{"name","kind","initial","min","max","bits"}], "rules": [{"id","at"|"when","becomes","after","nth"|"from","signal","value"}], "answer": 0.5, "initial": {"<name>": <v>} }`, written only when non-empty (keeps old files byte-identical), read with schema errors naming the field. **[2nd pass]** Write it like the existing optional fields `work_frame`/`measures` (archive.rs:454-477, the project's own `Json` type, no serde); read it next to where those are read (grep `"measures"` in archive.rs). **No version bump** (an older build passes over the field, as it does for `measures`; D19's allocation applies only to packages that need a new version, and the test `io_section_does_not_change_the_version` pins that `VERSION` stays whatever it is at integration). `kind` is one of `"di" "do" "ai" "ao" "gi" "go"`.
- **[2nd pass]** `setup_for_run` sets `unknown = Refuse` only for a station whose own signal list is non-empty; backups and list-less stations get `Accept` (U20).
- Runs: `program.rs:1188` and `imported.rs:3034` pass `io: state.io.setup_for_run(..)`. Headless (`--script`, `--exec`, MCP) and window use the same `AppState`, so the same setup. When M4-c5 (`AppAutomation::simulate_with`, `vcbuild.rs`) and M4-d1 (`program::run_station(state, RunConfig, controls)`, D20) land after this, they carry `state.io.setup_for_run(..)` in the `ExecOptions` they build (`docs/plan/northstar.md` already writes `state.io.setup_for_run(None)` into `run_station`).
- I/O tab for **both** modes (same-window rule; M4-a3b): move the backup tab's body (ui/cell.rs:2238-2370) into `ui/io.rs` shown under Simulation for station and backup: signal table (name, type, initial, source "EIO.cfg"/"station", used by, value now, problem), add/edit/delete, scripted inputs list with a one-line editor per rule ("At [t] s set [signal] to [v]" / "When [signal] becomes [v], [s] s later set [signal] to [v] [every / only the n-th / from the n-th]"), auto-answer checkbox + seconds, the last run's I/O trace and trap lines. Every button calls an engine command. Strings in `i18n.rs` (no forbidden glyphs). `ui/controller.rs:171` opens the tab in both modes. A window test uses M2-a5's headless harness (`ui::testkit::Headless`, shared code S12) rather than a screenshot.
- Retire A34 (verified by Fact 21) in decisions.md; update A19, A22 (U15), A30 (kept as the fallback).
- **Engine commands** (owned here, D28: `io.signal.add|edit|delete` and every `io.*`; other briefs, including M8-ev2's coverage table and the north-star scripts, use these names). Each command's `api::Spec` kind (D15): `io.signals`, `io.rules`, `io.trace`, `io.value` are **Read**; `io.signal.add|edit|delete`, `io.at`, `io.react`, `io.rule.delete`, `io.answer` are **Edit** (they change the station or the backup's saved I/O setup, one undo step each, saved in `.ostation`). If the `kind` field has not landed when M4-a3a is coded, set `edits` false/true accordingly and the package that adds `kind` classifies them by this list. `io.signals problems=true` lists only rows with a problem (missing from EIO.cfg, wrong type for the instruction that uses it: the A34 check the backup I/O tab shows today), so no separate `io.check` command is needed (M8-ev2 rewires its "I/O check" row to it).
- **[2nd pass] Automation facade.** `hook.rs:350` `StationOp::SetSignal { name, value }` stops being "unsupported ... M4" (this is M4): it runs the engine command `io.signal.edit names=<name> initial=<0|1|v>` (digital `SignalValue::Digital(b)` -> 0/1, `Analog(v)` -> v), i.e. it sets the value the signal starts with in the next run. A name that is not in the signal list (station list or EIO.cfg) is an error naming `io.signal.add`. `Probe::Signal` keeps reading the last run's trace (hook.rs:503-518); add a fallback to the configured initial value when the last run never drove the signal (instead of today's "never drove" error), so `perform(SetSignal)` then `probe(Signal)` round-trips without a run, as the in-memory reference facade does (automation-api/src/lib.rs:296-323). Forcing a signal during a live run is M4-c4/M4-c5's `Control` record (Section J), not this op.

### J. What M4-c4 (services, after M4-b1b) builds on

M4-c4 lands after this work (D2) and must keep every test of M4-a2a..M4-b1b green. The blocked states make its services simple; this is the contract:
- `stop(Instruction)` ("the current move or wait finishes") = run until the top activation has no `blocked`. Resume after a stop mid-wait needs nothing: the wait is data and is re-checked.
- PP view: while blocked, the PP is the activation's `pc` (the wait instruction, or the instruction that asked for the flush); the motion pointer is unchanged.
- PP moves: drop heap events with `t > now` (delayed sets, pulse ends, scripted inputs and timers after now), drop queued interrupts; PP to main also clears the interrupt table and timers and re-enables interrupts (Facts 6, 36, 39); rebuild `IoState` as initial values + the remaining I/O events (M4-c4's S13: values as of now).
- Forced signals (a `Control` record): push a new `EventKind::Forced { signal, value }` at `t(now_us)` into the heap; the loop applies it in order and it triggers rules and interrupts like any change. M4-c4 adds the variant and its `IoSource::Forced`.
- `LogKind` gains one variant here, `Interrupt` (canonical `interrupt`), for the queued/ignored/TRAP lines (M4-b1a); `Io`, `Wait`, `Note`, `Error` are used as M4-c3 defines them.

## Work packages

All virtual-controller packages are core-only: they build and test `virtual-controller`; their only app edits are the one-line `ExecOptions` literal changes named below, checked by the closing `cargo clippy --workspace --all-targets -- -D warnings`. They sit in the `exec.rs` serial chain (D2, F1): never two of them, or one of them and an M3-c/M4-c `exec.rs` package, in one wave. Planned waves (critic section 5): M4-a1 W6, M4-a2a -> M4-a2b W9, M4-b1a -> M4-b1b W10, M4-a3a -> M4-a3b W12 (spine lane), M4-b2 W14 (spine lane, before M4-d1).

### M4-a1 - Error model, the ERR table and the ADR (M, virtual-controller; on the recursive interpreter)
Depends on M3-c6 (the `exec.rs` chain before it; M3-c4 if M3-c6 is dropped). Must land before M4-c2 (its rules are captured by M4-c2's golden fixtures).
Files: `virtual-controller/src/faults.rs` (new), `rapid_sys.rs` (new: ERR table and mapping, `high/low/edge`, `tpwrite`/`stop` moved from `exec.rs`, `ResetRetryCount`, `BookErrNo`, `fmt_rapid_num`), `exec.rs`, `lib.rs` (module list, status doc); `openstation-app/src/imported.rs` (one line: the `ExecOptions` literal at :3034 ends in `..ExecOptions::default()`).
Steps: ADR (Section A) first; ERR table + lookups; `high/low/edge`; `read_place` order; RAISE range + BookErrNo; fault sites to Raised (list in E); handler-internal errors fatal; engine-level retry counter, `max_retries`, ERR_EXCRTYMAX, `ResetRetryCount`; TPWrite format fix; error log lines.
Unit tests (exec.rs / rapid_sys.rs): `err_table_has_182_manual_names_and_no_duplicates`, `err_names_resolve_in_expressions`, `divzero_is_handled_with_err_divzero_and_retry`, `out_of_bounds_index_raises_err_outofbnd`, `missing_optional_parameter_raises_err_notpres`, `raise_outside_1_to_90_raises_err_illraise`, `bookerrno_assigns_a_number_and_raise_uses_it`, `error_inside_a_handler_reaches_the_system_error_handler`, `coded_raise_free_propagation_still_reaches_the_caller`, `fifth_retry_raises_err_excrtymax_into_the_same_handler`, `reset_retry_count_allows_four_more`, `retry_counter_resets_after_the_retried_instruction_succeeds`, `tpwrite_num_has_no_space_and_six_digits`, **[2nd pass]** `long_jmp_all_err_is_an_honest_not_yet_error`, `coded_raise_inside_a_handler_reaches_the_system_error_handler` (Fact 14), `err_names_in_a_handler_filter_select_the_handler` (`ERROR (ERR_DIVZERO)` catches a division by zero, `ERROR (ERR_OUTOFBND)` lets it pass to the caller), `retry_in_the_caller_after_a_propagated_raise_reexecutes_the_call` (Fact 40 example). Existing tests that must still pass unchanged: `error_handlers_catch_raise_and_trynext_continues`, `handler_fall_through_reaches_the_system_error_handler`, `unhandled_raise_ends_the_run` (exec.rs:3034-3133).
Docs: decisions.md (the ADR; U1, U4, U16 as A4x; A19 updated), CHANGELOG.

### M4-a2a - Signal matrix, scripted inputs, outputs and the machine's time step (M, virtual-controller)
Depends on M4-a1, M4-c2, M4-c3 (the machine and `Engine::record`). Files: `io.rs` (new), `rapid_sys.rs`, `machine.rs` (`Activation::blocked`, `Blocked`, `WaitKind`, the loop's `pump`/`next_instant`/`take_instant`, Motion blocking at the flush micro-step and `play_joint_move`), `exec.rs` (`ExecOptions.io`, signal reads, `signal_ref`, Set/Reset/InvertDO, WaitDI/WaitDO/WaitTime entry and completion without options), `inspect.rs`, `lib.rs`; `openstation-app/src/imported.rs` (one line: `io: IoSetup { auto_answer_s: self.response_s, ..IoSetup::default() }`).
Steps: `IoSetup` in `ExecOptions` (remove `simulated_input_s`); `IoState` and the heap; signal pre-scan; `take_instant` and the loop of Section C; Motion and WaitTime as blocked states (no events: identical clock values); hold-sample guard; signal reads in expressions + D/A/G Input/Output functions; Set/Reset/InvertDO type checks; SetDO/PulseDO/SetAO/SetGO; rules; WaitDI/WaitDO without options woken by events, auto-answer through the heap, forever check with the new tail; final sorting of marks/trace; `IoEvent.source: IoSource { Program, Delayed, Pulse, Rule(u32), Answer }` (keep `simulated` = Rule or Answer); `Step::Call.signal`.
Unit tests: `signal_list_rejects_unknown_names`, `permissive_mode_accepts_any_name_once_noted`, `program_cannot_write_an_input`, `di_reads_in_if_and_assignment`, `dinput_and_doutput_return_values`, `setdo_sdelay_changes_later_and_execution_continues`, `second_setdo_cancels_a_pending_delay`, `setdo_sdelay_over_2000_raises_err_argvalerr`, `pulsedo_default_length_is_0_2_s`, `pulsedo_high_on_a_high_signal_ends_low`, `pulsedo_without_high_on_a_high_signal_is_an_honest_error`, `setgo_outside_bits_raises_err_go_lim`, `setao_outside_limits_raises_err_ao_lim`, `at_rule_sets_an_input_at_its_time`, `when_rule_answers_an_output_after_its_delay`, `nth_occurrence_rule_skips_the_others`, `zero_delay_rule_loop_is_reported`, `waitdi_already_true_takes_no_time`, `waitdi_ends_at_the_input_event_time_not_polled`, `waitdi_forever_without_events_is_an_honest_error`, `auto_answer_still_answers_undriven_inputs`, `input_during_a_motion_is_stamped_inside_the_motion`, `marks_and_trace_are_sorted_by_time`, `same_setup_gives_byte_identical_log_and_trace`, **[2nd pass]** `signal_read_before_any_signal_instruction_is_known` (pre-scan), `misspelt_variable_is_still_an_unknown_name_error`, `predefined_data_wins_over_a_signal_of_the_same_name`, `backup_mode_accepts_unknown_names_with_one_note`, `waitdo_is_still_auto_answered`, `aliasio_signal_variable_is_an_honest_error`, **[reconciled]** `motion_and_waittime_without_events_keep_the_m4_c2_goldens` (M4-c2's fixtures still match; only the wait-forever tail is reblessed), `io_runs_are_identical_across_chunkings`, `blocked_wait_keeps_the_pc_on_the_wait_instruction`. `a_simulated_cell_answers_waits_after_its_response_time` (exec.rs:2610-2705) is ported to `io.auto_answer_s` and must give the same log.
Docs: decisions.md (U2, U5-U7, U12, U13, U14, U20 as A4x; A30 updated), lib.rs status and the exec.rs module doc (exec.rs:25-33), CHANGELOG.

### M4-a2b - Wait options and WaitUntil (S, virtual-controller)
Depends on M4-a2a. Files: `rapid_sys.rs` (`wait_options`, `waituntil`), `io.rs` (`WaitOpts`), `machine.rs` (Until polling, timeout completion), `exec.rs` (WaitDI/WaitDO options).
Steps: the option parser with `Conditional` arguments; `\MaxTime` deadlines; `\TimeFlag`, `\ErrorNumber`, `\TimeOutSignal`, `\TimeOutGOSignal/Value`; display options noted once; WaitUntil entry, poll instants `t0 + k*p`, deadline evaluation, `Cond` errors to the handler; `Fault::WaitTimeout`.
Unit tests: `waitdi_maxtime_raises_err_wait_maxtime`, `waitdi_timeflag_true_on_timeout_no_error`, `waitdi_errornumber_wins_over_timeflag`, `waitdi_timeoutsignal_set_on_timeout`, `waituntil_polls_every_0_1_s_by_default`, `waituntil_pollrate_and_maxtime`, `auto_answer_slower_than_maxtime_times_out`, **[2nd pass]** `timeoutsignal_without_maxtime_is_refused`, `timeflag_without_maxtime_is_ignored`, `conditional_maxtime_follows_the_callers_optional_parameter`, `waituntil_errornumber_gets_err_wait_maxtime`, `pollrate_below_0_004_is_refused`, **[reconciled]** `waituntil_cond_error_goes_to_the_handler_not_errornumber` (Fact 18), `retry_after_a_timeout_restarts_the_wait_with_a_new_deadline`, `timed_out_wait_is_identical_across_chunkings`.
Docs: decisions.md (U3, U9, U19 as A4x), CHANGELOG.

### M4-b1a - Interrupt delivery as pushed activations (M, virtual-controller)
Depends on M4-a2b. Files: `interrupts.rs` (new), `machine.rs` (`OnReturn::Trap`, delivery in the loop's step 1, return, unwinding stops at a trap, motion-in-trap guard), `exec.rs` (BindInterrupt, `INTNO`), `rapid_sys.rs` (ISignalDI/DO, ITimer, IDelete), `execlog.rs` (`LogKind::Interrupt`), `lib.rs`.
Unit tests: `connect_writes_a_new_interrupt_number`, `connect_twice_raises_err_alrdycnt`, `connect_101_raises_err_inomax`, `isignaldi_fires_on_rising_edge_only`, `isignaldi_edge_fires_on_both_flanks`, `isignaldi_ignores_a_change_before_the_order`, `isignaldi_single_fires_once`, `isignaldo_fires_on_program_output_at_next_statement`, `trap_runs_during_waittime_at_the_event_time`, `trap_runs_during_a_motion_and_stamps_its_io_there`, `trap_runs_at_statement_entry_after_zero_time_output`, `interrupts_are_disabled_inside_a_trap_and_queued`, `idelete_then_reconnect_works`, `itimer_single_and_cyclic_timing`, `intno_identifies_the_interrupt_in_a_shared_trap`, `error_in_a_trap_reaches_the_system_error_handler`, `move_in_a_trap_while_moving_is_an_honest_error`, **[2nd pass]** `idelete_of_an_unknown_interrupt_is_a_note` (U17), `isignaldi_twice_without_idelete_is_an_honest_error` (U11), `connect_in_a_loop_raises_err_alrdycnt_the_second_time` (Fact 36), `trap_waiting_past_the_motion_end_keeps_the_clock_monotonic`, `trap_with_its_own_error_handler_recovers_inside_the_trap`, `cyclic_timer_wait_ends_at_the_virtual_time_limit` (moved here from M4-a2: it needs `ITimer`), **[reconciled]** `trap_is_a_pushed_activation_and_the_interrupted_wait_resumes` (stack depth during the trap is one more; the WaitDI below ends at its own input after the return), `trap_runs_are_identical_across_chunkings`.
Docs: decisions.md (U2 confirmed for traps, U8, U11, U15, U17 as A4x), lib.rs status, CHANGELOG.

### M4-b1b - Interrupt control: sleep, watch, disable, limits, not-yet list (S, virtual-controller)
Depends on M4-b1a. Files: `interrupts.rs`, `rapid_sys.rs` (ISleep, IWatch, IDisable, IEnable, the not-yet list), `machine.rs` (drop queued interrupts at program end).
Unit tests: `idisable_queues_and_ienable_delivers_fifo`, `isleep_discards_and_iwatch_resumes`, `isleep_on_a_safe_interrupt_raises_err_inoissafe`, `iwatch_unknown_raises_err_unkino`, `isleep_on_a_connected_unordered_interrupt_raises_err_unkino` (U18), `queue_overflow_at_30_is_reported`, `queued_interrupts_at_program_end_are_dropped_with_a_note`, `a22_copy_out_overwrites_a_trap_write_documented`, `isignalai_is_an_honest_not_yet_error`, `queued_items_survive_isleep` (U10).
Docs: decisions.md (U10, U18 as A4x; not-yet list including long jump and `LONG_JMP_ALL_ERR`; the pre-existing handler-search difference from Risks), lib.rs status, the exec.rs module doc, CHANGELOG.

### M4-a3a - App: I/O model, saving, engine commands, automation facade, golden traces, E2E SC-M4-02 (M, openstation-app)
Depends on M4-a2b and M4-b1a (`io.trace` prints trap lines). It uses nothing of M4-c4 and edits no file of the `virtual-controller` crate, so it may be built beside M4-c4 (lead note L31; the first plan placed it after M4-c4 in the waves). Files: `src/io.rs` (new), `state.rs` (AppState field; F8 serial), `journal.rs` only if the undo snapshot needs the field listed, `archive.rs` (F3: no version bump), `program.rs`, `imported.rs` (IoConfig defaults, signal uses for calls, ExecOptions; F11 spine lane), `api.rs` (`Kind::Signals`), `api/commands.rs` + a new `api/io.rs` (append-only registry, F7), `hook.rs` (F4 serial: `StationOp::SetSignal` and the `Probe::Signal` fallback), tests.
Engine commands (names: lowercase, `.`, `-`). **[2nd pass]** Add `Kind::Signals` to `api.rs:338` ("signals: names, `*` wildcards, comma-separated"; resolved against the merged list of the open station or backup, an unmatched name is an error listing the close names, as `Targets` does). `initial=` on an EIO.cfg row writes `IoModel::initial_overrides`, never EIO.cfg.
- `io.signals [problems=true]` - list (name, type, initial, source, used by, problem). Read.
- `io.signal.add names=<names> type=di|do|ai|ao|gi|go initial=<n> min=<n> max=<n> bits=<int>` - several names at once. Edit.
- `io.signal.edit names=<names> type= initial= min= max= bits=` - every listed signal; refuses EIO.cfg rows for type. Edit.
- `io.signal.delete names=<names>` - refuses EIO.cfg rows; lists rules that use them and refuses unless `rules=true` deletes those too. Edit.
- `io.at t=<s> signal=<name> value=<n>` - adds a timed rule, prints its id. Edit.
- `io.react when=<signal> becomes=<n> after=<s> signal=<name> value=<n> nth=<int> from=<int>` - adds a reaction (neither nth nor from = every time). Edit.
- `io.rules` - list with ids. Read.
- `io.rule.delete ids=<ints>` - several at once. Edit.
- `io.answer s=<n>` / `io.answer off=true` - the A30 fallback. Edit.
- `io.trace` - last run's I/O trace and TRAP lines as text. Read.
- `io.value signal=<name> t=<s>` - value at a time of the last run. Read.
Each edit is one undo step (journal). Integration tests (`openstation-app` src tests): `io_model_round_trips_in_ostation`, `old_station_without_io_loads_and_saves_identical`, `io_section_does_not_change_the_version`, `eio_signals_are_read_only_rows`, `commands_act_on_every_listed_signal`, `io_signals_problems_lists_missing_and_wrong_type`, **[2nd pass]** `station_list_refuses_unknown_names_backup_accepts_them`, `eio_initial_override_is_saved_and_used`, `undo_restores_the_io_model`, `hook_set_signal_sets_the_initial_value_and_probe_reads_it`, `hook_set_signal_on_an_unlisted_name_names_io_signal_add`. All of them build `AppState`/`AppAutomation` in memory with test settings (never the real settings file, as the existing E2E tests do).
Golden traces: `crates/openstation-app/tests/vc_golden.rs` with fixtures `crates/openstation-app/tests/fixtures/vc/{handshake,timeout_retry,pulses,waituntil}.mod` + `.trace`. Each `.trace` holds the canonical execution log (M4-c3's `canonical_text`, integer-microsecond times) followed by `t name value source` lines with `t` printed from integer microseconds the same way. The test builds each module through the same RAPID build the app uses (`program::build_source` or `rapid_core` directly; openstation-app already depends on both crates) and calls `virtual_controller::exec::execute` with an `IoSetup` written in the test. Fixtures are regenerated only with `OPENSTATION_BLESS=1` (D18) through a `compare_or_bless(path, text)` helper that prints the first differing line; use the app test crate's shared helper if one exists by then (for example `tests/common/bless.rs`), else write it in `vc_golden.rs` with that signature and message format. The goldens live here, not in M4-a2, because the RAPID build is in the app's dependency set (the virtual-controller crate stays IR-only and gains no dependency edge); M4-a2a/a2b's unit tests assert exact times meanwhile.
E2E **SC-M4-02** `e2e/scenarios/SC-M4-02-signals-scripted-inputs-waits.md`, test `crates/openstation-app/tests/m4_signals.rs::sc_m4_02_scripted_inputs_timeouts_and_retry`:
```
SCENARIO SC-M4-02: Scripted inputs answer outputs, a timed-out wait is handled and retried
  GIVEN  station.new with the IRB 4600-40/2.55, then rapid.write text=<the module below>
         (the signal names are the ones write_sample_backup's EIO.cfg already types:
         doTorch DO, diArcOk DI, imported.rs:4310-4316)
  WHEN   io.signal.add names=doTorch type=do; io.signal.add names=diArcOk type=di;
         io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1 from=2;
         io.react when=doTorch becomes=0 after=0 signal=diArcOk value=0; simulate entry=main
  THEN   io_trace (t, name, value, source) is exactly, in order:
           0.0 doTorch 1 Program            (1st time: no rule answers it)
           1.0 doTorch 0 Program            (in the handler, after the timeout)
           1.5 doTorch 1 Program            (2nd time)
           1.7 diArcOk 1 Rule               (from=2)
           1.7 doTorch 0 Program
           1.7 diArcOk 0 Rule
           1.7 doTorch 1 Program            (pass 2, 3rd time)
           1.9 diArcOk 1 Rule
           1.9 doTorch 0 Program
           1.9 diArcOk 0 Rule
         (times within 1e-9 s; the diArcOk 0 rule at 1.0 makes no event: the value is
         already 0); the log contains "error ERR_WAIT_MAXTIME handled in main (t=1.000 s)";
         the run ends clean with cycle time 1.9 s within 1e-9 s; a second run in a fresh
         AppAutomation gives a byte-identical log and trace; save + open of the .ostation
         keeps the two signals and the two rules (io.rules lists them with the same ids);
         a backup made by write_sample_backup, opened, with the same module written into it
         (rapid.write module=<the module that holds main> text=<the module>), the same two
         io.react rules and simulate entry=main gives the same (t, name, value) sequence
         (the backup's 0.5 s auto-answer does not apply: a rule drives diArcOk)
  TAGS:  M4 signals scripted-inputs waits err-table
```
The module for SC-M4-02 (RAPID that the VC must run after M4-a1/a2; `nTry` counts the handler's retries):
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
(A code-less `RAISE` in `main`'s handler with no caller reaches the system error handler: if the second attempt also timed out, the run would end with "unhandled error ERR_WAIT_MAXTIME", which a variant of the test checks by removing the `from=2` rule.)
Docs: roadmap (feature to SC mapping), progress, decisions (A34 retired), CHANGELOG.

### M4-a3b - App: the I/O tab for station and backup (M, openstation-app)
Depends on M4-a3a and M2-a5 (`ui::testkit::Headless`). Files: `ui/io.rs` (new, from `ui/cell.rs:2238-2370`), `ui/cell.rs` (the old body removed; F20 serial with M3-c4/M5-b2/M8-5b2), `ui/controller.rs` (the I/O button in both modes; F20, before M4-c5 reworks the file), `i18n.rs` (append-only, glyph test re-run).
Steps: the tab of Section I; every button through the `io.*` commands; station and backup show the same layout.
Tests: `io_tab_shows_the_same_sections_in_station_and_backup_mode` and `io_tab_add_signal_button_runs_io_signal_add` (both with `ui::testkit::Headless`), the existing glyph test over UI literals; launcher `openstation.cmd smoke` and `doctor`; one screenshot of each mode through the existing `--demo-menu` mechanism if one fits.
Docs: USER_GUIDE (I/O tab), progress, CHANGELOG.

### M4-b2 - Interrupts end to end (S, openstation-app, e2e)
Depends on M4-b1b, M4-a3b. Files: `ui/io.rs` (trap lines in the trace, interrupt count), `imported.rs`/inspect use (CONNECT/ISignal uses appear as signal uses), `tests/vc_golden.rs` fixtures `tests/fixtures/vc/{sensor_trap,disable_window,timer}.mod` + `.trace`, e2e scenario + test.
E2E **SC-M4-03** `e2e/scenarios/SC-M4-03-interrupts-and-traps.md`, test `m4_signals.rs::sc_m4_03_sensor_trap_during_motion_and_disable_window`. **[2nd pass: made exact.]** Module (the two robtargets must be reachable by the IRB 4600-40/2.55 from the station's start joints; copy a reachable `MoveL` pair from an existing station test, e.g. grep `MoveL` in `crates/openstation-app/tests/e2e_scenarios.rs` or `program.rs` tests):
```
MODULE MainModule
  VAR intnum irEye;
  VAR num nTrap := 0;
  CONST robtarget pA := <reachable>;
  CONST robtarget pB := <reachable, about 300 mm from pA>;
  PROC main()
    MoveJ pA, v1000, fine, tool0;
    CONNECT irEye WITH trEye;
    ISignalDI diPhotoEye, 1, irEye;
    MoveL pB, v100, fine, tool0;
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
```
SCENARIO SC-M4-03: A sensor interrupt runs its TRAP during a move; ISleep and IDisable windows behave
  GIVEN  station.new with the IRB 4600-40/2.55; rapid.write text=<the module above>;
         io.signal.add names=diPhotoEye type=di; io.signal.add names=doLamp type=do;
         a first simulate with no rules, from whose report the test reads the MoveL's mark
         [m0, m1], the first WaitTime's mark [s0, s0+1] and the second's [d0, d0+1]
  WHEN   io.at t=(m0+m1)/2 signal=diPhotoEye value=1; io.at t=(m0+m1)/2+0.05 ... value=0;
         io.at t=s0+0.5 ... value=1; io.at t=s0+0.55 ... value=0;
         io.at t=d0+0.5 ... value=1; io.at t=d0+0.55 ... value=0; simulate entry=main
  THEN   report.traps has exactly 2 entries; the first has t_start = (m0+m1)/2 (1e-9 s),
         strictly inside [m0, m1], and the trace has "doLamp 1 Program" at that time;
         the log has "interrupt 1 ignored: ISleep (t=...)" at s0+0.5 and no TRAP between
         s0 and s0+1; the second TRAP has t_start = d0+1 (the IEnable time, 1e-9 s) and the
         log has "interrupt 1 queued" at d0+0.5; the log has "TPWrite: eye 1" twice (INTNO
         = irEye = 1, U8); the MoveL's mark and the cycle time equal the first run's (the
         trap takes no time); a second run gives a byte-identical log and trace; the same
         module written into a write_sample_backup backup with the same rules gives the same
         (name, value, source) sequence and TRAP times at the same positions relative to its
         own marks (diPhotoEye and doLamp are not in
         its EIO.cfg: accepted with a note each, U20); for the backup half the rule times
         are computed from that backup run's own first-run marks, in case its base pose
         differs from the station's (A32)
  TAGS:  M4 interrupts traps
```
Docs: roadmap, progress, CHANGELOG.

North-star features mapped to these packages (the program files themselves are M4-d):
- PickAndPlace-01 "WaitDI handshake on the sensor before close-gripper": WaitDI + At/When rules (M4-a2a/a3a).
- "TRAP that logs an interrupt when the sensor fires unexpectedly": CONNECT, ISignalDI, ISleep/IWatch around the expected detection (or a flag checked in the trap), TPWrite/ErrWrite in the trap (M4-b1a/b1b, M4-a1 TPWrite fix).
- "ERROR handler using RETRY": ERR_WAIT_MAXTIME + retry counter (M4-a1/a2b).
- PlasmaCut-01 "set doTorchOn, then WaitDI diArcOk, 1 \MaxTime:=...; ERROR handler turns the torch off and uses RETRY once before raising": SetDO, WaitDI \MaxTime, `io.react ... nth=` to make one hole fail once, counter variable in the handler, code-less RAISE (M4-a1/a2a/a2b/a3a). The north-star scripts use `io.signal.add` and `io.react` (these names, D28). Note for M4-d: `Incr` is not in the VC yet (exec.rs:1038 would refuse it); use `n := n + 1` or add `Incr` with its manual page.
- "Complete I/O trace ... in order": sorted `io_trace` with `source`, golden traces (M4-a2a, M4-a3a).

### M4-c8 - The execution log's place after a trap routine returns (S, virtual-controller and the app's golden traces; added 2026-12-24, lead note L44)
- **Why:** M4-b2's finding 6 (decisions.md, round 13): an event that happens after a trap routine returned, while the program still waits or the robot still moves (the input of a scripted rule, the end of a pulse), is written to the execution log with the trap routine and its `TRAP` line as its place, not the routine that waits. The place comes from the last statement position the engine noted, and nothing puts it back when the trap returns. Seen in `crates/openstation-app/tests/fixtures/vc/sensor_trap.trace` record 17 and `timer.trace` records 18, 24 and 30.
- **Do:** when a trap routine returns, the place the log gives later events is again that of the interrupted statement (the wait or the move it interrupted), until the program moves on. No other record changes: what is written, its time and its order stay. Read section G (interrupts, Facts 1-11) and the canonical log's rules (M4-c3) first.
- **Goldens:** the three app traces are written again (`OPENSTATION_BLESS=1`, a debug build on the machine that wrote them, one test at a time); the difference is those records' routine and place and nothing else, shown by a diff in the notes. Every golden file of `virtual-controller` and every other app trace stays as it is in the exact hold, unless it holds such a record, in which case the notes list the file and the records. Golden files that M4-d3 (PickAndPlace-01, TRAP during motion) wrote are among those to look at: this package runs after it.
- **Tests:** a unit test in the virtual controller (a TRAP fired during a `WaitTime` or a move, then an event before the program moves on: the record's place is the interrupted statement), with the old behaviour shown failing it.
- **Depends on:** M4-b2, M4-d3.
- **Docs:** decisions.md (the finding closed), CHANGELOG (Fixed).

## Checks and where they run

- Every unit test above (virtual-controller), the app integration tests, `vc_golden.rs`, `m4_signals.rs` and the headless-harness window tests are `cargo test` targets: CI's `check` job (`.github/workflows/ci.yml`) runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build` and `cargo test --workspace --locked` on `windows-latest`, `ubuntu-latest` and `macos-latest`. A package is reported green only with a quoted local run, and its CI run on all three systems is quoted in `docs/progress.md` once pushed.
- The golden fixtures without motion (handshake, timeout_retry, pulses, waituntil, disable_window, timer) involve only decimal additions and must be byte-identical on all three systems. `sensor_trap` contains a motion whose duration comes from `kine` (platform `libm` for trigonometry); its times are printed at 1 µs. If CI shows a difference on one system, record the finding in `docs/decisions.md` and report it; do not bless per system and do not loosen the comparison silently. SC-M4-03 already compares against its own first run, so it is system-independent.
- The launcher checks (`openstation.cmd smoke`, `doctor`) run on the development PC (Windows, no C compiler, no admin rights); CI's `app-smoke` job runs `--smoke` on all three systems.
- What stays [UNVERIFIED] is only what needs a controller or a RobotStudio VC (U1-U20 semantics, below); nothing here waits for a remote.

## Risks and what stays [UNVERIFIED]

- All U1-U20 above stay [UNVERIFIED] until a controller or a RobotStudio VC is compared (M6); especially ERRNO numbers (U1) and trap latency (U2).
- Traps during motion change log order (trap lines after the motion's `Move` records, which are written at the flush) and overlap marks; `RunInsights` time-per-routine sums can double count trap time inside a motion. Check `imported.rs:3111-3137` and the Simulations window after M4-b1a.
- Removing `ExecOptions::simulated_input_s` touches `imported.rs` and its tests; keep the backup default (0.5 s answer) so existing backup runs keep their cycle times. Re-run the backup E2E (SC-M7-02) and compare cycle times before and after M4-a2a.
- Programs that call `SetDO`, `PulseDO`, `WaitUntil` used to fail with "not available"; they now run. Station process templates with I/O hooks (process.rs, edgepath.rs) will produce I/O traces where they failed before; check their tests.
- `ISignalAI` and other sampled interrupts stay "not yet" until the sample period is verified (Fact 12).
- Cross connections (Fact 29) are not modelled (see Questions).
- The executor's single-thread model has no prefetch (A28); a real controller's trap can run while the program pointer is several moves ahead. Log and trace times of program logic between zoned moves stay approximate.
- Build/test: this brief's author did not run cargo (research-only task); every test named above is a plan, not a result.
- **[2nd pass]** Pre-existing difference, not fixed here: the VC searches handlers routine by routine up the call chain (exec.rs:619-658; activation by activation after M4-c2), so an intermediate routine whose handler has no filter catches an error before an error recovery point higher up; the kernel's long-jump search (Fact 40) looks for a recovery point with that number first. Programs relying on long jump through catch-all handlers behave differently. Record it in decisions.md with the not-yet list (long jump, `LONG_JMP_ALL_ERR`).
- Serial chain (D2, F1): M4-a1, M4-a2a, M4-a2b, M4-b1a, M4-b1b are on the critical path with M3-c and M4-c; a delay in M4-c2 or M4-c3 delays M4-a2a. M4-a1 does not wait for them.
- Changing the flush from `clock += duration` to a blocked Motion state must not change any time value when no event exists; `motion_and_waittime_without_events_keep_the_m4_c2_goldens` blocks the merge otherwise. M4-c2's 5 % speed budget is re-measured after M4-a2a on the same programs (the loop adds one heap peek per instant).
- **[2nd pass]** `ExecOptions` is built with struct literals at imported.rs:3034, program.rs:1188 (with `..Default`), exec.rs:2688/2991/3014 (tests); M4-a1 adds `..ExecOptions::default()` to the first so later fields touch only the crate.
- **[2nd pass]** Backups that wait on outputs (`WaitDO`) or on inputs no rule drives keep the invented 0.5 s answer (A30); the I/O tab must keep labelling those events "simulated" so a cycle time built on them is not mistaken for a measured one.

## Questions for the user

Settled by the decisions of record: where the new instructions live (D3: inside the virtual controller, `rapid_sys.rs`, ADR in M4-a1) and the interpreter order (D2). Still open (non-blocking; merged into the critic's Q25):

1. **ERRNO numbers.** ABB's numeric `ERR_*` values are not in the manuals; recommendation: OpenStation's own fixed numbers (1001 upward), documented as an assumption, replaced when read from a controller in M6. Non-blocking.
2. **Cross connections** (EIO.cfg `Cross Connection`): recommendation: leave them out of M4 (the north-star programs do not need them; mixed AND/OR precedence is in a manual not on file) and record that in decisions.md. Non-blocking.
3. **[2nd pass] Unknown signal names in backups** (U20): recommendation: accept them as digital signals with a note (a backup that runs today keeps running; the I/O tab already lists them as missing), and refuse unknown names only when a station has its own signal list. Non-blocking; the alternative (refuse, as a controller's linker would) can stop real backups whose EIO.cfg OpenStation reads only partly (A33).

## Reconciliation notes

- D2 / C1 / F1 / critic "weakest briefs": Sections C, D and G rewritten onto M4-c2's machine (waits are `Blocked` activation states, the robot finishing a path is a `Blocked` Motion state, TRAPs are pushed activations with `OnReturn::Trap`, one time step `take_instant`); the `advance(until, deliver, depth, wake)` primitive and nested `run_routine` delivery are gone; M4-a1 stays before M4-c2 on the recursive interpreter.
- D2: dependencies set to the decided order (M4-a1 after M3-c6; M4-a2a after M4-c2 and M4-c3; M4-b1a/b1b before M4-c4); wave placement listed.
- D3: the IR question removed from Questions; ADR text added to M4-a1 with the neutral IR kinds; `faults.rs` made neutral (`Fault` with neutral variant names) and the ERR table, dionum constants, wait option names and the signal-argument list moved into `rapid_sys.rs`.
- m4-services Reconciliation / M4-c3: log lines go through `Engine::record` with `LogKind` (`Io`, `Wait`, `Error`, `Note`, new `Interrupt`); goldens store M4-c3's canonical text with integer-microsecond times.
- New Section J: the contract M4-c4 builds on (stop at instruction, PP while blocked, PP moves clearing events and interrupts, forced signals as heap events).
- Retry counter: stated that it is engine-level (`core.retries`) and that M4-c2 keeps it there.
- Package split (size rule): M4-a2 into M4-a2a and M4-a2b, M4-b1 into M4-b1a and M4-b1b, M4-a3 into M4-a3a (engine, saving, facade, goldens, SC-M4-02) and M4-a3b (I/O tab); `cyclic_timer_wait_ends_at_the_virtual_time_limit` moved to M4-b1a; the RAPID-text golden fixtures moved into the app packages so every virtual-controller package stays core-only.
- `ExecOptions` literal: M4-a1 adds `..ExecOptions::default()` at imported.rs:3034 so later field additions do not touch the app; M4-a2a's one app line named.
- D18 / S14 / C26: goldens bless with `OPENSTATION_BLESS=1` through `compare_or_bless(path, text)`; the wait-forever tail rebless of an M4-c2 fixture is named.
- D28 / C17 / C19: `io.*` ownership stated; `io.signals problems=true` added so M8-ev2's `io.check` is not needed; the north-star names (`io.signal.add`, `io.react`) confirmed.
- D15 / C23 / S17: every `io.*` command classified Read or Edit for `api::Spec::kind`, with the fallback if the field has not landed.
- D19 / C9 / F3: `.ostation` `io` section stays additive without a version bump; test `io_section_does_not_change_the_version` added.
- D20 / C25: `run_station` (M4-d1) and `simulate_with`/`vcbuild.rs` (M4-c5) carry `state.io.setup_for_run(..)`.
- D30: scenario ids SC-M4-02 and SC-M4-03 unchanged.
- S12: the I/O tab tests use M2-a5's `ui::testkit::Headless`; M4-a3b depends on M2-a5.
- F4, F7, F8, F11, F20: file-overlap notes added to the app packages (hook.rs, registries, state.rs, imported.rs/program.rs, ui/cell.rs and ui/controller.rs).
- N1 / N3: new section "Checks and where they run" (CI `check` job on Windows, Linux and macOS; cross-system golden policy; launcher checks on the development PC); no "until a remote exists" wording remains.
- N1 public-repository rules: checked; the brief holds no personal paths, machine details, private cell data or chat quotes (only the public IRB 4600-40/2.55 and RobotWare 6 facts).
- D6 / C22 (netguard): no network or process site is added by these packages; nothing to register.
- U13/U14 assumptions pointed at M4-c4's S13 and `StopReason::Instruction` instead of "M4-c".
