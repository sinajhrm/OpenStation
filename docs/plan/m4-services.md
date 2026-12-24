# M4 execution services as a trait - brief

**Packages:** M4-c (split below into M4-c1 to M4-c6) - **Closes:** the M4 scope bullets "Execution services, exposed via a trait (this same trait is implemented by the real-controller client in m6-controller-comms.md): load program; select routine; start / stop / pause / step; PP-to-main; PP-to-cursor; motion pointer; speed override (25/50/75/100%); variable watch with live values" and "the instruction stream drives `kine` in simulated time (1 kHz internal step); an execution log records every instruction with simulated timestamps". No acceptance box is ticked by M4-c alone; it is the base for M4-d ("runs headless in CI"), M4-e ("runs through the UI ... speed override working", "Execution log from headless and UI runs is identical"), M6-a/M6-c (the trait) and M7-a (log hashes). - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 24 facts confirmed, 3 corrected (5, 6 and 18: wording and scope), 1 claim moved to unverified (the 1 ms condition grid, now contradicted by fact 27 and by `docs/plan/m4-signals-interrupts.md`); 2 facts added (26 UNDO handlers, 27 WaitDI is event-driven). Code claims corrected: fifteen log-push sites, not ten; `Probe::ExecutionLog` and `SimulationReport.log` must stay the old report log (tests in `hook.rs:748` and `tests/e2e_scenarios.rs:285-292,1204-1588` compare them and match `starts_with("Move")`); `simulate speed=` cannot extend `automation_api::SimulationRequest` without breaking every struct literal; command names `controller.mode`, `controller.log`, `controller.stop mode=quick` and `controller.pp to=` collided with `docs/plan/m6-rws.md` and are renamed or aligned below. Design additions: integer-microsecond observer time, UNDO handlers on PP moves, signal and I/O rollback on PP moves, a motion-only mark list for the motion pointer, a host that tests can pump with a scripted clock, a hosted-controller enum so M6 reuses the host, `controller.wait` never blocking the window, per-move override for the run insights, and the contract with M4-a/M4-b's event clock.

**Reconciled with the plan 2026-12-23:** the interpreter order is now fixed (M4-c2 after M3-c and M4-a1, before M4-a2 and M4-b1, which are written on the machine as blocked states and pushed frames), the trait crate is written for `controller-api` with the decided fallback, the station run path defers to M4-d1's `run_station`, every `controller.*` command carries a command kind, the trait gains a signal read for the mock-backed north-star check, the window work is split into its own package M4-c6, and CI now runs the checks on Windows, Linux and macOS.

## What exists

The virtual controller is a function, not a controller: it runs a program from start to end and returns a report. Everything the window calls "controller state" is a UI flag or playback of a finished run.

Line numbers below are as of 2026-12-23. M3-c1..c4, M3-c6 and M4-a1 edit `exec.rs` before M4-c2 starts (D2), so re-locate every cited line at implementation time (grep the names, not the numbers).

Engine (`crates/virtual-controller`, deps `program-ir`, `kine`, `station-model`, `glam`; `Cargo.toml`):
- `exec.rs:56-106` `ExecOptions`: entry, `max_instructions` (2 000 000), `max_virtual_s` (600), `sample_dt` (0.02 s trajectory sampling), `speed_override` in (0, 1], base pose, start joints, `simulated_input_s` (A30), `stop: Option<Arc<AtomicBool>>`, `progress_ms: Option<Arc<AtomicU64>>`.
- `exec.rs:166-186` `RunReport { log: Vec<String>, io_trace, cycle_time_s, final_joints, trajectory, tcp_trace, instructions, marks: Vec<ExecMark>, error }`. `exec.rs:191-228` `execute(&ModuleIr, &RobotModel, &ExecOptions) -> RunReport` builds an `Engine`, runs, appends `program ended: cycle time ... s` or `error: ...`.
- `exec.rs:358-377` `Engine<'a>` borrows `module`, `robot`, `opts` and owns `module_data`, `signals: HashMap`, `joints`, `clock: f64`, `errno`, `log`, `io_trace`, `trajectory`, `tcp_trace`, `pending: Vec<QueuedMove>` (look-ahead queue, cap 50 at `exec.rs:1047`), `instructions`, `warned`, `marks`.
- `exec.rs:408-463` `run`: initializes all module data (a fresh "load" every run), finds the entry, refuses functions and routines with required parameters, logs `program started: <name>`, calls `run_routine`, flushes motion at the end.
- `exec.rs:472-506` `budget`: per instruction; reads the stop flag (ends the run with error `stopped`, `STOPPED` at `exec.rs:89`), writes `progress_ms`, enforces the two caps.
- `exec.rs:513-662` `run_routine`: the recursive interpreter. Locals per call (`Frame`, `exec.rs:313-317`), flat IR body with `pc`, error handler entry, `RETRY` / `TRYNEXT` (max 64 retries), handler fall-through = system error handler (kernel §7.1). The call stack is the Rust stack. (M4-a1 moves the retry counter to the engine with a limit of 4 and `ERR_EXCRTYMAX` before M4-c2 starts; see `docs/plan/m4-signals-interrupts.md` §E.)
- `exec.rs:675-695` the flush rule: assignments, jumps, returns, motions, RETRY/TRYNEXT, CONNECT (`InstrKind::BindInterrupt`) and calls into the module do not flush the motion queue; everything else flushes first (A28: no prefetch, `docs/decisions.md` line 1096).
- `exec.rs:757-855` waits: `WaitSignal` with `simulated_input_s` advances `clock` by the response time **and immediately** inserts the awaited value into `signals` and pushes an `IoEvent` stamped at the future time (`exec.rs:786-798`); `WaitTime` pushes a mark ending in the future and a trajectory sample at `clock + s` (`exec.rs:841-851`). Anything that cuts a run at an observer time earlier than `clock` (PP move, quick stop) must therefore roll back I/O events, signal values, marks and samples with a time later than the cut.
- `ExecMark` (`exec.rs:146-153`) has no kind: motion, wait and signal marks are indistinguishable. A motion pointer needs its own list (Approach).
- `program_ir::ir::Routine` has `undo: Option<Body>` (`crates/program-ir/src/ir.rs:222-223`), lowered by `rapid-core` (`lower.rs:245`); the interpreter never runs it today.
- `exec.rs:886-1001` `call_routine`: binds arguments, by-reference copy-in/copy-out (A22) via `WriteBack`, recurses into `run_routine(depth + 1)`, depth limit 128 (`exec.rs:523`).
- `exec.rs:1003-1043` external procedures: `TPWrite` (log line), `Stop` (graceful end), others are errors. (M4-a2 moves this dispatch into `rapid_sys.rs`, D3.)
- `exec.rs:1050-1241` `exec_motion`: the override multiplies `v_tcp` and `v_ori` (`exec.rs:1098-1100`) and is passed as `speed_scale` to `kine::motion::JointMove::plan`, whose doc says "Acceleration is not scaled by the override, matching RAPID's split between VelSet and AccSet" (`crates/kine/src/motion.rs:154-156`). MoveJ/MoveAbsJ play at once (`play_joint_move`, `exec.rs:1368-1409`); MoveL/MoveC queue.
- `exec.rs:1244-1332` `flush_motion`: plans the queued chain with `kine::path::plan_path`, appends all samples, advances `clock` by the plan's duration, pushes one `ExecMark` and one log line per move.
- `exec.rs:1894-1946` `eval`: a user function inside an expression runs through `call_routine` (`exec.rs:1930-1942`), i.e. a nested full interpreter run.
- `exec.rs:2237-3300` about 40 unit tests (`run()` helper at `exec.rs:2366`); the test programs are hand-built IR (`module(..)` helper at `exec.rs:2354`), because `virtual-controller` does not depend on `rapid-core`.
- `inspect.rs`: static outline (no execution). `lib.rs:1-30` describes the crate's contract: "exposes execution services: start/stop/step, program pointer, variable inspection, execution log, and deterministic virtual time" - none of which exist as services yet.

App (`crates/openstation-app`):
- Station runs: `program.rs:1160-1202` `RunControls { stop, progress_ms }` and `run_source`, which builds `ExecOptions { entry, base_pose, start_joints, stop, progress_ms, ..Default }`: **the speed override is never passed for station runs** (always 1.0). `ui.rs:1372-1458` `run_simulation` runs it on a background task with Cancel and a "s of robot time" progress phase; `ui.rs:1461-1486` installs the finished run; `ui.rs:1504-1525` `tick_playback` advances `play_t += stable_dt * play_rate` and drives the robot from the finished trajectory (`ui.rs:1489-1501`).
- Backup runs: `imported.rs:1018-1067` `SimJob` (owned `ModuleIr`, `RobotModel`, `ExecOptions`, `lines: Vec<LineIndex>`), `run()` executes twice for a warm start; `imported.rs:3014-3040` `ImportedCell::job` takes the override from `RunSettings`; `imported.rs:1008-1016` `RunInsights::mark_at(t)` is "the program pointer": the last mark started at or before playback time `t`. `ui/cell.rs:2559-2606` shows Play/Pause, a scrub slider, a playback rate and the pointer line of a finished run; `ui/cell.rs:4334-4369` starts a backup run on a thread.
- `ui/simman.rs:1-12,37-65`: the Simulations manager keeps one active run, up to 6 parked runs, up to 3 backup computations; "Stop ends a computation at its next instruction (the virtual controller's stop flag), its result is dropped".
- `ui/controller.rs`: `VcState { motors_on, auto, speed_pct, pp: String, events }` (`:38-62`) are plain UI fields. `controller_act` (`:123-178`): Restart drops the active run and sets `pp = "main"`; Motors toggles a flag and stops playback; Mode toggles a flag; Stop sets `playing = false`; PP to Main sets the string. `vc_start` (`:181-206`) refuses when the motors flag is off, then for a backup sets the Run tab's entry and speed (Manual mode caps at 25 %, an OpenStation stand-in) and starts a computed run; for a station it calls `run_simulation` / `run_path_simulation`, ignoring the speed. The event log (`:88-103`) stamps status lines with `ctx.input(|i| i.time)` (wall clock); it is the UI's event log, not an execution log.
- Ribbon Controller group: `ui/ribbon.rs:906-960` (Motors, Start etc. dispatch `Act::Controller(VcAct::...)`).
- Engine command `simulate` (`api/commands.rs:725-731`, handler `:3026-3039`) builds an `automation_api::SimulationRequest { entry, timeout_s }` and calls `AppAutomation::simulate`; `hook.rs:137-180` `simulate_cell` (override fixed at 1.0, `hook.rs:159`), `hook.rs:387-438` station `simulate` (through `program::simulate`, i.e. `generate_source` + build + run from the robot's current joints), `hook.rs:522-529` `Probe::ExecutionLog` returns `report.log`; `report_out` (`hook.rs:~120-134`) copies `report.log` into `SimulationReport.log`. `SimulationRequest` (`crates/automation-api/src/lib.rs:141-148`) is **not** `#[non_exhaustive]` and is built with struct literals in tests; automation-api's own doc says surface changes go through `docs/decisions.md` (`lib.rs:29-30`). Tests that pin the old log: `hook.rs:748` (`Probe::ExecutionLog == report.log`), `tests/e2e_scenarios.rs:285-292` (two runs' logs equal, probe equals report log), `:1204-1588` (`starts_with("Move")`, `"MoveC"` counts). No `controller.*` command exists (checked the full `name: "..."` list in `api/`); `docs/plan/m6-rws.md` plans `controller.connect|disconnect|mode|state|modules|pp|start|stop|speed|motors|signals|signal|log|forget|discover` in `api/controlcmds.rs`, with `controller.mode` meaning Virtual/Real and `controller.log` meaning the controller's event log (D28).
- A command is a `Spec { name, summary, params, edits, run }` (`api.rs:421-431`); `edits: false` commands are never tried on a copy. D15 adds an explicit `kind` (Read, Edit, Setting, File, Controller) from which the read-only rule, try-on-a-copy, extension access, allow rules and "always ask on a real controller" derive.
- Station runs build from `program::generate_source` (`ui.rs:1388-1403`), not from the Code tab's text. M4-d1 (`docs/plan/northstar.md`) adds `program::station_source` and `program::run_station(state, &RunConfig, &RunControls)` as the single station-run entry point (D20).
- `imported.rs:3233-3247`: the run insights ("slower than their speed data") multiply every move's speed data by **one** override for the whole run (`job.opts.speed_override`). A run whose override changes mid-way would be misjudged.
- `crates/automation-api` (ADR-002) is the precedent for a zero-dependency vocabulary crate. `crates/controller-comms/src/lib.rs` is a 38-line skeleton with no dependencies. SHA-256 exists twice: `backup::sha256::{digest, hex_digest}` (one-shot, `crates/backup/src/sha256.rs:30,61`) and `mcp::sign::sha256` (`crates/mcp/src/sign.rs:23`). `rapid_core::task::TaskImage` (`crates/rapid-core/src/task.rs:46-135`) maps merged-image byte offsets back to modules (`locate`, `locate_span`) and back again (`to_merged(module, local)`, `task.rs:128`); `Segment { module, merged, local_start }` fields are public. `virtual-controller` does not depend on `rapid-core` (its `Cargo.toml`: `program-ir`, `kine`, `station-model`, `glam`).
- Workspace members are `crates/*` (root `Cargo.toml`), so a new crate folder is picked up without editing the root manifest.

**Answer to "what is real":** program pointer = the mark of a finished run at the playback time (playback); motors = a UI flag gating Start; speed override = an input to the next backup computation (station runs ignore it); pause/resume = playback of a finished trajectory; Stop = stop playback, or (Simulations manager) abandon a computation through the AtomicBool. The virtual controller holds no state between runs, has no step, no PP to cursor, no motion pointer distinct from the program pointer, no watch, and its log records only effectful instructions.

## What is missing

- A controller object with state between calls: loaded program, PP (call stack), motion in progress, module data that survives a stop.
- Resumable execution: stop mid-motion and resume identically; step into / over / out / to the next motion; PP to main, to a routine, to a cursor position.
- A motion pointer distinct from the program pointer (the controller runs logic ahead of motion).
- Speed override as live state (25/50/75/100 presets and any 1-100 %), honoured by station runs too, recorded in the log when it changes.
- Variable watch: module data (and the top frame's locals when stopped) as RAPID literal text, live while running.
- An execution log that records every executed statement with virtual timestamps, in a canonical text form that is byte-identical headless and in the window, and hashable (M7).
- A meaning for the scope's "1 kHz internal step" that the user accepts (Questions 4; the first pass's 1 ms condition grid is withdrawn, see S9).
- UNDO handlers of routines aborted by a PP move (fact 26).
- The `RobotController` trait (M6 scope: "Define the `RobotController` trait (M4's services) and implement it twice"), its home crate and ADR.
- A host in the app that runs a controller at real-time pace for the window and at full speed headless; engine commands `controller.*`; the Controller tab driven by real state.

## Facts

1. RWS start - https://developercenter.robotstudio.com/api/rwsApi/rapid_execution_start_page.html - URL `/rw/rapid/execution`, POST, `action=start`; form data, all six marked Required: "regain={continue | regain | clear}", "execmode={continue | stepin | stepover | stepout | stepback | steplast | stepmotion}", "cycle={forever | asis | once}", "condition={none | callchain}", "stopatbp={disabled | enabled}", "alltaskbytsp={true | false}"; success "NO_CONTENT(204)". The page names no defaults (its sample sends continue / continue / forever / none / disabled / false), so a client must send all six. (Re-read by the second pass 2026-12-23.)
2. RWS stop - https://developercenter.robotstudio.com/api/rwsApi/rapid_execution_stop_page.html - "stopmode={cycle | instr | stop | qstop} (default: stop)", "usetsp={normal | alltsk} (default: normal)", success "NO_CONTENT(204)".
3. RWS execution state - https://developercenter.robotstudio.com/api/rwsApi/rapid_execution_get_page.html - `ctrlexecstate`: "Rapid execution state {running | stopped}"; `cycle`: "Current run mode { forever | asis | once | oncedone }".
4. RWS PP to main - https://developercenter.robotstudio.com/api/rwsApi/rapid_execution_resetpp_page.html - POST `/rw/rapid/execution`, `action=resetpp`, data parameters "None", success 204.
5. RWS program and motion pointer - https://developercenter.robotstudio.com/api/rwsApi/rapid_task_pcp_get_page.html - GET `/rw/rapid/tasks/{task}/pcp` returns two `pcp-info` items titled `progpointer` and `motionpointer`. The `progpointer` sample has `beginposition` "9,8", `endposition` "9,20", `modulemame` [sic] "module_test", `routinename` "main", `changecount` "-1", `executiontype` "normal". **Correction:** the `motionpointer` sample is not symmetric: it has `beginposition` "9,8", then a field classed `begposition` "9,20" where `endposition` would be expected, `executiontype` "-1" and no `changecount`. The M6 parser must accept both spellings and must not assume the documented sample is exact (M6-b fixtures from a real controller settle it).
6. RWS PP actions - https://developercenter.robotstudio.com/api/rwsApi/rapid_task_pcp_get_actions_page.html - the sample response has four forms; their `action=` URLs are `set-pp-cursor` (inputs `module`, `line`, `column`, `routine`), `set-pp-routine` (inputs `module`, `routine`, `userlevel`), `set-pp-prev-inst`, `set-pp-next-inst`. **Correction:** the page's visible titles are spelled differently ("setPPtocursor", "setpptoroutine"); the wire values are the hyphenated `action=` strings. The same page offers subscriptions on `/rw/rapid/tasks/T_ROB1/pcp;programpointerchange` and `/rw/rapid/tasks/T_ROB1/pcp;motionpointerchange`.
7. RWS PP to cursor - https://developercenter.robotstudio.com/api/rwsApi/rapid_task_pcp_set_to_position.html - POST `/rw/rapid/tasks/{task}/pcp`, `action=set-pp-cursor`, required `module`, `routine`, `line`, `column`; notes "Line number and Column number should be in given routine range." and "RAPID mastership is required."
8. RWS speed override - https://developercenter.robotstudio.com/api/rwsApi/panel_speedratio_set_page.html - POST `/rw/panel/speedratio`, `action=setspeedratio`, `speed-ratio` "The speed ratio value between 0 and 100."; note "Only supported in auto mode."
9. RWS variable read - https://developercenter.robotstudio.com/api/rwsApi/rapid_symbol_data_get_page.html - GET `/rw/rapid/symbol/data/{symbolurl}`, sample `.../symbol/data/RAPID/T_ROB1/user/reg1`, response `<span class="value">0</span>`.
10. RWS variable subscription - https://developercenter.robotstudio.com/api/rwsApi/rapid_symbol_data_subscribe.html - "It is possible to subscribe on persistent rapid variables." (resource form `/rw/rapid/symbol/data/{symbolurl};value`). Non-persistent VARs are not addressed.
11. The RWS pages are the Robot Web Services Application Manual 3HAC050973-001 Revision M (stated on https://developercenter.robotstudio.com/api/rwsApi/rapid_symbol_data_page.html).
12. Program and motion pointer - Operating manual IRC5 with FlexPendant 3HAC050941-001 rev G (RW 6.08) p. 167, §5.3.6 - "The Program Pointer (PP) indicates the instruction with which the program will start when you press any of the Start, Forward, or Backward buttons"; "if the cursor is moved to another instruction when the program is stopped, the Program Pointer can be moved to the position of the cursor ... and execution can be restarted from there"; "The Motion Pointer (MP) indicates the instruction that the robot is currently executing. This is normally one or more instructions after the Program Pointer, as the system executes and calculates the robot path faster than the robot moves." (The official library download needs a sign-in; the copy read is the full PDF hosted at https://bpb-us-e1.wpmucdn.com/wp.txstate.edu/dist/3/3147/files/2020/12/ABB-Robot-Operation-Manual.pdf, footer "3HAC050941-001 Revision: G".)
13. Step modes - same manual p. 86, §3.5.5 - Step Into "Steps into called routines and executes them step-by-step."; Step Out "Executes the remains of the current routine and then stops at the next instruction in the routine from which the current routine was called. Not possible to use in the Main routine."; Step Over "Called routines are executed in one single step."; Next Move "Steps to the next move instruction. Stops before and after movement instructions".
14. Stepping and backward limits - same manual p. 214, §5.8.6 - "Stepping can be done in three ways; step in, step over, and motion step."; backward execution cannot leave IF/FOR/WHILE/TEST or the start of a routine, and "There are instructions affecting the motion that cannot be executed backwards".
15. FlexPendant speed presets - same manual p. 87, §3.5.6 - buttons -1 %, +1 %, -5 %, +5 %, "Set speed to 0%", "Run at quarter speed (25%)", "Run at half speed (50%)", "Run at full speed (100%)". (No 75 % button; the scope's 25/50/75/100 is OpenStation's preset list.)
16. What the override scales - Technical reference manual RAPID Instructions, Functions and Data types 3HAC050917-001 rev AC p. 785 (SpeedRefresh) - "Speed override set from SpeedRefresh is not equal to setting the speed from the FlexPendant. These are two different values. The product of these two values and the programmed speed will be the speed that is used in the movement."; "All speed data components for any mechanical units in current motion task will be influenced."; "If a PP to main is done or if a new program is loaded, the speed that was set with SpeedRefresh will be reset"; "with SpeedRefresh the speed override will not be done momentary. Instead there will be a lag of 0.3 - 0.5 seconds". (PDF: https://library.e.abb.com/public/c74d669abbda47debfa11262540152d6/3HAC050917%20TRM%20RAPID%20RW%206-en.pdf, reached through search.abb.com DocumentID 3HAC050917-001.)
17. Same manual p. 1239 (CSpeedOverride) - "CSpeedOverride is used to read the speed override set by the operator from the FlexPendant. The return value is displayed as a percentage where 100% corresponds to the programmed speed."; "The override speed value in percent of the programmed speed. This will be a numeric value in the range of 0 - 100."
18. Same manual pp. 1022-1023 (VelSet) - "The argument Override affects: All velocity components (TCP, orientation, rotating, and linear external axes) in speeddata"; VelSet's default values are restored "when moving the program pointer to main", "when moving the program pointer to a routine", "when moving the program pointer in such a way that the execution order is lost". **Scope correction:** this is VelSet's own `Override` argument, a program instruction, not the operator's FlexPendant override (fact 17 warns: CSpeedOverride "must not be mixed up with the argument Override in the RAPID instruction VelSet"). It is cited only as an analogy for S2 and as the PP-move reset rule for VelSet/AccSet state; VelSet itself is not modelled (kept out of scope, D24), so M4-c has no VelSet state to reset.
19. Same manual p. 1080 (WaitTime) - "WaitTime is used to wait a given amount of time."; "Program execution temporarily stops for the given amount of time." (Resolution "0.001 s", same page.) The manual does not say whether the operator override affects the wait; S2 assumes it does not.
20. Same manual p. 1389 (OpMode return values) - "Automatic operating mode OP_AUTO 1"; "Manual operating mode max. 250 mm/s OP_MAN_PROG 2"; "Manual operating mode full speed, 100 % OP_MAN_TEST 3".
21. PP ahead of MP - Technical reference manual RAPID kernel 3HAC050946-001 rev L p. 112, §7.6 - "the program pointer can be ahead of the motion pointer. Also, when using procedure calls, the program pointer and the motion pointer are not always in the same procedure when the error is raised."
22. Variable lifetime - same kernel manual p. 40, §2.18 - "a variable value is lost (re-initialized) at the beginning of each new session - at module load (module variable) or routine call (routine variable) - a persistent keeps its value between sessions."
23. Moving the PP aborts routines - same kernel manual p. 14 - "A routine can be aborted at any point by moving the program pointer out of the routine."
24. String literal form (for watch values) - same kernel manual p. 25, §2.7 - "A string literal is a sequence of zero or more characters enclosed by the double quote (\") character."; "If a back slash or double quote character should be included in a string literal it must be written twice."
26. UNDO handlers - kernel 3HAC050946-001 rev L p. 14 (§1.2, "Undo execution") - "A routine can be aborted at any point by moving the program pointer out of the routine. ... Using an UNDO handler it is possible to protect such sensitive routines against an unexpected program reset. The UNDO handler is executed automatically if the routine is aborted." PDF: https://library.e.abb.com/public/c2f5be6d8f0a47819674789441dd4e8c/3HAC050946%20TRM%20RAPID%20Kernel%20RW%206-en.pdf (reached through search.abb.com DocumentID 3HAC050946-001; title page "RobotWare 6.16.03 Document ID: 3HAC050946-001 Revision: L"). The order in which several aborted routines' handlers run is not stated on that page (S12).
27. WaitDI / WaitDO are event-driven, and a stop re-evaluates them - TRM 3HAC050917-001 rev AC p. 1039 (WaitDI) and p. 1045 (WaitDO) - "the change is detected with an interrupt, which gives a fast response (not polled)"; pp. 1027/1033 (the same text in WaitAI/WaitAO, which also say: "If program execution is stopped, and later restarted, the instruction evaluates the current value of the signal. Any change during program stop is rejected."). Consequence for this brief: no polling grid for waits on signals; a resumed wait re-reads the current value (M4-a2 implements the waits on the machine as blocked states; the machine re-enters a blocked wait on resume rather than replaying a stored wake time).
25. (Kept under its first-pass number.) Repository: station runs ignore the override (`program.rs:1188-1195` builds `ExecOptions` without `speed_override`); the backup path passes it (`imported.rs:3039`); joint-move acceleration is not scaled by the override (`kine/src/motion.rs:154-156`); planning accelerations are A24/A25 assumptions (`docs/decisions.md` lines 1077-1084).

All of facts 1-24 were re-opened by the second pass in the cited sources (the RWS pages on developercenter.robotstudio.com; the TRM and kernel PDFs downloaded from library.e.abb.com; the operating manual from the third-party-hosted copy named in fact 12, whose title page reads "RobotWare 6.08 Document ID: 3HAC050941-001 Revision: G") and the quotes were found on the cited pages.

## Assumptions / unverified

Number them at integration as the next free `A<n>` in `docs/decisions.md` (A40 is the last one today; other briefs may take numbers first). Each is an `// ASSUMPTION:` in code.

- **S1 - override and planned motion.** A changed override applies to every motion planned after the change; a motion already planned keeps its speed. Real controllers change the ongoing movement (SpeedRefresh, fact 16, describes a 0.3-0.5 s lag for its own value; the FlexPendant's behaviour on an ongoing move is not stated). Verify on a RobotStudio VC: change the override mid-MoveL and time the move.
- **S2 - override scales speeds only.** TCP, reorientation and joint speeds scale; accelerations do not (kine's existing choice); WaitTime and auto-answer response times do not. Evidence is indirect: fact 16 says the FlexPendant value multiplies the programmed speed ("The product of these two values and the programmed speed will be the speed that is used in the movement"), fact 17 says it is a percentage of the programmed speed; fact 18 is VelSet's own argument (an analogy, not proof); fact 19 does not mention the override. Whether the controller also scales accelerations, or what it does to waits, is not published.
- **S3 - module VARs on PP to main.** PP to main and PP to a routine keep module data (VAR and PERS); only `load` and `restart` re-initialize it (fact 22 names module load as the re-initialization point; it does not say whether PP to main also re-initializes). The window's Simulate keeps today's behaviour (fresh load per run). Verify on a RobotStudio VC: set a module VAR, PP to main, read it. (Pending the user's answer, Questions 3.)
- **S4 - step granularity.** A step stops at the next executed IR instruction that starts on a different source line (or after a frame change); compiler jumps never stop. The FlexPendant steps per RAPID instruction (fact 13); IR lowers one statement into several instructions (e.g. FOR at `crates/rapid-core/tests/golden/05-control-flow.ir.txt` items 12-21) and has no statement flag, so source lines are the nearest stable unit. Two statements on one line step together.
- **S5 - zones in step mode.** While stepping, every motion runs as a stop point (the queue is flushed after each move). The manual does not say how fly-by behaves in step mode.
- **S6 - after the program ends.** At the end of main (cycle once) the PP moves to the first instruction of main and the state is stopped. After an error stop the PP stays on the failing instruction and Start is refused until the PP is moved. Not stated in the manuals read.
- **S7 - Manual reduced speed.** Manual mode caps the programmed TCP speed at 250 mm/s (fact 20) instead of today's "at most 25 %" stand-in; how the controller limits reorientation and joint moves in that mode is not modelled. Needs the user's approval (Questions 2).
- **S8 - RWS positions.** RWS `beginposition` "9,8" is read as 1-based line, 1-based column; the trait uses that convention. Verify against the mock fixtures from a real controller in M6-b.
- **S9 - "1 kHz internal step" (second pass: the first pass's reading is withdrawn).** The first pass read the scope's "(1 kHz internal step)" as a 1 ms grid on which time-dependent conditions are re-checked. That contradicts fact 27 (WaitDI/WaitDO are "not polled": they end at the input's event time) and the M4-a brief (`docs/plan/m4-signals-interrupts.md` §C-D: an event heap, WaitDI ends at the event time, WaitUntil polls at its own `\PollRate`). M4-c therefore adds **no** polling grid; time-dependent conditions belong to M4-a2's event heap, which runs on the machine (Contract below). What the 1 kHz phrase should require is a user decision (Questions 4). Recommended reading, to be logged as an assumption when approved: every virtual time is exact (event-driven planning, `f64` seconds) and is published at 1 µs resolution in the log, which is finer than a 1 ms step; the observer can ask for the robot's joints at any instant (`joints_at`); `docs/quality.md` "Headless simulation step at 1 kHz or better" is met when a headless run computes virtual time at least as fast as real time (measured in M4-c2 and reported). The alternative, sampling trajectories at 1 ms instead of today's 20 ms (`ExecOptions::sample_dt`), multiplies trajectory memory by 20 (about 34 MB of `TrajSample` for a 600 s run, plus the TCP trace) and is not recommended.
- **S10 - nested functions.** A user function called inside an expression runs to completion without a pause point (step over it); motion inside such a function still advances the clock and is logged at its correct virtual time, but the window cannot stop inside it.
- **S11 - stops are instantaneous in virtual time.** `stop(Stop)` and `stop(Quick)` freeze the observer clock at once; the virtual robot does not decelerate along its path. A real controller brakes over some time and distance (not published in the manuals read). The log is unaffected (pure stops are not logged), and a PP move after such a stop starts its next motion from rest at the frozen joints.
- **S12 - UNDO order.** On a PP move, the UNDO handlers of the aborted activations run innermost first, each in its own frame, at the observer time of the PP move, without pause points (like S10); motion inside an UNDO handler is refused with an error record (the robot is stopped). Fact 26 states that the handler runs, not the order or the motion rules.
- **S13 - signals across PP moves.** PP moves keep digital/analog signal values as of the PP move's time (they are I/O state, not program data); `controller.load` and `controller.restart` reset them to the initial values. Not stated in the manuals read. (This is how M4-a's U13, "signal values do not persist between runs", is revisited for multi-cycle runs.)
- **S14 - motion pointer between motions.** The motion pointer stays on the last motion instruction that started (also during a following WaitTime or a blocked wait) and is empty before the first motion. The operating manual (fact 12) defines it only while the robot executes an instruction.
- **S15 - pending I/O on a PP move.** A PP move cancels everything the abandoned program scheduled for later: delayed sets (`SetDO \SDelay`) not yet due are dropped, a pulse in progress ends at once with its end value (logged at the PP move's time), pending auto-answers and inputs scheduled by `When` rules after the cut are dropped and the `When` occurrence counts revert to their values at the cut. Inputs from `At` rules (independent of the program) stay scheduled. Not stated in the manuals read; verify on a RobotStudio VC with a `PulseDO \PLength:=2` and a PP to main during the pulse.
- **S16 - interrupts on a PP move.** A PP move deletes every interrupt connection, empties the interrupt queue, invalidates timer subscriptions, and leaves interrupts enabled and no trap running; the program connects them again when it runs its CONNECT statements. Not verified: the IDelete page of TRM 3HAC050917-001 is expected to say when connections are deleted automatically; read it in M4-c4 and replace this assumption by a fact if it does.
- **S17 - steps and TRAPs.** A step never stops inside a TRAP frame: a trap delivered during a step runs completely as part of that step (like S10). A plain stop may land while a trap frame is on top; the PP then shows the trap's statement and the watch shows the trap's locals; resume continues the trap. Not stated in the manuals read.
- Unverified, not assumed in code: the operating manual was read from a third-party-hosted copy of the official PDF (fact 12); RWS behaviour for routine locals and non-persistent VARs (fact 10 covers persistents only); float results of `sin`/`cos` may differ between operating systems, so byte-identical logs across systems are checked by CI on Windows, Linux and macOS (N3), not assumed.

## Approach

### 1. Execution model: a resumable interpreter with an explicit stack (option a)

| | (a) explicit stack, single thread | (b) recursive interpreter on a worker, channel + pause points | (c) record then replay |
|---|---|---|---|
| Determinism | yes: no threads involved | yes if no wall clock is read, but pause is a thread handshake | yes |
| Same log headless and window | yes: the window only chooses how far to advance | yes, with a pacer that blocks the worker | same log, but no live interaction |
| Pause mid-motion with live watch | natural: state is data | worker must park at a consistent point; watch reads race unless snapshotted | only by replaying recorded snapshots |
| PP to cursor / to routine | replace the stack | needs a restart-at-pc entry and abandoning the worker | rerun from scratch |
| Testability | unit tests call `advance`/`step` directly | tests need threads and condvars | easy but cannot test services |
| Change to exec.rs | `run_routine` (150 lines) and `call_routine` (115) become a frame stack; `eval`, places, motion, values untouched | small in exec.rs, large in synchronization code | none |
| Fits M4-b TRAPs, M4-a waits | a TRAP is one pushed activation; a wait is a blocked state | TRAP needs re-entrant calls from a pause point | no |
| Fits the RWS client | yes: same poll-style trait | needs a different shape for RWS | no |

Choose (a). Keep (c) where it already is: finished runs stay replayable in the Simulations manager. Option (b) is rejected because pause, step and PP moves become cross-thread protocols whose correctness tests would be timing-dependent, which is the opposite of what M4-e must prove.

#### Order of the `exec.rs` work (D2)

Everything that edits `crates/virtual-controller/src/exec.rs` (and the new `machine.rs`) lands strictly in this order, never two in one wave: M3-c1, M3-c2, M3-c3, M3-c4, M3-c6, M4-a1, **M4-c2** (golden capture, then the machine), **M4-c3**, M4-a2, M4-b1, **M4-c4**, (M3-c5 only if approved later). Consequences for this brief:
- M4-c2 converts the interpreter as M3-c and M4-a1 left it: fly-by on joint moves (M3-c6, D26) and M4-a1's engine-level retry counter, `max_retries`, `ERR_EXCRTYMAX`, handler rules and ERR names in the log are part of the behaviour the goldens capture.
- M4-a2 (waits, event heap, signals, outputs) and M4-b1 (interrupts, TRAPs) are written **on** the machine, following the Contract below: a wait is a `Blocked` state of an activation, a TRAP is a pushed frame, never a nested `run_routine`. Their log lines go through M4-c3's `Engine::record`.
- M4-c4 (services) comes after M4-b1, so its PP-move rollback covers M4-a2's I/O state and M4-b1's interrupt table (S15, S16), and its step rules cover trap frames (S17).

#### Contract for M4-a2 and M4-b1 (written on the machine)

- **Event pump.** M4-a2's event heap (`io.rs`, D3) is applied by the machine, not by a Rust loop: before each `step_once`, the machine applies every heap event with `time <= min(t_observer, core.clock)` in (time, sequence) order, each stamped at its event time; then, if interrupts are enabled, no trap is running and the look-ahead queue is empty, it delivers the next queued interrupt.
- **Blocked waits.** M4-a2 adds `blocked: Option<Blocked>` to `Activation` (with `Blocked { kind: BlockKind, deadline: Option<f64>, next_poll: Option<f64>, opts: WaitOpts }`; `BlockKind` covers WaitDI/WaitDO, WaitUntil and WaitTime; `WaitOpts` is M4-a2's option parser result). A blocked activation executes nothing; `advance_to_us` moves through it event by event: it applies due events up to `t_observer`, re-evaluates a WaitDI/WaitDO after each applied event (fact 27), a WaitUntil at its poll instants `t0 + k * p`, and any wait at its deadline. While blocked, `core.clock` stays at the time the wait started; when the wait ends (condition, deadline), `core.clock` is set to the wake time and the hold sample is pushed then. This keeps the trajectory and log independent of how the observer chunks time (no hold samples at observer instants). On resume after a stop, a blocked WaitDI/WaitDO is re-evaluated against the current value (fact 27).
- **Motion as a block.** After M4-a2, the flush micro-step plans the chain, appends its samples, sets `motion_until = start + duration` and leaves `core.clock = start` with the activation in `BlockKind::Motion { until }`; the machine advances `core.clock` from event to event up to `motion_until` exactly as for a wait. Before M4-a2 (M4-c2, M4-c3), the flush simply advances `core.clock` by the plan's duration and the machine waits until the observer reaches it.
- **TRAPs.** M4-b1 adds `OnReturn::Trap { intno }` and pushes one activation for the trap at its event time, also while the robot is still moving (`core.clock < motion_until`); the interrupted activation (possibly blocked) resumes after the trap returns and its wait is re-evaluated. A motion instruction inside a trap while `core.clock < motion_until` keeps M4-b's fatal error text. `in_trap`, `intno` and the queue live in M4-b1's `interrupts.rs` state inside the engine, never in Rust locals.
- **Stops.** The stop flag and `progress_ms` are checked by the machine between steps and at every applied event (long waits stay stoppable), with the same texts as today and M4-a2's `max_virtual_s` rule.
- **Logs.** M4-a2 logs I/O and wait lines with `LogKind::Io` and `LogKind::Wait`; M4-b1 adds `LogKind::Trap` (canonical kind text `trap`) for its `TRAP ... for interrupt` and `TRAP ... returned` lines. Programs without traps keep their canonical text.
- M4-a's U13/U14 (signals per run, `Break`) map to S13 and `StopReason::Instruction`.

The decisions entry for D3 (I/O, wait and interrupt instructions stay VC-side in `io.rs`, `interrupts.rs`, `faults.rs` and `rapid_sys.rs`; no `program-ir` change) is M4-a's; the machine keeps that split: `machine.rs` has no RAPID instruction names.

#### Data structures (new file `crates/virtual-controller/src/machine.rs`)

```rust
pub struct Machine {
    module: Arc<ModuleIr>,
    robot: Arc<RobotModel>,
    opts: ExecOptions,          // owned (was borrowed)
    core: Engine,               // today's Engine fields, now owning Arcs (see below)
    stack: Vec<Activation>,     // top = last
    state: MachineState,
    now_us: u64,                // the observer's virtual time in integer microseconds (see "Virtual time")
    step: Option<StepGoal>,
    exec_log: ExecLog,          // added by M4-c3
    motion_marks: Vec<ExecMark>, // motion instructions only, in start order: the motion pointer (S14)
    overrides: Vec<(u64, u8)>,  // (t_us, pct) every override change, for per-move insights (M4-c4)
}

struct Activation {
    frame: Frame,               // existing struct: routine, params, slots
    in_handler: bool,           // body = main or error handler
    pc: usize,
    failed_pc: usize,
    errno: Option<f64>,
    depth: usize,
    on_return: OnReturn,
    // M4-a2 adds `blocked: Option<Blocked>` (Contract above).
    // The retry counter stays where M4-a1 put it (engine-level, `core.retries`, limit `opts.max_retries`).
}

enum OnReturn {
    Entry,                                              // the entry routine: program end
    Procedure { writebacks: Vec<WriteBack>, call_span: Span },
    // M4-b1 adds `Trap { intno }`; M4-c4 adds `Undo` for UNDO handler runs.
}

pub enum MachineState {
    Ready,                       // loaded, PP set, never started or PP moved
    Running,
    Stopped(StopReason),
    Ended { error: Option<RunError> },
}

pub enum StopReason { User, StepDone, Instruction, Cycle }

pub enum StepMode { Into, Over, Out, Motion }

struct StepGoal { mode: StepMode, start_depth: usize, start_line: Option<(usize, u32)>, executed_motion: bool }
```

Variants and fields are added by the package that first uses them (clippy `-D warnings` refuses unused ones).

`Engine<'a>` keeps its methods. Change its three borrowed fields to `module: Arc<ModuleIr>`, `robot: Arc<RobotModel>`, `opts: ExecOptions` (owned) so a `Machine` is `Send + 'static` and can live on a host thread. Mechanical edits: the nine `let module = self.module;` become `let module = Arc::clone(&self.module);` followed by `&*module` uses; `self.robot` call sites take `&self.robot` (deref coercion). `execute()` keeps its signature: it clones the module into an `Arc` (measure the cost on the largest module available; if it exceeds 2 % of a run, add `execute_shared(Arc<ModuleIr>, Arc<RobotModel>, ExecOptions)` and switch `SimJob` to `Arc`).

#### The run loop

`run_routine`'s loop becomes `Machine::step_once(&mut self) -> Result<Progress, Flow>` that executes at most one IR instruction of the top activation, with the activation popped off the stack while it runs (so `&mut act.frame` and `&mut self.core` do not alias), then pushed back:

- End of body: in handler -> fatal (system error handler, unchanged text); in main body -> return: pop; `OnReturn::Procedure` applies write-backs with `write_resolved` into the caller's frame (now the top); `OnReturn::Entry` -> program end (flush motion; log `program ended ...` exactly as `execute` does today).
- `CallProcedure { Callee::Routine }` -> `prepare_call` (the argument binding half of `call_routine`, unchanged logic, plus slot initializers from `run_routine`) returns a new `Activation`; push caller, push callee. Depth limit 128 unchanged.
- `RETRY` / `TRYNEXT` / raised errors: the same rules as M4-a1 left them (engine-level retry counter, `ERR_EXCRTYMAX`, code-less RAISE propagation, errors inside a handler fatal), applied by unwinding the stack activation by activation (handler filter expressions evaluated in that activation's frame) instead of returning through Rust frames. `Flow::Stop` (EXIT, `Stop`) ends the program as today.
- Functions in expressions: `call_routine` stays for `ExprIr::CallFunction` but calls `run_nested(idx, params, depth)`, which pushes the callee onto the same stack and loops `step_once` until the stack is back at its floor, with no yield and no `now` gating (S10).

**Flush before effect, as its own micro-step.** Today `exec_instr` flushes the motion queue and then performs the effect in the same call (`exec.rs:681-695`). Split it: if the instruction needs a flush and the queue is not empty, flush (planning advances `clock`) and return `Progress::Flushed` without executing the instruction or counting it in the budget. The next loop iteration sees `clock > now` and waits. This is what makes a `SetDO` after a zoned chain happen when the robot arrives, for every advance granularity.

#### Virtual time

- `core.clock` (f64 seconds, unchanged) is the interpreter's time: the end of everything planned so far. Planning stays exact and event-driven; trajectory sampling stays at `sample_dt` for display.
- `now_us: u64` is the observer's time in integer microseconds; `t(now) = now_us as f64 * 1e-6`. `advance_to_us(t_us: u64)` (and `advance_to_end()` = headless "run to the end", `u64::MAX`): while running, loop { if `core.clock > t_us as f64 * 1e-6` -> break (the interpreter waits for the robot); else `step_once` and check stop/step goals }; then `now_us = t_us` while motion is in progress, `now_us = round(core.clock * 1e6)` when the program ended or stopped on a goal. The host converts wall time to microseconds with integer arithmetic and carries the remainder (no float accumulation). After M4-a2, a blocked activation is advanced through its events as the Contract describes.
- Why integer microseconds: user actions (override change, PP move, forced signal) are logged at `now_us`, and a headless replay (`controller.wait until=<t>` then the same command) must reach **exactly** the same observer instant, or an instruction whose `clock` falls between a float `now` and its rounded log time would execute on different sides of the action. With integer `now_us`, replaying `until=<t_us as decimal seconds with 6 digits>` reproduces the instant bit for bit.
- No polling grid in M4-c (S9). Time-dependent conditions are M4-a2's event heap (Contract above).
- Observer views at `now`: joints = `joints_at(trajectory, t(now))` (move today's `program::joints_at`, `program.rs:1247`, into the crate as `exec::joints_at`, re-export from `program.rs`), TCP likewise, signals = initial values + I/O events with `t <= t(now)`, motion pointer = the last entry of `motion_marks` with `t_start <= t(now)` (S14; `motion_marks` is filled where `flush_motion` and `play_joint_move` push their marks, so it holds motions only, unlike `marks`), program pointer = the top activation's next instruction; when its `pc` is past the end of the body (waiting for the robot before returning), the PP is the last line of the routine's span (its `ENDPROC`); a flush micro-step that is waiting leaves the PP on the not-yet-executed instruction that asked for the flush.
- Why this is chunk-independent: an instruction executes only when `clock <= t`, and `clock` depends only on what was executed and planned, never on `t`. The only inputs that depend on wall time are user actions (override changes, forced signals, PP moves), which are logged with their `now_us`.

#### Services on the machine (M4-c4)

- `start(mode)`: from `Ready`, `Stopped(User | StepDone | Instruction)` -> `Running`; from `Stopped(Cycle)` or `Ended { error: None }` with PP at main's start (S6) -> `Running`; from `Ended { error: Some }` -> refused until the PP is moved. Pause = `stop(StopMode::Stop)`; resume = `start(Continue)`: nothing is re-planned, so a stop/resume pair does not change the log (test below).
- `stop(mode)`: `Stop` and `Quick` -> `Stopped(User)` at the current `now`, motion frozen; `Instruction` -> keep running until `clock <= now` holds again (the current move or wait finishes), then stop; `Cycle` -> stop when main ends.
- Steps (facts 13, 14; S4, S5, S17): `Into` stops when the next instruction to execute is on another line than `start_line` or in another frame, and `now >= clock`; `Over` like Into but ignores deeper frames; `Out` stops at the caller's next statement after the current frame returns, refused at depth 0 ("Not possible to use in the Main routine"); `Motion` stops before the next motion instruction, or if the PP is on one, after it has moved. Trap frames never satisfy a step goal (S17). Step back and step last are refused (`Unsupported`).
- PP moves (allowed when not running; facts 4, 6, 7, 18, 23): `pp_to_main`, `pp_to_routine(name)` (procedure, no required parameters - the same rule as `run` today), `pp_to_cursor(offset)` (the routine whose span contains the offset; the first IR instruction of its main body starting at or after the offset on that line; error if none or if the offset is in an error handler). Each, in this order (the order matters: UNDO output must be stamped at `now`, so the rollback comes first):
  1. clears the motion queue and rolls back everything stamped after `t(now)`: trajectory and TCP samples (then appends one sample at `t(now)` with `joints_at(now)`), `marks`, `motion_marks`, I/O events and signal values (`IoState::rollback_to(t)`, added to M4-a2's `io.rs` by this package: every applied change stamped after the cut is undone in reverse order, each change recording its previous value; then the pending events are pruned per S15); exec-log records with `t_us > now_us` are removed (they describe motion that will not happen, e.g. `Move` records of a flushed chain);
  2. sets `core.joints` and `core.clock` to the values at `now` and clears `motion_until`;
  3. runs the UNDO handler of every activation on the stack that has one, innermost first (fact 26, S12), through `run_nested` with `OnReturn::Undo` (motion inside refused, S12);
  4. resets the interrupt state (S16: connections deleted, queue emptied, timers invalidated, `in_trap` false, enabled);
  5. replaces the stack with one fresh activation (locals re-initialized, no blocked wait);
  6. keeps module data (S3) and signal values as of `now` (S13);
  7. appends one `Control` record `pp moved to <routine> (<n> records after t abandoned)`.
- Speed override (facts 16, 17; S1, S2): `set_speed_override(pct: u8)` (1..=100; 0 refused, it would stall the virtual clock) stores the value used by `exec_motion`'s `ovr` (`exec.rs:1098`, today read from `opts.speed_override`; read it from a machine field instead) for motions planned from now on, pushes `(now_us, pct)` to `overrides` and logs a control record at `now`. Caveat for S1: a chain already flushed keeps its speed, and a flush can cover up to 50 queued moves (`LOOKAHEAD`, `exec.rs:1235`), so a change can take effect many seconds later on a long zoned chain; the E2E checks "moves after the change" only for moves planned after it. Manual reduced mode caps `v_tcp` at 250 mm/s (S7) in addition. `RunReport` gains `overrides` so `imported.rs` insights (`imported.rs:3233-3247`) use the override in force when each move started instead of one value for the run.
- Watch: `watch(&[SymbolRef])` resolves `module_data` by name (case-insensitive identity) and, when stopped, the top frame's params and slots (a trap's when a trap frame is on top, S17); returns RAPID literal text (`TRUE`/`FALSE`, numbers via `fmt_num`, strings quoted with doubled `"` and `\`, fact 24; aggregates `[a,b,...]`) plus the declared type name. A missing symbol is `NotFound`; an uninitialized one is `"<no value>"`.
- Cycle forever (fact 3): at the end of main, if `RunMode::Forever` and no cycle stop is pending, reset the stack to main (module data kept) and log `cycle <n> started`.

### 2. The execution log

`crates/virtual-controller/src/execlog.rs` (M4-c3):

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind { Start, Exec, Move, Io, Wait, Print, Note, Control, Error, End }   // M4-b1 adds Trap

#[derive(Clone, Debug, PartialEq)]
pub struct LogRecord {
    // No stored sequence number: records are kept in execution order and a
    // PP move may remove trailing records (Services); canonical lines number
    // records by position, 1-based, so the printed `seq` never has gaps.
    pub t_us: u64,            // virtual time of the event, microseconds, (t * 1e6).round()
    pub kind: LogKind,
    pub routine: Option<u32>, // ModuleIr::routines index
    pub span: Span,           // source range in the program image
    pub text: Box<str>,       // empty for Exec; today's log line otherwise
}

pub struct ExecLog { records: Vec<LogRecord>, exec_cap: u64, exec_dropped: u64 }

impl ExecLog {
    pub fn records(&self) -> &[LogRecord];
    pub fn canonical_lines(&self, module: &ModuleIr, map: Option<&SourceMap>) -> Vec<String>;
    pub fn canonical_text(&self, module: &ModuleIr, map: Option<&SourceMap>) -> String; // lines joined with '\n', trailing '\n'
}
```

`SourceMap` is defined in `execlog.rs` by M4-c3 (it needs it for `Module:line:col`); M4-c5 re-exports it from `controller.rs`.

- One `Exec` record per executed user-visible IR instruction (everything except `Jump`), at the clock when it starts. Every place that pushes a log line today calls `self.record(kind, span, text)`, which appends to both `RunReport::log` (unchanged, so every existing test and UI keeps working) and the exec log. On 2026-12-23 there are fifteen such sites: twelve on one line - `exec.rs:205, 211, 468, 808, 870, 1031, 1035, 1136, 1181, 1302, 1305, 1441` - and three split over two lines - `:213-214` program ended, `:452-453` program started, `:852-853` WaitTime. M3-c and M4-a1 add more before M4-c3 (for example M4-a1's `error ... handled in ...` lines), so find them by grepping for `log` followed by `.push(` across lines, not only `log.push`. M4-a2 and M4-b1, which land after M4-c3, use `record` from the start. `RunReport` gains `exec_log: ExecLog` and `overrides: Vec<(u64, u8)>`.
- `RunReport::log`, `SimulationReport.log` and `Probe::ExecutionLog` stay the old report log, unchanged (`hook.rs:748` and `tests/e2e_scenarios.rs:285-292,1204,1336,1488,1588` compare them or match `starts_with("Move")`). The canonical execution log is reached through `RunReport::exec_log`, the engine command `controller.execlog`, and, for M4-d/M4-e and the north-star tests, `AppAutomation::last_exec_log_text(&self) -> Option<String>` (an inherent method, so `automation-api` does not change). If the canonical log is wanted in the automation vocabulary later, that is a new `Probe` variant (the enum is `#[non_exhaustive]`) under the ADR-002 addendum process (D10), not a change of `Probe::ExecutionLog`.
- Control records (`Control`) for behaviour-changing user actions only: PP moves (with UNDO handler runs and the abandoned-records count), override changes, forced signals, motors off while running, cycle restarts. Pure stop/resume and pace changes are not logged (they change nothing in the run), so an interrupted window run and an uninterrupted headless run produce the same log.
- Canonical line: `{secs}.{micros:06} {seq} {kind} {routine} {where}[ {text}]`, `kind` lowercase (`exec`, `move`, ...), `routine` its display name or `-`, `where` = `Module:line:col` through the `SourceMap` or `@<byte>` without one. Time is printed from the integer `t_us` with integer arithmetic, never `{:.N}` on a float. No wall clock, thread id, frame time, pace, HashMap iteration, absolute path or memory address may enter a record; a test enforces it (below).
- Volume: `ExecOptions::max_exec_records` default 1 000 000; beyond it `Exec` records stop and one `Note` says so (deterministic, by count). Measure memory on the largest program available before choosing the default.
- Hash (M7-a): `backup::sha256::hex_digest(canonical_text.as_bytes())`, computed in the app (virtual-controller does not depend on `backup`); no new SHA-256 copy is written. If the shared `codec` crate is approved (D11), the call moves to `codec::sha256` when that crate's package moves the existing copies; the hash text does not change. Engine command `controller.execlog hash=true` returns it; `docs/plan/northstar.md` and `docs/plan/m7-backup.md` use the same function.
- Floats inside `text`: today's log lines contain `{:.3}`-formatted floats (`WaitTime 0.5 s (t=1.234 s)`, `program ended: cycle time ...`). They are deterministic for identical `f64` inputs on one machine, which is all the headless-versus-window promise needs; do not reformat them (the old `RunReport::log` must not change). Whether they are also identical across Windows, Linux and macOS is checked by CI (see "Checks and CI").
- Speed override at 50 %: the sequence of `seq`/`kind`/`routine`/`where` is the same as at 100 % for a program without time-dependent logic; `t_us` and the duration text of `Move` and `Wait` records after the first motion differ; `WaitTime` durations themselves do not (fact 19); one `Control` record appears where the override changed during the run. A test pins exactly this.

### 3. The trait and where it lives

Options compared:
- **New zero-dependency crate `controller-api`** (like `automation-api`): the trait and its vocabulary only. `virtual-controller` and `controller-comms` each depend on it and implement it; the app depends on it. Neither implementation drags the other's dependencies along; the M6 client stays free of kine/glam/program-ir. Cost: one crate, an ADR, a crate-map row.
- Trait in `virtual-controller`, `controller-comms` depends on it: the RWS client would compile the interpreter, kine, station-model and glam to get a trait. Rejected.
- Trait in `controller-comms`, `virtual-controller` depends on it: the offline engine would depend on the network crate, whose contract is "the only crate in the workspace that talks to a network". Rejected.
- Trait in the app, adapters there: M4 says the services are "exposed via a trait" by the engine, and headless tests of the services would need the whole app. Rejected.
- Trait in `virtual-controller` (module `services`), with the RWS adapter in the **app**: needs no new crate and no crate-map change, and the RWS client still does not compile the interpreter. Cost: M6-b's mock tests cannot exercise the trait mapping inside `controller-comms`; the mapping is tested in the app. This is the fallback (below).

**Decision D1 (pending the user's OK): `crates/controller-api`.** `virtual-controller` implements the trait in `controller.rs`; `controller-comms` implements it as `RwsController` (`docs/plan/m6-rws.md`, M6-a3); the app drives controllers only through it. ADR text, to append to `docs/decisions.md` with the next free number:

> ## ADR-0NN: `controller-api` crate - the controller services trait - 2026-12-NN
> Status: proposed (accepted when the user approves)
> Context: M4 requires the execution services "exposed via a trait" that M6's RWS client also implements (m4-virtual-controller.md scope; m6-controller-comms.md: "Define the `RobotController` trait (M4's services) and implement it twice"). Putting the trait in either implementation crate couples the offline engine to the network crate or the network client to the interpreter and kinematics. Changing the crate map requires an ADR (architecture.md).
> Decision: add the UI-agnostic, zero-dependency crate `controller-api` holding the `RobotController` trait and its vocabulary (state, events, errors, capabilities, positions, symbol references, signal values). `virtual-controller` and `controller-comms` depend on it and implement it; the app depends on it and drives controllers only through it; `controller-api` depends on nothing in or outside the workspace. Types are controller-neutral where a neutral concept exists; values are carried as the controller language's literal text with a type name, positions as module/line/column (the form RWS uses).
> Consequences: the crate map gains one row; architecture.md updated in the same commit. No new external dependency. The trait is poll-based (no async runtime, consistent with std threads only); a real controller's subscription stream is drained by `update`. The mock RWS server can be backed by any `RobotController` (D21).

Crate-map row: `| controller-api | The controller services trait (`RobotController`) and its vocabulary: load, PP, start / stop / step, speed override, watch, signals, state and events; zero-dependency; implemented by virtual-controller and controller-comms, driven by the app (ADR-0NN) |`.

**Fallback if the user declines the crate (D1, C2):** the same trait and types live in `crates/virtual-controller/src/services.rs` (re-exported as `virtual_controller::services`); `controller-comms` does not implement the trait, and the RWS adapter `RealController` (M6-a3's `controller.rs` and its `controller_trait_maps` test) moves into the app (M6-c1); the mock backed by a `RobotController` (D21) is then driven from the app's tests. Nothing else in this brief changes: the host, commands and tests use the same names through a different path.

The trait (`crates/controller-api/src/lib.rs`, std only, every public item documented, `#[non_exhaustive]` on enums that will grow):

```rust
pub type Result<T> = std::result::Result<T, ControllerError>;

pub enum ControllerKind { Virtual, Real }
pub struct ControllerIdentity { pub name: String, pub kind: ControllerKind, pub robotware: Option<String>, pub task: String }

pub struct ModuleSource { pub name: String, pub text: String }
pub struct ProgramSource { pub task: String, pub modules: Vec<ModuleSource> }
pub struct LoadReport { pub modules: Vec<String>, pub diagnostics: Vec<String> }

pub struct SourcePos { pub module: String, pub line: u32, pub column: u32 }          // 1-based (S8)
pub struct PointerPos { pub module: String, pub routine: String, pub begin: (u32, u32), pub end: (u32, u32) }
pub struct SymbolRef { pub module: Option<String>, pub routine: Option<String>, pub name: String }
pub struct WatchValue { pub symbol: SymbolRef, pub type_name: String, pub value: std::result::Result<String, String> }
pub struct SignalState { pub name: String, pub kind: String /* "DI" "DO" "AI" "AO" "GI" "GO" */, pub value: f64 }

pub enum ExecState { Stopped, Running }                 // RWS ctrlexecstate (fact 3)
pub enum RunMode { Once, Forever }                      // RWS cycle once / forever
pub enum StepMode { Into, Over, Out, Motion, Back, Last }   // RWS execmode (fact 1)
pub enum StartMode { Continue, Step(StepMode) }
pub enum StopMode { Stop, Quick, Instruction, Cycle }   // RWS stop | qstop | instr | cycle (fact 2)
pub enum OperatingMode { Auto, ManualReduced, ManualFull }   // OpMode values (fact 20)
pub enum StopCause { User, StepDone, ProgramEnd, Error(String), Instruction, Cycle }

pub struct ControllerState {
    pub exec: ExecState,
    pub cause: Option<StopCause>,
    pub run_mode: RunMode,
    pub operating_mode: OperatingMode,
    pub motors_on: bool,
    pub speed_override_pct: u8,
    pub loaded: bool,
    pub program_pointer: Option<PointerPos>,
    pub motion_pointer: Option<PointerPos>,
    pub joints_deg: Option<[f64; 6]>,
    pub virtual_time_s: Option<f64>,                  // None for a real controller
}

pub enum ControllerEvent {
    State(ControllerState),                            // whenever exec, pointers or override changed
    Signal { name: String, value: f64, virtual_time_s: Option<f64> },
    Message { error: bool, text: String },             // TPWrite, errors, controller messages
}

pub struct Capabilities {
    pub steps: Vec<StepMode>,          // VC: Into, Over, Out, Motion; RWS: per fact 1
    pub pp_to_cursor: bool,
    pub pp_to_routine: bool,
    pub motion_pointer: bool,
    pub override_in_manual: bool,      // RWS: false (fact 8)
    pub watch_locals: bool,            // VC true; RWS unverified -> false
    pub watch_subscribe: bool,         // RWS persistents only (fact 10)
    pub execution_log: bool,           // VC true; RWS false
    pub virtual_time: bool,            // VC true
    pub motors: bool,
    pub set_operating_mode: bool,      // VC true; a real controller uses its key switch -> false
    pub set_signals: bool,
    pub read_signals: bool,
    pub run_forever: bool,
}

#[non_exhaustive]
pub enum ErrorKind { NotLoaded, InvalidState, NotFound, Unsupported, Program, Refused, Connection, Auth, Timeout, Protocol }
pub struct ControllerError { pub kind: ErrorKind, pub message: String, pub controller_text: Option<String> }
// impl Display ("<message>" + " (controller: <text>)" when present) and std::error::Error

pub trait RobotController {
    fn identity(&self) -> ControllerIdentity;
    fn capabilities(&self) -> Capabilities;
    fn load(&mut self, program: &ProgramSource) -> Result<LoadReport>;
    fn pp_to_main(&mut self) -> Result<()>;
    fn pp_to_routine(&mut self, module: Option<&str>, routine: &str) -> Result<()>;   // "select routine"
    fn pp_to_cursor(&mut self, routine: &str, at: &SourcePos) -> Result<()>;
    fn start(&mut self, mode: StartMode, run_mode: RunMode) -> Result<()>;
    fn stop(&mut self, mode: StopMode) -> Result<()>;
    fn set_speed_override(&mut self, pct: u8) -> Result<()>;
    fn set_motors(&mut self, on: bool) -> Result<()>;
    fn set_operating_mode(&mut self, mode: OperatingMode) -> Result<()>;
    fn set_signal(&mut self, name: &str, value: f64) -> Result<()>;
    fn signals(&mut self) -> Result<Vec<SignalState>>;                               // current values, sorted by name
    fn watch(&mut self, symbols: &[SymbolRef]) -> Result<Vec<WatchValue>>;
    fn state(&self) -> ControllerState;
    /// Called regularly by the owner with the wall time since the last call.
    /// A real controller reads its subscriptions or polls; the virtual one
    /// advances its clock by `elapsed` times its pace.
    fn update(&mut self, elapsed: std::time::Duration) -> Result<Vec<ControllerEvent>>;
}
```

The trait is object safe (`Box<dyn RobotController + Send>`); a test proves it with a fake, as `automation-api` does. The M6 brief's requirements on the trait (fallible calls with a message, `capabilities()`, a state snapshot with PP/MP/speed/motors/mode, start once/forever, stop stop/cycle/instr/qstop, no step for Real in M6) are met; `signals()` is the one addition since the M6 brief was written, and `RwsController` implements it with the RWS signal read M6 already plans for `controller.signals`.

**Mock-backed north-star (D21).** The mock RWS server (M6-b1) holds a `Box<dyn RobotController + Send>` backend; with a `VirtualController` behind it, the north-star flow over RWS asserts the same I/O trace and timing through the RWS client (M6-c2). For that, everything the mock serves must be reachable through the trait alone: load (the uploaded modules as a `ProgramSource`, built by the backend's `ProgramBuilder`), PP, start, stop, speed, motors, state with pointers and virtual time, `signals()`, `set_signal`, `watch`, and the `ControllerEvent::Signal` stream with `virtual_time_s`. M4-c5 pins this with `virtual_controller_runs_through_the_trait_object_alone`. Because `controller-comms` never depends on `virtual-controller`, the VC-behind-mock test lives in the app's tests.

`virtual-controller` implements it in `crates/virtual-controller/src/controller.rs`:

```rust
pub trait ProgramBuilder: Send {
    fn build(&self, program: &ProgramSource) -> std::result::Result<BuiltProgram, Vec<String>>;
}
pub struct BuiltProgram {
    pub module: Arc<ModuleIr>,
    pub map: SourceMap,
    pub robotware: Option<String>,
    pub options: ExecOptions,          // the run options the app uses for the same source (D20); entry is replaced by the PP
    pub source_hash: [u8; 32],         // of the module texts, for the PP-to-cursor check
}
pub struct SourceMap { pub modules: Vec<MapModule>, pub segments: Vec<MapSegment> }   // defined in execlog.rs (M4-c3)
pub struct MapModule { pub name: String, pub line_starts: Vec<usize> }      // byte offsets in the module's own text
pub struct MapSegment { pub module: usize, pub merged: std::ops::Range<usize>, pub local_start: usize }
impl SourceMap {
    pub fn single(name: &str, text: &str) -> Self;
    pub fn locate(&self, offset: usize) -> Option<(usize, u32, u32)>;           // module, line, column (1-based)
    pub fn offset_of(&self, module: &str, line: u32, column: u32) -> Option<usize>;
}
pub enum Pace { RealTime(f64), Max, Manual }   // Manual: only explicit advances (tests)

pub struct VirtualController { /* robot: Arc<RobotModel>, base_pose, rest_joints, builder, program: Option<BuiltProgram>,
                                  machine: Option<Machine>, speed_pct, motors_on, op_mode, run_mode, pace, events */ }
impl VirtualController {
    pub fn new(robot: RobotModel, base_pose: Pose, start_joints: [f64; 6]) -> Self;
    pub fn with_builder(self, builder: Box<dyn ProgramBuilder>) -> Self;
    pub fn load_built(&mut self, program: BuiltProgram) -> controller_api::Result<()>;
    pub fn set_pace(&mut self, pace: Pace);
    pub fn advance_virtual_us(&mut self, dt_us: u64);                // tests and the host (integer microseconds)
    pub fn advance_to_us(&mut self, t_us: u64);                      // replay of a recorded user action time
    pub fn run_to_end(&mut self) -> controller_api::Result<()>;      // advance to infinity
    pub fn report(&self) -> Option<RunReport>;                       // what ran so far
    pub fn exec_log_text(&self) -> Option<String>;
    pub fn joints_now(&self) -> [f64; 6];
}
```

The builder keeps the architecture rule "the interpreter consumes IR only": `virtual-controller` never sees RAPID text; the app supplies a builder (station: the station source, see "One station-run path" below; backup: the already-built `CellBuild`, loaded with `load_built` so nothing is rebuilt). The backup's `SourceMap` comes from `rapid_core::task::TaskImage::segments` plus each module's line starts. `BuiltProgram::options` carries the I/O setup (M4-a3's `state.io.setup_for_run(..)`), `max_retries` and `sample_dt` the app's other runs use, so a live run and a Simulate of the same source start from identical `ExecOptions` apart from the entry and the override.

### 4. App: one host for window and headless

#### One station-run path (D20)

M4-c5 lands before M4-d1. It extracts the station's run options into one function, `program::station_run_options(state: &AppState, entry: &str, speed_pct: u8, controls: &RunControls) -> ExecOptions`, used by `program::run_source`, `AppAutomation::simulate_with` and `vcbuild::station_program`. M4-d1 then replaces it with `program::run_station(state, &RunConfig, &RunControls)` and `program::station_source(state)` (`docs/plan/northstar.md`): `simulate_with`, the hook, the window's Simulate and `vcbuild.rs` all call those, so headless and window logs come from the same code. M4-c5 must not add a second options builder anywhere else; a test (`host_options_equal_simulate_options`) compares the options the host's builder produces with those `simulate_with` uses for the same station.

#### The host

`crates/openstation-app/src/controller_host.rs` (no egui; usable by `--exec`, `--serve`, MCP and tests):

```rust
pub struct HostCore { hosted: Hosted, view: HostView }
impl HostCore { pub fn apply(&mut self, cmd: HostCmd); pub fn pump(&mut self, elapsed: Duration); }

pub struct ControllerHost { tx: mpsc::Sender<HostCmd>, shared: Arc<Mutex<HostView>>, thread: Option<JoinHandle<()>> }
#[derive(Clone)] pub struct ControllerHandle { /* tx and shared of one ControllerHost */ }

pub enum Hosted { Virtual(VirtualController) }   // M6-c1 adds Real(..)
pub enum HostCmd {
    Call(Box<dyn FnOnce(&mut dyn RobotController) -> Result<String, ControllerError> + Send>, mpsc::Sender<Result<String, ControllerError>>),
    Virtual(Box<dyn FnOnce(&mut VirtualController) -> Result<String, ControllerError> + Send>, mpsc::Sender<Result<String, ControllerError>>),
    SetPace(Pace), Advance(u64 /* µs, Pace::Manual only */), Watch(Vec<SymbolRef>), Shutdown,
}
pub struct HostView { pub state: ControllerState, pub joints_rad: [f64; 6], pub watch: Vec<WatchValue>, pub events: Vec<ControllerEvent>, pub finished: Option<RunReport>, pub log_len: usize }
```

- The threaded `ControllerHost` owns a `HostCore`; its loop only measures `Instant` differences and calls `pump`. It applies commands, calls `update(elapsed)` with the measured wall time when running (`Pace::RealTime(1.0)` in the window, `Pace::Max` headless), refreshes `HostView` about every 10 ms, sleeps 2 ms when running and 20 ms when idle. When a run ends its `RunReport` lands in `finished`, and the window installs it in the Simulations manager like any finished run (replay, scrub, insights, trace keep working). Determinism is not affected by the thread: the controller's results never depend on `elapsed`.
- **Testable without a thread or a wall clock.** Tests (SC-M4-21, and the north-star brief's SC-M4-05, which drives "the host's `update(elapsed)` with a scripted wall clock of 16.7 / 33.4 / 8.3 ms and one 250 ms stall") call `HostCore::pump` directly with scripted durations. With `Pace::Manual` the host never advances on its own; only `HostCmd::Advance(us)` moves time.
- **Ready for M6.** `HostCmd::Virtual` calls (report, exec log, pace) are refused with `Unsupported` when the hosted controller is not virtual. M6-c1 adds `Hosted::Real(controller_comms::RwsController)` and its own commands without a second host (`docs/plan/m6-rws.md`, "Holder"): one host for both kinds, RWS-only calls reachable, a cloneable handle, and nothing in `AppState`.
- **Where the handle lives.** `AppAutomation` gains `controller: Option<ControllerHandle>` (created on first use of a `controller.*` command). Nothing controller-related lives in `AppState`, which `scratch()` clones. A trial copy of `AppAutomation` (try-on-a-copy, subagents, extension runs; F4's `trial_copy()` if it exists by then) gets `None`, and every `controller.*` command on a copy is refused with "controller commands do not run on a trial copy". `hook.rs` is a serial file (F4): this package adds one field and its initialiser only.
- **Joints published per frame** are `joints_at(trajectory, t(now))` of the run being computed, bit-equal to what the finished run's playback would show at that time (the north-star brief's SC-M4-05 asserts this).
- **No network, no child process.** The host is a std thread and channels; M4-c adds no socket, listener, HTTP call or spawned program, so netguard (D6) has nothing to guard here. Real controllers reach the network only through M6's code under netguard's `Controller` purpose.

#### Engine commands

File `crates/openstation-app/src/api/controlcmds.rs` (the file `docs/plan/m6-rws.md` also extends), specs registered in `api/commands.rs` under a "---- Controller" heading (an append-only registry file, F7). Every `controller.*` name belongs to this brief (D28), except `controller.log` (the real controller's event log, M6) and the connection commands M6 adds. The same command works for Virtual and Real where both apply.

Each spec carries a command kind (D15). If the `kind` field on `api::Spec` has landed when M4-c5 is coded, set it as in the table; if not, set `edits: false` on all of them and add every `controller.*` name whose kind below is not Read to the read-only rule's exclusions (C23), and convert to `kind` when the field lands.

| Command | Parameters | Kind (D15) | What it does |
|---|---|---|---|
| `controller.load` | `entry` (optional, routine for the PP) | Controller | build the open source (station: through `vcbuild::station_program`, exactly what Simulate runs; backup: the already built `CellBuild`), load it, PP to main or `entry`. M6 adds Real-only parameters (`modules`, `task`, `unload`, `replace`) and M6-c2 adds `package=` for the transfer layout M7-a7 writes (U8); on Virtual these are refused with a clear message unless M6-c2 defines them there |
| `controller.restart` | - | Controller | reload (module data and signals re-initialized, S3, S13), PP to main, motors on |
| `controller.start` | `step` = `into`, `over`, `out`, `motion` (optional), `cycle` = `once` (default) or `forever` | Controller | start or step |
| `controller.stop` | `mode` = `stop` (default), `instr`, `cycle`, `qstop` (RWS fact 2 and the M6 brief use `qstop`) | Controller | stop (resumable) |
| `controller.pp` | `to` (optional: `main` by default, or a routine name), `module` (optional), `line` + `column` (optional; with `line`, the PP goes to that position inside routine `to`, i.e. PP to cursor; `column` defaults to 1) | Controller | move the program pointer |
| `controller.speed` | `pct` 1..100 | Controller | speed override (M6 adds `remember`) |
| `controller.motors` | `on` true/false | Controller | motors |
| `controller.opmode` | `mode` = `auto`, `manual`, `manual-full` | Controller | operating mode (virtual controller only; refused with "the operating mode is the controller's key switch" on Real). Not `controller.mode`, which M6 uses for Virtual/Real |
| `controller.pace` | `rate` = `realtime`, `max` or a factor | Controller | how fast virtual time runs against wall time (virtual controller only) |
| `controller.state` | - (M6 adds `wait`) | Read | exec state, cause, PP, MP, override, motors, opmode, virtual time |
| `controller.watch` | `add` (list), `remove` (list), none = values of the watch list | Read | variable watch (changes only the host's watch list, never the program) |
| `controller.execlog` | `from` (1-based line), `count`, `hash` true/false | Read | canonical execution log or its SHA-256. Not `controller.log`, which M6 uses for the controller's event log |
| `controller.execlog.export` | `path` (File parameter) | File | write the canonical log to a file (through the agent layer's file confirmation like every file-writing command) |
| `controller.wait` | `until` = `stopped` (default) or a virtual time in seconds with up to 6 decimals (parsed to integer microseconds, never through `f64`), `timeout` (wall s, default 3600) | Read | headless only: block until the controller stops or reaches `until` |
| `simulate` (existing) | add `speed` 1..100 (default 100, as today; **not** silently "the controller's override") | as today | unchanged otherwise |

Notes:
- "Commands act on every selected item" does not apply (controller-level commands); `controller.watch add=` takes lists.
- Headless (`--exec`, `--script`, `--serve` without a window, `--mcp` headless) uses `Pace::Max`, so `controller.start` followed by `controller.wait` is a full run.
- **`controller.wait` never blocks the UI thread:** when the app has a window it is refused with "wait is for scripts; the window shows the run live". An AI client on the open window polls `controller.state` instead.
- **`simulate speed=`** must not add a field to `automation_api::SimulationRequest` (not `#[non_exhaustive]`, built with struct literals in tests and in `api/commands.rs:3027`). Add an inherent `AppAutomation::simulate_with(&mut self, request: &SimulationRequest, speed_pct: u8) -> automation_api::Result<SimulationReport>`; the trait method `simulate` calls it with 100; `simulate_cell` (`hook.rs:159`) and `program::run_source` (`program.rs:1188-1195`) take the override from it through `station_run_options`. M4-d1 later points `simulate_with` at `run_station` (D20).
- `Probe::ExecutionLog` and `SimulationReport.log` stay unchanged (see "The execution log"); the hook tests at `hook.rs:558`, `hook.rs:748` and `tests/e2e_scenarios.rs:285-292` keep passing untouched.
- Agent layer: commands of kind Controller are never tried on a copy (like `simulate`) and are not "reading", so `tool.before` hooks, subagents and read-access extensions cannot run them; M6 adds "always ask on a real controller" for kind Controller on top (derived from the kind, D15). Nothing in M4 asks.
- PP to cursor from the Code tab is refused when the Code tab's text of that module differs from the text that was loaded (compare with `BuiltProgram::source_hash`): positions would point into a different program.
- Playback of a finished run keeps its own commands (`playback.seek|play|pause|rewind`, M2-a8) and the Simulations manager has `sim.stop run=` and `sim.expect` (D28); `controller.*` never duplicates them. M8-ev2 rewires the Controller tab's buttons to these names and invents no `vc.*` commands (C17).

#### The window (M4-c6)

`ui/controller.rs`, `ui/ribbon.rs`, `ui/code.rs`, `ui.rs`:
- `VcState`'s `motors_on`, `auto`, `speed_pct`, `pp` are replaced by the host's `ControllerState`; buttons call the engine commands above. Start = live run at real-time pace through the host (the robot moves from `HostView::joints_rad`); Stop pauses (resumable); new Step Into / Over / Out / Next move buttons; PP to Main; PP to routine (today's combo box); speed slider 1-100 % with 25/50/75/100 buttons; mode Auto / Manual (reduced, S7) / Manual 100 %; a Watch card (symbols added from the Code tab's right-click "Watch" or typed; values refresh live); program pointer and motion pointer shown as text and as markers in the Code tab (yellow arrow = PP, robot glyph = MP, fact 12) with "PP to cursor" on the Code tab's right-click.
- The event log card keeps its wall-clock stamps (it is the UI's event log); a new "Execution log" card or a link opens the canonical log with Copy / Export / hash.
- Program ▸ Simulate and the Simulations manager keep computing finished runs in the background exactly as today (through `execute`, which now runs the machine to the end); they gain the override (`simulate speed=`), fixing the station-runs-ignore-the-override gap (fact 25). Playback rate stays the replay speed of finished runs and is not the speed override; the live run has its own pace control (1x default).
- Same window for station, backup and `.ostation`: the host loads the station program or the backup's task image through the same calls.
- Window tests use M2-a5's headless harness (`ui::testkit::Headless`, S12) before falling back to screenshots.

UI strings go to `i18n.rs` (no "→", "▸", curly quotes, "²" in new strings; the glyph test runs after each merge). No `unwrap`/`expect`/`panic` on these paths. Tests never touch the user's settings. `.ostation` files do not change (no format version is taken, D19).

### 5. Checks and CI

CI runs on Windows, Linux and macOS (N1, N3). What runs where:
- `controller-api` tests, the `virtual-controller` unit tests, the machine goldens, the chunking tests and `tests/services.rs`: `cargo test -p controller-api -p virtual-controller` in CI on all three systems. This is where byte-identical logs and goldens across systems are first checked. The goldens are blessed on Windows (`OPENSTATION_BLESS=1`, D18); if Linux or macOS differ only in float bits from the platform `libm`, the package records the CI output in `docs/progress.md` and asks the user how to proceed (per-system goldens or a tolerance would change what the tests promise); it does not bless per system on its own.
- The app's `tests/controller_services.rs` (SC-M4-20, SC-M4-21 and the command tests): in CI on every system where the app's test suite runs (all three per N1); they need no window.
- The window tests of M4-c6: in CI wherever M2-a5's headless harness runs; screenshots of the Controller tab are taken on the development PC only.
- The existing app E2E (simulate tests, SC-M7-02 cycle times) is the app-level regression check for M4-c2 to M4-c4, which only build small crates: it runs at integration and in CI on the pushed commit.
- Performance (M4-c2's 5 % budget, virtual seconds per wall second) is measured on the development PC, debug and `--release`, and reported; CI timings are not used as a gate.
- Before pushing: `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`, and the cross-target clippy for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` (D9); the launcher's `smoke` and `doctor` for the app packages.

## Work packages

### M4-c1 - `controller-api` crate and ADR (S, small crates only)
- Needs the user's OK (D1). Then add `crates/controller-api/{Cargo.toml,src/lib.rs}` (no dependencies, `[lints] workspace = true`, description line), the ADR and the crate-map row in `docs/architecture.md`. If the user declines, this package instead adds `crates/virtual-controller/src/services.rs` with the same items (fallback above) and no new crate.
- Tests (in the crate): `trait_is_object_safe_with_a_fake`, `error_display_carries_controller_text`, `capabilities_default_is_all_false`.
- Docs: decisions.md (ADR), architecture.md, CHANGELOG.
- Depends on: the user's answer only. Wave: W2, in the small-crate chain `M6-a2 -> M4-c1 -> M6-a3`. Cargo manifests are merged one at a time (F22).

### M4-c2 - golden capture, then the resumable machine, behaviour-preserving (L, small crates only)
- First commit: golden fixtures from the engine as it is after M3-c6 and M4-a1 (D2, D26): for every program in the `exec.rs` tests plus a few larger hand-built IR programs written for this purpose (a 20-move zoned MoveL/MoveC chain with a SetDO after it, nested calls with error handlers and RETRY, a function with motion inside an expression, WaitTime, a FOR loop), store `RunReport.log`, `io_trace`, `cycle_time_s`, `final_joints` (printed with `{:?}`, round-trip exact), `trajectory.len()`, `marks.len()` under `crates/virtual-controller/tests/golden/`. A small `compare_or_bless(path, text)` helper (in the crate's test module, or `tests/common/` if an earlier package created one there) writes them when `OPENSTATION_BLESS=1` is set and otherwise prints the first differing line (D18). Programs that need `rapid-core` (the demo station, synthetic backups) are covered by the app's existing E2E at integration and in CI, not by this crate.
- Then: `Engine` owns `Arc`s and `ExecOptions`; add `machine.rs` with `Activation`, `step_once`, the flush micro-step, `run_nested`, `advance_to_us`, `advance_to_end`, `now_us`, `motion_marks` (no polling grid: S9; no blocked states yet: those are M4-a2's); `execute()` = `Machine::new(..).advance_to_end()` + report. Keep the stop flag and `progress_ms` working (checked between instructions). Keep M4-a1's retry counter and handler rules unchanged. The golden fixtures of the first commit must still match byte for byte (old `RunReport::log` included).
- Tests: `machine_matches_golden_for_every_program`, `advance_in_chunks_gives_identical_results` (chunks of 1 000, 7 000, 16 667, 33 333 µs, a seeded pseudo-random sequence of 1..50 000 µs from a fixed-seed xorshift written in the test, and `advance_to_end`: identical `RunReport.log`, `io_trace`, `final_joints`, `trajectory`, `marks`), `stop_flag_still_stops`, `progress_still_reported`, `nested_function_with_motion_completes_atomically`, `set_after_zoned_chain_happens_at_arrival_for_every_chunking`, all existing exec.rs tests (including M4-a1's) unchanged and passing.
- Performance: time `execute` on the largest hand-built program and, through the app's existing simulate path at integration, on the demo station and the largest backup available, debug and `--release`, before and after; report the numbers (no identifiers from private files). Budget: at most 5 % slower; otherwise optimize before merging. The same measurement reports the ratio of virtual seconds computed per wall second (S9's recommended reading).
- Files: `exec.rs`, new `machine.rs`, `lib.rs` (module list and status text).
- Depends on: M3-c6 and M4-a1 (the last `exec.rs` packages before it, D2). Wave: W7, alone on `exec.rs` (F1). About 900-1 200 new lines including tests.

### M4-c3 - the execution log (M, small crates only)
- `execlog.rs` (`LogKind`, `LogRecord`, `ExecLog`, `SourceMap` with `MapModule`/`MapSegment`, canonical text), `Engine::record` replacing every log-push site (fifteen on 2026-12-23 plus those M3-c and M4-a1 added; grep), `Exec` records per executed non-jump instruction, `RunReport::exec_log`, `ExecOptions::max_exec_records`; `ExecOptions` gains a field, so fix every full struct literal (most use `..ExecOptions::default()`).
- Tests: `every_executed_statement_is_recorded_with_its_virtual_time`, `report_log_is_the_non_exec_records_in_order` (old `log` equals the filtered new log), `canonical_text_is_identical_across_chunkings_and_wall_delays` (sleep between chunks), `canonical_time_is_integer_microseconds`, `exec_record_cap_is_deterministic`, `canonical_text_uses_module_line_with_a_source_map`, `source_map_locates_and_inverts`, `canonical_text_has_no_wall_clock_path_or_address` (runs the same program twice from two different working folders and with a wall delay; texts equal; no `:\`, `/home`, `/Users`, `0x` in any line). The M4-c2 goldens still match.
- Depends on: M4-c2. Wave: W8. M4-a2 starts after it and uses `record`.

### M4-c4 - machine services (L, small crates only)
- In `machine.rs` (and `io.rs`/`interrupts.rs` only for the rollback and reset hooks): start/stop modes, steps (with S17 for trap frames), PP moves with the seven-step order (rollback including `IoState::rollback_to` and S15 pruning, UNDO handlers through `OnReturn::Undo`, interrupt reset S16), override (logged, `overrides` list, `RunReport::overrides`), Manual reduced cap (S7, behind the user's answer; until then the cap is the existing 25 % rule), watch with RAPID literals, cycle forever, state snapshots and events.
- Tests (`crates/virtual-controller/tests/services.rs` with small hand-built IR modules as in exec.rs's helpers, driving `Machine` directly): `pp_runs_ahead_of_mp_in_a_zoned_chain`, `stop_mid_motion_and_resume_gives_the_uninterrupted_log`, `step_into_enters_a_call_and_stops_at_its_first_statement`, `step_over_runs_a_call_in_one_step`, `step_out_returns_to_the_callers_next_statement`, `step_out_in_main_is_refused`, `step_motion_stops_before_and_after_a_move`, `stepping_runs_zoned_moves_as_stop_points`, `pp_to_main_resets_the_stack_and_keeps_module_data`, `pp_to_routine_refuses_required_parameters`, `pp_to_cursor_lands_on_the_statement_of_that_line`, `pp_to_cursor_outside_a_routine_body_is_not_found`, `pp_move_mid_path_truncates_the_trajectory_and_logs_it`, `speed_override_50_changes_motion_times_only` (same seq/kind/where sequence, longer Move durations, identical WaitTime durations, one Control record when changed mid-run), `override_change_applies_to_the_next_planned_motion`, `override_zero_is_refused`, `manual_reduced_caps_tcp_speed_at_250` (only once the user approves S7), `watch_returns_rapid_literals` (num, bool, quoted string with doubled quote, robtarget aggregate), `watch_unknown_symbol_is_not_found`, `watch_locals_when_stopped`, `start_after_error_needs_a_pp_move`, `forever_cycle_restarts_main_until_cycle_stop`, `pp_move_runs_undo_handlers_innermost_first` (main calls A calls B, both with UNDO handlers that `TPWrite`; stop inside B; `pp_to_main`; the exec log shows B's then A's handler output, then the Control record; fact 26, S12), `pp_move_rolls_back_a_future_input_event` (an `At` rule or auto-answer due 2 s into a WaitDI, stop 0.5 s into the wait, `pp_to_main`: the event's effect is gone, the signal reads its old value, no record has `t_us > now_us`, and the `At` rule is still scheduled), `pp_move_cancels_a_pending_delayed_set_and_ends_a_pulse` (S15), `pp_move_deletes_interrupt_connections` (S16: a CONNECTed ITimer does not fire after the PP move until CONNECT runs again), `step_never_stops_inside_a_trap` (S17), `stop_inside_a_trap_resumes_the_trap`, `blocked_waitdi_is_reevaluated_on_resume` (fact 27), `pp_move_removes_move_records_of_the_abandoned_chain_and_numbers_lines_without_gaps`, `motion_pointer_stays_on_the_last_move_during_a_wait` (S14), `motion_pointer_ignores_signal_and_wait_marks`, `override_replay_at_the_same_microsecond_is_byte_identical` (run A: advance in 16 667 µs chunks, set 50 % at whatever `now_us` the chunk lands on; run B: `advance_to_us(that now_us)`, set 50 %, run to end; canonical texts equal), `override_change_inside_a_flushed_chain_waits_for_the_next_plan` (S1 caveat: a 5-move zoned chain flushed before the change keeps its durations), `report_overrides_list_each_change`, `resumed_run_after_stop_mid_wait_matches_uninterrupted` (WaitTime). Each must be able to fail: assert concrete values (record counts, `t_us`, joint values), not only "no error".
- Docs: decisions.md (S1-S17 as A-numbers, once per assumption), CHANGELOG.
- Depends on: M4-c3, M4-a2, M4-b1 (D2: the last `exec.rs` package before it). Wave: W11. About 1 300-1 500 new lines including tests; if it grows past that, move the watch and cycle-forever services with their tests into M4-c5 (they need no `exec.rs` change).

### M4-c5 - `VirtualController`, host and engine commands (L, builds the app)
- `virtual-controller`: `controller.rs` (`ProgramBuilder`, `BuiltProgram` with `options` and `source_hash`, re-export of `SourceMap`, `Pace`, `VirtualController` implementing `RobotController` including `signals()`); `virtual-controller/Cargo.toml` gains `controller-api` (path dependency; with the fallback, nothing).
- App: `controller_host.rs` (`HostCore`, `ControllerHost`, `ControllerHandle`, `Hosted`), `api/controlcmds.rs` with the table's commands and kinds, `vcbuild.rs` (station via `program::station_run_options` + the station source; backup via `CellBuild` + `TaskImage`), `program::station_run_options` used by `run_source`, `AppAutomation::simulate_with` for `simulate speed=`, `AppAutomation::last_exec_log_text`, the `controller` handle field on `AppAutomation` (`None` on copies), per-move override in `imported.rs` insights; `Probe::ExecutionLog` unchanged.
- Tests in `virtual-controller` (`tests/controller.rs`): `start_without_load_is_not_loaded`, `start_with_motors_off_is_invalid_state`, `step_back_is_unsupported`, `virtual_controller_runs_through_the_trait_object_alone` (a `Box<dyn RobotController + Send>` with a test builder returning a hand-built module: load, start, `update` at `Pace::Max` until stopped, `signals()` and the `Signal` events equal the `io_trace` of `execute` for the same module and options; D21), `pace_manual_advances_only_on_request`.
- Tests in the app (`crates/openstation-app/tests/controller_services.rs`): `sc_m4_20_step_pause_and_pointers_on_the_virtual_controller`, `sc_m4_21_host_run_log_equals_headless_log` (`HostCore::pump` fed scripted durations 7 / 16.667 / 33.333 ms and one 250 ms stall, versus `controller.start` + `controller.wait` at `Pace::Max`; canonical text equal; `controller.execlog hash=true` equal for two runs), `controller_commands_refuse_without_a_program`, `controller_wait_is_refused_with_a_window`, `controller_commands_refused_on_a_trial_copy`, `controller_specs_have_their_kind` (or, before D15's field, `controller_commands_are_not_reading`), `host_options_equal_simulate_options` (D20), `simulate_honours_speed_for_station_runs` (cycle time at `speed=50` longer than at 100 for the demo station; `SimulationReport.log` move count unchanged), `the_backup_window_and_the_station_window_use_the_same_controller_calls`, `report_log_and_probe_are_unchanged` (the old assertions at `tests/e2e_scenarios.rs:285-292` still hold after a run through `controller.*`).
- Test fixture: a synthetic backup written by the test (follow `openstation_app::imported::write_sample_backup`, used at `tests/e2e_scenarios.rs:931-934`) whose program module declares `VAR num nCount := 0;`, a `main` that calls `PathA` and `PathB` (each three zoned `MoveL` with `z10` then one `fine`), increments `nCount` after each call, `SetDO` on a signal the synthetic EIO declares, and `WaitTime 0.5;`. Nothing from private files. The station half of `the_backup_window_and_the_station_window_use_the_same_controller_calls` uses the existing demo station (`--sample-cell` path) and checks only load / start / stop / state / execlog.
- E2E scenario `e2e/scenarios/SC-M4-20-controller-services.md` (the number is reserved for M4-c in `docs/plan/northstar.md`):
  ```
  SCENARIO SC-M4-20: Step, stop and the program pointer on the virtual controller
    GIVEN  a synthetic backup whose main calls PathA and PathB (three zoned MoveL and
           one fine MoveL each), adds 1 to the module VAR nCount after each call,
           sets a digital output and waits 0.5 s
    WHEN   controller.load; controller.start step=into (1st: PP on main's first
           line, the call PathA; 2nd: PP on PathA's first MoveL; 3rd: that MoveL ran,
           PP on PathA's second MoveL); controller.watch add=nCount;
           controller.start; controller.wait until=<a time inside PathB's chain>;
           controller.state; controller.speed pct=50; controller.start;
           controller.wait
    THEN   after each step the robot stands still (joints equal at two later
           states) and the PP line is the one named above; at the wait inside
           PathB the PP is on PathB's ENDPROC line (the fine MoveL flushed the
           whole chain, so the interpreter is past it) while the MP is on one of
           PathB's MoveL lines, and nCount reads 1; the run ends with nCount 2;
           the canonical log equals that of a headless run that sets 50 % at the
           same now_us; every Move record planned after the change lasts longer
           than in a 100 % run while the WaitTime record lasts 0.5 s in both; one
           Control record names the change
    TAGS:  M4 services step pointer override watch log
  ```
  and `SC-M4-21-headless-and-host-logs.md` (GIVEN the same synthetic backup and, separately, the demo station; WHEN each runs headless with `Pace::Max` and through `HostCore::pump` with the scripted irregular durations; THEN the canonical logs are byte-identical, their SHA-256 hashes equal, and the joints published at each pump equal `joints_at(trajectory, t(now))` of the finished run).
- Verify through the launcher (`openstation.cmd smoke`, `doctor`).
- Docs: decisions.md (a decisions entry for the `controller.*` names and kinds shared with M6), roadmap feature table rows for SC-M4-20/21, progress, CHANGELOG.
- Depends on: M4-c4, M4-c1 (or its fallback), M4-a3 (the I/O setup in `ExecOptions`; `ui/controller.rs` and `program.rs` are serial files, F11, F20). Wave: W13, lane A1. About 1 300-1 500 new lines including tests.

### M4-c6 - Controller tab, Code tab markers, watch card (M, builds the app)
- Rework `ui/controller.rs` and the ribbon's Controller group onto the host and the `controller.*` commands; PP/MP markers, "PP to cursor" and "Watch" in `ui/code.rs`; the live run feeding `HostView` joints to the robot in `ui.rs`; finished live runs installed in the Simulations manager; the Execution log card (Copy / Export through `controller.execlog.export` / hash); i18n strings.
- Tests with `ui::testkit::Headless` (M2-a5): `controller_tab_buttons_run_engine_commands` (each button issues its command and the tab shows the resulting `ControllerState`), `code_tab_shows_pp_and_mp_markers` (after a step, the marker rows equal the state's pointer lines), `watch_card_refreshes_live_values`, `pp_to_cursor_refused_when_the_code_tab_text_changed`. The glyph test covers the new strings.
- Screenshot of the Controller tab during a live run via the existing `--demo-menu` mechanism (local, development PC).
- Docs: USER_GUIDE (Controller tab, Code tab markers, the difference between speed override, pace and playback rate), roadmap, progress, the M4 milestone status line, CHANGELOG.
- Depends on: M4-c5, M2-a5 (headless harness). Wave: W13, lane A1 after M4-c5 (one structural `ui.rs` package per wave, F5). M4-e1 builds on it (the north-star through the window and the signal panel).

### M4-c7 - a deep recursion of functions ends with its error in every build (S, small crates only; added by the lead 2026-12-24)
- **What M4-c2 found** (decisions.md, round 5, "Found, not changed"): the call depth limit is 128, and each function call inside an expression nests the interpreter once on the Rust stack. `FUNC num Deeper(num k) RETURN Deeper(k + 1);` takes about 340 KiB of stack for the whole depth in an optimized build and about 2.2 MiB in a debug build (Windows x86-64). The optimized application has room; a debug build on a 2 MiB thread, or any build on a smaller stack, ends the process instead of reporting "call depth exceeded 128". Procedures that call themselves use the machine's own stack and are not affected. A run must never end the process (Definition of Done: no panic on a path a user can trigger).
- **The job:** the full depth of 128 nested function calls ends with the error message it has today, in a debug and in an optimized build, on a thread whose stack is 512 KiB; a recursion of depth 100 that returns computes its result there.
- **Approach, in order of preference; measure before choosing and say in the notes what was tried:**
  1. Continue a deep nest on a stack of its own: when the nesting of function calls inside expressions passes a set depth, the rest of that evaluation runs on a scoped thread (`std::thread::Builder::stack_size` with `spawn_scoped`) whose stack holds the full depth in a debug build, and its result or error comes back to the caller. The limit, the messages, the order of every effect and every number of every run stay as they are; a nest that stays shallow never starts a thread. Measure the stack per level in both builds on this PC, size the stack with a margin of two, and state the figures.
  2. If borrowing the engine across the scoped thread cannot be made to work without changing the machine's public shape: run expressions without recursion for function calls only (the call is pushed on the machine's stack as a procedure call is). This is a larger change; ask the lead before starting it.
  3. Not acceptable without asking: a lower limit for nested functions (it changes what programs run).
- **Must not change:** any report of any run. Proof: the virtual controller's golden files pass in the exact hold on the development PC (lead note L28), and no golden file changes.
- **Tests:** `deep_function_recursion_ends_with_an_error` and its relatives run on a thread with a 512 KiB stack in both build kinds (`cargo test` and `cargo test --release`) instead of the 16 MiB thread they use today; a returning recursion of depth 100; a recursion that fails at depth 128 inside an error handler; the speed of a shallow function call is unchanged (the `exec_timing` example's lines for `function-with-motion` before and after).
- **Files:** `crates/virtual-controller/src/exec.rs` (or the module that evaluates function calls), `src/machine.rs`, `tests/machine.rs`.
- **Depends on:** M4-c3. Serial with every other package that edits `exec.rs` (D2): it runs after M4-a2b and M4-b1b and before or after M4-c4, never beside them.

## Risks and what stays [UNVERIFIED]

- Regression in the interpreter refactor: mitigated by golden fixtures captured before the change and the chunking tests; any golden difference blocks the merge.
- Speed: an `Arc` clone per routine call and per-instruction gating checks; measured in M4-c2, budget 5 %.
- Memory of `Exec` records on very long backup runs: capped and measured.
- `exec.rs` is the critical path (F1): eleven packages land on it in the D2 order. M4-a2 and M4-b1 depend on the machine's shape; any change to `Activation`, `OnReturn` or the event-pump rule after M4-c2 must be repeated in `docs/plan/m4-signals-interrupts.md`.
- PP-move rollback against M4-a2's I/O state and M4-b1's interrupt table (S15, S16) is new design on top of their code; its tests assert concrete event lists.
- [UNVERIFIED] until a real or RobotStudio controller is available: S1 (override on an ongoing move), S2 (accelerations, waits), S3 (VARs on PP to main), S5 (zones in step mode), S6 (PP after end and after an error), S7 (manual reduced details), S8 (RWS line/column base), S11 (instant stop), S12 (UNDO order), S13 (signals across PP moves), S14 (MP between motions), S15 (pending I/O on a PP move), S16 (interrupts on a PP move, until the IDelete page is read), S17 (steps and traps). The RWS `pcp` sample's field names are inconsistent between the two pointers (fact 5); M6-b settles them.
- Cross-brief: `docs/plan/m6-rws.md` and `docs/plan/northstar.md` consume this brief's command names (`controller.execlog hash=true`, `controller.wait until=<time>`), `HostView::finished` and the trait. Any rename here must be repeated there.
- The RWS mapping in the trait follows the documented endpoints (facts 1-10) but is not exercised until M6-b's mock.
- Byte-identical logs across operating systems (platform `libm`): checked by CI on Windows, Linux and macOS; a difference is reported to the user, not hidden (see "Checks and CI").
- The operating-manual facts come from a third-party-hosted copy of the official PDF (the ABB library download needs a sign-in).

## Questions for the user

1. **New crate `controller-api` for the controller trait (D1, pending)?** Recommendation: yes. It keeps the offline engine away from the network crate and the RWS client away from the interpreter, lets M6-b test the trait mapping inside `controller-comms`, mirrors `automation-api` and adds no external dependency. Fallback: the trait in `virtual-controller::services` and the RWS adapter in the app (section 3). Blocking for M4-c1; M4-c2 and M4-c3 do not need it.
2. **Manual mode = 250 mm/s TCP cap instead of "at most 25 %"?** The ABB manual names manual reduced speed "max. 250 mm/s" (fact 20); today's 25 % rule is an OpenStation stand-in. Recommendation: switch to the 250 mm/s cap and add "Manual 100 %" as a third mode. (Part of the critic's merged question Q25.)
3. **PP to main keeps module variables (S3)?** The kernel manual names module load as the re-initialization point; Simulate would stay "fresh every run", and Controller > Restart would re-initialize. Recommendation: yes, until a RobotStudio VC check says otherwise. (Q25.)
4. **What should "1 kHz internal step" (M4 scope) require?** The first pass's 1 ms polling grid is withdrawn (it contradicts the manuals: WaitDI/WaitDO are "not polled", fact 27). Recommendation: exact event-driven virtual time published at 1 µs resolution, joints available at any instant, and a headless run that computes at least as fast as real time (measured and reported), logged as an assumption; do not change the 20 ms trajectory sampling (1 ms sampling costs about 20 times the trajectory memory). (Q25.)

## Reconciliation notes

- D1 / C2: the trait is written for `controller-api` (pending the user's OK); the fallback (trait in `virtual-controller::services`, RWS adapter and `controller_trait_maps` in the app, mock-backed test in the app) is one paragraph in section 3 and in M4-c1.
- D2 / C1 / F1: the `exec.rs` order is fixed; the old "whichever lands second" reconciliation and Question 3 are replaced by "Order of the exec.rs work" and the "Contract for M4-a2 and M4-b1" (waits as `Blocked` activation states, motion as a block, TRAPs as pushed frames with `OnReturn::Trap`); M4-c2 depends on M3-c6 and M4-a1, M4-c4 on M4-a2 and M4-b1.
- D3: the machine keeps RAPID names out of `machine.rs`; I/O, waits and interrupts stay in M4-a's `io.rs`, `interrupts.rs`, `faults.rs`, `rapid_sys.rs`.
- D6 / C22: stated that M4-c adds no network or spawn site.
- D9: cross-target clippy added to the pre-push checks.
- D10: a later canonical-log `Probe` variant would go through the ADR-002 addendum process.
- D11 / S1: the log hash keeps using `backup::sha256` (no new copy) and moves to `codec` if that crate is approved.
- D15 / C23 / S17: every `controller.*` spec has a kind (Controller, Read or File) with an interim rule before the field exists; `controller.execlog export=` became the separate File command `controller.execlog.export`.
- D18 / S14: goldens use `OPENSTATION_BLESS=1` with a `compare_or_bless` helper that prints the first differing line.
- D19: stated that M4-c takes no `.ostation` version.
- D20 / C25: one options builder `program::station_run_options` in M4-c5, replaced by M4-d1's `run_station` / `station_source`; `BuiltProgram` carries the run options; test `host_options_equal_simulate_options`.
- D21: the trait gains `signals()`, `SignalState` and `Capabilities::read_signals`; test `virtual_controller_runs_through_the_trait_object_alone`.
- D24: fact 18's note says VelSet is not modelled.
- D26: M4-c2's goldens are captured after M3-c6's fly-by on joint moves.
- D28 / C17 / C18 / C19: command ownership stated (`controller.*` and `controller.execlog` here, `controller.log` M6, `playback.*` M2-a8, `sim.stop`/`sim.expect`); no `vc.*` names.
- U8: `controller.load` notes M6-c2's `package=` for the M7-a7 transfer layout.
- F4: one `controller` handle field on `AppAutomation`, `None` on trial copies, with a refusal test.
- F5 / F9 / F11 / F20: the window work moved to the new package M4-c6, so one structural `ui.rs` package runs per wave and the serial app files are named.
- F7 / F22: registry and manifest files named as append-only or merged one at a time.
- S12: M4-c6's window tests use M2-a5's `ui::testkit::Headless`.
- Package sizes: M4-c5 (host, commands, VirtualController) and M4-c6 (window) split from the old M4-c5; `VirtualController` moved from M4-c4 to M4-c5 so M4-c4 stays the `exec.rs`-serial services package.
- New assumptions S15 (pending I/O on a PP move), S16 (interrupts on a PP move) and S17 (steps and traps), needed because M4-c4 now lands after M4-a2 and M4-b1.
- N1 / N3: CI section added (which tests run on Windows, Linux and macOS); "until CI exists" wording removed; no private paths or details were present.
