# The two north-star demos as files, and their tests across M4-M7 - brief

**Packages:** M4-d (M4-d1a, M4-d1b, M4-d2, M4-d3), M4-e (M4-e1, M4-e2) (owned here); inputs to M5-c2, M6-c2, M7-a6 (owned by `m5-visual.md`, `m6-rws.md`, `m7-backup.md`) - **Closes:** M4: "The north-star demo ([../north-star.md](../north-star.md)) runs headless in CI, asserting final joint state, complete I/O trace, and cycle time within tolerance." (the headless tests run in the CI matrix on Windows, Linux and macOS; the box is ticked when a CI run's output is quoted), "The identical scenario runs through the UI with the viewport animating the robot in real time and the speed override working.", "Execution log from headless and UI runs is identical." This brief does NOT close the M5 box ("The north-star demo's program ... can be built entirely visually and is AST-equivalent to its hand-written original."), M6 acceptance 1 or M7 acceptance 1: those are closed by the owning briefs' packages (SC-M5-08/09, SC-M6-03, SC-M7-19), which consume the files this brief creates (section 9). - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 11 facts confirmed, 3 corrected, 0 moved to unverified. Also corrected: 6 code references, scenario ids that collided with other briefs (SC-M5-03/04, SC-M6-03, SC-M7-19), the TCP-on-rim check (the VC's `tcp_trace` is the planner's polyline, not FK), run determinism (every station run starts from the robot's current joints and leaves the robot at the end), `simulate` failing before it could write files, and the M5/M6 later forms, which contradicted the owning briefs. Assumption N6 (Code to Station on the drafts) is now a verified fact (Fact 14).

**Reconciled with the plan 2026-12-23:** `run_station`/`station_source` are now the single station-run entry point that M4-c5's `simulate_with` and `vcbuild.rs` call (D20), command and scenario names follow their owners (`io.signal.add`, `controller.execlog hash=true`, SC-M2-21, SC-M7-19's test name), the M6 form follows D21 (mock backed by a `RobotController` with the virtual controller behind it), goldens are captured after fly-by on joint moves (D26), the `.ostation` version is taken at integration (D19), M4-d1 is split in two, and CI now runs the headless checks on three systems.

**Golden files across machines (2026-12-24; lead note L28, decisions.md "Golden files across machines"):** the first CI run of the virtual controller's golden files failed on Linux and on GitHub's Windows runner. A run's numbers depend on the platform's C library in their last bits, and in one run in the seventh digit of a cycle time (0.27 microseconds, enough to move a time of the canonical log by one microsecond). N10's last sentence asked for a decision in that case; it is taken: no golden file per system, a stated tolerance off the machine that wrote the files, and the user has been told. Where this brief and the text below disagree, this paragraph stands:
1. `golden/run.log` and `golden/report.json` are compared byte for byte only on the machine that wrote them, in a debug build. The record that decides it is the one the virtual controller's golden files use (`crates/virtual-controller/tests/golden/machine.txt`, a fingerprint of the floating-point library). On every other machine, in CI and in an optimized build, the log is compared record by record: kind, routine, place and text must agree (a number the engine rounded for a reader as the close hold of `crates/virtual-controller/tests/common/golden.rs` treats it), a record's time may differ by 2 ms plus 0.1 %, and the report's numbers by 0.002 plus 0.1 % of their size.
2. A check that compares two runs made in one test run stays exact on every system: two runs after fresh opens, headless against the window, the separate process on the same machine, backup and restore (M7-a6's hash A == B == C).
3. `expected.json` holds no hash of a log and no number with all its digits to be met exactly. Where section 9 says "the golden hash matches", it means the hash of a run of the same test run. `final_joints_rad` against the golden report is within 1e-9 rad off the writing machine; the pose and configuration check of section 5 (0.001 mm, 0.001 deg) is unchanged and holds everywhere.
4. Check 7 (a pierce target equals its CAD centre bit for bit) stays exact: every coordinate is a whole number of millimetres and no C library function is involved; if CI shows otherwise, the brief's statement is wrong and is corrected, not the check widened silently.
5. The shared part of the golden helper (the machine fingerprint, which hold applies, the comparison of text with numbers) moves to where the app's tests reach it as well: a module of `fuzzkit`, the workspace's test-support crate, used by `virtual-controller` and the app as a test-only dependency (lead note L20). M4-d1b makes that move as its first step, with every test of the virtual controller's golden files unchanged in what it checks, and adds the record-by-record comparison of a canonical log to it.

Read with: `docs/north-star.md`, `docs/plan/m4-services.md` (M4-c: machine, canonical execution log, `ControllerHost`, `controller.*` commands, `simulate speed=`, `simulate_with`, `vcbuild.rs`), `docs/plan/m4-signals-interrupts.md` (M4-a/M4-b: `io` model, `io.signal.add` / `io.react` rules, `ERR_*` table, interrupts), `docs/plan/m2-robots.md` (M2-d: IRB 1200 models, ids `irb1200-7-0.7` / `irb1200-5-0.9`, `station.new robot=`), `docs/plan/m2-display-snap.md` (M2-a4: `station.new robotware=`), `docs/plan/m5-visual.md` (M5-c2, SC-M5-08/09), `docs/plan/m6-rws.md` (M6-c2, SC-M6-03), `docs/plan/m7-backup.md` (M7-a6, SC-M7-19). This brief builds on their designs and names; where they change, follow them and adjust here.

## What exists

- **North-star text**: `docs/north-star.md:8-65`. Scenario 2 fixes names `wobjTable`, `tTorch`, `doTorchOn`, `diArcOk`, plate 300 x 200 x 10 with four D30 holes, IRB 4600-40/2.55, RobotWare 6.10, `rapid_check --robotware 6.10.01` clean.
- **Plate**: `crates/station-model/src/step/sample.rs:45-61` `plasma_plate()` holes at (60,55), (150,50), (240,55), (150,150), D30, thickness 10, plate corner at the local origin, top face z = 10. `e2e/samples/plasma-plate.step` is kept equal to `plate_step(&plasma_plate())` by `crates/station-model/src/step/mod.rs:1642` (`OPENSTATION_BLESS=1` rewrites). The STEP import keeps 8 exact circles (top and bottom rims; `e2e_scenarios.rs:88`). `.ostation` saves a mesh's circles exactly (`archive.rs:174-186`, read back `archive.rs:535-543`, exact f64 via `jsonio`).
- **Bit-exact snap precedent**: `tests/e2e_scenarios.rs:73-132` SC-M2-03 clicks beside each hole through the camera with `SnapMode::CircleCentre` and asserts `assert_eq!(p.translation_mm, centre)`.
- **Demo station**: `state.rs:249-339` `AppState::demo()` (IRB 4600 at origin, table, plate, `wobj_plate`, 4 targets, one path). `state.rs:407-424` `add_demo_step_plate()` at `DEMO_STEP_PLATE_AT = (1450, 100, 720)` (`state.rs:37`). Neither is a north-star station; there is no file for either demo.
- **New station**: `modeling.rs:188-231` `AppState::new_station(&NewStation)` (IRB 4600 only today, `RobotChoice::Irb4600_40_255`; optional table; default tool; one empty `Path_10`), engine command `station.new name= table=` (`api/commands.rs:108-116`). Engine commands that already exist for building a demo: `import path=` (`:136`), `place ... at= r= frame=` (`:179`), `rapid.write text=` (`:1086`; for a station it calls `sync_from_code`, `api/inspect.rs:645-666`), `save path=` (`:125`), `program.check` (`:719`), `simulate entry=` (`:726`). Planned by other packages that land before M4-d: `station.new robot=<id>` (M2-d3, SC-M2-21), `station.new robotware=` and `station.robotware version=` (M2-a4).
- **Sample cell** (`--sample-cell`): `imported.rs:4221-4320` `write_sample_backup`, a synthetic backup with `tTorch`, `wTable`, `doTorch`, `diArcOk`; not the north-star program (no `\MaxTime`, no handler).
- **Station program**: generated from paths (`program.rs:694-836` `generate_source`; declaration order: tool, own speeddata, work objects, robtargets in first-use order with a MoveC circle point before its destination, `main`, one PROC per path); hand-edited code lives in `state.rapid: Option<RapidCode>` (`workflow.rs:27-39`: `text`, `synced_from`, `station_from`), saved as `.ostation` `rapid` (`archive.rs:208-225`, `:712-721`). The main Simulate, the hook's `simulate` and the `simulate` command always run the *generated* source (`ui.rs:1372-1458`, `hook.rs:387-438`, `program.rs:1210-1217`); only the RAPID tab's own run button runs `rapid.text` (`ui.rs:1336-1368`). Code to Station (`codesync.rs:1-33`, `sync_from_code` `:142-188`) takes work objects, robtargets, the tool and parameterless PROCs' moves from the code, maps the code's own speeddata to the nearest predefined one in the paths, and keeps the code text as written; I/O, waits, calls of non-path routines, IF/loops "stay in the code". What it does with the two drafts is Fact 14.
- **Runs**: `program.rs:1175-1202` `run_source` builds `ExecOptions` with defaults: speed override 1.0, `simulated_input_s: None` (an unmet `WaitDI` is fatal, `exec.rs:815-826`). Backup runs answer waits after `DEFAULT_RESPONSE_S = 0.5` (`imported.rs:51`, used at `:1313` and `:3042`) and take the Run tab's override (`ui/cell.rs:4280`).
- **Planned station-run paths of M4-c5** (`m4-services.md` "Engine commands" notes and M4-c5): an inherent `AppAutomation::simulate_with(&mut self, request: &SimulationRequest, speed_pct: u8) -> automation_api::Result<SimulationReport>` that the trait's `simulate` calls with 100; one options builder `program::station_run_options(state: &AppState, entry: &str, speed_pct: u8, controls: &RunControls) -> ExecOptions` used by `run_source`, `simulate_with` and `vcbuild::station_program`; and `vcbuild.rs`, whose station builder uses `program::generate_source` + `program::build_source` for the controller host. M4-c5's test `host_options_equal_simulate_options` pins that the host and `simulate_with` use the same options. M4-c5 lands before M4-d; M4-d1a replaces `station_run_options` with `run_station`/`station_source` and re-points `simulate_with` and `vcbuild.rs` at them (D20, section 3). M4-c6 (after M4-c5) reworks the Controller tab onto the host: Start = live run at real-time pace, speed slider 1-100 %, the robot drawn from `HostView::joints_rad`, finished live runs installed in the Simulations manager.
- **Start joints (matters for determinism)**: every station run starts from the robot's *current* joints (`program.rs:1148-1153`, `ui.rs:1398`), and the hook's `simulate` then drives the robot to the run's final joints (`hook.rs:419-422`; backups the same, `hook.rs:172-174`); window playback also moves the robot (`ui.rs:1489-1501`). So a second `simulate` in the same process starts somewhere else and produces a different log. The `.ostation` saves the robot's joints at save time.
- **TCP trace is the planner's polyline**: in a cartesian plan the sampled TCP is `nodes[k].pos.lerp(nodes[k+1].pos, g)` (`kine/src/path.rs:716`, pushed at `:754`), nodes every `ds = max(total/20000, 0.5)` mm (`path.rs:574`); the joints at a sample are IK of that point (`path.rs:730`). Joint moves trace `fk(joints) * tframe` (`exec.rs:1398-1403`). Each flushed plan includes its end sample (`path.rs:712`: `tau = min(j*dt, duration)`; `exec.rs:1264-1275` skips only the start sample), and a mark's `t_end` equals that sample's time bit for bit (`exec.rs:1282-1286`). (Line numbers are today's; the M3-c and M4-c packages that land first move them. Re-find them at implementation.)
- **`simulate` fails before it reports**: when the run ends with an error the hook returns `Err("the program failed: ...")` (`hook.rs:424-428`) and the command fails (`api/commands.rs:3026-3039`), so a script stops there (`main.rs` exits 1 at the first failing command).
- **Virtual controller today**: `exec.rs:1011-1042` external procedures are only `TPWrite` and `Stop`; `exec.rs:769` `\MaxTime` "is ignored (v1)"; `exec.rs:873-879` `CONNECT` noted, interrupts never fire; `exec.rs:599-605` RETRY guard 64; `exec.rs:1441-1445` every `Set`/`Reset` logs `Set <name> := v (t=...)`; `exec.rs:213-216` final line `program ended: cycle time X s`. `RunReport` (`exec.rs:166-186`) has `log`, `io_trace`, `cycle_time_s`, `final_joints`, `trajectory`, `tcp_trace` (base frame, mm, TCP of the move's tool), `marks` (t_start, t_end, span). M4-a1, M4-a2a/b, M4-b1a/b, M4-c2..c4 change all of this before M4-d lands (D2 order).
- **Hook**: `hook.rs:30-60` `AppAutomation { state, last_sim, .. }`; `report_out` (`hook.rs:116-135`) maps to `automation_api::SimulationReport`; `StationOp::SetSignal` is Unsupported (`hook.rs:350`); `Probe::ExecutionLog` returns `last_sim.report.log` (`hook.rs:522-529`). `automation-api/src/lib.rs:141-162` `SimulationRequest { entry, timeout_s }`, `SimulationReport { final_joints, io_trace, cycle_time_s, log }`.
- **CLI**: `main.rs:86-114` `--script <file>` / `--exec "<cmds>"` run engine commands headless on `AppAutomation::default()` (`main.rs:473-505`), exit 1 at the first failing command. `--serve`, `--mcp` exist. `simulate` command (`api/commands.rs:725-731`, `:3026-3039`) prints only "ran main: X s of robot time".
- **Window run**: computes the whole run in the background, then plays the trajectory at `play_rate` (`ui.rs:1417-1457`, `tick_playback` `ui.rs:1504-1525`). No window test harness exists today; M2-a5 adds `ui::testkit::Headless` (eframe's kittest constructors, S12) before M4-e. `OpenStationApp::new` needs an `eframe::CreationContext` (`ui.rs:477`). Window-level verification so far is `--smoke` / `--smoke-shot` / `--demo-*` flags (`main.rs:1-70`). `tests/mcp_station.rs:597` shows an integration test spawning `env!("CARGO_BIN_EXE_openstation-app")`.
- **CI** (`.github/workflows/ci.yml`): job `check` runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build` and `cargo test --workspace --locked` on `ubuntu-latest`, `windows-latest`, `macos-latest`; job `e2e-smoke` (SC-M0-01) runs `--smoke` on all three, on Linux under `xvfb-run` with software Vulkan (`mesa-vulkan-drivers`).
- **Hash**: `backup::sha256::hex_digest(&[u8]) -> String` (`crates/backup/src/sha256.rs:61`); there is no `backup::sha256(..)` function.
- **Golden helper**: none shared. The bless pattern is inline in `station-model/src/step/mod.rs:1638-1652` and `sat/mod.rs:1072-1090` (`OPENSTATION_BLESS` env var, the repository convention per D18). `northstar.rs` writes its own small `compare_or_bless(path, text)`.
- **Packages**: `backup::package::{create, verify, restore}` (`crates/backup/src/package.rs:124, 202, 229`); SC-M7-01 (`e2e_scenarios.rs:465-511`) already restores a demo-station package and compares logs. `controller-comms` is a skeleton (`crates/controller-comms/src/lib.rs`).
- **Scenario ids already claimed by other briefs**: SC-M4-02 (M4-a), SC-M4-03 (M4-b), SC-M4-20/21 (M4-c), SC-M2-21 (M2-d, D30); SC-M5-03..09 (`m5-visual.md`; its north-star scenarios are SC-M5-08 PlasmaCut and SC-M5-09 PickAndPlace); SC-M6-01..03 (`m6-rws.md`; SC-M6-03 is its north-star-on-mock scenario); SC-M7-19..22 (`m7-backup.md`; SC-M7-19 is its north-star backup round trip, test `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical`, D30). This brief uses only SC-M4-01, SC-M4-04, SC-M4-05. SC-M7 files go to 18 today.

## What is missing

- Both demos as files: station, RAPID module, I/O signals and scripted cell behaviour, expectations, golden outputs.
- A way for a station to run its RAPID code as written (the demos' programs contain handlers, I/O and non-path routines that the path model cannot hold before M5-a).
- One run function used by the hook, the window, the CLI and M4-c's host builder, so the logs can be identical (D20).
- `simulate` writing the log and a report to files; a command that checks a run against an expectations file (asserting "from the command line").
- The assertions themselves: final pose, ordered I/O trace, cycle-time bounds, log determinism, TCP on the hole edge, pierce = CAD centre bit for bit.
- The run through the window at real-time pace with speed override and live signals, testable without a human, with a byte comparison against headless.
- The later forms: visual build + AST comparison (M5), the north-star flow over RWS against the mock (M6), backup/wipe/restore/hash (M7) - designed in `m5-visual.md`, `m6-rws.md`, `m7-backup.md`; they need this brief's files.
- A defined start for compared runs (every run starts from the robot's current joints and `simulate` moves the robot to the end pose).
- `simulate` that still writes its files when the run fails (failure-injection variants).
- VC capabilities the demos need, delivered by other packages before M4-d in the plan's order: scripted reactions and `\MaxTime` timeouts with `ERR_WAIT_MAXTIME` (M4-a), interrupts and TRAPs (M4-b), handler/RETRY/interrupt lines in the log and a canonical log text (M4-c3), IRB 1200 (M2-d).

## Facts

Manual = *Technical reference manual - RAPID Instructions, Functions and Data types*, 3HAC050917-001 Revision AC (RobotWare 6.16.04), the public ABB PDF: https://search.abb.com/library/Download.aspx?DocumentID=3HAC050917-001&LanguageCode=en&DocumentPartId=&Action=Launch (also https://library.e.abb.com/public/c74d669abbda47debfa11262540152d6/3HAC050917%20TRM%20RAPID%20RW%206-en.pdf). PDF page = printed page. The second pass re-checked every quote below against the text extracted from that PDF (title page "Document ID: 3HAC050917-001 / Revision: AC"). Kernel = *Technical reference manual - RAPID kernel*, 3HAC050946-001 Revision L, https://library.e.abb.com/public/c2f5be6d8f0a47819674789441dd4e8c/3HAC050946%20TRM%20RAPID%20Kernel%20RW%206-en.pdf.

1. WaitDI syntax and timeout - Manual p. 1036-1037 - "WaitDI Signal Value [\MaxTime] [\TimeFlag] ..."; "[\MaxTime] ... If this time runs out before the condition is met and the TimeFlag argument or ErrorNumber argument is not used then the error handler can be called with the error code ERR_WAIT_MAXTIME. If there is no error handler then the execution will be stopped." Syntax block: "WaitDI [ Signal ':=' ] <variable (VAR) of signaldi>',' [ Value ':=' ] <expression (IN) of dionum> ['\'MaxTime' :='<expression (IN) of num>]".
2. ERR_WAIT_MAXTIME has a name, no number in the manual - Manual p. 1672 (§3.27 errnum) - "Time-out when executing a WaitDI, WaitDO, WaitAI, WaitAO, WaitGI, WaitGO, WaitUntil, WaitSensor or WaitWObj instruction. ERR_WAIT_MAXTIME". The log must print the name.
3. Optional wait arguments that RobotWare 6.10 lacks - repository `crates/rapid-core/src/target.rs:1090-1107` (from Manual revision table p. 24): `\ErrorNumber` of WaitUntil and `\TimeOutSignal`, `\TimeOutGOSignal`, `\TimeOutGOValue` of the Wait* instructions arrived in 6.14. The demos use only `\MaxTime`.
4. RETRY - Manual p. 624 - "The RETRY instruction is used to resume program execution after an error starting with (re-executing) the instruction that caused the error."; "If the maximum number of retries (4 retries) is exceeded then the program execution stops with an error message. The maximum number of retries can be configured in System Parameters (type General RAPID)."; "If the error was created using a RAISE instruction then program execution cannot be restarted with a RETRY instruction." Kernel (p. 98 area, retry section) agrees: "the maximum number of retries is determined by the parameter No Of Retry. To make more than 4 retries, you must configure this parameter."
5. Code-less RAISE and the system error handler - Manual p. 581 (RAISE): "If the instruction is present in a routine's error handler then the error is propagated to the error handler of the calling routine. In this case the error number does not have to be specified." Kernel p. 98 (§7.1, "System error handler"): "If an error occurs in a routine that does not contain an error handler or reaching the end of the error handler (ENDFUNC, ENDPROC, or ENDTRAP), the system error handler is called. The system error handler just reports the error and stops the execution."; "If the top of the call chain (the entry routine of the task) is reached without any error handler found or if reaching the end of any error handler within the call chain, the system error handler is called." So in arc-fails, TorchOn's `RAISE` reaches `Hole3` and `main` (no handlers) and the run stops with ERR_WAIT_MAXTIME. Also logged in `docs/decisions.md` 883-893.
6. ISignalDI - Manual pp. 322-324 - syntax "ISignalDI [ '\' Single ] | [ '\' SingleSafe ] ',' [ Signal ':=' ] < variable (VAR) of signaldi > ',' [ TriggValue' :=' ] < expression (IN) of dionum > ',' [ Interrupt' :=' ] < variable (VAR) of intnum > ';'"; "The signal is edge-triggered upon changeover to 0 or 1."; "When the signal assumes the specified value a call is made to the corresponding trap routine. When this has been executed, program execution continues from where the interrupt occurred."; "If the signal changes to the specified value before the interrupt is ordered no interrupt occurs."; "The same variable for interrupt identity cannot be used more than once without first deleting it."
7. CONNECT - Manual pp. 163-164 (section starts p. 163; the syntax block is on p. 164) - "CONNECT <connect target> WITH <trap>';'"; p. 164: "When an interrupt has been connected to a trap routine, it cannot be reconnected or transferred to another routine; it must first be deleted using the instruction IDelete." IDelete - Manual p. 255 - "IDelete [ Interrupt ':=' ] < variable (VAR) of intnum > ';'".
8. TPWrite - Manual pp. 884-885 - "TPWrite String [\Num] | [\Bool] | [\Pos] | [\Orient] | [\Dnum]"; example `TPWrite "No of produced parts="\Num:=reg1;` "If, for example, reg1 holds the value 5 then the text No of produced parts=5 is written". The VC inserts a space today (`exec.rs:1023-1027`); M4-a1 fixes it (`m4-signals-interrupts.md` Fact 30).
9. Every instruction the drafts use is in the RW6 catalog, "RobotWare Base": `crates/rapid-core/src/target/rw6_catalog.rs` rows connect p.163, idelete p.255, isignaldi p.322, movec p.406, movej p.438, movel p.462, raise p.580, reset p.613, retry p.624, set p.694, tpwrite p.884, waitdi p.1036, waittime p.1080; data types errnum p.1665, intnum p.1687, tooldata p.1788, wobjdata p.1814, robtarget p.1746, speeddata p.1763. (The first pass omitted RAISE and errnum.)
10. MoveC - Manual p. 409: "The TCP of the tool is moved circularly at a constant programmed velocity."; p. 411: "If the system parameter Restrict placing of circle points is set to Yes, then the following additional limitations are active: - The angle of the circular path (θ in the picture above) may not be larger than 240°. - The circle point must be in the middle part of the circular path (α must be 25-75% of θ ...)". OpenStation executes such moves with a warning (`exec.rs:1311-1323`; `docs/decisions.md` 1041-1060). The drafts put each circle point at 50 % of a 180 deg arc, so no warning.
11. IRB 1200 - ABB data sheet 9AKK106103A6066, https://library.e.abb.com/public/a2343909f52f463794af0380c8525df7/IRB1200%20datasheet_220308.pdf (re-opened by the second pass): specification table rows "IRB 1200-7/0.7 0.7 7 0.3" and "IRB 1200-5/0.9 0.9 5 0.3" (Reach (m), Payload (kg), Armload (kg)); "Working range, IRB 1200 7/0.7" drawing with 703 / 703 / 1304 / 202, "Working range, IRB 1200 5/0.9" with 901 / 901 / 1642 / 342; "Controller OmniCore C30, C90XT, IRC5 Compact /IRC5 Single Cabinet". Kinematic data comes from M2-d (`m2-robots.md` Facts 2-4 and its model table: `irb1200-7-0.7`, shoulder height 399.1 mm, from PS 3HAC046982-001).
12. Both drafts below check clean for RobotWare 6.10.01 on the backup build path - verified by the first pass and **re-run by the second pass** with the same copied debug exe (built 2026-12-21; no cargo run): each draft in a synthetic backup folder (`backinfo.txt` "RobotWare Version: 6.10.01.00", `EIO.cfg` with the draft's signals), `--exec "open path=<folder>; program.check"` printed `builds (0 notes)` for both.
13. The PlasmaCut-01 draft runs on today's engine (backup path, A30 answers after 0.5 s): `simulate entry=main` printed `ran main: 18.4 s of robot time` (re-run by the second pass: same output); `autoconf path=Hole1` and `autoconf path=Hole4` printed `0 targets in another configuration, 0 suggested` (second pass; the first pass ran N = 1..4 and, with `[0,0,0,0]`, saw `pH1: arrives in [-1, 0, 1, 0]` ... `pH4: arrives in [0, 0, 2, 0]`). The PickAndPlace-01 draft fails today: `the program failed: procedure 'isignaldi' is not available in the virtual controller yet` (re-run: same; on an IRB 4600, the only model a backup gets today).
14. Code to Station on both drafts (station path; second pass, same exe, `--script` with `station.new name=nscheck table=false`, `rapid.write text="<module on one line, comments dropped, quotes doubled>"`, `program.check`, `overview`): PlasmaCut01 gave "Station taken from the code: 6 path(s), 24 move(s); targets 24 added, 0 changed; work objects 1 added, 0 moved. Robot tool: tTorch. Paths no longer in the code were removed: Path_10. 1 note(s) on what stays in the code only"; paths `Hole1..Hole4` "6 moves, 222 mm, called from main, targets in wobjTable, calls 2 path(s)" and `TorchOn`, `TorchOff` with "0 moves"; `wobjTable at (1200.0, -400.0, 700.0)`; `pH1 at (1510.0, -45.0, 710.0)` (world). PickPlace01 gave "3 path(s), 6 move(s); targets 4 added ... work objects 2 added ... Robot tool: tGripper ... 3 note(s)", `WaitForPart` a 0-move path, `Pick` "calls 1 path(s)". `program.check` then printed `builds (0 notes)` for both - but on the station path that builds the *generated* program (empty `TorchOn`, no I/O, no CONNECT), which is exactly why a station needs to run its code as written (section 2). Hence `rapid.write` is a working builder step today, and the former assumption N6 is settled: parameterless procedures without moves become empty paths that the hole paths call; nothing fails.

## Assumptions / unverified

- **N1 - cell behaviour is invented.** Arc response 0.3 s, arc-off 0.05 s, feeder 1.5 s, gripper/part timings: simulation conventions (A30 family), not any cell's timing. Stated in `e2e/northstar/README.md` and in the scenario files.
- **N2 - tool data values are invented**; only the `tooldata` structure is from §3.87 (`docs/decisions.md` 870). Mass/CoG are plausible, not measured.
- **N3 - no kerf compensation.** The torch cuts on the CAD edge so the north-star check "TCP on the hole edge" is literal. Real plasma programs offset by half the kerf; out of scope.
- **N4 - PickAndPlace-01 reach on the IRB 1200** is not verified until M2-d lands; the layout keeps every target within 500 mm of axis 1 and below the shoulder height so both variants (Fact 11) should reach. The M4-d3 test runs `reach.check` first and fails with its report if not.
- **N5 - cycle-time tolerance of 2 %** is a project choice (below), not an ABB figure.
- **N6 - (settled, see Fact 14.)** `TorchOn`/`TorchOff`/`WaitForPart` become 0-move paths called from the hole/pick paths. Keep that behaviour (no codesync change); the builder test asserts the report numbers of Fact 14 (6 paths / 24 moves / 24 targets / 1 work object; 3 / 6 / 4 / 2). If M5-a2 changes Code to Station, update the numbers with it.
- **N7 - override mid-run semantics** follow M4-c's S1 (applies to motions planned after the change). Unverified on a controller.
- **N8 - real-time pacing tolerance** (virtual time within 2 % + 0.1 s of wall time over a live run) is a project choice; frame timing on a loaded PC, or on a CI runner with software rendering, can exceed it, so the window check is a launcher step, not a cargo test, and its pacing gate applies on the development PC only (section 7, L2).
- **N9 - which IRB 1200 variant.** Draft uses `irb1200-7-0.7` (M2-d id). Question 1.
- **N10 - Station-file bytes across platforms.** The `.ostation` stores the plate's tessellated mesh (`archive.rs:170-188`, f32 positions from f64 trigonometry). Rust's `sin`/`cos` call the platform's maths library, so mesh coordinates may differ in the last bit on macOS/Linux and the byte-equal bless test could fail there although nothing is wrong. The development PC runs Windows only; the CI matrix (Linux, macOS) settles it on its first run. Mitigation in WP M4-d1b: the test compares bytes; on a mismatch it re-compares with every number under `meshes[*].positions` allowed to differ by 1e-4 mm and reports "mesh rounding differs on this platform" as a pass with a printed note. Everything else (circles, poses, targets, code, io) stays byte-exact. The golden logs and reports do not depend on the mesh (they are computed from targets, the robot model and the circles), but a platform `sin`/`cos` difference inside IK could still change the last bit of a joint; if CI shows it, the decision (per-platform goldens or a documented tolerance for `final_joints_rad` only) goes to the user, never a silent widening. (CI showed it on 2026-12-24 for the virtual controller's golden files; the decision is the paragraph "Golden files across machines" at the top of this brief.)

## Approach

### 1. The demos are files under `e2e/northstar/`, built by code, kept equal by a bless test

```
e2e/northstar/README.md                      synthetic-data statement, how to run, how to bless
e2e/northstar/plasmacut-01/PlasmaCut01.mod   the hand-written program (authoritative)
e2e/northstar/plasmacut-01/station.ostation  written by samples::plasmacut_01(); bless-checked
e2e/northstar/plasmacut-01/bare.ostation     written by samples::plasmacut_01_bare() (no code/tool/wobj; M5-c2's start); bless-checked
e2e/northstar/plasmacut-01/expected.json     hand-written assertions, never blessed
e2e/northstar/plasmacut-01/golden/run.log    canonical execution log, blessed
e2e/northstar/plasmacut-01/golden/report.json final joints (exact), io trace, cycle time, log sha256; blessed
e2e/northstar/plasmacut-01/run.oscmd         the CLI form of the headless run
e2e/northstar/plasmacut-01/variants/{arc-retry,arc-fails}.{ostation,oscmd,expected.json}   failure injection
e2e/northstar/pickandplace-01/ (same set, PickPlace01.mod)
```

`crates/openstation-app/src/samples.rs` (new, no egui): `pub fn plasmacut_01() -> Result<AppState, String>` and `pub fn pickandplace_01() -> Result<AppState, String>`. House rule "the UI runs through the engine": the builders drive the **engine commands** on a fresh `AppAutomation::default()` through `api::run` (the same path `--script`, the UI and MCP use), not private functions, so every step a builder takes is also something a user can type:
```
station.new name=PlasmaCut-01 table=false robotware=6.10.01   # IRB 4600-40/2.55; robotware= is M2-a4's; PickAndPlace adds robot=irb1200-7-0.7 (M2-d3)
robot.joints deg=0,0,0,0,30,0                        # the start joints (existing command, api/commands.rs:755)
shape kind=box size=800,600,700 at=...               # CutTable / Bench / nests / photo-eye (kind=cylinder): existing command (:661-677); read modeling.rs add_shape (:248) for what `at` anchors (centre, base or corner) and compute it so the table top is at z = 700; rename to CutTable with `rename`
import path=e2e/samples/plasma-plate.step            # the committed STEP plate (kept equal to plate_step(&plasma_plate()) by step/mod.rs:1638)
place objects=<plate> at=1450,-100,700 frame=world
rapid.write text=<the module text>                   # Code to Station (Fact 14)
io.signal.add names=doTorchOn type=do                # M4-a3a's commands (m4-signals-interrupts.md)
io.signal.add names=diArcOk type=di
io.react when=doTorchOn becomes=1 after=0.3 signal=diArcOk value=1
io.react when=doTorchOn becomes=0 after=0.05 signal=diArcOk value=0
program.runs from=code                               # section 2
```
The module text comes from `include_str!("../../../e2e/northstar/<demo>/<Mod>.mod")` and is passed as the `text` value programmatically (the one-line, doubled-quote form of Fact 14 is only needed in a typed script; the builder sets the argument directly via `Call`). Where a command's object name is produced by the app (the imported part's name), read it from the command's outcome or from `state` and pass it on. A test `northstar_station_files_match_their_builders` saves the built state with `archive::save_text` and compares bytes with the committed `station.ostation` (N10 for other platforms); `OPENSTATION_BLESS=1` rewrites it (the `plasma-plate.step` pattern; D18). The journal (undo history) is not saved, so it does not matter that the builder made many steps. The same functions back File > Open sample (REL-a5 builds on this module and these files and must not create a second `samples.rs`; Question 3).

### 2. A station can run its code as written

- `program.rs`: `pub enum RunsFrom { Paths, Code }`, field `Program::runs` (default `Paths`). `.ostation`: `program.runs = "code"` written only when `Code`. Version (D19): at integration re-read `archive.rs` `VERSION` and take the highest plus one (in the plan's order M2-d3 = 5 with the version-4 line fix, M3-b4a = 6, so this is expected to be 7); a station with `runs = Code` is written with that version so an older build refuses the file instead of running the paths, and every other station keeps the lowest version that holds its content. Add the new number to the loader's accepted list.
- `program.rs`: `pub fn station_source(state: &AppState) -> Result<String, ProgramError>`: `Code` returns `state.rapid.text` (error `NoCode` when absent), `Paths` returns `generate_source(..)`. Every station run and build calls it: `hook.rs` `build_program`/`simulate`, `ui.rs` `run_simulation` (both branches), `program::simulate`, `program.check` on a station, and M4-c5's `vcbuild.rs` station builder (its `program::generate_source` call is replaced by `station_source`). With `Code`, Synchronize to RAPID asks before overwriting (existing conflict question).
- UI: the Program panel shows "Runs the RAPID code as written" with a toggle (engine command `program.runs from=code|paths`, `kind: CmdKind::Edit` on its `api::Spec` (ENG-1, D15), one undo step). i18n strings without the forbidden glyphs. One window for every source: with a backup open the same row is shown, fixed on "code" and disabled (a backup always runs its code), so the layout does not change.
- Relation to M5-a2 (`m5-visual.md` section 2, "a lossless station program": statements the rows cannot hold travel verbatim as code rows): once that lands, a station built from the demo code can run from its paths with the same text. `RunsFrom::Code` is still needed for M4 (before M5) and stays as a user feature; when M5-a2 lands, add a test that the demo station run from `Paths` gives the same canonical log as from `Code` (only if M5-a2 generates byte-identical text; otherwise the `where` fields differ, see section 9). `program.runs` does not overlap M5-a4's `program.take` / `program.sync wins=` (those move content between code and station; this chooses which one runs).

### 3. One run function, one run configuration (D20)

```rust
// program.rs
pub struct RunConfig { pub entry: String, pub speed_pct: u8 /* 1..=100 */, pub sample_dt: f64 }
impl Default for RunConfig { /* "main", 100, 0.02 */ }
pub fn run_station(state: &AppState, cfg: &RunConfig, controls: &RunControls) -> Result<Simulation, SimError>;
```
`run_station` takes `station_source`, the robot model and base pose, `robot.joints` as start joints, `state.io.setup_for_run(None)` (M4-a3a) and `speed_override = speed_pct / 100`, and calls `run_source`. It absorbs M4-c5's `program::station_run_options` (the options it built now come from `RunConfig` inside `run_station`; no second options builder remains), and M4-c5's `host_options_equal_simulate_options` stays green against it. It is the only station-run entry point: M4-c5's `AppAutomation::simulate_with(request, speed_pct)` builds a `RunConfig { entry: request.entry, speed_pct, .. }` and calls `run_station` (the trait's `simulate` keeps calling `simulate_with(.., 100)`); the `simulate` command (`speed=` is M4-c5's parameter) goes through `simulate_with`; the window's Simulate calls `run_station`; M4-c5's `vcbuild.rs` (which M4-c6's Controller tab and SC-M6-03's mock backend both load through) builds the live host's program from `station_source` with the same start joints, I/O setup and override. So headless and window logs come from the same code. `sample_dt` is part of the config, never changed by the window (it interpolates between samples with `joints_at`). `simulate_with`'s backup branch (`simulate_cell`) is unchanged.

**Start joints rule.** A run starts from the robot's current joints (unchanged behaviour), and `simulate` leaves the robot at the end pose (`hook.rs:419-422`). Every north-star comparison therefore starts from the joints saved in the station file: tests and scripts `open` the file before each run they compare (two runs "in one process" = open, simulate, open, simulate); the window check opens the file and starts the live run before anything moves the robot. Do not change `simulate`'s end-pose behaviour (the UI relies on it). Optional, only if the user wants it (not needed to close the boxes): a saved "start pose" per station.

`automation-api`: no change (M4-c5 deliberately keeps `SimulationRequest` unchanged and adds the inherent `simulate_with`). Tests in this brief use the engine command (`simulate speed=`), `simulate_with` or `run_station`, never a new hook field.

### 4. What the log is, and how it is compared

- The log is M4-c3's `ExecLog::canonical_text` (`m4-services.md` §2: integer microsecond times, no float formatting), read through M4-c5's `AppAutomation::last_exec_log_text`. M4-c3 lands before M4-d (wave 8 vs 14), so the north-star goldens are canonical from their first bless; `RunReport.log` (the old lines) is not used by this brief.
- Hash: `backup::sha256::hex_digest(text.as_bytes())` (`crates/backup/src/sha256.rs:61`; M4-c's `controller.execlog hash=true` uses the same). This is an existing function, not a new primitive; if the `codec` crate is approved (D11), the package that moves SHA-256 there changes this call site with the others.
- `simulate` gains `log=<file>` (writes the canonical text), `report=<file>` (JSON via `jsonio`: `entry`, `speed_pct`, `cycle_time_s`, `final_joints_rad` (exact f64, what the bit-equality checks use) and `final_joints_deg` (for reading), `io` list of `{t, signal, value, source}`, `log_sha256`, `error` (null or the run error's message)), `allow_failure=<bool>` (default false). `speed=<1..100>` is M4-c5's parameter; reuse it. Parameter names follow the existing style (lowercase, underscores: `step_a`, `max_turns`). `log=` and `report=` are declared as file parameters, so the agent layer's file rule asks before an AI client writes them; `simulate`'s `CmdKind` stays what ENG-1 gives it (this brief does not change it).
- Order inside `simulate`: run, then write `log=` and `report=` **whether or not the run failed**, then return. Without `allow_failure=true` a failed run still fails the command (today's behaviour; a script stops there). With `allow_failure=true` the command succeeds and says "ran main: the program stopped with <error> after X s", so a failure-injection script (`arc-fails.oscmd`) can go on to `sim.expect`, which checks the expected error. Test: `api::tests::simulate_writes_files_even_when_the_run_fails`.
- Byte comparison everywhere: `assert_eq!(a.as_bytes(), b.as_bytes())`, on mismatch print the first differing line number and both lines (the `compare_or_bless` message format of D18).
- Required content of a complete log for these demos (M4-c3 and M4-a/b must produce lines for each, with virtual time): program start; every motion with its duration; every signal change with its source (program / rule / answer); every wait start and end, and a wait timeout with `ERR_WAIT_MAXTIME` by name; error-handler entry; RETRY / TRYNEXT / RAISE; interrupt delivery naming the TRAP and its end; TPWrite text; speed-override changes (Control records); program end with cycle time. M4-d2/d3 assert presence and order of these kinds (not the exact wording, which M4-c owns).

### 5. The assertions, exactly (`crates/openstation-app/src/expect.rs`, shared by tests and the CLI)

`expected.json` (hand-written; format `"openstation-expect"`, version 1) is parsed by `expect::Expectations::from_json`. The checker works on neutral run facts, not on `AppAutomation`, so that a run collected another way (a backup run, a run restored from a backup, or a run observed through the RWS client, section 9) can be checked by the same code:

```rust
pub struct RunFacts {
    pub entry: String,
    pub error: Option<String>,
    pub final_joints_rad: Option<[f64; 6]>,
    pub io: Vec<IoFact>,               // (t_s, signal, value, source) in order
    pub cycle_time_s: f64,
    pub log_text: Option<String>,      // canonical text
    pub motion: Option<MotionFacts>,   // trajectory + marks + source (rims check)
}
impl RunFacts { pub fn from_app(app: &AppAutomation) -> Option<RunFacts>; } // from last_sim + last_exec_log_text
pub fn check(facts: &RunFacts, state: &AppState, exp: &Expectations) -> Vec<Finding>;
```
A `Finding { what: String, expected: String, got: String }`; empty = pass. Every key is optional; a check runs only when its key is present, so the same checker serves both demos and the variants. A check whose key is present but whose data the facts lack (for example `rims` on facts without `motion`) reports a finding "not available from this run source"; it never passes silently. `Expectations::only(&[..keys])` gives a subset for callers that cannot supply everything. Schema (PlasmaCut nominal shown; numbers are placeholders until the first verified run):

```json
{
  "format": "openstation-expect", "version": 1,
  "robotware": "6.10.01",
  "error": null,
  "final": { "at_target": "pH4App", "tol_mm": 0.001, "tol_deg": 0.001 },
  "io": [ ["doTorchOn", 1, "program"], ["diArcOk", 1, "rule"], ["doTorchOn", 0, "program"], ["diArcOk", 0, "rule"] ],
  "rule_delays": true,
  "cycle": { "lower_bound_s": 14.0048, "nominal_s": 0.0, "tol_rel": 0.02, "measured_with": "<commit>" },
  "log": { "must_contain_in_order": ["..."], "must_not_contain": ["error:", "is ignored (v1)", "not available in the virtual controller"] },
  "rims": [ { "part": "PlasmaPlate", "near_target": "pH1", "moves": ["MoveC pH1E90", "MoveC pH1E270"], "start_target": "pH1E0", "radius_mm": 15.0, "tol_mm": 0.01, "min_sweep_deg": 359.9 } ],
  "pierce": [ { "target": "pH1", "part": "PlasmaPlate" } ]
}
```
(`io` lists all 16 events in the real file; `rims` and `pierce` have one entry per hole.) The hole circle for `near_target` / `pierce.target` is chosen as: among the part's `CircleFeature`s (`station.circles(mesh)`), transformed to world by the part's world pose, the one with the largest world z (top rim) whose centre is nearest (xy) to the target; the check fails with a finding if none lies within 1 mm. `error` is a string for the arc-fails variant (must appear in the run error and name `ERR_WAIT_MAXTIME`). Checks:

1. **Build**: `program.check` clean for `robotware` (here "6.10.01"); zero diagnostics of any severity.
2. **Final joint state**: the run ended without error; with `final.at_target = "pH4App"` (PlasmaCut) / `"pPlaceApp"` (PickAndPlace): `fk(final_joints)` composed with the tool's `tframe`, in world (base pose), equals the target's world pose within 0.001 mm and 0.001 deg; `kine::ik::conf_data(model, &final_joints)` (`kine/src/ik.rs:71`, returns `Option<ConfData>`; `None` is a finding) equals the target's written robconf. Determinism is separate: final joints from two runs (each after a fresh `open`, section 3 start-joints rule), and from headless vs window, must be bit-equal (`assert_eq!` on `[f64; 6]`). Why not a joint tolerance: the posture is what matters and a pose/conf check is independent of IK numeric details that M3-a may change.
3. **I/O trace**: the complete ordered list of `(signal, value, source)` equals `expected.io` exactly (no extra, none missing). For events caused by a rule, the delay from the triggering event equals the rule's `after` within 1e-9 s (deterministic arithmetic on the virtual clock).
4. **Cycle time**: (a) `cycle_time_s >= lower_bound_s` where `lower_bound_s` is written in `expected.json` with its derivation in the README: the sum over linear and circular moves of path length / programmed TCP speed (scaled by the override) plus every `WaitTime` and every rule delay a wait sits through; joint moves count 0. (b) `|cycle_time_s - nominal_s| <= 2 % of nominal_s`, `nominal_s` recorded in `expected.json` from the first verified run, with the engine commit in a comment field. Why 2 %: the run is deterministic, so any difference comes from an intended model change (M3-c AccSet, reorientation zones; M4-a waits); the golden log catches every change byte for byte, and this bound stops a re-bless from silently accepting a large timing shift. A change beyond 2 % edits `expected.json` with a decisions.md note, never a bless.
5. **Execution log**: (a) bytes equal `golden/run.log` (blessed fixture, testing.md "Golden / regression fixtures": "Regenerating a fixture requires an explicit `--bless` flag and a note in the change"; the repository's flag is `OPENSTATION_BLESS=1`, D18, which testing.md now names; no package here edits testing.md); (b) two runs in one process (open, simulate, open, simulate) and one run in a fresh process (CLI) give identical bytes; (c) `log.must_contain_in_order` (hand-written kinds/strings, e.g. the TRAP line, the RETRY line) and `log.must_not_contain` (`"error:"`, `"is ignored (v1)"`, `"not available in the virtual controller"`).
6. **TCP on the hole edge (PlasmaCut)**: per hole n, take the `trajectory` samples (joints) with `t` in `[t_start, t_end]` of the two `MoveC pHnE90` / `MoveC pHnE270` marks (find the marks whose span text in `Simulation.source` starts with that instruction) and compute the TCP **from the joints**: `base_pose * fk::flange_pose(model, &joints) * tframe` (tTorch's tframe). Do not use `tcp_trace` for this check: for cartesian moves it is the planner's own interpolated point (`kine/src/path.rs:716`), so it would pass even if the robot's joints did not realise it. CAD circle: the plate's top-rim `CircleFeature` chosen as in the schema, in world. Require: radial error `| |p_xy - c_xy| - r | <= 0.01 mm` for every sample; axial `|p_z - c_z| <= 0.01 mm`; a least-squares (Kasa) circle fit of the samples has centre within 0.01 mm of `c` and radius within 0.01 mm of r = 15; unwrapped swept angle >= 359.9 deg; first and last samples within 0.01 mm of `pHnE0`. The window contains both arc end points because a `fine` move is planned on its own (`exec.rs:1235-1236` flushes at once), each plan pushes its end sample, the next plan starts at that same clock value (its `t_start`), and the mark's `t_end` is the end sample's time bit for bit (What exists, "TCP trace"); so the sweep is 360 deg up to round-off; 359.9 leaves room only for that. Why 0.01 mm: the planner interpolates linearly between nodes on the arc spaced `ds = max(total/20000, 0.5)` mm (`path.rs:574`), so a sample can sit inside the circle by at most the sagitta `ds^2 / (8 r)` = 0.25 / 120 = 0.0021 mm for ds = 0.5 mm, r = 15 mm; IK/FK round-off adds far less. 0.01 mm is about 5x that bound yet catches any authoring error (a wrong centre or radius is >= 1 mm here). Unit test `expect::tests::tcp_edge_fit_detects_a_wrong_radius` (15.5 mm fails) and `..._detects_a_wrong_centre` (0.1 mm off fails). If the M3-c packages change the planner's node spacing or flush rule, re-derive this bound from the new code before blessing.
7. **Pierce targets = CAD hole centres, bit for bit (PlasmaCut)**: for each hole, the station target `pHn` (from Code to Station) world translation `assert_eq!` the CAD top-rim centre in world, as `[f64; 3]`; tool Z of the target is antiparallel to world Z within 1e-12. Exactness holds because every coordinate is an integer number of mm (wobj (1200,-400,700) + robtarget (310,355,10) = plate (1450,-100,700) + hole (60,55,10)), so all sums are exact in f64. From M5 the same check runs on targets created by snapping or `target.create hole=` (SC-M5-08, `m5-visual.md`). Rounding note: composing with the identity rotations used here leaves each coordinate unchanged (quaternion-vector product with x = y = z = 0), so only the integer additions remain; the test asserts this holds rather than assuming it.
8. **TRAP (PickAndPlace)**: exactly one interrupt delivery line for `trSensor` printing `Unexpected sensor signal, count 1`, during the transfer (between the `MoveL pPickApp` after the grip and `MoveL pPlace`), and the handler path: one `ERR_WAIT_MAXTIME`, one RETRY, `No part yet, waiting again, try 1`.

Engine command `sim.expect path=<expected.json>` (name owned here per D28: Simulations manager and checks) runs `expect::check` on `RunFacts::from_app` and fails with the findings listed (one per row) so `--script` exits 1; with no run yet it fails with "simulate first". `kind: CmdKind::File` (ENG-1, D15: it reads a file the caller names; it never edits the station). It is a user feature too (check any program's run against expectations, station or backup; checks that need a part, such as `rims`/`pierce`, report a finding when the part is missing); USER_GUIDE section. Its E2E coverage is SC-M4-01 (the CLI form runs it) plus the unit tests below.

### 6. The headless run, in a test and on the command line

Test (`crates/openstation-app/tests/northstar.rs`, new file; `#![allow(clippy::unwrap_used, clippy::panic)]` like the other test files):
```rust
use automation_api::AutomationHook; // load_station is a trait method (automation-api/src/lib.rs:250)
let station = repo("e2e/northstar/plasmacut-01/station.ostation"); // CARGO_MANIFEST_DIR/../../
let mut app = AppAutomation::default();
app.load_station(&station).unwrap();
app.simulate(&SimulationRequest { entry: "main".to_owned(), timeout_s: 60.0 }).unwrap();
let facts = RunFacts::from_app(&app).unwrap();
let findings = expect::check(&facts, &app.state, &Expectations::load(&repo(".../expected.json")).unwrap());
assert!(findings.is_empty(), "{findings:#?}");
let first = app.last_exec_log_text().unwrap(); // section 4
compare_or_bless(&repo(".../golden/run.log"), &first); // local helper in northstar.rs (D18)
app.load_station(&station).unwrap();         // start-joints rule
app.simulate(&SimulationRequest { entry: "main".to_owned(), timeout_s: 60.0 }).unwrap();
assert_eq!(first.as_bytes(), app.last_exec_log_text().unwrap().as_bytes());
```
Command line (`run.oscmd`):
```
open path=e2e/northstar/plasmacut-01/station.ostation
simulate log=target/northstar/plasmacut-01.log report=target/northstar/plasmacut-01.json
sim.expect path=e2e/northstar/plasmacut-01/expected.json
```
`openstation-app --script e2e/northstar/plasmacut-01/run.oscmd` from the repository root; exit 0 = pass. Test `northstar_cli_log_equals_in_process_log` spawns `env!("CARGO_BIN_EXE_openstation-app")` with `--script` on a copy of `run.oscmd` whose output paths point into the test's scratch folder, and compares the log file bytes with the in-process run. Relative paths in scripts resolve against the working directory (current `open` behaviour); the test sets `current_dir` to the repo root.

**In CI:** everything in this section is a cargo test, so the `check` job runs it on `windows-latest`, `ubuntu-latest` and `macos-latest` (the test that spawns the binary included; Cargo builds it for integration tests). That is the "runs headless in CI" half of the M4 box; it is ticked when a CI run's output for these tests is quoted in progress.md.

**Network and processes (D6):** this brief adds no socket, listener, HTTP call or child process in `src`; the only spawns are in test code (`northstar_cli_log_equals_in_process_log`) and in the launcher scripts (M4-e2), neither of which netguard's source scan covers. Nothing to list in `network_sites.rs`.

### 7. The run through the window, made testable

The acceptance needs (a) the viewport animating at real-time pace, (b) speed override working, (c) the log identical to headless. Real time is a property of the pacing loop; identical logs are a property of the engine (M4-c's machine is chunk-independent: "an instruction executes only when clock <= t, and clock depends only on what was executed and planned, never on t", `m4-services.md` §1). So three layers:

- **L1, cargo test, no window (SC-M4-05 automation; runs in CI on all three systems)**: reuse M4-c5's fake-clock host harness (`m4-services.md` M4-c5 test `sc_m4_21_host_run_log_equals_headless_log`: `HostCore::pump` fed scripted durations 7 / 16.667 / 33.333 ms and one 250 ms stall); if the host cannot take a fake clock, drive `VirtualController::update(Duration)` with `Pace::RealTime(1.0)` directly, which is what the host thread calls (`m4-services.md` section 3/4). Steps: `controller.load`, `controller.speed pct=`, `controller.start`, then irregular frame steps 16.7 / 33.4 / 8.3 ms and one 250 ms stall until stopped; take `HostView::finished` (or `VirtualController::report()`), and compare its canonical log bytes with the headless `simulate speed=` run at the same override (both after a fresh `open`). Because `vcbuild.rs` builds from `station_source` and `simulate_with` calls `run_station` (section 3), both sides run the same program with the same start joints and I/O setup. Plus: at 50 % every `move` record lasts longer than at 100 %, `WaitTime` and rule delays are unchanged, the I/O order is unchanged (the drafts' timings have margins for this, see §8); a mid-run `controller.speed pct=50` produces one Control record and a headless replay of the same command at the same virtual time (`controller.wait until=<that virtual time>`, then `controller.speed pct=50`) gives byte-identical logs; at each frame the published joints (`HostView::joints_rad` / `VirtualController::joints_now()`) equal `joints_at(trajectory, ControllerState::virtual_time_s)` of the finished run (bit-equal), proving the animation shows the run that was logged; the signal panel model (signal values from `ControllerEvent::Signal` events collected up to that frame) shows each rule-driven input at its event time; where the model alone is not enough, render the I/O tab at that frame with `ui::testkit::Headless` (M2-a5, S12) and read the row values. This overlaps SC-M4-21 by design: SC-M4-21 proves it on the demo station, SC-M4-05 on the north-star stations with I/O, waits and interrupts.
- **L2, real window, launcher step**: dev flags `--run-live` (after `--open`, press the Controller tab's Start as M4-c6 wires it: `controller.load`, `controller.start` on the window's host at `Pace::RealTime(1.0)`, the robot drawn from `HostView::joints_rad`), `--speed <pct>` (the tab's speed slider, `controller.speed pct=`), `--run-log <file>` (write the canonical log when the run ends), `--pace-log <file>` (one line per frame: wall s, virtual s), `--exit-after-run` (close with 0, or 1 when the run failed). New launcher command `openstation.cmd northstar` (and `openstation.sh northstar`): for each demo run the CLI script, then the window with `--run-live --run-log --pace-log --exit-after-run` at 100 % and at 50 %, compare the logs byte for byte with the CLI runs at the same speed (`fc /b` / `cmp`), check pacing (|virtual - wall| <= 0.1 s + 2 % at the end, N8), print PASS/FAIL. Option `--no-pace-gate` prints the pacing result without failing on it. Not a cargo test because it needs a display and takes about a minute. It runs at M4-e's integration on the development PC (pacing gate on) and in CI: M4-e2 adds a step to the `e2e-smoke` job on all three systems (Linux under `xvfb-run`) running `northstar --debug --no-pace-gate`, so the log comparison gates in CI while pacing gates only on the development PC (software rendering on CI runners, N8).
- **L3, screenshot**: `--run-live --smoke-shot` mid-run for the progress record (visual check only).

What the host must expose for this: M4-c5's `HostView { state: ControllerState (has virtual_time_s, joints_deg, speed_override_pct), joints_rad, watch, events: Vec<ControllerEvent> (ControllerEvent::Signal { name, value, virtual_time_s }), finished: Option<RunReport> (with exec_log), log_len }` already covers it (`m4-services.md` sections 3-4), and M4-c6's Controller tab is the window part that starts, paces and overrides the live run; M4-e1 adds no second Start path. Add only a convenience `HostView::signal_values() -> Vec<(String, f64)>` (current value per signal, from the events) if the I/O tab needs it.

### 8. The two demos, drafted (all names and numbers invented)

**PlasmaCut-01 station.** IRB 4600-40/2.55 (`irb4600-40-2.55`) at the world origin, joints `[0, 0, 0, 0, 30 deg, 0]` saved in the file. Fixture `CutTable`: `Mesh::cuboid((0,0,-700), (800,600,0))` at world (1200, -400, 700). Work object `wobjTable` at (1200, -400, 700), identity rotation (from the code). Part `PlasmaPlate` from the STEP generator, world pose translation (1450, -100, 700) (plate corner at `wobjTable` (250, 300, 0)); hole centres in world (1510,-45,710), (1600,-50,710), (1690,-45,710), (1600,50,710). Tool `tTorch` from the code. RobotWare "6.10.01". `io` (M4-a3a format): signals `doTorchOn` (do), `diArcOk` (di); rules `io.react when=doTorchOn becomes=1 after=0.3 signal=diArcOk value=1` and `io.react when=doTorchOn becomes=0 after=0.05 signal=diArcOk value=0`; no `answer`. Variants replace the rising-edge rule with occurrence-filtered ones (M4-a3a's `io.react ... nth=<k>` = only the k-th time, `from=<k>` = the k-th time and later). The k-th rising edge of `doTorchOn` is the k-th strike. `arc-retry`: three rules `io.react when=doTorchOn becomes=1 after=0.3 signal=diArcOk value=1` with `nth=1`, `nth=2`, `from=4` (strike 3 = hole 3's first strike gets no arc; the handler resets, waits 0.5 s, strikes again = edge 4, RETRY re-runs the `WaitDI`, the arc comes 0.3 s later; hole 4 = edge 5). `arc-fails`: two rules, `nth=1` and `nth=2` (hole 3 never gets an arc: timeout, RETRY once, timeout, `RAISE`; the run stops with `ERR_WAIT_MAXTIME` unhandled, Fact 5; last I/O event `doTorchOn 0` from the handler's `Reset`). The falling-edge rule stays as in nominal; a `Reset` while `diArcOk` is already 0 records nothing (edges only, M4-a's `IoState::change`). Each variant is its own station file (`variants/arc-retry.ostation`, `variants/arc-fails.ostation`, built by `samples::plasmacut_01_variant(Variant)`) plus its `.oscmd` and `expected.json`, because the rules are station data saved in `.ostation` `io` (m4-signals-interrupts.md); the arc-fails script uses `simulate allow_failure=true`.

**Corners and fly-by (D26).** The goldens are blessed after M3-c6 (fly-by zones on joint moves, MoveJ to MoveJ only). Neither draft has a MoveJ-to-MoveJ corner: every zoned joint move is followed by a linear move (`MoveJ pHnApp z10` then `MoveL pHn fine`; `MoveJ pPickApp z20` then `MoveL pPick`) and every zoned linear move that ends a path is followed by a joint move (`MoveL pHnApp z10` then the next hole's `MoveJ`; `MoveL pPickApp z20` then `MoveJ pPlaceApp`). Those mixed corners stay stop points with a note (D26), so M3-c6 does not change the drafts' timing; the order still matters because blessing before M3-c6 would mean a second bless if M3-c6 touched any shared planner code.

**PlasmaCut01.mod** (checked clean, Fact 12; ran, Fact 13; taken into a station, Fact 14). Declaration order follows `generate_source` (tool, own speeddata, work object, robtargets in first-use order with each MoveC circle point before its destination), which `m5-visual.md` Question 1 asks the originals to follow because its AST comparison zeroes spans only and does not allow declaration-order differences. `VAR num nArcRetries` (and PickPlace01's `VAR intnum`/`bool`/`num`) are declarations the generator does not write today; where M5-a2 puts carried declarations decides their final place. Moving a line later changes the golden log's `where` fields (rebless with a note), so settle this with M5-a2's author before the goldens are blessed if possible. Robtargets per hole n with centre (cx, cy) in `wobjTable`: `pHnApp` (cx, cy, 70), `pHn` (cx, cy, 10) pierce, `pHnE0` (cx+15, cy, 10), `pHnE90` (cx, cy+15, 10), `pHnE180` (cx-15, cy, 10), `pHnE270` (cx, cy-15, 10); centres H1 (310,355), H2 (400,350), H3 (490,355), H4 (400,450); orientation `[0, 1, 0, 0]`; robconf `[-1, 0, 1, 0]` for holes 1-3 and `[0, 0, 2, 0]` for hole 4 (from `autoconf`, Fact 13; at M4-d1b re-take them from the station's `reach.check` walk and assert the module equals `written_target_confs`). Text (robtargets abbreviated to the first and last; write all 24 in this order: per hole App, centre, E0, E90, E180, E270):

```
MODULE PlasmaCut01
    ! North-star demo PlasmaCut-01 (synthetic; docs/north-star.md).
    PERS tooldata tTorch := [TRUE, [[0, 0, 400], [1, 0, 0, 0]], [4, [0, 0, 180], [1, 0, 0, 0], 0, 0, 0]];
    CONST speeddata vCut := [40, 500, 5000, 1000];
    TASK PERS wobjdata wobjTable := [FALSE, TRUE, "", [[1200, -400, 700], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    CONST robtarget pH1App := [[310, 355, 70], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    ...
    CONST robtarget pH4E270 := [[400, 435, 10], [0, 1, 0, 0], [0, 0, 2, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR num nArcRetries := 0;

    PROC main()
        Hole1;
        Hole2;
        Hole3;
        Hole4;
    ENDPROC

    PROC Hole1()
        MoveJ pH1App, v1000, z10, tTorch \WObj:=wobjTable;
        MoveL pH1, v200, fine, tTorch \WObj:=wobjTable;
        TorchOn;
        MoveL pH1E0, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH1E90, pH1E180, vCut, fine, tTorch \WObj:=wobjTable;
        MoveC pH1E270, pH1E0, vCut, fine, tTorch \WObj:=wobjTable;
        TorchOff;
        MoveL pH1App, v500, z10, tTorch \WObj:=wobjTable;
    ENDPROC
    ! Hole2, Hole3, Hole4: the same with pH2*, pH3*, pH4*.

    PROC TorchOn()
        nArcRetries := 0;
        Set doTorchOn;
        WaitDI diArcOk, 1 \MaxTime:=2;
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME THEN
            Reset doTorchOn;
            IF nArcRetries < 1 THEN
                nArcRetries := nArcRetries + 1;
                WaitTime 0.5;
                Set doTorchOn;
                RETRY;
            ENDIF
        ENDIF
        RAISE;
    ENDPROC

    PROC TorchOff()
        Reset doTorchOn;
        WaitDI diArcOk, 0;
    ENDPROC
ENDMODULE
```
Notes: the program is written in the generator's style (explicit robtargets, one PROC per path, `main` only calls paths, hook calls `TorchOn;`/`TorchOff;`) so that M5-c can build it visually; `Offs` and parameterized routines are avoided for that reason. `TorchOff` waits for the arc to drop: it makes the trace symmetric per hole and needs no special handling. The `WaitTime 0.5` re-strike delay is inside the handler; RETRY re-executes the `WaitDI` (Fact 4). The code-less `RAISE` propagates to `Hole3`/`main`, which have no handler, so the system handler stops the run (Fact 5). Fine zones on every cutting move keep the TCP exactly on the arc.

Expected I/O (nominal), 16 events: per hole `doTorchOn 1 program`, `diArcOk 1 rule (+0.3)`, `doTorchOn 0 program`, `diArcOk 0 rule (+0.05)`. Lower bound per hole: 60/200 + 15/40 + 2 * (pi * 15)/40 + 60/500 = 3.1512 s; four holes 12.6048 s; waits 4 * (0.3 + 0.05) = 1.4 s; `lower_bound_s = 14.0048`. (Today's backup-path run with 0.5 s answers took 18.4 s against a bound of 16.6 s, Fact 13.)

**PickAndPlace-01 station.** IRB 1200 (`irb1200-7-0.7`, Question 1) at the origin, joints `[0, 0, 0, 0, 30 deg, 0]`. Fixture `Bench`: cuboid (0,0,-100)-(400,800,0) at world (250,-400,100). Fixture `PickNest` cuboid (0,0,-20)-(100,100,0) at world (350,-250,120); `PlaceNest` same at (350,200,120); fixture `PhotoEye` (cylinder r 10, h 40) beside the pick nest at (470,-200,120) (visual only). Work objects from the code: `wobjPick` (350,-250,120), `wobjPlace` (350,200,120). `io`: signals `doGripper` (do, 1 = closed), `doFeedReq` (do), `diPartPresent` (di, the photo-eye); rules: `io.react when=doFeedReq becomes=1 after=1.5 signal=diPartPresent value=1`; `io.react when=doGripper becomes=1 after=0.4 signal=diPartPresent value=0` (part lifted out of the beam); `io.react when=doGripper becomes=1 after=0.8 signal=diPartPresent value=1` and `io.react when=doGripper becomes=1 after=0.9 signal=diPartPresent value=0` (a stray object: the unexpected fire).

**PickPlace01.mod** (checked clean, Fact 12; run blocked today, Fact 13):

```
MODULE PickPlace01
    ! North-star demo PickAndPlace-01 (synthetic; docs/north-star.md).
    PERS tooldata tGripper := [TRUE, [[0, 0, 120], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];
    TASK PERS wobjdata wobjPick := [FALSE, TRUE, "", [[350, -250, 120], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    TASK PERS wobjdata wobjPlace := [FALSE, TRUE, "", [[350, 200, 120], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    CONST robtarget pPickApp := [[50, 50, 80], [0, 1, 0, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pPick := [[50, 50, 0], [0, 1, 0, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pPlaceApp := [[60, 40, 80], [0, 1, 0, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pPlace := [[60, 40, 0], [0, 1, 0, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    VAR intnum intSensor;
    VAR bool bExpectPart := FALSE;
    VAR num nUnexpected := 0;
    VAR num nFeedRetries := 0;

    PROC main()
        CONNECT intSensor WITH trSensor;
        ISignalDI diPartPresent, 1, intSensor;
        Reset doGripper;
        Pick;
        Place;
        IDelete intSensor;
    ENDPROC

    PROC Pick()
        MoveJ pPickApp, v1000, z20, tGripper \WObj:=wobjPick;
        MoveL pPick, v200, fine, tGripper \WObj:=wobjPick;
        WaitForPart;
        Set doGripper;
        WaitTime 0.3;
        MoveL pPickApp, v200, z20, tGripper \WObj:=wobjPick;
    ENDPROC

    PROC Place()
        MoveJ pPlaceApp, v1000, z20, tGripper \WObj:=wobjPlace;
        MoveL pPlace, v200, fine, tGripper \WObj:=wobjPlace;
        Reset doGripper;
        WaitTime 0.3;
        MoveL pPlaceApp, v200, fine, tGripper \WObj:=wobjPlace;
    ENDPROC

    PROC WaitForPart()
        nFeedRetries := 0;
        bExpectPart := TRUE;
        Set doFeedReq;
        WaitDI diPartPresent, 1 \MaxTime:=1;
        Reset doFeedReq;
        bExpectPart := FALSE;
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME AND nFeedRetries < 3 THEN
            nFeedRetries := nFeedRetries + 1;
            TPWrite "No part yet, waiting again, try "\Num:=nFeedRetries;
            RETRY;
        ENDIF
        RAISE;
    ENDPROC

    TRAP trSensor
        IF NOT bExpectPart THEN
            nUnexpected := nUnexpected + 1;
            TPWrite "Unexpected sensor signal, count "\Num:=nUnexpected;
        ENDIF
    ENDTRAP
ENDMODULE
```
Confdata `[0,0,0,0]` is a placeholder: take the values from the station's `reach.check` walk on the IRB 1200 at M4-d3 (as for PlasmaCut). The four-target path with approach/exit is pPickApp, pPick, pPlaceApp, pPlace. Why the error path runs in every nominal run: the part arrives 1.5 s after the request and the wait allows 1 s, so the first wait always times out once, independently of motion timing (the request is set right before the wait); `nFeedRetries < 3` stays within the 4-retry default (Fact 4). The expected rise during the wait also delivers the interrupt; `bExpectPart` is TRUE then, so nothing is logged. The stray pulse comes 0.8-0.9 s after the grip; the place sequence cannot reach its `Reset doGripper` earlier than 0.3 + 0.4 + 0.44 + 0.4 = 1.54 s after the grip at 100 % (WaitTime; 80 mm at v200, twice; the 440 mm chord from pPickApp (400,-200,200) to pPlaceApp (410,240,200) at v1000, the A20 lower bound for a joint move), and only later at lower override, so the I/O order is the same at every override.

Expected I/O (nominal): `doGripper 0 program` (Reset at start: recorded only if M4-a records unchanged values; M4-a's `IoState::change` records edges only, so expect it absent), `doFeedReq 1 program`, `diPartPresent 1 rule (+1.5)`, `doFeedReq 0 program`, `doGripper 1 program`, `diPartPresent 0 rule (+0.4)`, `diPartPresent 1 rule (+0.8)`, `diPartPresent 0 rule (+0.9)`, `doGripper 0 program`. Log must contain, in order: the timeout `ERR_WAIT_MAXTIME`, a RETRY, `TPWrite: No part yet, waiting again, try 1`, the interrupt delivery to `trSensor` after `Set doGripper`, `TPWrite: Unexpected sensor signal, count 1`, program end.

### 9. Later forms

These three are designed and owned by other briefs. This brief only supplies their inputs and must not define a competing design.

**M5 - owned by `m5-visual.md` M5-c2 (SC-M5-08 PlasmaCut, SC-M5-09 PickAndPlace; not SC-M5-03/04, which that brief uses for other scenarios).** Its comparison is the one public span stripper in rapid-core, `rapid_core::ast::normalize` (written by M1-a1, D31): "spans zeroed, nothing else" (whitespace, comments and keyword case may differ; identifier spelling, numbers, declaration order and statement order may not). Do not implement a looser comparison (map of declarations, case-insensitive identifiers): it conflicts. Its build scripts start "from M4-d's station file without its program". What this brief provides for it: (1) the two `.mod` originals, in the generator's declaration order (section 8); (2) a program-less station per demo: `samples::plasmacut_01_bare()` / `pickandplace_01_bare()` (robot, fixtures, plate, `io` signals and rules; no code, no tool, no work object), saved as `e2e/northstar/<demo>/bare.ostation` and bless-checked like the full one; (3) the expectations files, so M5-c2 can also run the headless checks on the visually built station. Directory: M5-c2 puts its scripts at `e2e/northstar/<demo>/build.oscmd` (agreed in `m5-visual.md`). **Log equality caveat:** the canonical log line carries `where` = `Module:line:col` (`m4-services.md` section 2), so a visually built module whose text is AST-equal but laid out differently does NOT give a byte-identical log. If M5-c2 wants a log comparison, compare with the `where` field removed (kind, routine, time and text only), or require the generated text to equal the original byte for byte; do not promise byte equality otherwise.

**M6 - owned by `m6-rws.md` M6-c2 (SC-M6-03 "North-star programs through the mock, with the virtual controller behind it", test `sc_m6_03_northstar_over_rws_same_trace_and_timing` in `crates/openstation-app/tests/controller_rws.rs`).** The mock RWS server backed by the virtual controller (D21) stands: M6-b2's `MockBackend::Controller` holds a `Box<dyn RobotController + Send>`, and SC-M6-03 puts a `VirtualController` behind it, built for the north-star station as M4-c5's host builds it (`vcbuild.rs`, whose station builder takes `program::station_source` after M4-d1a), at `Pace::Max`. The north-star programs then run through the RWS client (`controller.connect`, `controller.mode mode=real confirm=true`, `controller.load`, `controller.pp to=main`, `controller.start cycle=once`), and the scenario asserts, against the reference run `program::run_station(state, &RunConfig::default(), &controls)` (section 3): the uploaded bytes equal `program::station_source(state)` as Latin-1; the I/O trace received through the client (`ControllerEvent::Signal` with `virtual_time_s`, compared as integer microseconds) equals the reference `io_trace` in order, value and time; the virtual time of the "exec stopped" event equals the reference cycle time; the final `jointtarget` read over RWS equals the reference final joints. **Where the timing comes from:** no documented RWS event carries a time stamp, so the times are read from the OpenStation-only `<span class="os-vtime">` that only the controller-backed mock adds to each event (`m6-rws.md` R20; marked "OpenStation mock extension, not part of RWS"); against a real controller `virtual_time_s` stays `None`. SC-M6-03 therefore proves the transport path (the client carries the virtual controller's trace and timing unchanged), not a real controller's timing, and its scenario file says so plainly. The routing, the pump thread and the span are M6-b2's and M6-c2's design. What this brief provides: the station files (PlasmaCut from M4-d1b, PickAndPlace from M4-d3), `station_source`, `run_station` and `RunConfig` (M4-d1a), and the golden `report.json` per demo as a cross-check of the reference run. (Other briefs cite "M4-d1": that is M4-d1a for the run path and M4-d1b for the files.) Optional, not required by SC-M6-03: because `expect::check` works on `RunFacts`, the same RWS-observed values can also be checked against `expected.json` with `Expectations::only(&["io", "rule_delays", "cycle", "final", "error"])`; keys the RWS path cannot supply report a finding rather than pass (section 5). If `controller-api` is declined (D1 fallback), the trait lives in `virtual-controller` and the RWS adapter in the app; nothing in this brief changes.

**M7 - owned by `m7-backup.md` M7-a6 (SC-M7-19, test `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical`, D30).** Its design already covers both north-star stations from M4-d's files (log hash before and after backup, wipe, restore) and already includes check 7 (pierce bit-exact) on the restored PlasmaCut station. One addition this brief asks M7-a6 to include (send to its implementer; it is cheap and uses this brief's checker): after the restore, run `sim.expect` with the demo's `expected.json` (all checks pass, the golden hash matches).

### 10. Order, and what each package needs

In the plan's waves the north-star packages come late in the spine lane, one per wave (`docs/plan/packages.tsv` is authoritative for the wave numbers): M4-d1a, M4-d1b, M4-d2, M4-d3, M4-e1, M4-e2. By then ENG-1 (`CmdKind` on `api::Spec`), M2-a4 (`station.new robotware=`), M2-a5 (`ui::testkit`), M2-d3 (IRB 1200, `.ostation` 5), M3-c6 (fly-by on joint moves, D26), M3-b4a/M3-b4b (`.ostation` 6), M4-a1, M4-a2a/M4-a2b, M4-a3a/M4-a3b (ERR table, signals, waits, `io.*`, I/O tab), M4-b1a/M4-b1b and M4-b2 (interrupts), M4-c2..c5 (machine, canonical log, services, host, `simulate_with`, `vcbuild.rs`) and M4-c6 (the Controller tab on the host, before M4-e1) have landed. M4-d does not edit `exec.rs`; it waits for the whole D2 chain up to M4-c4.

If that order slips, the rules are: `RunsFrom::Code`, `station_source`, `RunConfig`/`run_station` and `simulate log= report= allow_failure=` need nothing from M4-a/b; the station files need M4-a3a for their `io` section (do not commit a station file without its rules and rebless later); the PlasmaCut run cannot pass on the station path before M4-a2a/M4-a2b and M4-a3a (stations have no input answers, `program.rs:1188-1195`; the first `WaitDI diArcOk` is a fatal unmet wait; `\MaxTime` is ignored, `exec.rs:769`); goldens need M4-c3 and M3-c6. Do not put a temporary `io.answer`-style shortcut into the committed demo files to make a run pass early.

### Alternatives rejected

- Demos as controller backups (folder with `RAPID/` and `EIO.cfg`): opens and runs today, but has no place for the plate part, fixtures or rules, and M5's visual form and M7's station backup are station features. Kept only as the scratch verification route (Fact 12).
- Golden log only, no hand-written expectations: every bless would silently accept any change. Expectations only, no golden: misses small unintended changes. Both, with the split above.
- A window test inside `cargo test`: needs a display and a minute; flaky under load (N8). Launcher step plus the chunk-independence test instead.
- Precomputed run + playback as the "real time" proof: cannot show a mid-run override change. Use M4-c's host.
- A second station-run path beside `simulate_with`/`vcbuild.rs`: two paths can drift and break headless/window log identity. One entry point instead (D20).

## Work packages

Every package here builds the app crate (`openstation-app`); none edits a small crate. All of them touch registry files (`api/commands.rs` SPECS, `i18n.rs`, `tests/*.rs`), which are append-only (F7); the structural files are named per package so the integrator can keep them out of a shared wave (F3 `archive.rs`, F4 `hook.rs`, F5 `ui.rs`, F11 `program.rs`, F18 scripts).

**M4-d1a - Code-run stations and the one station-run entry point (M, builds the app).** Depends on: ENG-1 (`CmdKind` on `api::Spec`; first in the app lane), M4-c5 (`simulate_with`, `station_run_options`, `vcbuild.rs`, `last_exec_log_text`, `simulate speed=`), M3-b4a/M3-b4b (so the `.ostation` version is taken after M3-b4a's; D19), M4-a3a/M4-a3b (`state.io.setup_for_run`).
- Change `program.rs` (`RunsFrom`, `Program::runs`, `station_source`, `RunConfig`, `run_station`; `station_run_options` folded into `run_station`), `archive.rs` (`program.runs`, version = highest plus one at integration, loader's accepted list), `hook.rs` (`build_program`, `simulate_with` through `run_station`), `vcbuild.rs` (station builder through `station_source`), `ui.rs` (Simulate through `run_station`; the Program panel row), `api/commands.rs` (`simulate log= report= allow_failure=`, `program.runs from=` with `kind: CmdKind::Edit`; `program.check` on a station builds `station_source`), `i18n.rs`. No `automation-api` change. Structural files: `program.rs`, `archive.rs`, `hook.rs`, `ui.rs`.
- Unit tests: `program::tests::code_station_runs_its_code_not_its_paths` (a station whose code sets a signal the paths cannot hold: the run's `io_trace` has it), `program::tests::code_station_without_code_is_an_error` (`NoCode`), `program::tests::simulate_with_and_the_host_builder_use_the_same_source` (for a `Code` station, `vcbuild.rs`'s station program text equals `station_source`), `archive::tests::runs_from_code_round_trips_and_bumps_the_version`, `archive::tests::paths_stations_keep_their_exact_bytes`, `archive::tests::loader_accepts_every_listed_version`, `api::tests::{simulate_writes_log_and_report_files, simulate_writes_files_even_when_the_run_fails, program_runs_is_one_undo_step}`.
- Existing tests that must stay green unchanged: M4-c5's `sc_m4_21_host_run_log_equals_headless_log`, `host_options_equal_simulate_options`, `simulate_honours_speed_for_station_runs`, `report_log_and_probe_are_unchanged`, `controller_specs_have_their_kind`.
- Docs: USER_GUIDE (run code as written, `simulate log= report= allow_failure=`), decisions (`program.runs` and the version number taken, `run_station` as the one entry point per D20), progress, CHANGELOG.

**M4-d1b - North-star files, builders, expectations, `sim.expect`, CLI (M, builds the app).** Depends on: M4-d1a, M4-a3a/M4-a3b (`io.signal.add` / `io.react` in the builders), M2-a4 (`station.new robotware=`). (PickAndPlace's station file follows in M4-d3.)
- Add `e2e/northstar/README.md`, `plasmacut-01/{PlasmaCut01.mod, station.ostation, bare.ostation, expected.json, run.oscmd}`, `pickandplace-01/PickPlace01.mod`; `crates/openstation-app/src/{samples.rs, expect.rs}`; `api/commands.rs` (`sim.expect path=` with `kind: CmdKind::File`), `i18n.rs`, `lib.rs`. No structural file beyond `lib.rs`'s module lines.
- Unit tests: `expect::tests::{every_check_reports_a_finding, io_order_extra_and_missing_events, tcp_edge_fit_detects_a_wrong_radius, tcp_edge_fit_detects_a_wrong_centre, cycle_time_bounds, missing_part_is_a_finding, absent_keys_skip_their_checks, present_key_without_data_is_a_finding}`, `api::tests::sim_expect_without_a_run_fails`.
- Integration (`tests/northstar.rs`, `#![allow(clippy::unwrap_used, clippy::panic)]` like the other test files): `northstar_station_files_match_their_builders` (bless; N10), `northstar_builders_report_what_code_to_station_took` (Fact 14 numbers), `northstar_programs_check_clean_for_6_10_01` (both modules, `program.check` after `program.runs from=code`, zero diagnostics), `plasmacut_pierce_targets_are_cad_hole_centres_bit_for_bit`, `plasmacut_confs_equal_the_reach_check_walk` (module robconfs equal `written_target_confs`).
- E2E scenario file `e2e/scenarios/SC-M4-01-north-star-headless.md` written now (both demos; status lines per part, honest about what the PickAndPlace half still needs).
- CI: all tests above run in the `check` job on Windows, Linux and macOS; the first CI run settles N10.
- Docs: USER_GUIDE (`sim.expect`, File > Open sample is REL-a5's), decisions (N1-N10 as A-numbers, the expectations-file format), roadmap feature-to-scenario row (SC-M4-01; the audit of U9 is REL-a8's), progress, CHANGELOG.

**M4-d2 - PlasmaCut-01 headless, complete (S, builds the app; tests and files only).** Depends on: M4-d1b, M4-a1 (4-retry limit, ERR names in the log), M4-a2a/M4-a2b and M4-a3a/M4-a3b (signals, rules, `\MaxTime`), M4-c3 (canonical log), M3-c6 (fly-by on joint moves before the goldens, D26).
- Variant stations and scripts; golden files (`OPENSTATION_BLESS=1`, note in the commit message); `expected.json` nominal values (`nominal_s` from the first verified run, with the commit in `measured_with`).
- Tests: `sc_m4_01_plasmacut_runs_headless_with_every_assertion` (checks 1-7, golden, two runs identical after fresh opens), `northstar_cli_log_equals_in_process_log` (spawns `env!("CARGO_BIN_EXE_openstation-app")` with `--script` on a copy of `run.oscmd` whose output paths point into the test's scratch folder; `current_dir` = repo root; compares the log file bytes with the in-process run), `sc_m4_01_plasmacut_arc_retry_variant` (handler, one RETRY, extra events `doTorchOn 0` / `doTorchOn 1` 0.5 s apart, then `diArcOk 1` 0.3 s later; the motion is unchanged and the robot stands still during the handler, so assert cycle time = the nominal run's cycle time (measured in the same test) + 2.0 s timeout + 0.5 s re-strike delay, within 1e-6 s), `sc_m4_01_plasmacut_arc_fails_variant` (via `--script variants/arc-fails.oscmd` with `simulate allow_failure=true` then `sim.expect`: run error names `ERR_WAIT_MAXTIME`, the I/O trace ends with `doTorchOn 0`, no `MoveC pH3E90`/`pH4*` mark exists).
- SC-M4-01: GIVEN `e2e/northstar/plasmacut-01/station.ostation` (IRB 4600-40/2.55, RobotWare 6.10.01, STEP plate, runs its code, rules arc +0.3 s / off +0.05 s) WHEN it is opened and `simulate` runs headless (in-process and `openstation-app --script e2e/northstar/plasmacut-01/run.oscmd`, which ends with `sim.expect`) THEN the build is clean, the 16 I/O events come in order with exact delays, the robot ends at `pH4App` in conf `[0,0,2,0]` (0.001 mm / 0.001 deg), the cycle time is >= 14.0048 s and within 2 % of nominal, each cut's TCP computed from the joints lies on its CAD rim (0.01 mm, sweep >= 359.9 deg), each pierce target equals its CAD centre bit for bit, the log equals the golden and repeats byte for byte across two fresh opens and a separate process; the two variants retry once and stop with `ERR_WAIT_MAXTIME` respectively. TAGS: M4 north-star headless.
- CI: runs in the `check` job on all three systems; quote the CI output for these tests in progress.md before ticking the headless M4 box (together with M4-d3).

**M4-d3 - PickAndPlace-01 headless (M, builds the app; tests and files).** Depends on: M4-d2, M2-d3 (IRB 1200 model and `station.new robot=`), M4-b1a/M4-b1b and M4-b2 (ISignalDI, CONNECT, IDelete, TRAP delivery during motion), M4-c3, M3-c6.
- `samples::pickandplace_01` and `pickandplace_01_bare`, station files, rules, `expected.json`, golden, `run.oscmd`; confdata from `reach.check`.
- Tests: `sc_m4_04_pickandplace_runs_headless_with_every_assertion` (checks 1-5 and 8), `pickandplace_io_order_is_the_same_at_25_50_75_100_percent`.
- SC-M4-04: GIVEN `e2e/northstar/pickandplace-01/station.ostation` (IRB 1200, gripper, two work objects, photo-eye on `diPartPresent`, rules) WHEN `simulate` runs headless THEN the first wait times out once with `ERR_WAIT_MAXTIME`, one RETRY, the part arrives, the gripper closes, exactly one unexpected-sensor TRAP line `Unexpected sensor signal, count 1` appears during the transfer, the I/O trace equals the expected 8 events in order, the robot ends at `pPlaceApp`, cycle time within bounds, log equals golden and repeats. TAGS: M4 north-star headless trap retry.
- CI: `check` job, all three systems. Closes, with M4-d2's CI output, the headless M4 box.

**M4-e1 - The demos through the window: live run, speed override, signal panel (M, builds the app).** Depends on: M4-c5 (host, `HostView`, `controller.*` commands), M4-c6 (the Controller tab on the host: Start = live run at real-time pace, speed slider, robot drawn from `HostView::joints_rad`, finished live runs in the Simulations manager), M4-a3a/M4-a3b (I/O model and I/O tab), M4-d2 (M4-d3 for the PickAndPlace half), M2-a5 (`ui::testkit::Headless`).
- The I/O tab shows live values from `HostView` events during a live run (add `HostView::signal_values()` only if needed) and forced inputs go through `io.*` commands; dev flags `--run-live`, `--speed`, `--run-log`, `--pace-log`, `--exit-after-run` in `main.rs`/`ui.rs` (Startup), each verified with a smoke shot. These are developer flags like `--smoke`/`--demo-*`, not user features, so they need no engine command; `--run-live` and `--speed` drive M4-c6's Controller tab (its Start and speed slider, which issue `controller.load`, `controller.start`, `controller.speed pct=`), so the window check exercises the same path a user clicks. The window run must start from the opened file's joints (section 3). Structural files: `ui.rs`, `main.rs`.
- Tests (`tests/northstar.rs`): `sc_m4_05_window_host_log_equals_headless_at_100_and_50` (both demos, irregular chunks incl. a 250 ms stall), `sc_m4_05_mid_run_override_change_is_logged_and_replays_headless`, `sc_m4_05_published_joints_follow_the_logged_trajectory`, `sc_m4_05_signal_panel_shows_rule_inputs_at_their_times`. They need no display and run in the `check` job on all three systems.
- SC-M4-05: GIVEN either north-star station WHEN it runs through the window's controller host at real-time pace at 100 %, at 50 %, and with the override changed to 50 % mid-run THEN the canonical log bytes equal the headless run with the same override (and the same change at the same virtual time), motions take longer at 50 % while waits and rule delays do not, the I/O order is unchanged, the published robot joints match the run's trajectory at every frame, the signal panel shows each input when its rule fires; the launcher's window check (L2) passes at 100 % and 50 %. TAGS: M4 north-star window override signals.
- Docs: USER_GUIDE (live run vs playback, speed override, signal panel), progress with the L2 output quoted.

**M4-e2 - Launcher window check and its CI step (S, scripts and CI; runs the app).** Depends on: M4-e1.
- `openstation.cmd northstar` and `openstation.sh northstar` (parity; every launcher package edits both scripts, F18), as described in §7 L2, with `--no-pace-gate`; `doctor` lists it. Mind the PowerShell encoding pitfalls (BOM, quotes). No other script package in the same wave.
- `.github/workflows/ci.yml`: a step in the `e2e-smoke` job on all three systems runs `northstar --debug --no-pace-gate` (Linux under `xvfb-run -a`). Whether the launchers run unattended on the CI images is [UNVERIFIED] until the first CI run; if one does not, run the same app flags and `cmp` from the CI step and record why.
- Evidence: quote the development-PC run (pacing gate on) and the CI step's output for each system in progress.md.

**No packages here for M5, M6, M7.** M5-c2 (`m5-visual.md`, SC-M5-08/09), M6-c2 (`m6-rws.md`, SC-M6-03) and M7-a6 (`m7-backup.md`, SC-M7-19) own them (section 9). This brief's deliverables they consume: the `.mod` originals, `station.ostation` and `bare.ostation` per demo, `expected.json`, the goldens, `RunFacts` + `expect::check`, `sim.expect`. M6-c2 also consumes `station_source`, `run_station` and `RunConfig` (M4-d1a) for SC-M6-03's upload bytes and reference run. The requests to pass on: M5-c2 scripts live in `e2e/northstar/<demo>/build.oscmd` and must not promise byte-equal logs unless the generated text equals the original (`where` fields); M6-c2's SC-M6-03 compares the RWS-observed I/O trace, cycle time and final joints with `run_station`'s reference run, its times coming from the mock-only `os-vtime` span (R20), and states that it proves the transport path, not a real controller's timing (D21; checking the same values with `expect::check` is optional); M7-a6 adds `sim.expect` after its restore.

## Risks and what stays [UNVERIFIED]

- **Golden churn**: every VC timing change rewrites both goldens. Mitigation: bless is one command; `expected.json` guards keep meaning. Each bless needs a note in the change (testing.md, D18). Blessing after M3-c6 (D26) avoids one known re-bless.
- **Merge order**: M4-d does not edit `exec.rs`, but M4-d2/d3 can only finish after the D2 chain (M3-c1..c6, M4-a1, M4-c2, M4-c3, M4-a2a/b, M4-b1a/b, M4-c4) and M4-c5, M4-a3a/b, M4-b2; M4-e1 also waits for M4-c6 (the Controller tab).
- **M5 feasibility**: AST equality requires the visual tools to express handlers, TRAPs and `\MaxTime`; if M5-a/b stop short, SC-M5-08/09 stay open honestly (owned by `m5-visual.md`).
- **Declaration order vs M5-a2** (section 8): if M5-a2 places carried declarations differently, the `.mod` files and goldens change once (rebless with a note).
- **Start joints**: any code path that moves the robot between `open` and a compared run (playback, `simulate` end pose, `robot.joints`) breaks byte equality; the tests always reopen. A future "start pose" feature would remove this trap (not needed now).
- **Cross-platform bytes** (N10): station files and possibly the last bit of joints on Linux/macOS; settled by the first CI run, with any decision taken to the user.
- **[UNVERIFIED]**: the launcher window check unattended on the CI images until the first CI run; the pacing gate on CI runners (not gated there, N8); the IRB 1200 reach of the draft layout until M2-d (N4); override-on-ongoing-move semantics (N7, M4-c S1); all cell timings (N1) by design; the mock's fidelity to a real controller (M6): SC-M6-03's timing rests on the mock-only `os-vtime` span (R20), so it proves the transport path only; a real controller running these programs (A29 family). The headless and L1 checks are verified only once a CI run's output is quoted.

## Questions for the user

1. **Which IRB 1200 for PickAndPlace-01?** Both variants are in M2-d's plan (7/0.7 and 5/0.9, Fact 11). Recommendation: IRB 1200-7/0.7 (compact; the draft layout uses under 500 mm of its 703 mm reach). Not blocking: the layout suits both. (Also in the critic's merged question on M2 robots.)
2. **May the window check (L2) open real windows for about a minute in `openstation.cmd northstar`, run at M4-e's integration, on request and in CI's `e2e-smoke` job, instead of inside `cargo test`?** Recommendation: yes; `cargo test` keeps the windowless chunk-independence test (L1).
3. **Should the two north-star stations also be the bundled samples under File > Open sample (REL-a5)?** Recommendation: yes; they are synthetic, already tested, and give a first run that reaches a simulation.
4. **May the north-star originals follow the visual generator's shape?** This is `m5-visual.md` Question 1 (paths without parameters, approach points as declared targets, the generator's declaration order, confs from OpenStation's reach check). The drafts in section 8 already follow it. Recommendation: yes; answer it once for both briefs.

## Reconciliation notes

- D20 / C25: `run_station` and `station_source` are the one station-run entry point; M4-c5's `simulate_with` and `vcbuild.rs` call them (sections 2, 3, 7; M4-d1a files and test `simulate_with_and_the_host_builder_use_the_same_source`).
- C19 / D28: `io.signal ...` replaced by `io.signal.add names= type=` and `io.react when= becomes= after= signal= value=`; `controller.log hash=true` replaced by `controller.execlog hash=true`; `sim.expect` and `program.runs` recorded as owned here; `station.new robot=` (M2-d3) and `robotware=` (M2-a4) used as their owners name them.
- C14 / D30: claimed-id list says SC-M2-21 (M2-d), not SC-M2-14; SC-M7-19's test is `sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical`.
- C16: the M7 section uses m7-backup's test name; the check-7 request dropped because M7-a6 already includes it, `sim.expect` request kept.
- D21 (supersedes the critic's Q12 recommendation): the M6 section rewritten: mock backed by a `RobotController` with the virtual controller behind it, I/O trace and timing asserted through the RWS client; `expect::check` takes neutral `RunFacts` (usable on RWS-observed runs, optional for M6-c2, see L5 below); "present key without data is a finding" rule and test added.
- D26: goldens blessed after M3-c6; M4-d2/d3 depend on M3-c6; note that neither draft has a MoveJ-to-MoveJ corner (mixed corners stay stop points).
- D19 / C9 / F3: `.ostation` version taken at integration as highest plus one (expected 7), loader list test added; M4-d1a depends on M3-b4a/M3-b4b.
- D18 / C26 / S14: `OPENSTATION_BLESS=1` named as the convention, `compare_or_bless` prints the first differing line.
- D2 / C1 / F1: M4-d does not edit `exec.rs`; dependencies list the D2 chain; exec.rs line numbers flagged as moving.
- D31 / C10: the M5 comparison references `rapid_core::ast::normalize` written by M1-a1.
- D15 / C23 / S17: kinds stated (`program.runs` Edit, `sim.expect` File; `simulate`'s `log=`/`report=` declared as file parameters).
- D6 / C22: stated that this brief adds no network or spawn site in `src`.
- D11 / S1: the log hash uses the existing `backup::sha256::hex_digest`; moves with the others if `codec` is approved.
- D1 / C2: the M6 note says nothing here changes under the `controller-api` fallback.
- S12: M4-e1 uses M2-a5's `ui::testkit::Headless` for the I/O tab check where the model is not enough.
- U9: SC-M4-01/04/05 rows go into the roadmap feature-to-scenario table; the audit itself is REL-a8's.
- N1 / N3: "until a remote exists" removed; CI jobs named per check (`check` job for all cargo tests on three systems, `e2e-smoke` step for the launcher window check in M4-e2); "this PC" wording replaced by "the development PC"; N10 now settled by CI.
- Waves (critic section 5, W14-W16) and F4/F5/F11/F18: section 10 rewritten as the planned order with fallback rules; structural files named per package.
- Package split: M4-d1 split into M4-d1a (run path, about 800 lines) and M4-d1b (files, builders, expectations, about 1,200 lines), each ending compiling and tested; ids M4-d2, M4-d3, M4-e1, M4-e2 unchanged.
- Lead note L5 (mock): section 9's M6 paragraph rewritten to match `m6-rws.md` SC-M6-03 and M6-b2: the mock backed by a `RobotController` with the virtual controller behind it stands (D21); SC-M6-03 (`sc_m6_03_northstar_over_rws_same_trace_and_timing`) compares the RWS-observed I/O trace, cycle time and final joints with `run_station`'s reference run; times come from the mock-only `<span class="os-vtime">` (R20), so the scenario proves the transport path, not a real controller's timing; `expect::check` on RWS facts is optional; "M4-d1" in other briefs mapped to M4-d1a / M4-d1b; the no-packages paragraph and the [UNVERIFIED] list say the same.
- Lead note L5 (window): M4-e1 now depends on M4-c6 (Controller tab) as well as M4-c5; `--run-live` / `--speed` drive M4-c6's Start and speed slider (no second Start path); "What exists", section 7, section 10 and the merge-order risk name M4-c6.
- Lead note L2 (`CmdKind`): `program.runs` carries `kind: CmdKind::Edit` and `sim.expect` `kind: CmdKind::File` on their `api::Spec`; `simulate`'s kind stays ENG-1's; M4-d1a depends on ENG-1; M4-c5's `controller_specs_have_their_kind` added to the must-stay-green list. No interim exclusion list exists in this brief.
- Lead note L11: testing.md already names `OPENSTATION_BLESS=1`; section 5 says so and no package here edits testing.md.
- M4-c5 alignment: `program::station_run_options` (M4-c5's single options builder) is folded into `run_station` by M4-d1a, and `host_options_equal_simulate_options` stays green; `HostView` fields listed as M4-c5 defines them (`watch`, `log_len` included).
- Package ids aligned with `packages.tsv` and the owning briefs: M3-b4a/M3-b4b, M4-a2a/M4-a2b, M4-a3a/M4-a3b, M4-b1a/M4-b1b in dependencies and references; section 10 defers wave numbers to `packages.tsv`.
- Lead notes L1, L3, L4, L6-L10, L12, L13 checked: nothing in this brief touches their subjects beyond what already matches (M4-e2 only adds a step to the existing `ci.yml` `e2e-smoke` job; the M5 comparison already uses M1-a1's `rapid_core::ast::normalize`; the demos use no VelSet, PathAccLim or SingArea).
