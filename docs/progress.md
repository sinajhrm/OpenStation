# Progress Log — session summaries

**Read when:** session start (always, with [roadmap.md](roadmap.md)). **Update:** session end (always) — this is a CLAUDE.md rule, not a courtesy.
**Related:** [roadmap.md](roadmap.md) · [../CLAUDE.md](../CLAUDE.md) (Current status line)

## Format (latest session at the top)

    ### Session <date> — <focus>
    - Done:
    - Stubbed (honest):
    - [UNVERIFIED]: (anything you could not actually run)
    - How to run what exists (verified this session):
    - Next:

## Log

### Session 2026-12-24 (m) — round 14 of the completion plan: 8 packages

Request: build the fourteenth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's changes, commits and decisions: decisions.md, "Round 14 of the completion plan — 2026-12-24 (m)". Working rule 11 and lead notes L28 and L32 hold for all of them. Golden files written in this round, each in a debug build on the development PC, the machine that wrote every golden file: PlasmaCut-01's golden log and report (M4-d2), PickAndPlace-01's (M4-d3), and, written again by M4-c8, the app's traces `sensor_trap` and `timer` and PickAndPlace-01's golden log; they compare within the close hold elsewhere. No golden file of the virtual controller changed.

- **Done:**
  - **M4, virtual controller:**
    - M4-d2: PlasmaCut-01 headless, complete: its canonical execution log and report are golden files under `fuzzkit::golden` (the close hold reads a canonical log as numbers in full, so the helper is unchanged); `expected.json` holds the nominal cycle time 15.770688 s; two failure variants as station, script and expectations files, `arc-retry` (the arc answers late once; the handler strikes again and `RETRY` succeeds) and `arc-fails` (the run stops with `ERR_WAIT_MAXTIME`); the run repeated on one application, in another and in a separate process, byte for byte; SC-M4-01 complete (`tests/northstar.rs`, five new tests).
    - M4-d3: PickAndPlace-01 headless on the IRB 1200-7/0.7: station and bare station built through the engine, expectations, script, golden log and report; the first wait times out once, `RETRY`, a TRAP reports the stray object during the transfer; the I/O order the same at 25, 50, 75 and 100 % speed; PickPlace01's configurations taken from the reach walk (they were placeholders); N4 settled (all six moves reached as planned); SC-M4-04 (`tests/northstar.rs`, four new tests).
    - M4-c8: an event after a trap routine has returned (a scripted input, a pulse's end) is logged at the place the trap routine interrupted, the wait or the move, not at the `TRAP` line (Kernel p. 117); two tests in `crates/virtual-controller/tests/interrupts.rs`; `sensor_trap.trace`, `timer.trace` and PickAndPlace-01's golden log written again (only those records' routine and place changed); closes M4-b2's finding 6.
  - **M5, visual programming:** M5-a2a: the station program holds a whole RAPID module (statements as written, routine data, ERROR / BACKWARD / UNDO, trap routines, a `main` of its own or none, module attributes, the declarations' order and text, a move's own tool and optional arguments); the generator writes them back in the module's order and is byte-identical for every station that uses none of it; station file version 8 (`V_LOSSLESS`), written only for such a station; a call keeps its place among instructions; `path.main` refuses a trap routine; 27 new tests. Nothing fills the new places from the window or a command yet (M5-a3, M5-b2a, M5-a2b).
  - **M8, the assistant:**
    - M8-5b1: read-only subagents on copies of the station: the `agent` tool, three built-in definitions (`explore`, `reach-check`, `rapid-draft`) and the user's in the `agents` folder (a changing tool refused), at most three at once, the chat's Stop ends them, one shared ledger so a chat's budget covers its subagents, their requests in the chat's sent-data log, `ai.agent.list`, `ai.agent.run`, rows in the Assistant panel, `--demo-menu aiagents`; SC-M8-07's subagents part.
    - M8-5b2: one event bus (`events.rs`) and the user's hooks (`station.opened`, `station.saved`, `export.before` and `tool.before` with `blocks`, `simulation.finished`), `hook.add|list|remove|enable|disable|test`, `program.check strict=true`, Preferences ▸ Automation ▸ Hooks; Export geometry, the program package and Write backup through the engine; `--demo-menu aihooks`; SC-M8-07's hooks part.
    - M8-2a10: each provider's models list (`ai.models`, kept in `ai-models.json`), a chat's context window from what the provider reported, the header's Model picker and Effort control (`ai.model effort=default`), open chats follow a new model or effort, Preferences' Models section and **Summaries by**, the price table with its sources, the ribbon's **Models**, `ai.budget summary=` (a cheaper model for summaries, the chat's own model when it cannot).
  - **Release:** REL-a5: PlasmaCut-01 ships inside the program and opens as a station saved nowhere (`sample.open`, File ▸ Open sample, Ctrl+Shift+F1), a welcome card on the first start (`welcome show=`; Help, Welcome at the foot of the File menu), a hint strip and an outlined Run until the first run; File ▸ Open sample cell and `--sample-cell` through `sample.open name=cell`; README's first-start line; SC-M0-02 (`tests/first_run.rs`).
  - **The lead's changes at integration:** M4-d2, M4-d3, M8-5b2, M5-a2a and M4-c8 unchanged; M8-5b1: keep-both merges with REL-c3b in `api.rs`'s module list and `i18n.rs`; REL-a5: keep-both merges with M8-5b1 and M8-5b2 in `api.rs`, the window's fields in `ui.rs`, the demo scenes (57) and `i18n.rs`; M8-2a10: built beside M8-5b1, the chat's models lists and summary model travel in the session's parts (a subagent gets its parent's lists and summarizes with its serving model), the summary's budget check holds the shared ledger only while it reads and bills the parent chat for a subagent, both window commands kept (20), and the lead's narrow-panel test uses a tall window.
  - **The lead's own commits:** `6e8763b` and `8cb7b03` (CI requires the headless view's picture on Windows and Linux, then macOS: `OPENSTATION_TEST_GPU=1`); `63838fa` (lead note L44: M4-c8, the GPU rule, macOS runners; 222 packages); `f191114` (a subagent's row stays inside the Assistant panel: one header line with the arrow, a spinner and the title cut with "…" to the width, the whole title on hover, its tool calls under it; its answer as Markdown, a RAPID draft as a code block with Copy and Open in Code tab; `a_subagent_row_stays_inside_a_narrow_assistant_panel` failed before with "drawn 366.40625 wide in a 320-point dock"); `b429f31` (the menu bar names an unsaved sample "(sample)" as the title does; `sc_m0_02_welcome_card_opens_the_sample_in_the_window` checks it and failed first); `52afba0` (lead note L45; M5-a2b's brief gains the refusal of a call of a trap routine and the test `calling_a_trap_routine_is_refused`); `4f9315d` (controller-comms' `silent_controller_times_out_message` waits up to its usual 10 s until the failed connect's logout is in the mock's log; it failed once on macOS in CI run 51676050905; no behaviour changes); round 13's docs `7fb7864`.
  - **The lead's decisions** (L44, L45): station file version 8 for M5-a2a (D19); M5-a2a's open item 11 (a call of a trap routine from another path is not refused) goes to M5-a2b; M4-c8 after M4-d3, `OPENSTATION_TEST_GPU=1` on all three systems, a macOS job without a runner re-run with `gh run rerun --failed` and a package's macOS line the placeholder until a run has it; the two window defects the screenshots found fixed on main (`f191114`, `b429f31`).
  - **Boxes:** one ticked by the lead: M4 box 1, "The north-star demo … runs headless in CI, asserting final joint state, complete I/O trace, and cycle time within tolerance.", on CI run 51676050905 (commit `b429f31`), the same lines in the Windows, Linux and macOS jobs: `test sc_m4_01_plasmacut_runs_headless_with_every_assertion ... ok`, `test sc_m4_04_pickandplace_runs_headless_with_every_assertion ... ok`, `test pickandplace_io_order_is_the_same_at_25_50_75_100_percent ... ok` (`crates/openstation-app/tests/northstar.rs`); M4-d2's tests also passed on all three in run 51661138629; run 51676050905 is marked failed by the unrelated macOS flake fixed in `4f9315d`. Advanced, still open: M8 stage 5 (subagents and hooks parts), the release box of a fresh user's first run (SC-M0-02 its automated part), M5's round-trip and visual-build boxes (M5-a2a's groundwork). 30 boxes open: M0 0, M1 0, M2 0, M3 0, M4 2, M5 2, M6 3, M7 2, M8 17, release 4.
  - **Screenshots** (the lead, the debug program in a real window): `--demo-menu aihooks` at `8fb9341` (Preferences at Hooks with `check-before-export` and `after-run`, the form, "Settings in memory: hooks are kept for this run only."); `--demo-menu aiagents` at `8fb9341` (the panel's content drawn past the dock's left edge, fixed by `f191114`: the panel fits, a long title ends in "…", the draft is a RAPID block); `--demo-menu welcome` at `2bc24f1` (the card over the 3D view, three buttons, "Open the sample station" in the accent colour, "Show this at start" ticked); `--demo-menu sample --demo-sim 0.6` at `2bc24f1` (the robot, the table and the plate with four hole paths; "Done: 15.77 s. Next: change a speed in Paths and run again, or open the Code tab."; Run no longer outlined; the menu bar's name without "(sample)", fixed by `b429f31`); `--demo-menu aiproviders` at `a494bee` (the Models section: 11 models, the picker on claude-opus-5-5, "context 1000000, output 128000"; Summaries by and the price table below the fold, not looked at); `--demo-menu assistant` at `a494bee` (the header's Model row and Effort control, Plan / Ask / Auto, the context meter, the AI request card). M4-d2, M4-d3, M5-a2a and M4-c8 have no window part of their own.
  - **CI:** run 51661138629 (commit `7fb7864`: round 13's docs with `6e8763b`, `63838fa`, M4-d2 and `8cb7b03`): green on all three systems on the first attempt (Windows 3 404 passed, Linux 3 390, macOS 3 390, 0 failed), the credential-store and benchmark jobs green, the smoke run's network report `{"attempts":[]}` on all three, `offscreen_view_matches_the_window_picture` ok on all three under `OPENSTATION_TEST_GPU=1` (the first run that requires the picture on all three). Run 51676050905 (commit `b429f31`): Windows 3 517 passed, 0 failed; Linux 3 503 passed, 0 failed; macOS 3 502 passed, 1 failed (`silent_controller_times_out_message`, the timing flake fixed by `4f9315d`), so the run is marked failed; the credential-store job green; the benchmark job green (`bench_gate: parse/module_5023_lines mean=+0.75% lower_bound=+0.30% confidence=95% limit=+20% result=ok`, `parse_budget: lines=5023 median=14.74ms min=14.29ms max=16.49ms budget=100ms`); the network report `{"attempts":[]}` on Windows and Linux (the macOS smoke step skipped after the failed Test step); the offscreen picture test ok on all three. The CI run of commit `4f9315d`: run 51679027901 green on Linux (3 505 passed) and macOS (3 505 passed), 0 failed, with the smoke run's network report `{"attempts":[]}` and `offscreen_view_matches_the_window_picture` ok on both; on Windows 3 517 passed and 1 failed (`controller_tab_buttons_run_engine_commands` read the pace before `controller.pace`'s change had reached the window's controller; fixed on main by `f43e8a8` after this round: the command now answers when the controller has the pace), so the run is marked failed; `silent_controller_times_out_message` and the north-star tests passed on all three.
  - **Plan changes by the lead:** L44 (M4-c8, the picture rule, macOS re-runs) and L45 (station file version 8, the trap-call refusal to M5-a2b, the two window defects, the first run with the picture on all three). `packages.tsv`: 222 rows; 158 `done`.
  - Every package that added tests showed that they can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 14.
- **Stubbed (honest):**
  - M4-d2, M4-d3, M4-c8, M5-a2a, REL-a5, M8-2a10: nothing of their lists. M5-a2a's places are filled by nothing in the window or a command yet (Code to station by statements M5-a3, commands M5-b2a, tree and clipboard M5-a2b; until then only a version 8 file written by hand holds them); a call of a trap routine from another path is not refused yet (M5-a2b, L45); a path run alone still refuses a path without moves or calls, also one with statements.
  - M8-5b1: `ask_headless` not rewritten on top of `run_helper`; `trial_copy` still keeps the clip and the kept previews (the subagent's copy clears both on top); the SC-M8-07 window half through `Headless::start_agents_demo`, not `run_demo`; the process-wide shared ledger instead of one in the window, the session (not the window) collects the answers, and the panel row is `ai.agent.run`'s card.
  - M8-5b2: the brief's guard "without `strict` the file is written" cannot hold (every export refuses a program that does not build); Export modules and the program written into a backup fire `export.before` from the window (no engine command yet); the Write backup button's file dialog is not driven (its test runs the call the button runs); the window half through `Headless::start_hooks_demo`; `backup.restore open=true` and `import` fire no `station.opened`.
- **[UNVERIFIED]:**
  - CI: M4-d2 is settled on all three systems by run 51661138629. M4-d3, M8-5b1, M8-5b2, M5-a2a, REL-a5 and M8-2a10 are settled on Windows and Linux by run 51676050905; on macOS their tests passed in the same run (one unrelated test failed there) and the macOS smoke run waits for the CI run of `4f9315d`. M4-c8 (and PickAndPlace-01's golden log as it wrote it again), lead note L45 and `4f9315d` wait for the CI run of `4f9315d`: run 51679027901: Linux and macOS green (3 505 passed each), Windows 3 517 passed and 1 failed (`controller_tab_buttons_run_engine_commands`, a `controller.pace` race fixed by `f43e8a8` after this round); M4-c8's golden log (`sc_m4_04_pickandplace_runs_headless_with_every_assertion`) and `silent_controller_times_out_message` passed on all three. Settled at integration: the launcher's `smoke` and `doctor` for every package; the windows the lead looked at (above).
  - M4-d2, M4-d3: whether the station files matched byte for byte or only within N10's mesh tolerance on Linux and macOS (their tests passed; a passing test prints no note).
  - M4-d3: a real controller running PickAndPlace-01 (A29 family); every cell timing is invented by design (A-NS6) and stays so.
  - M4-c8: the changed records on Linux and macOS (they hold no new number) until the CI run of `4f9315d`.
  - M8-5b1: a real model choosing to ask subagents, and their answers (scripted models only).
  - M8-5b2: the hook line under `> simulate` in the real window's Command line, not reported in the lead's screenshot (the window test `sc_m8_07_the_window_shows_the_hook_line_and_the_hooks_preferences` checks it without a renderer).
  - M8-2a10: every live models endpoint (Anthropic, OpenAI, Gemini, compatible servers); Gemini's paging and `models/` prefix (two `// ASSUMPTION:` lines); Gemini on Vertex and `{base}/models`; the header's model and effort controls and Preferences' picker not clicked in a test (their commands are tested); the Summaries by field and the price table in the real window (below the fold).
  - REL-a5: the outlined Run button and the strip "Press Run (F5) to simulate the cutting program." before the first run (the lead's screenshot shows the Done strip and Run without its outline; none was taken without `--demo-sim`); the 30-minute trial by a person on an installed copy (needs the CI-built installers and a tagged build).
  - Nothing in this round used the network, a real key store, a real controller or a live provider. Still [UNVERIFIED] across the project: every live-provider, AWS, Google Cloud, Azure and real-controller fact; the items listed in sessions (a) to (e) of 2026-12-23 and (a) to (l) of 2026-12-24. The version stays 0.0.1.
- **Figures the packages measured** (in their own runs on the development PC with other work running, not at integration):
  - M4-d2, the committed runs: PlasmaCut-01 `ran main: 15.8 s of robot time`, the nominal cycle 15.770688 s; `arc-retry` 18.270688 s (the nominal plus 2.0 s plus 0.5 s); `arc-fails` stops after 13.2 s of robot time with `ERR_WAIT_MAXTIME`.
  - M4-d3, the committed run: `ran main: 4.7 s of robot time; no collision in 138 positions (0.01 s)`, cycle time 4.704044 s; the unexpected-sensor line at 3.219174 s, during `MoveJ pPlaceApp` (3.133 s to 3.577 s).
  - M5-a2a, a large station (1 000 and 4 000 moves), optimized, before and after: generate 78.5–85.4 / 78.6–80.1 ms and 355.1–553.6 / 333.1–340.0 ms; save and load within the noise; the same sizes of RAPID and station file; no difference a user sees.
- **How to run what exists:**
  - The integration checks (Windows, the development PC, the golden files held exactly with `OPENSTATION_GOLDEN_EXACT=1`; `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and clippy for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` clean at each state; Rust 1.101.0's clippy for Windows clean at `864e8f1`, `8fb9341`, `2bc24f1` and `52afba0`): `cargo test --workspace` 3 402 passed, 0 failed, 105 binaries at `864e8f1`; 3 479, 105 binaries at `8fb9341`; 3 515, 106 binaries at `2bc24f1`; 3 517 passed, 0 failed, 106 binaries at `a494bee`. The optimized run of `virtual-controller` and `kine` at `a494bee`: 618 passed, 0 failed, 18 binaries; 94 of 215 golden comparisons the same to the last character, the others within the close hold. Launcher at `8fb9341`, `2bc24f1` and `52afba0`: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed", network report `{"attempts":[]}`; `openstation.cmd doctor` printed "everything needed to build and run is in place.". After `4f9315d`: controller-comms `rws6_mock` 75 passed, the fixed test alone five times in a row. CI: as above; the run of `4f9315d`: run 51679027901: Linux and macOS green (3 505 passed each), Windows 3 517 passed and 1 failed (`controller_tab_buttons_run_engine_commands`, a `controller.pace` race fixed by `f43e8a8` after this round); M4-c8's golden log (`sc_m4_04_pickandplace_runs_headless_with_every_assertion`) and `silent_controller_times_out_message` passed on all three.
  - To try (taken from the packages' notes, not run at integration unless said; run by hand by a package only where its notes say so: M4-d2's, M4-d3's and REL-a5's `--script` / `--exec` lines, quoted in decisions.md; the window steps through the tests named and the lead's screenshots): from the repository folder `openstation-app --script e2e/northstar/plasmacut-01/run.oscmd`, `.../plasmacut-01/variants/arc-retry.oscmd`, `.../variants/arc-fails.oscmd`, `openstation-app --script e2e/northstar/pickandplace-01/run.oscmd` (exit code 0 when every expectation holds); `openstation-app --exec "sample.open; simulate; sim.expect path=e2e/northstar/plasmacut-01/expected.json"`; start OpenStation with no file (the welcome card), File ▸ Open sample, Ctrl+Shift+F1; in the Command line `hook.add name=after-run event=simulation.finished run=measure.list` then Simulate, `hook.list`, `ai.agent.list`, `ai.agent.run kind=explore task="Which paths are there?"`, `ai.models`, `ai.budget summary=none`; `--demo-menu welcome`, `--demo-menu sample --demo-sim 0.6`, `--demo-menu aihooks`, `--demo-menu aiagents`, `--demo-menu aiproviders`, `--demo-menu assistant`. Tests: `cargo test -p openstation-app --test northstar`, `--test first_run`, `--test assistant_extras`, `--test assistant_chat -- models summary`, `--lib -- program:: archive:: reach:: paths:: bulk::`; `cargo test -p virtual-controller --test interrupts`; `cargo test -p ai-core --lib -- models`. On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Running now (8 packages in five chains): M4-e1 (the north-star demos through the window, after M4-c8); M5-a3 then M5-a5; M8-4a2-1 then M8-4a2-2; M8-5a2 then M8-5a4; M7-a6 (the north-star backup, wipe and restore, which closes both M7 boxes). Ready and not started: M5-a2b. REL-b1b and M8-4a4 wait for the user (the installer answers; the one real install of the managed Python); LIC-2, M6-a4, M8-live-2b and M8-live-3 wait for the user (`with-user`).
  - Leftovers with their places: M5-a2a's open item 11 (a call of a trap routine from another path) in M5-a2b (L45); REL-c3b's two findings in M8-3a7; M4-c6's two in M4-e1; `dev.source.exec` on the window's thread until M8-6a2; the GUI subsystem's PowerShell caveat (REL-b1a; the user's answer to Question 9); the File menu is close to the 800-pixel window's height (REL-a5: the next entry should go into a submenu).
  - Open for the user (nothing waits for them except where named): the items of completion-plan.md's table "Still open for the user"; REL-b1a's Questions 9 and 11 (built as the lead's choice); M8-2a5b's question whether found-on-demand becomes the default for cloud providers.

### Session 2026-12-24 (l) — round 13 of the completion plan: 9 packages

Request: build the thirteenth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's changes, commits and decisions: decisions.md, "Round 13 of the completion plan — 2026-12-24 (l)". Working rule 11 and lead notes L28 and L32 hold for all of them; M4-b2 blessed three new golden traces of the app on the machine that wrote them, and no other golden file changed or was blessed.

- **Done:**
  - **M4, virtual controller:**
    - M4-b2: interrupts through the app. The I/O tab's Last run card and `io.trace` list, at their times, the trap routines, the interrupts that waited in the queue (IDisable, or a trap routine running) and those ignored while their interrupt slept (ISleep), with a line that counts both, for a station and an opened backup; `ISignalDI` / `ISignalDO` tested as signal uses; three golden traces with trap routines (`sensor_trap` during a linear move, `disable_window`, `timer`) and the four earlier I/O traces held by `fuzzkit::golden` (L32 point 3); SC-M4-03 (`tests/m4_signals.rs::sc_m4_03_sensor_trap_during_motion_and_disable_window`, station and backup, a second run byte for byte).
    - M4-d1a: a station can run its RAPID code as written (`program.runs from=code|paths`, the row **Runs the RAPID code as written** on Program ▸ RAPID, one undo step, station file version 7 written only for such a station); one station-run entry (`program::run_station`, `station_source`, `station_options`) for Simulate, `simulate`, a path's own run, `program.check` and the hosted controller; `simulate log= report= allow_failure=` (the execution log, a JSON run report, files written also when the program stops with an error); an AI client's call that names a file in a file argument asks in every mode; Synchronize to RAPID asks first for a code-run station; the diagnostics bundle's program row says what the station runs.
    - M4-c6: the Controller tab on the controller's host, the same for a station, an opened backup and a station file that links one: every button a `controller.*` command (Load, Start, Stop, Restart, the four steps, PP to Main and to a routine, mode, motors, the speed override, the pace); the live run moves the robot in the 3D view, and a run that ends is the last run, listed in the Simulations manager; Watch and Execution log cards (Copy, Export…, Hash); the Code tab marks the program and motion pointers and its right-click menu moves the program pointer to a line or watches a name; `controller.pp line=` without `to=`; a station Run tab Speed slider that Program ▸ Simulate runs at; a running program stopped when another source is opened; `--demo-menu controller`.
    - M4-d1b: the north-star demo PlasmaCut-01 as files under `e2e/northstar/plasmacut-01/` (program, station, bare station, `expected.json`, `run.oscmd`) and PickAndPlace-01's program, built by `samples.rs` through the engine; `sim.expect path=` checks the last run against an expectations file (RobotWare build, error, final pose and configuration, the complete I/O trace with sources, rule delays, cycle-time bounds, log texts, cuts on CAD hole edges, pierce targets on hole centres bit for bit); `openstation-app --script e2e/northstar/plasmacut-01/run.oscmd` runs and checks it headless; SC-M4-01's first part (`tests/northstar.rs`, 6 tests).
  - **M8, the assistant:**
    - M8-2a6: a tool's answer over 16 000 characters goes to the model cut with a handle, scrubbed of known keys first and never cut inside a mask or a name span; the new tool `read_more` reads on; the chat keeps the whole answer (2 MB a chat); `ai.result` writes it to a file; `ai.provider.add timeout=`; a provider that cannot be reached is said with its host and what to do, and the panel offers a provider on this computer (**Ask … instead**, `ai.fallback use= model=`), in the same chat.
    - M8-2a11: `view` without the window: under `--mcp --headless`, `--serve` and scripts the window's own renderer draws the 3D view offscreen (wgpu, no window, no new crate) and the picture is the window's within OpenStation's tolerances; the station's camera does not move; the no-adapter sentence; one frame builder for the window and the picture (`render::frame::station_frame`); the reference picture from `--demo-menu viewref`; `bottom` in the tool's sides; a CI step that prints "picture" or "no adapter".
    - M8-2a7: the change card's **Apply**, **Apply all in this chat** and **Skip**, with **Always allow <command>**; `ai.allow` rules from the command's kind (Edit commands only; files always ask); the sent-data log beside each chat (`ai.sent`, CSV or JSON lines, never a key, header or address path); `ai.context` and the meter's tip with the station and the attachments; Preferences ▸ AI providers' **Allowed without asking** and **Sent data**; `@module:Name` sends a module's RAPID (cut with a `read_more` handle when long).
    - M8-5a1: skills in the open Agent Skills format: a lenient front-matter reader of OpenStation's own, built-in, user and (switched on) other assistants' skills, the `skill` and `skill_read` tools in every tool mode, a skill loaded once per chat and kept word for word through a summary, five built-in skills, `ai.skill.list|show|new|enable|disable|reload|use|folder`, Preferences ▸ AI ▸ Skills, `/name` in the Assistant panel, `--demo-menu aiskills`; SC-M8-05's skills part (`tests/assistant_extras.rs`, 4 tests).
  - **Release:** REL-c3b: keeping or forgetting a key (Keep the key, Remove, `ai.key`, `ai.provider.remove` from the Command line or the local API) runs off the window's thread, one write at a time in the order started and never beside a read, with Cancel until the store is asked and "keeping the key in the key store…" on the provider's row; `ai.provider.remove` forgets the key under the provider's own id; in ai-core `SecretStore::get_fresh`, so every read of a sign-in on macOS and Linux sees what another OpenStation program wrote.
  - **The lead's changes at integration:** M4-b2, M4-d1a, M4-d1b and M8-2a7 unchanged; M8-2a11 with one keep-both merge of `i18n.rs`; M8-2a6: the window's `ai.result` for a chat that is not open was logged twice and now uses `api::run_unlogged` (the window test counts its lines once each); M4-c6: the window's station run keeps M4-d1a's `run_station` and takes the Run tab's override through `RunConfig::new("main", pct)`, keep-both merges in `api.rs`, `ui/controller.rs` and the demo scenes (52); M8-5a1: keep-both merges with M8-2a7 in `api/commands.rs`, `i18n.rs`, `assistant.rs`, `session.rs` and `ui/assistant.rs` (18 window commands), a message's body built as M8-2a7 builds it with a skill in use before it (53 demo scenes); REL-c3b: keep-both merges of `api.rs`'s module list and `i18n.rs`.
  - **The lead's own commits:** `10b9d53` (the I/O tab's Now column keeps one width per run, the table laid out again before a frame whose width changes is shown, a solid sideways scroll bar; `io_tab_now_column_keeps_one_width_while_the_playback_moves`); `4b1652f` (the Assistant's code blocks keep their lines and scroll sideways; `ui::markdown::tests::code_lines_are_not_wrapped_in_a_narrow_panel`, 8 rows instead of 2 without it); `0da8e38` (`--tab` shows the same tab for a station as for a backup; `tab_flag_shows_the_same_tab_for_a_station_and_a_backup`); `4616f3a` (ai-core's curl test waited for ever for a client a stopped curl never brought: CI run 51632989365's Windows job hung over 40 minutes in `curl::tests::no_curl_is_left_running`, cancelled by the lead, reproduced with the stop at 0 ms; the test server waits at most 20 s; `tests/http_local.rs` `a_silent_server_times_out` drops its server instead of joining it; no product code changed); `ad7f413` (CI: the Test step stops after 30 minutes, the job after 75; the Test step takes 4 to 7 minutes); `62cc729` (a program the window starts no longer holds a client's connection open: a `TcpStream::try_clone` copy is inheritable on Windows, which was the flake of `the_window_takes_mcp_over_its_local_api_port`; `serve_client` reads and writes through `&TcpStream`; `server::tests::a_closed_connection_is_not_held_open_by_a_child_process` fails with "Err(ConnectionReset) after 6.08s" with the copy back; `mcp_station` 60 runs, 0 failures, 1 in about 23 before); plan commits `ad14747` (L42, REL-c3b; 221 packages) and `edd50ad` (L43); round 12's docs `a501b57`.
  - **The lead's decisions** (L43 holds all but the M5-a2a one, which is the lead's decision recorded in decisions.md, round 13): station file version 7 for M4-d1a (D19); REL-c3b's two findings to M8-3a7 and M4-c6's two to M4-e1, Manual mode's 250 mm/s cap (S7) still the user's; M5-a2a runs on the stronger model as a delicate package; never `try_clone` a socket in code that runs in a process that starts programs.
  - **Boxes:** none ticked; no package's notes claim one. Advanced, still open: M4 box 1 (M4-b2, M4-d1a, M4-d1b; left: M4-d2, M4-d3 and the CI output), M4 box 2 (M4-c6; left: M4-e1), M8 stage 2 **Context.** (`@module:Name` in; left: its 2026-12-21 parts recorded with their tests), M8 stage 5 (the skills part). M8 stage 1's **Tools, resources, prompts.** box loses its note that `view` needs the window. 31 boxes open: M0 0, M1 0, M2 0, M3 0, M4 3, M5 2, M6 3, M7 2, M8 17, release 4.
  - **Screenshots** (the lead, the debug program in a real window): `--demo-menu io` after `10b9d53` ("1 (answered)" fits in the Now column, the solid scroll bar under the table); `--demo-menu assistantmd` after `4b1652f` (the RAPID block one statement a row, cut at the panel's edge, the heading on screen); `--demo-menu viewref` (the 3D view alone at 1280 x 800; the reference PNG holds a generated station and no text chunk); `--sample-cell --tab rapid` (the row "Runs the RAPID code as written" ticked and greyed out) and `--tab rapid` on the demo station (unticked and enabled); `--demo-menu controller`, station and `--sample-cell` (the State chips, pointers "MainModule:15 in Path_10" / "Service:5 in GoHome", virtual time 0.069 s; the Pace, Watch and Log cards below the fold at 1600 x 1000; the robot had barely moved; the status bar's engine sentence, whose window wording goes to M4-e1); `--demo-menu aiskills` (the five built-in skills ticked, "built in", New skill and Open folder greyed; the tool row "+ skill <skill_content name="openstation-plate">"); `--demo-menu assistant` (the align card with what it changes, "Always allow align", Apply, Apply all in this chat, Skip).
  - **CI:** run 51629227148 (commit `10b9d53`): Windows 3 269 passed, Linux 3 255, 0 failed, the credential-store and benchmark jobs green, network reports empty; its macOS job got no runner (queued 15 minutes, no steps, cancelled), so the run is marked failed. Run 51632989365 (commit `4b1652f`): macOS 3 256 passed, Linux 3 256, 0 failed, network reports empty, golden files the same to the last character 93 on macOS and 94 on Linux, the credential-store and benchmark jobs green; its Windows job hung in the curl test and was cancelled by the lead. Run 51641663542 (commit `4616f3a`, up to M4-c6 with the hang's fix): Windows 3 323 passed (the Test step 6.4 minutes), Linux 3 309, 0 failed, network reports empty, golden files the same to the last character 175 on Windows and 94 on Linux, `bench_gate: parse/module_5023_lines mean=-0.36% lower_bound=-1.07% confidence=95% limit=+20% result=ok`, `parse_budget: lines=5023 median=16.90ms min=16.60ms max=24.71ms budget=100ms`; its macOS job got no runner again. The CI run of commit `62cc729`: run 51654815738 green on Windows (3 399 tests) and Linux (3 385), 0 failed, in the credential-store job and in the benchmark job (`bench_gate: parse/module_5023_lines mean=-0.64% lower_bound=-1.13% confidence=95% limit=+20% result=ok`, `parse_budget: lines=5023 median=17.75ms min=17.38ms max=21.33ms budget=100ms`), the smoke run's network report `{"attempts":[]}` on both, golden files the same to the last character 175 on Windows and 94 on Linux; the headless view step printed "picture" on both (the iso view within 0.21 and 0.22 of 255 of the reference; Linux through Ubuntu's software Vulkan); its macOS job got no runner, and the lead re-ran it: green on macOS too (3 385 tests, 0 failed, the smoke run's network report `{attempts:[]}`, golden files the same to the last character 93, the headless view's picture within 0.24 of 255 of the reference).
  - **Plan changes by the lead:** L42 (REL-c3b; REL-b3's release workflow runs the release-build import test on the program it ships) and L43 (station file version 7 confirmed, leftovers placed, the hangs and the flake closed, the `try_clone` rule). `packages.tsv`: 221 rows, 222 with M4-c8 (lead note L44, after this round's docs); 150 `done`.
  - Every package that added tests showed that they can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 13.
- **Stubbed (honest):**
  - M4-b2, M8-2a6, M8-2a11, M8-2a7, M4-d1a, REL-c3b: nothing of their lists.
  - M4-c6: S7, the 250 mm/s cap of manual reduced speed, not approved and not built (the tab shows the 25 % rule, A-M4-c5-2); a run of one path (Simulate path) keeps 100 % (placed in M4-e1 with the window's wording of the controller's position, L43); the Simulations manager's runs keep 100 % too.
  - M4-d1b: `expected.json` has no nominal cycle time yet (written with the first verified run by M4-d2); the record-by-record comparison of a canonical log is left for M4-d2; PickPlace01's configurations `[0, 0, 0, 0]` are placeholders until M4-d3; PickAndPlace-01's station follows with M4-d3; File ▸ Open sample is a later package.
  - M8-5a1: `openstation-extensions` and `openstation-source-mode` are hidden placeholder skills, their text the owning packages'; the router knows `Skill` and `SkillRead` only (memory, subagents and external tools come with M8-5a2, M8-5b1 and M8-5b4a).
- **[UNVERIFIED]:**
  - CI: M4-b2 is settled on Linux and macOS by run 51632989365 and on Windows by 51641663542; M8-2a6, M8-2a11, M4-d1a and M4-c6 on Windows and Linux by 51641663542, macOS by run 51654815738's macOS job (green in its re-run); M4-d1b, M8-2a7, M8-5a1 and REL-c3b, and M4-d1b's N10 (the north-star station files' bytes on Linux and macOS), by the run of `62cc729`: run 51654815738: green on Windows and Linux (the headless view drew its picture on both), macOS green in its re-run. Settled at integration: the launcher's `smoke` and `doctor` for every package; the windows the lead looked at (above).
  - M4-b2: an optimized run of the app's tests; every interrupt semantic against a controller (the assumptions of M4-b1a and M4-b1b, U2 trap latency, U8 interrupt numbers).
  - M4-c6: the window on a real display with a real GPU during a live run (the frame cost is the headless window's); the Pace, Watch and Log cards and the robot part way along its path in the real window (not in the lead's screenshot).
  - M4-d1b: the station files' bytes on Linux and macOS (N10, A-NS5).
  - M8-2a6: whether a real model follows the note and calls `read_more`; the engine's `ai.provider.test` without a window against an unreachable provider; a real network that is off, through WinHTTP, in the panel; the panel's offer line in the real window (no demo scene shows it).
  - M8-2a11: the software fallback adapter (WARP, lavapipe) and the macOS adapter until a CI run prints "picture" there (`OPENSTATION_TEST_GPU` set nowhere); other graphics cards on Windows; a window whose surface offers neither `Rgba8Unorm` nor `Bgra8Unorm`; the saved look in `--script` / `--exec` pictures; `--serve` answering `view` over a socket.
  - M8-2a7: a real provider's requests through the sent-data log; the Preferences rows and the message menu's **What was sent in this chat** not driven in a window test (their commands are tested).
  - M8-5a1: real skills written for other assistants (A-S5-7); a real model choosing to load a skill; **Open folder** on macOS and Linux and on Windows outside tests.
  - REL-c3b: a real Keychain or Secret Service and its unlock dialog during a background write; two real OpenStation programs renewing one sign-in side by side (two `Cached` over one store in ai-core's tests); the "keeping the key…" row on a screen (not looked at by the lead).
  - M8-6a1's approval card in Ask mode in the real window (still not looked at).
  - The `mcp_station` flake was seen in two of the lead's full runs and in one package's runs before `62cc729`; none since.
  - Nothing in this round used the network, a real key store, a real controller or a live provider. Still [UNVERIFIED] across the project: every live-provider, AWS, Google Cloud, Azure and real-controller fact; the items listed in sessions (a) to (e) of 2026-12-23 and (a) to (k) of 2026-12-24.
- **Figures the packages measured** (in their own runs on the development PC with other work running, not at integration):
  - M4-c6, a frame with a live run in the headless window (pace 0.25): debug, still median 6.186 ms, live median 6.231 ms over 1 070 frames, largest 42.403 ms; optimized, still 0.457 ms, live 0.467 ms over 14 826 frames, largest 4.143 ms; a late frame costs what an early one does.
  - M4-d1a, a plain station run of the demo station (debug, best of the per-process minimums): 7.332 ms before, 7.428 ms after; medians 7.685 and 7.574 ms: no difference beyond the noise.
  - M8-2a11, the offscreen picture against the window's: mean difference 0.193, 0.195, 0.191 of 255 per channel and 0.0015 % far pixels (limits 4 and 1 %); another side gives 36.1, 35.2, 36.2 and 37.1 %.
  - M4-d1b, the committed run: `ran main: 15.8 s of robot time; no collision in 738 positions (0.01 s)`, cycle time 15.771 s, `sim.expect` 9 checks met.
- **How to run what exists:**
  - The integration checks (Windows, the development PC, the golden files held exactly with `OPENSTATION_GOLDEN_EXACT=1`; `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean at every state; clippy for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` clean at each; Rust 1.101.0's clippy for Windows clean at `10b9d53`, `4b1652f`, `a87b8f9`, `3c0027c` and `62cc729`): `cargo test --workspace` 3 268 passed, 0 failed, 102 binaries at `10b9d53`; 3 269 at `4b1652f`; 3 306, 103 binaries at `a87b8f9`; 3 321 at `3c0027c` (the run at `0da8e38` alone: 3 306 passed, 1 failed, the `mcp_station` flake); 3 388, 105 binaries at `e48f0ee`; 3 394 passed, 1 failed (the same flake) at `8b528e0`; 3 397 passed, 0 failed, 105 binaries at `62cc729`. The optimized run of `virtual-controller` and `kine` was not repeated (only the app's and ai-core's tests changed; 616 passed in round 12). Launcher at `a87b8f9` and `62cc729`: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed", network report `{"attempts":[]}`; `openstation.cmd doctor` printed "everything needed to build and run is in place". CI: as above; the run of `62cc729`: CI run 51654815738 green on Windows and Linux, macOS green in its re-run.
  - To try (taken from the packages' notes, not run at integration unless said; run by hand by a package only where its notes say so: M4-d1a's and M4-d1b's `--exec` lines, quoted in their notes; the window steps through the tests named and the lead's screenshots): `openstation-app --script e2e/northstar/plasmacut-01/run.oscmd` from the repository folder (exit code 0 when every expectation holds); `openstation-app --exec "station.new name=s; rapid.write text=\"MODULE M PROC main() Set doA; WaitTime 0.5; ENDPROC ENDMODULE\"; program.runs from=code; program.check; simulate log=out/s.log report=out/s.json"`; the Controller tab (Ribbon ▸ Controller: Load, Start, Step into, Watch, Hash) and the Code tab's right-click **Move the program pointer here**; `--demo-menu controller`, `--demo-menu aiskills`, `--demo-menu assistant`, `--demo-menu viewref --smoke-shot shot.png`; `openstation-app --mcp --headless`, then a `tools/call` of `view` with `{"view": "iso"}`; in the Command line `io.trace` after a run with interrupts, `ai.allow`, `ai.sent`, `ai.context`, `ai.skill.list`, `/openstation-reach Path_10` in the Assistant's input, `ai.provider.add preset=ollama timeout=900`. Tests: `cargo test -p openstation-app --test m4_signals`, `--test northstar`, `--test controller_services`, `--test headless_view -- --nocapture` (prints "picture" or "no adapter"), `--test assistant_chat -- huge timeout unreachable kept_result allow_rules apply_all sent_log module_mention`, `--test assistant_extras`, `--test ui_headless -- io_tab the_rapid_tab keeping_a_key tab_flag`, `--test mcp_station`; `cargo test -p ai-core --lib -- cached oauth::store curl`. On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Brought onto main after this round's cut, its docs follow in round 14: M4-d2 (PlasmaCut-01 headless complete: the golden canonical log and report, the nominal cycle time 15.770688 s in expected.json, the arc-retry and arc-fails variants; commit `864e8f1`), with `cargo test --workspace` 3 402 passed, 0 failed, 105 binaries, clippy clean for the three targets and with Rust 1.101.0 for Windows; and the lead's commits `6e8763b` and `8cb7b03` (CI requires the headless view's picture on all three systems) and `63838fa` (lead note L44: package M4-c8 for the trap log's place, 222 packages). Running now (6 packages in four chains): M4-d3; M5-a2a (on the stronger model, the lead's decision); M8-5b1 then M8-5b2; REL-a5 then M8-2a10. Ready and not started: M8-5a2, M8-5a4. REL-b1b and M8-4a4 wait for the user (the installer answers; the one real install of the managed Python); LIC-2 and M6-a4 wait for the user (`with-user`).
  - Leftovers with their places: REL-c3b's two findings in M8-3a7 (`ai.provider.remove` and the sign-in record; `ai.provider.list` on the window's thread); M4-c6's two in M4-e1 (a path's own run at the speed override; the window's wording of the controller's position); M4-b2's finding 6 (the execution log attributes an event after a trap routine returned to the trap routine; the virtual controller's; not placed in a package yet); M4-d1b's record-by-record log comparison in `fuzzkit::golden` (M4-d2, with the lead's decision); `dev.source.exec` on the window's thread until M8-6a2; the GUI subsystem's PowerShell caveat (REL-b1a; the user's answer to Question 9).
  - Open for the user (nothing waits for them except where named): the items of completion-plan.md's table "Still open for the user" (installer names and choices, REL-b1b; the one real install of the managed Python, M8-4a4; the Windows build without Microsoft libraries, LIC-2; the HTTPS session for OmniCore controllers, M6-a4; Manual mode capped at 250 mm/s; what a robot without a tool is checked with, M3-b4c built as the lead decided); REL-b1a's Questions 9 and 11 (built as the lead's choice); M8-2a5b's question whether found-on-demand becomes the default for cloud providers.

### Session 2026-12-24 (k) — round 12 of the completion plan: 11 packages; M2 complete

Request: build the twelfth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's changes and decisions at integration: decisions.md, "Round 12 of the completion plan — 2026-12-24 (k)". Working rule 11 and lead notes L28 and L32 hold for all of them; no golden file changed or was blessed.

- **Done:**
  - **M2, 3D station:**
    - M2-b5a: SC-M2-20's CPU half, `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part`: two headless windows hold a generated torus each (156 800 and 627 200 triangles); in all 20 combinations of display mode x selected x orbiting it counts per frame (no mesh handed over again, the renderer's meshes never dropped, edge list and pick tree never rebuilt, no exact-bounds walk; edges drawn in shaded-edges and wireframe only) and checks a same-run ratio of median frames ≤ 1.6 (measured again at most twice when over; the only check that sees an edge list built again on the CPU). The overlays painted after the scene are not run headless and not covered. Shown to fail on a per-frame vertex walk (2.48 to 2.53, and the counter) and on a per-frame edge list (2.77 to 2.96, the ratio only). Healthy spread on Windows, debug, under a concurrent build: max 1.30 (500 ratios), the whole binary max 1.23 (400); optimized max 1.45. Four test helpers in `ui::testkit::Headless`. Nothing in the program changed.
    - M2-b6: every station load is timed (`archive::load_file_timed`: read, parse, meshes, build, cell; the window adds swap and upload) and listed by `perf.report`, in the window until every mesh is drawn and without a window until built; the perf check (`openstation.cmd perf`, `--perf-check`) opens three generated stations through the window's Open (the demo, the demo linked to the synthetic sample backup, the demo with the 1M torus, at most 1 000 000 triangles asked for) and prints a line each with its own 1 s verdict (`--perf-out` lists them under `"stations"`); a station over 1 s is reported and the exit code stays the glTF run's. Every station passed, so neither fix of the brief was built: the station file's format did not change. `Mesh::display_edges_shared` removed (L37 item 1).
    - **The M2 performance box is ticked** (the lead's decision, below): **M2 is complete**.
  - **M3, kinematics and motion:** M3-b4c: a station robot without a tool is checked without the 50 mm stub (`collision::tool_body`: `Mounted`, `Stub` only with a backup open or linked, `Absent`); its base and links are checked, nothing beyond the flange, and link 6's last tip clearance before the flange's face is left out (the lead approved this deviation); a tip that leaves none of link 6 is refused; `bodies=tool`, `tool0` and the like are refused with the reason on such a station; the Collision matrix has no Tool row there; the demo station's run reports no collision, so the status bar keeps the run's sentence and the panel stays; `--demo-menu io` runs a plain `simulate` again. Tests: `collision::tests::{a_station_without_a_tool_has_no_stub, the_flange_face_is_left_out_by_the_tip_on_a_station_without_a_tool, a_tip_that_leaves_none_of_link6_is_refused, a_station_file_that_links_a_backup_keeps_the_stub}`, `tests/collision.rs::{the_demo_run_reports_no_collision, a_tip_that_leaves_none_of_link6_is_refused_by_the_engine, a_station_without_a_tool_refuses_the_tool_by_name}`, `ui_headless::the_demo_run_in_the_window_keeps_the_run_sentence_and_the_panel`; SC-M3-02's two tests unchanged.
  - **M4, virtual controller:** M4-c5: `virtual_controller::controller::VirtualController` implements `controller_api::RobotController` (load, program pointer to main / routine / cursor, start, stop and the four steps, speed override, motors, operating mode, signals read and set by hand, the watch with RAPID literals, state, events, pace); the machine gained the watch, cycles with a cycle stop (interrupts kept from one cycle to the next, A-M4-c5-4), a signal set by hand, a stop at `Break` for a run somebody can start again, limits per run; one host (`controller_host`) on a thread that follows the clock in the window and in place without one; fourteen `controller.*` commands for a station's program and an opened backup's task (`controller.wait until=` stops at an exact virtual time); `simulate speed=`; one options builder for every station run; run insights judge a move by the override it was planned with, and count a trap routine's wait inside a move once (L33 point 4). Scenarios SC-M4-20 and SC-M4-21; `tests/controller.rs` (19), 14 more in `tests/services.rs`, `tests/controller_services.rs` (16), one in `tests/m4_signals.rs`.
  - **M8, the assistant:**
    - M8-2a5b: a third tool mode, found on demand (`ai.model provider=<id> tools=full|deferred|compact`, Preferences ▸ AI providers ▸ Tools, kept per provider in `ai.json`); `tool_search` (answered in the session from the chat's deferred tools, with OpenStation's own scoring, never a hidden command) and `call_tool` (through the same tool layer as a direct call); requests built for the least able provider of their fallback chain; the meter counts the tools the requests send. The default stays "All" (the brief's Question 1 is open).
    - M8-2a8: per-chat instructions (`ai.instructions`, the panel header's **Instructions**), in the first message and later as a note, never in the system prompt, kept word for word through summaries, taken back with a declined first message, in the Markdown export; the documented names `ai.chat.new` and `ai.provider.test` beside `ai.new` and `ai.test`, which the panel and Preferences now run.
    - M8-2a9: pictures with a question (drop, **3D view**, **Paste picture** from the Windows clipboard's CF_DIB, **Picture…**, Ctrl+V; `ai.ask images=` and, in the window, `attached=true`), checked against Anthropic's documented 8000 px a side and Bedrock's 5 MB base64 cap (3.75 MB of file, "MB" read as 1 000 000 bytes, an assumption) and OpenStation's own cap of ten pictures a message (an OpenStation choice), the same limits applied to every provider (an OpenStation choice), and sent on every wire format; answers drawn by OpenStation's own small Markdown reader, laid out once and kept, with **Copy** and **Open in Code tab**; tool rows folded to one line; `--demo-menu assistantmd`.
    - M8-6a1: source mode's core, thirteen engine commands `dev.source.init|status|branch|list|read|search|write|edit|diff|commit|delete|abort-merge|exec`: a git checkout as it is or a private repository for sources without history, a branch `my/<name>` in its own git worktree, file tools inside the branch's folder only, a diff that stages nothing in the real index, commit (and a merge's end once no conflict marker is left), delete, exec; one guarded program start with an argument list, no shell; git only with subcommands that work on this computer and without prompts; offered to the built-in assistant only while set up, never to MCP clients, extensions or the local API. `tests/source_mode.rs` (12) and unit tests in `source`, `api::devcmds`, `agent`.
  - **Release:**
    - REL-c3: Preferences ▸ AI providers reads the key store on a thread of its own on every system ("checking the key store"; a failed read says so, with the reason on hover, and is asked again only when Preferences opens or a key is kept or forgotten); one check at a time, the start's included; `prime_secrets` at start when the assistant is on; the key field's tip names each system's store; the shared fake provider and SC-M8-30 (`tests/system_https.rs`: the system's curl, a streamed answer, Stop during a stream, a refused key).
    - REL-b1a: the optimized Windows program is built for the GUI subsystem (no console window from Explorer, a shortcut or the Start menu) and attaches to the console of a terminal that starts it before its first printed line, at `--mcp` and before a panic's message; console programs started from the window get `CREATE_NO_WINDOW`; a generated icon (`src/appicon.rs`, `examples/make_icons.rs`, `packaging/icons/`) in the title bar, taskbar and Alt+Tab; the subsystem checked by `tests/windows_imports.rs`.
  - **The window's own paths and the log:** ENG-3, seventeen repairs from the third reading: a typed key stays out of the log when Recheck adds to its refusal; name marks inside a name cannot end its span; `diagnostics.save`'s file name and Simulate path's start logged as the bundle rules want; the window's own branches of `open`, `recent.open`, `simulate` and the assistant's commands give the engine's refusals first and log each call once (`api::run_unlogged`); busy and stale background edits logged; names in other letters routed as in lower case; the AI clients' change check sees the simulated I/O, the RobotWare, main's calls, a path's calls and pinned configurations (with a guard over every Edit command); the automatic answer survives a background edit; reads keep the last run; a failing AI or local-API backup command keeps the typed queue; the collision check after a station run waits for a running one, follows `collisions=false`, checks a run stopped by a program error everywhere and never runs on the window's thread for `simulate speed=`; a too-big uv download says so; the I/O tab test settles before it clicks.
  - **The lead's changes at integration:** M8-2a5b, M8-2a8, M2-b5a, M3-b4c and REL-b1a unchanged except keep-both merges of lists (`i18n.rs`, the window test harness); M8-2a9: the `--demo-menu` list keeps M4-a3b's `io` and the package's `assistantmd` (50 scenes); M4-c5: keep-both merges (`simulate` keeps `collisions=` and `speed=`, a run at another speed adds the collision check's sentence; `AppAutomation` keeps `crash_reports` and `controller`; the two `controller-api` dependencies carry no version key, `release-check: ok`; the check on the window's thread for `simulate speed=` given to ENG-3 as its item 15); REL-c3: both sides of the Assistant panel's fields; M2-b6: both new end-to-end tests, both new lines of quality.md, SC-M2-20's status line merged; M8-6a1: `Session::with_source_tools` offers source mode's tools in every tool mode but the compact one (sent whole in the deferred mode), and keep-both merges of the `AppAutomation` fields, the module list, the file commands' cross-check (27 names) and the assistant's session builder; ENG-3: in the window's local-API path both changes kept (only a command that may change something catches the window up; source mode kept away from the local API's callers).
  - **The lead's own commits:** `3740825` (osclip's clipboard round-trip test runs only with `OPENSTATION_TEST_CLIPBOARD=1`, in a step of its own in CI's Windows job; testing.md names the rule); `998a9f3` (Rust 1.101.0's clippy: one closure for `bool::then` in rapid-core's constant folding and six closures passed by reference in the app, changed with no behaviour change; the development PC still builds with 1.100.1, the lead runs 1.101.0's clippy at integration); plan commits `65300fe` (ENG-3, L40), `a9fc83c` (ENG-3's items 15 and 16), `ae0bd55` (the package runner can resume an interrupted fix), `089ebf7` (L41).
  - **The lead's decisions** (L40, L41): M3-b4c's decision 2 approved; REL-b1a builds the brief's recommended answers to Questions 9 and 11 as the lead's choice (the user may turn either back; the PowerShell caveat stays in the user guide); a station run that stops on a program error is checked for collisions everywhere (ENG-3 item 14); M8-2a11's dependency on M8-2a10 relaxed; M4-c5's review fixed in a second attempt after an account usage limit stopped the first, its major findings checked again after the fix.
  - **Boxes ticked** (the lead's decision, on the evidence below): M2 "A ≥1M-triangle glTF loads in under 5 s and orbits smoothly at 60 fps (budgets in quality.md)." M2-b5a claims it in full as the second half of the reading settled on 2026-12-23 (L16, L39); its test `crates/openstation-app/tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part` passed on Windows, Linux and macOS in CI run 51616258219; the first half, the launcher's `perf` on the optimized build with vsync off, passed for both 1M-triangle models (round 11 and this round). **M2 is complete.** On-screen 60 fps at a 60 Hz display, other graphics cards and the timing on macOS and Linux stay [UNVERIFIED].
  - **Boxes advanced, still open:** M8 stage 2 **Context.** (tool search built; `@module:Name`, M8-2a7, left); M8 stage 6 (source mode's core; M8-6a2 to M8-6a4 and a real run left); M4's execution services through the engine (the window is M4-c6). No other note claims a box. 31 boxes open: M0 0, M1 0, M2 0, M3 0, M4 3, M5 2, M6 3, M7 2, M8 17, release 4.
  - **Screenshots** (the lead): `--demo-menu assistantmd` shows the answer as Markdown (the paragraph with inline code, the list with its nested item, the numbered steps, the RAPID block with **Copy** and **Open in Code tab**); its heading and the two folded tool rows lie above the visible part of the chat at the screenshot's size; long RAPID lines wrap inside the narrow panel. `--demo-menu io` with M3-b4c: the I/O tab stays in front after the run and the status bar keeps "Simulation finished: 1.85 s virtual cycle time.", so the check after the run found nothing; in the same picture the I/O tab's signal table is too wide for the docked panel ("1 (answered)" runs into the "From" column, "Used" is cut at the edge; L41). REL-b1a's icon (`packaging/icons/icon_256.png`): a white robot arm on a blue tile with an orange target.
  - **CI:** run 51605458291 (commit `1c78503`: M8-2a5b, M8-2a8, M8-2a9, the clipboard test and round 11's docs) failed in the Clippy step on all three systems: the runners had moved to Rust 1.101.0 (fixed by `998a9f3`); its Test step did not run. Runs 51604221805 and 51604729017 were cancelled by newer pushes. Run 51616258219 (commit `998a9f3`: the three assistant packages, M4-c5, M2-b5a, the clipboard change and the 1.101.0 fixes): green on Windows (3 188 tests), Linux (3 178) and macOS (3 178), 0 failed, built with Rust 1.101.0; the credential-store job green; the new step "System clipboard round trip (Windows)" passed; the benchmark job `bench_gate: parse/module_5023_lines mean=+1.96% lower_bound=+0.84% confidence=95% limit=+20% result=ok` and `parse_budget: lines=5023 median=16.29ms min=15.44ms max=18.77ms budget=100ms`; the smoke run on each system "smoke: window opened and closed cleanly" with an empty network report; golden files the same to the last character 86 on macOS; `sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part` passed on Windows, Linux and macOS. The CI run of commit `089ebf7` (M3-b4c, REL-c3, M2-b6, M8-6a1, ENG-3, REL-b1a), run 51624704818: green on Windows (3 262 tests), Linux (3 248) and macOS (3 248), 0 failed, built with Rust 1.101.0; the credential-store job green; the "System clipboard round trip (Windows)" step passed; the benchmark job `bench_gate: parse/module_5023_lines mean=+1.46% lower_bound=-0.56% confidence=95% limit=+20% result=ok` and `parse_budget: lines=5023 median=20.80ms min=20.42ms max=22.40ms budget=100ms`; the smoke run on each system "smoke: window opened and closed cleanly" with `network report: {"attempts":[]}`; golden files the same to the last character 168 on Windows, 87 on Linux, 86 on macOS.
  - **Plan changes by the lead:** lead notes L39 (M2-b5a; what "60 fps" is judged on settled and off the user's list), L40 (ENG-3, with items 15 and 16 found at integration) and L41 (M8-2a11's dependency, M3-b4c's decision 2, REL-b1a's PowerShell caveat, the I/O tab's width); the package runner can resume an interrupted fix. `packages.tsv`: 220 rows; 141 `done`.
  - Every package that added tests showed that they can fail, by breaking the code on purpose and running them (ENG-3's item 16 excepted: its race could not be made to fail on the development PC). Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 12.
- **Stubbed (honest):**
  - M8-2a5b: nothing that can be built now. Left: Deferred as the default for new chats with cloud providers (the brief's Question 1 to the user; `DEFAULT_TOOL_MODE` stays Full, one constant); `tool_mode` on ai-core's `Provider` in place of `compact_tools` (ai-core is outside the package, L31; kept in `AiSettings.tool_modes`). Not here by the brief's split: OpenAI's own client-side `tool_search` (M8-2a5c, optional); `read_more` is only reserved as a name (M8-2a6).
  - M8-2a8, M8-2a9, M2-b5a, REL-c3 (nothing of its list), ENG-3: nothing.
  - M2-b6: nothing; fix 1 (meshes as blobs) and fix 2 (open in the background) not built because no station missed, by the brief's rule, not a stub.
  - M3-b4c: nothing of the brief's list; its decision 2 is a deviation (approved by the lead).
  - M4-c5: S7, the 250 mm/s cap of manual reduced speed, not approved and not built (the 25 % rule stands, A-M4-c5-2). Lead note L26 not settled: no measurement on large programs was possible, so every run still keeps up to one million statement records. A `WaitDI` that only a hand could end still ends the run with the engine's "would wait forever" error, also on a hosted controller (M4-e1). No engine command sets a signal on the controller (M6's `controller.signal`; reached through the trait). The window: the Controller tab still shows its own flags, the robot does not move live in the 3D view during a controller run, the window's own Simulate runs at 100 % (M4-c6). The RAPID instruction `Stop` ends the run as before; only `Break` is a stop that goes on.
  - M8-6a1: `dev.source.init` does not run the launcher's `doctor` yet; `dev.source.list` says `not built` for every branch; `dev.source.exec` runs on the window's thread for up to 120 s (plus 2 s for its streams); at its deadline only the started program is ended, not programs it started: all M8-6a2.
  - REL-b1a: nothing of its list; left out or done otherwise, each in decisions.md: the optional `.res` step (the program file's own icon in Explorer) skipped; the attach made before the first line instead of first in `main`; a PNG entry in the ICO only at 256 pixels; the icon drawn by `appicon`'s own rasterizer.
- **[UNVERIFIED]:**
  - Settled by CI run 51616258219 (green on Windows, Linux and macOS): M8-2a5b, M8-2a8, M8-2a9, M4-c5 and M2-b5a on Linux and macOS. For M3-b4c, REL-c3, M2-b6, M8-6a1, ENG-3 and REL-b1a on Linux and macOS: settled by CI run 51624704818 of commit `089ebf7` (green on Windows, Linux and macOS). Settled at integration: the launcher's `smoke` and `doctor` for every package; `--demo-menu assistantmd` (M8-2a9) and `--demo-menu io` (M3-b4c) looked at by the lead; after the cut, at `10b9d53`, M3-b4c's two windows too: `--demo-menu collisions` as before (the mounted tool's contact, its label and the card's two collisions) and, after the demo station's run (`--demo-sim`, the path Simulate main takes), the Check card's "No collision in 94 positions checked (0.02 s)." with no stub note; REL-b1a's icon file looked at; M2-b6's station verdict (the lead's `perf` run, on a PC with other builds running); the two real backups with M4-c5 at the same robot times as in round 5.
  - M8-2a5b: every provider live (whether Anthropic accepts the `tool_reference` results as built is settled only by M8-live, L33 point 5); how well real models find tools by words; whether a real Claude model on a mixed fallback chain uses `call_tool` from the text; the Preferences Tools row and the meter's note not driven in the headless window or seen on screen.
  - M8-2a8: whether a real model keeps to the instructions, or to a change sent as a note (scripted provider only); typing into the instructions field in the headless window; no screenshot scene.
  - M8-2a9: the system clipboard itself (the reader is tested only on bitmaps the tests write; steps for a person in decisions.md, round 12); the **3D view** button and the **Picture…** dialog not driven; whether each provider takes the pictures as built (request bodies only).
  - M4-c5: every assumption (A-M4-c5-1 to A-M4-c5-5, A-M4-U14 extended) and S1 to S17 against a controller or a RobotStudio virtual controller: interrupts on a signal changed while stopped, queued moves before a `Break`, interrupts and motion settings at the next cycle, a move keeping the override it was planned with; the threaded host's timing against a real display's frames.
  - M2-b5a: the breaks measured in the debug build only; the spread on CI's shared runners beyond run 51616258219.
  - M2-b6: a quiet PC; the north-star stations (not until `samples.rs` exists); macOS, Linux and other GPUs' timing.
  - REL-c3: no real Keychain or Secret Service reached by any test; the unlock dialog of a real key ring during a Preferences check.
  - M8-6a1: the link part of `source::tests::paths_stay_inside_the_worktree` (the development PC's account may not make links; it runs on the Linux and macOS runners); the approval card in Ask mode in the real window (not looked at by the lead); `GIT_TERMINAL_PROMPT` (not observable by a test).
  - REL-b1a: the interactive cmd.exe prompt; a start by double-click in Explorer (the same ShellExecute start was run: no console host for the optimized build); `openstation.ico` on a shortcut (REL-b1b); the release workflow repeating the pipe check on the installed program (REL-b1b, REL-b3); the icon in the macOS and Linux window lists.
  - ENG-3: that item 16's race fails without the change on the development PC.
  - Nothing in this round used the network, a real key store, a real controller or a live provider. Still [UNVERIFIED] across the project: every live-provider, AWS, Google Cloud, Azure and real-controller fact; the items listed in sessions (a) to (e) of 2026-12-23 and (a) to (j) of 2026-12-24.
- **Figures the packages measured** (in their own runs on the development PC with other work running, not at integration):
  - M4-c5, `examples/exec_timing.rs` (optimized, alternating with the base commit; best minima): logic loop 142.5 against 140.7 ms, zoned chain 4.780 against 4.747 ms, waits 0.603 against 0.593 ms: no difference above the noise, inside the 5 % budget (not measured again after the review's fixes). One pump of the host on the synthetic backup: median 2.4 µs, largest 8.2 ms (a path planned in it), optimized.
  - M2-b6 (optimized, window, 4 runs): the demo median 0.021 s, the demo with the backup 0.031 s, the demo with the 1M torus median 0.477 s (0.414 to 0.679); a debug build misses 1 s for the big station (1.56 to 1.84 s).
  - M8-2a5b: `tool_search` over 105 tools about 1.2 to 1.5 ms per search in a debug build, about 0.21 ms optimized.
  - M8-2a9: a whole headless frame with a 200-line Markdown answer on screen 9.60 ms against 6.93 ms with the chat empty (debug); 20.54 ms with the layout cache broken on purpose.
  - REL-c3: SC-M8-30 through Windows' `curl.exe` 8.23.0: Stop ended the stream's connection after 109.4 ms.
- **How to run what exists:**
  - The integration checks (Windows, the development PC, the golden files held exactly with `OPENSTATION_GOLDEN_EXACT=1`; `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean at every state): `cargo test --workspace` 3 136 passed, 0 failed, 98 test binaries with M8-2a5b, M8-2a8 and M8-2a9 (the tree of `4bbf65d`); 3 186 passed, 100 binaries with M4-c5 (`72c3465`); 3 233 passed, 102 binaries with M3-b4c, REL-c3, M2-b6 and M8-6a1 (the tree of `7c22ff8`); 3 261 passed, 0 failed, 102 binaries with ENG-3 and REL-b1a (the tree of `932c9d3`). M2-b5a's targeted runs at `3d2790b`: `e2e_scenarios` 48 passed, `ui_headless` 40, `controller_services` 16. `cargo test --release -p virtual-controller -p kine`: 616 passed at `72c3465` and after, 215 golden comparisons each time, 94 the same to the last character, the widest 2.5 % of the tolerance. Clippy for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` clean at `72c3465`, at the tree of `7c22ff8` and at the tree of `932c9d3`; with Rust 1.101.0 clean for Windows, Linux and macOS at `998a9f3` and for Windows at the trees of `7c22ff8` and `932c9d3`. The two real controller backups that are not in the repository ran with M4-c5 to the same robot times as in round 5 (3 001.6 s and 317.6 s). Launcher at the trees of `3740825`, `3d2790b` and `089ebf7`: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` printed "everything needed to build and run is in place"; the smoke run's network report was `{"attempts":[]}`. `openstation.cmd perf` at `089ebf7` (REL-b1a's optimized program in the GUI subsystem; the launcher waits for it and reads its exit code): both 1M-triangle models pass (indexed: load 0.116 s, the p95 frame interval at most 7.6 ms in every mode; unindexed: load 0.453 s, at most 7.9 ms; the empty-scene floor not capped), and the three sample stations load within 1 s in both runs (the demo 0.023 and 0.030 s, the demo linked to the sample backup 0.031 and 0.030 s, the demo with the 1M torus 0.402 and 0.363 s); "perf: both runs passed." (a PC with other builds running, the development PC's discrete graphics card). CI: run 51616258219 green on the three systems (above); the run of `089ebf7`, 51624704818, green on the three systems too (Windows 3 262, Linux 3 248, macOS 3 248).
  - To try (taken from the packages' notes, not run at integration; run by hand by a package only where its notes say so: M4-c5's line without a window, M2-b6's `perf` check and `perf.report` through `--script`, REL-b1a's runs through a pipe such as `| Out-String`; the window steps and the `dev.source.*` steps were run by no one by hand, only through the tests named): in the Command line `controller.load; controller.start step=into; controller.start` then `controller.state`, `controller.watch add=<name>`, `controller.execlog count=5`; without a window `openstation-app --exec "open path=<a backup folder>; controller.load; controller.start; controller.wait until=12.5; controller.speed pct=50; controller.start; controller.wait"`; `simulate speed=50`. Preferences ▸ AI providers ▸ Tools: Found on demand (or `ai.model provider=<id> tools=deferred`). The Assistant panel's **Instructions**; `ai.chat.new`, `ai.instructions text="answer in millimetres"`. Drop a PNG on the window and ask; `ai.ask text="What is this?" images="<a picture file>"`; `--demo-menu assistantmd`. `dev.enable`, then `dev.source.init root=<the sources' folder>`, `dev.source.branch name=try-it`, `dev.source.read path=Cargo.toml lines=1-10`, `dev.source.diff`. Open the demo station and press Simulate: the Check card says "No collision in 94 positions checked" with no stub note (looked at by the lead); `collision.check bodies=tool` gives the refusal and its reason. Open a station, then `perf.report`; `openstation.cmd perf` prints the station lines. `openstation-app --version | Out-String` in PowerShell; `cargo run -p openstation-app --example make_icons` writes the icon files. Tests: `cargo test -p openstation-app --test e2e_scenarios sc_m2_20 -- --nocapture`, `--test controller_services -- --nocapture`, `--test source_mode`, `--test system_https -- --nocapture`, `--test collision`, `--test diagnostics`, `--test assistant_chat`, `--test ui_headless -- collision matrix_editor io_ the_demo_run preferences_read_the_key_store sc_m8_02`, `--release --test windows_imports`, `--lib -- source devcmds agent::search imgsize assistant::pictures osclip ui::markdown appicon osconsole prime_secrets`; `cargo test -p virtual-controller --test controller --test services` (with `OPENSTATION_GOLDEN_EXACT=1` on the machine that wrote the files). On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Brought onto main after this round's cut, their docs follow in round 13: M4-b2 (interrupts through the app: the trap lines and the count of interrupts that waited or were ignored in the I/O tab and `io.trace`, three golden traces, SC-M4-03; commit `3dd3bd8`) and the lead's repair of the I/O tab's signal table (`10b9d53`: the Now column keeps one width for the whole run, so a value that grows while the playback moves no longer runs into the From column, and the table's sideways scroll bar is solid), with `cargo test --workspace` 3 268 passed, 0 failed, 102 binaries, clippy clean for the three targets and with Rust 1.101.0 for Windows. Running now (4 packages): M4-c6 (built on M4-b2); M8-2a6 (its review fixes); M4-d1a; M8-2a11 (beside M4-c6, L41). Ready and not started: REL-b1b, which waits for the user's installer answers (names, NSIS, licence exceptions), and M8-4a4, which waits for the one real install of the managed Python. LIC-2 and M6-a4 wait for the user (`with-user`).
  - Leftovers with their places: the I/O tab's signal table too wide for its panel (L41, after M4-b2; repaired by the lead right after this round's cut, `10b9d53`); long RAPID lines wrap in the Assistant's Markdown code blocks (found in the lead's screenshot; no package yet); `dev.source.exec` on the window's thread until M8-6a2; the GUI subsystem's PowerShell caveat (REL-b1a; the user's answer to Question 9); REL-c3's open point, `ai.key` writing the key store on the window's thread (for the lead's decision); REL-c3's finding for ai-core (`Cached` and OAuth renewal by two programs on macOS and Linux).
  - Open for the user (nothing waits for them except where named): the items of completion-plan.md's table "Still open for the user" (installer names and choices, REL-b1b; the one real install of the managed Python, M8-4a4; the Windows build without Microsoft libraries, LIC-2; the HTTPS session for OmniCore controllers, M6-a4; Manual mode capped at 250 mm/s; what a robot without a tool is checked with, M3-b4c built as the lead decided); REL-b1a's Questions 9 and 11 (built as the lead's choice); M8-2a5b's question whether found-on-demand becomes the default for cloud providers.

### Session 2026-12-24 (j) — round 11 of the completion plan: 12 packages

Request: build the eleventh round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's changes and decisions at integration: decisions.md, "Round 11 of the completion plan — 2026-12-24 (j)", and "ADR-013 addendum, part two: keys off Windows through the systems' own tools". The lead's repairs of commit `8a317a4`, which M3-b4b, M7-a8 and REL-a2 build on, are in decisions.md, "The second reading of the lead's merges of rounds 9 and 10 — 2026-12-24 (i)". Working rule 11 and lead notes L28 and L32 hold for all of them.

- **Done:**
  - **M2, 3D station:** M2-b5: SC-M2-20's structural half is complete: `tests/e2e_scenarios.rs::sc_m2_20_generated_gltf_imports_with_caches_and_fast_picks` imports the generated torus (n = 100, indexed and unindexed) as the window does (`read_part_timed` + `add_read_part`), waits for the background prewarm without asking for its caches, and checks 2n² triangles, n² vertices (the unindexed file welded), 1.5 display edges per triangle from the cache, bounds ±500/±500/±100 mm to 1e-3, and picks through the camera equal to the brute-force loop (triangle, t, u, v; the tree's own query too); `perf.orbit` refuses without a window. The scenario file is brought up to date; testing.md ("3D view speed and load time") and quality.md ("How the 1M-triangle budget runs") say the timing budgets are checked by the launcher's `perf` on the development PC, not by `cargo test` or CI.
  - **M3, kinematics and motion:** M3-b4b, the collision window: every station run is checked by itself (the window in the background after Simulate, Simulate path, F5 or a typed `simulate`; the engine's `simulate` in the call; `simulate collisions=false` without it; an AI client's `simulate` in the window answers after the background check); each collision goes to the Controller tab's event log; during playback the bodies in contact are tinted toward the new "Collisions" line colour (one per colour set), a cross marks the contact and a label names both bodies; `collision.live` (a per-user setting) checks the pose shown on a worker thread with a kept scene, rebuilt only when the station changes; the collision matrix editor (Simulation ▸ Collision matrix) and the right-click entries for several bodies run `collision.matrix`, one undo step per click; station and opened backup alike; `--demo-menu collisions` shows a contact. Tests: three in `tests/collision.rs`, five window tests in `tests/ui_headless.rs` (among them `collision_tint_and_label_show_during_playback`, `matrix_editor_click_runs_collision_matrix`, `engine_station_runs_in_the_window_are_checked_in_the_background`), unit tests in `collision`, `look` and `ui::collmatrix` (among them `the_labels_are_painted_over_the_scene`, from the lead's fix).
  - **M4, virtual controller:**
    - M4-c4 (engine side; no command or window reaches it yet): the machine can be stopped (at once, also inside a move or a wait, or when the instruction is done) and started again without any change to the run; stepped (into, over, out, to the next move; every move a stop point while stepping; never inside a trap routine); its program pointer moved to main, a routine or the cursor, taking back everything later than that time (path, marks, I/O trace and signal values, trap runs, log records by a filter over all of them), dropping delayed outputs, ending a running pulse, running the UNDO handlers of the aborted routines innermost first, disconnecting interrupts, keeping module data and signals; the speed override changed while it runs; started again after a clean end on its data; the program pointer, motion pointer and joints read at the observer's time, as a snapshot and as events. The execution log's order rule (lead note L29 point 3) is in `execlog.rs`. 48 tests in the new `tests/services.rs` and unit tests in `machine`, `io` and `execlog`; no golden file changed.
    - M4-a3a: simulated I/O in the app, one model in `AppState` that every run uses (the hook, the window's station runs and RAPID tab, the backup Run tab's runs): the signal list (a station's own; a backup's EIO.cfg rows with their types and `-Default` start values, plus added rows), scripted inputs (timed, or reacting to an output with `nth=` / `from=`), the automatic answer; eleven `io.*` commands (one undo step on every listed signal); the station file's optional `io` section (no version change); the facade's `SetSignal` and the `Signal` probe's fallback; A34 retired by the manual's signal types. `tests/m4_signals.rs` (four golden I/O traces without moves, compared exactly; the move guard; SC-M4-02 for a station and a backup; the window's Command line) and 18 `io::tests`.
    - M4-a3b: Simulation ▸ I/O, one tab for a station and an opened backup (signals with type, start value, value at the playback time, source, uses and problems; ticked signals given a start value, a type, limits or a width, or deleted together; an Add line; scripted inputs with a timed-input and a reaction editor; the automatic answer, changed only here, shown in both Run tabs with **Change in I/O**; the last run's I/O trace and trap lines), every button an `io.*` command; the Controller tab's I/O button opens it for both; `--demo-menu io`. Eight window tests in `tests/ui_headless.rs`.
  - **M7, backups and portability:** M7-a8: File ▸ Back up station…, Restore station backup… and Verify station backup… for a station, an opened controller backup and a station file; the Replace question decided by `station_backup::restore_folder`, pinned to the restore engine's rule (Replace only over an earlier restore; no Replace for any other non-empty folder, a file or a folder that cannot be read); the three commands in the background in the window with progress and Cancel, wherever they come from (`api/backupcmds.rs`: plan, job, finish); unsaved work asked about before a restore from the menu; a restore does not open over work done while it ran; `backup.restore open=true` builds the station once. Tests in `ui::shell`, `api::backupcmds` and `station_backup`.
  - **M8, the assistant:** M8-3c5: no transport follows a redirect (WinHTTP's redirect policy "never" on every request; curl already followed nothing); `ai_core::http::send_following` follows 301/302/303/307/308 one bare GET per hop through `Transport::send`, so the guard checks and records every host (no body, no secret header, relative `Location`s resolved, https to http refused); the uv download follows up to 5 hops; a provider turn answered with a redirect ends with a sentence naming the host and asks no fallback model. Tests in `tests/http_local.rs` (both transports on Windows), `http` and `client`.
  - **Release:**
    - REL-c3a (ai-core only; the ADR-013 addendum, part two): `secrets.rs` became `secrets/` (callers see the same names); the login Keychain through `/usr/bin/security` on macOS and the Secret Service through `secret-tool` on Linux, both behind `Cached` (`SecretStore::peek`); one bounded child runner (`Purpose::Spawn`, 60 s, the key on standard input only, the program killed and waited for on every path), listed in `network_sites.rs`; the credential-store CI job's test keeps its name. 24 unit tests under `secrets::`.
    - REL-a6a: line coverage measured on Windows with `scripts\coverage.ps1`: kine 98.48 %, backup 95.70 %, virtual-controller 93.06 %, rapid-core 96.09 %, all above the 85 % gate; the warning "functions have mismatched data" explained (unused copies of registry-crate functions; none in a counted file); the script's table no longer lists a test-support file taken in from `tests/`, so its TOTAL row matches the number; testing.md says how to read the figures.
    - REL-a2: crash reports: a panic hook installed first in `main` writes a redacted report (message, place, thread, version, backtrace, the log's last lines) into the settings folder's `crashes` folder for the window, `--serve` and `--mcp`, keeps the ten newest and hands over to the previous hook, never waiting on the log's lock; the next start offers stops of the window's thread in a card (Save diagnostics…, Show the report, OK); task panics reported, not offered; `crash.list pending=` and `crash.show name=` (Read); the bundle's crash section; `--crash-test`; SC-M0-03's crash half. New test binary `tests/crash_hook.rs` and tests in `diagnostics`, `ui_headless`, `script_output`, `diag::crash`, `api::diagcmds`.
    - REL-b4: one version line (`openstation <version> (<commit>|dev)`) for `--version`, About, the bundle, crash reports and the log; the commit only through `OPENSTATION_COMMIT` at build time, set only by the launchers' `pack`, which now builds the optimized app first (a failed build still writes the archive, with the sources only); no `version` key on any path dependency (16 removed); `docs/RELEASING.md`; `scripts/release-check.py` (`--no-tag`, `--self-test`) in CI's `check` job on Linux. The version stays 0.0.1.
  - **Shared test infrastructure:** ENG-2f: the close hold gives the number that ends a `TPWrite: ` line one unit of its sixth significant digit (two whole numbers there may differ by one unit, no more) and compares a whole number against a number with a point in a printed line as numbers; the scan of the engine's number formats reads a folder or text the test names, takes a placeholder's own brace, reports precisions it cannot read, skips comments, knows only what the close hold gives slack to, and fails where it would skip code; the 50 formats of today's sources are found, none unknown. `golden_rules` went from 17 to 24 tests.
  - **The lead's changes at integration:** REL-c3a, M4-c4, ENG-2f, REL-a6a, M2-b5 and REL-b4 unchanged; M8-3c5's one line in the app (the uv download through `send_following`), written without a build, built and tested; M4-a3a and M4-a3b: keep-both merges in `api.rs` (`run` and `check_call` around the checks three packages had split out), `lib.rs`, `hook.rs`, `ui/tasks.rs` (`in_background` leaves out `collision.*` and `io.*`), the command table, `archive.rs` (the `collision` section, then the `io` section), `i18n.rs` and `tests/ui_headless.rs`; M3-b4b: keep-both merges, the check after a run keeps the log lines of `8a317a4`, the event log's lines also go to the run's log under `status`, the `--demo-menu io` scene runs its station with `collisions=false` (the first full run with it gave 3 068 passed, 1 failed: `ui_headless::io_demo_scene_sets_up_the_tab_through_the_commands`), and the labels of the bodies in contact are painted after the 3D scene (the first screenshot showed none; `ui::collmatrix::tests::the_labels_are_painted_over_the_scene` reads the order in the source); M7-a8: `ui/tasks.rs` keeps the backup routing and the rule of `8a317a4`, and `start_backup_call` gives the engine's refusals first and writes the engine's log lines (covered by the window test of `tests/diagnostics.rs` for a station and an opened backup); REL-a2: keep-both merges, its test in `tests/diagnostics.rs` takes its turn, SC-M0-03 keeps both halves.
  - **The lead's decisions** (lead notes L37, L38): new package M3-b4c (a station robot without a tool checked without the 50 mm stub; an opened backup keeps it; the user may overrule it; until it lands the demo station's runs report the stub's collisions); REL-a6b, REL-a6c and REL-a6d closed without work; the coverage gate stays on all lines of `src` until a crate comes near it; window paths that run a command's parts themselves (the collision check, Python's install, the station backup commands) give the engine's refusals first and write its log lines, and a fourth must too; `--script` and `--exec` read crash reports and write none; the event log's `log_line` lines also go to the run's log; the leftovers of round 10 placed in L37.
  - **Screenshot check of M3-b4b** (the lead, `--demo-menu collisions`, the debug program in a real window with a GPU): the first picture showed the tool tinted and the Collisions card ("2 collision(s) in 80 positions checked", the row "1.021 s tTool - Clamp contact at ...") but no label in the 3D view; after the fix the second picture shows "Collision: tTool - Clamp" beside the contact.
  - **CI:** run 51587021362 (commit `5c6d9dd`: REL-c3a, M4-c4, M4-a3a, M4-a3b, the repairs `8a317a4` and round 10's docs) green on Windows (3 025 tests), Linux (3 016) and macOS (3 016), 97 test binaries on each, 0 failed; credential-store job green; benchmark job `bench_gate: parse/module_5023_lines mean=-1.42% lower_bound=-1.84% confidence=95% limit=+20% result=ok`, `parse_budget: lines=5023 median=14.58ms min=14.24ms max=14.89ms budget=100ms`; the app smoke run on each system "smoke: window opened and closed cleanly" with `network report: {"attempts":[]}`; golden files the same to the last character 168 on Windows, 87 on Linux, 86 on macOS. It is the first macOS run of those four packages (run 51578240529, commit `a216e74`, was green on Linux with 2 978 tests and on Windows with 2 987 and was given no macOS runner). The CI run of commit `2bc13c0` (the eight later packages): run 51592779447 green on Windows (3 087 tests), Linux (3 078) and macOS (3 078), 98 test binaries on each, 0 failed; the credential-store job green; the benchmark job `bench_gate: parse/module_5023_lines mean=+1.06% lower_bound=+0.39% confidence=95% limit=+20% result=ok` and `parse_budget: lines=5023 median=14.49ms min=14.10ms max=14.93ms budget=100ms`; the app smoke run on each system "smoke: window opened and closed cleanly" with `network report: {"attempts":[]}`; golden files the same to the last character 168 on Windows, 87 on Linux, 86 on macOS; the new release check on Linux `release-check: ok - 20 Cargo.toml files, no path dependency carries a version; CHANGELOG.md has [Unreleased]`; `a_redirect_is_handed_back` passed through curl on Linux and macOS; the tests of `tests/crash_hook.rs` and the crash-report and typed-word tests of `tests/diagnostics.rs` passed on each system.
  - **Plan changes by the lead:** lead notes L37 (where the leftovers of round 10 and of the repairs go) and L38 (M3-b4c, the three coverage packages closed, REL-a6a's question answered, the rule for window paths, REL-a2's point confirmed, the event log's lines); a new row in completion-plan.md's table of what is open for the user (what a robot without a tool is checked with). After the cut: L39 (the second half of the M2 box's reading gets package M2-b5a; what "60 fps" is judged on is settled and off the user's list) and L40 (the third reading: sixteen defects, package ENG-3). `packages.tsv`: 220 rows; 130 `done` with the three closed coverage packages.
  - **Boxes:** none ticked; no package claims one. M3 stays complete (M3-b4b and M3-b4c are scope). Advanced, still open: the M2 performance box (SC-M2-20's structural half complete; the launcher's `perf` run and the user's answer left), M4 box 1 (M4-a3a and M4-a3b are preconditions; M4-d closes it), the release boxes on crash-level bugs (REL-a2; REL-a3 and REL-a4 left), on the CHANGELOG, tag, installers and guide (REL-b4 prepares the version and the steps) and on coverage (REL-a6a's Windows figures meet it; REL-b3's CI job ticks it).
  - Every package that added tests showed that they can fail, by breaking the code on purpose and running them; REL-a6a added no test (it changed `scripts/coverage.ps1` only). Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 11.
- **Stubbed (honest):**
  - REL-c3a: nothing of its own. Not here by the split (REL-c3, running): `prime_secrets`, the Preferences row using `peek`, the words `AiPrefKeyTip` / `AiPrefKeyChecking`, the shared fake provider, SC-M8-30. Until REL-c3 lands, on macOS and Linux every failed read of the key store starts the program again on the window's thread on every frame the AI providers page reads it; with a locked key ring each read can wait up to 60 s, so the window freezes again and again there (Windows not affected).
  - M4-c4: moved to M4-c5 (the brief's size rule; lead note L35): the variable watch and its three tests, running in cycles (`RunMode::Forever`, `StopMode::Cycle`, the "cycle `<n>` started" record), a signal set by hand and the real test of fact 27 under the name `blocked_waitdi_is_reevaluated_on_resume`, mapping the machine's events and snapshots to `controller-api`, refusing step back and step last at the trait. Not built, not approved: S7, the 250 mm/s cap of Manual reduced speed.
  - M4-a3a: the tool layer's question for a misspelt signal offers no names (`agent::names_for` has no arm for `Kind::Signals`; L37 gives it to M4-e1); the station half of SC-M4-02 runs the station's code through `program::simulate_source_with`, not `simulate entry=main` (M4-d1a switches it).
  - M4-a3b: the interrupt count in the tab (M4-b2); no screenshot was taken.
  - ENG-2f, M8-3c5, REL-a6a, M3-b4b, M7-a8, M2-b5, REL-a2, REL-b4: nothing of their lists (M7-a8 left out the brief's optional demo menu and its `BackupDone` key on purpose; M2-b5's window half is left to the lead's run, not stubbed). A stack overflow or a failed allocation writes no crash report: Rust ends the process without a panic.
- **[UNVERIFIED]:**
  - Settled by CI run 51587021362: REL-c3a's runner and store logic, M4-c4's tests, M4-a3a's golden traces and M4-a3b's window tests on Linux and macOS. For the eight later packages Linux and macOS: settled by CI run 51592779447 (green on Windows, Linux and macOS). Settled at integration: the launcher's `smoke` and `doctor` for every package; M8-3c5's app line built and tested; REL-c3a's `network_sites.rs` rows as the app's own test; REL-b4's `openstation.cmd pack` with a real build on Windows (above); M3-b4b's screenshot (above).
  - REL-c3a: no real Keychain or Secret Service has run (the opt-in round trips return at once without `OPENSTATION_TEST_CREDENTIALS=1`; they run only in REL-c6's CI jobs, not written yet); A50 to A54 stay open until then; the macOS and Linux code ran nowhere but CI.
  - M4-c4: every assumption against a controller or a RobotStudio virtual controller (S1 to S6, S11 to S17, A-M4-c4-1); the IDelete page (S16) not re-read; what a controller does with a delayed output or a running pulse when an ended program is started again; fact 27 on resume; speed in a debug build.
  - M4-a3a: the `-Default` attribute's spelling (A-M4-U12); no real EIO.cfg with it was read. The program's `--exec` with the `io.*` commands (not run in the lane or at integration).
  - M4-a3b: how the tab looks on a real screen (look at `--demo-menu io`, with and without `--sample-cell`).
  - ENG-2f: nothing beyond Linux and macOS.
  - M8-3c5: a real download of uv from GitHub through the redirect (no internet in tests).
  - REL-a6a: the CI job's figures (REL-b3) and any Linux or macOS figure; why no virtual-controller test program gave a matching record for three registry functions; that rustc 1.100.1 writes hash 0 for unused copies as rustc's master branch does; why the warning's count differs between build folders; that cargo-llvm-cov's default leaves out `src/../tests/common/golden.rs` (REL-b3's first run checks it).
  - M3-b4b: what a frame costs with the live highlight on and off on a GPU (`--perf-log` during playback; not measured by the lead); a station robot without a tool still checked with the stub until M3-b4c.
  - M7-a8: the system file dialogs themselves and the unsaved-work question before a restore (the window under test never asks).
  - M2-b5: on-screen 60 fps at a 60 Hz display, other GPUs, macOS and Linux timing, the debug build's budgets. (The window half of SC-M2-20 ran after the round's cut and passed: Next.)
  - REL-a2: the nightly release-mode run of `crash_hook.rs` on three systems (REL-b3's job); a real window started normally showing the card after a real stop under the user's settings folder.
  - REL-b4: `openstation.sh pack` end to end (no macOS or Linux machine; only its functions were driven with a stubbed build); that cargo fails as described while the optimized program runs; the CI step's first run on ubuntu-latest.
  - Nothing in this round used the network, a real key store, a real controller or a live provider. Still [UNVERIFIED] across the project: every live-provider, AWS, Google Cloud, Azure and real-controller fact; the items listed in sessions (a) to (e) of 2026-12-23 and (a) to (h) of 2026-12-24.
- **Figures the packages measured** (in their own runs on the development PC with other work running, not at integration):
  - M4-c4, `examples/exec_timing.rs` (optimized, alternating with the base commit; minima of each round): no difference above the noise, best minima 137.6 against 138.1 ms for the logic loop, 4.879 against 4.758 ms for the zoned chain, 0.614 against 0.605 ms for the waits; inside the 5 % budget.
  - M3-b4b, the whole window's frame without a GPU during playback of the demo run (120 frames each, times printed, not asserted): debug about 4 ms and optimized about 0.33 ms with the live highlight off and on alike; the scene built once for the whole playback.
  - M7-a8 (debug build, the synthetic sample backup with 100 MB of extra files): on the window's thread the `plan` of `backup.create` 27.6 ms and the `finish` of a restore with open 8.5 ms; on the worker the create 4.34 s and the restore 4.90 s.
  - REL-a2: the optimized program started with `--crash-test` stopped on its first frame with exit code 101 and wrote one report (72 lines) whose backtrace names functions in the optimized build (no file and line there without debug information).
- **How to run what exists:**
  - The integration checks (Windows, the development PC, the golden files held exactly with `OPENSTATION_GOLDEN_EXACT=1`; `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean at every state): `cargo test --workspace` 2 934 passed, 0 failed, 95 test binaries at `57c903d`; 2 987 passed, 96 binaries at `a76945e`; 3 022 passed, 97 binaries at `e6fa76c`; 3 025 passed, 97 binaries at `8a317a4`; 3 087 passed, 0 failed, 98 binaries at `2bc13c0`. `cargo test --release -p virtual-controller -p kine`: 576 passed at `a76945e` and at `8a317a4`, 583 passed at `2bc13c0`, each time 215 golden comparisons, 94 the same to the last character, the widest 2.5 % of the tolerance. Clippy for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` clean at `57c903d`, `a76945e`, `8a317a4` and `2bc13c0`. The two real controller backups that are not in the repository ran at `a76945e` to the same robot times as in round 5. Launcher at `5c6d9dd` and with all twelve packages (the tree of `2bc13c0` before its last fix, which changed only where the collision labels are painted): `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` printed "everything needed to build and run is in place"; the smoke run's network report was `{"attempts":[]}`. `openstation.cmd pack` at `2bc13c0`: the optimized program built in 3 min 40 s, the transfer archive written (17.2 MB), the packed program answered `--version` with `openstation 0.0.1 (2bc13c0)`. CI: run 51587021362 green on the three systems (above); the run of `2bc13c0`, 51592779447, green on the three systems (above)
  - To try (run by the packages, not at integration): run the station's program (Simulate or F5): the Collisions card fills by itself and the Controller tab's event log lists each collision; play the run or click Show for the tint, cross and label; tick "Live highlight" and jog the robot; Simulation ▸ Collision matrix. Simulation ▸ I/O for a station and for a backup (`--sample-cell`); in the Command line `io.signal.add names=diPart type=di`, `io.at t=2 signal=diPart value=1`, `io.trace`, `io.signals problems=true`. File ▸ Back up station…, Restore station backup…, Verify station backup…. `openstation-app --version`; File ▸ About OpenStation; `crash.list`, `crash.show name=…`; `openstation-app --crash-test` (stops the window and leaves a report). `python -I scripts/release-check.py --no-tag` and `--self-test`. `powershell -ExecutionPolicy Bypass -File scripts\coverage.ps1 -Crate kine -Offline`. Tests: `cargo test -p openstation-app --test collision`, `--test ui_headless -- collision matrix live_highlight screenshot_scene io_ sc_m0_03 about`, `--test m4_signals`, `--test e2e_scenarios sc_m2_20`, `--test crash_hook`, `--test diagnostics`, `--test script_output`, `--lib io:: ui::tasks diag::crash diag::tests::version ui::shell api::backupcmds station_backup collmatrix`; `cargo test -p virtual-controller --test services` and `--test golden_rules` (with `OPENSTATION_GOLDEN_EXACT=1` on the machine that wrote the files); `cargo test -p ai-core --lib secrets::`, `--lib redirect`, `--test http_local -- --nocapture` (both transports on Windows). On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Brought onto main after this round's cut, their docs follow in round 12: M8-2a5b (the deferred tool mode, `tool_search` and `call_tool`), M8-2a8 (per-chat instructions, `ai.chat.new`, `ai.provider.test`) and M8-2a9 (pictures in the assistant's input, Markdown answers, folded tool rows), commits `5cb97f9`, `f333120` and `4bbf65d`, with `cargo test --workspace` 3 136 passed, 0 failed, 98 binaries, clippy clean for the three targets and the launcher's `smoke` and `doctor` as above; and the lead's change to the clipboard test (`3740825`: it writes the system clipboard only with `OPENSTATION_TEST_CLIPBOARD=1`, in CI's Windows job). Running now (7 packages): M4-c5 (its review fixes, resumed after the account's usage limit for one model ended the first attempt) then M4-b2; M3-b4c, REL-c3 and M2-b6; M8-6a1; M2-b5a. The third reading of the code the lead merged by hand this afternoon is done: sixteen defects confirmed, all repaired by package ENG-3 (lead note L40). Ready and not started: ENG-3 and REL-b1a (each waits for a free lane). M8-4a4 waits for the one real install of the managed Python; LIC-2 and M6-a4 wait for the user (`with-user`).
  - After the round's cut the lead ran the window half of SC-M2-20 (`openstation.cmd perf` at commit `80a7b2a` (the code of `2bc13c0` and one changed text file), the optimized build, the development PC's discrete graphics card through Vulkan, vsync off, window 1280 x 800, while other builds were running): both 1M-triangle models pass; indexed: load 0.189 s, the p95 frame interval 3.1 to 5.4 ms over the five display modes (shaded 3.8, shaded with edges 5.4, wireframe 5.4, points 3.6, bounding boxes 3.1 ms), no frame over 16.7 ms, the empty-scene floor at p95 5.3 ms, not capped; unindexed: load 0.520 s (the weld 0.272 s of it), p95 2.6 to 5.8 ms (wireframe the widest), no frame over 16.7 ms, the floor at p95 2.8 ms, not capped; "perf: both runs passed." The M2 performance box now waits for M2-b5a, the per-frame CPU budget as a test on Windows, Linux and macOS (lead note L39).
  - Open for the user (nothing waits for them except where named): the items of completion-plan.md's table "Still open for the user", among them the new row on what a robot without a tool is checked with (M3-b4c; decided by the lead unless the user says otherwise), the one real install of the managed Python (M8-4a4), Manual mode capped at 250 mm/s (M4-c5), the HTTPS session for OmniCore controllers (M6-a4) and the Windows build without Microsoft libraries (LIC-2).

### Session 2026-12-24 (h) — round 10 of the completion plan: 9 packages; M3 complete

Request: build the tenth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's changes and decisions at integration: decisions.md, "Round 10 of the completion plan — 2026-12-24 (h)", and "ADR-013 addendum: HTTPS off Windows through the system curl". Working rule 11 and lead notes L28 and L32 hold for all of them.

- **Done:**
  - **M2, 3D station:** M2-b4: a frame no longer walks the selected part's vertices (the marks are worked out only while a scripted step still aims at one, `DemoPointer::reads_marks`); exact bounds of a part are cached per object until its mesh or pose changes (`modeling::ExactBoundsCache`, keyed by the mesh's identity and the pose's bits); new parts reach the renderer as `Arc<Mesh>` without a copy of their vertices or an edge list, and a part's edge segments are built the first time a frame draws it with edges (`render::edges_to_build`); autosave runs as a background task ("Autosave" with Cancel in the status bar), written whole through `fsutil::stage` and committed under a generation lock, so a save or a leave on purpose during it can no longer bring the copy back; `Mesh::display_edges()` returns the shared list (lead note L29 point 1). Tests in `render::geometry`, `render`, `modeling`, `recovery`, `fsutil`, `ui::guard`, `ui::context` and `ui_headless::a_frame_hands_over_the_stations_meshes_without_copies_or_edges`.
  - **M3, kinematics and motion:** M3-b4a: `collision.check` (`what=run|pose`, `clearance=`, `tip=`, `bodies=`; Read) and `collision.matrix` (list, `a= [b=] on=`, `reset=true`, `clearance=`; Edit, one undo step) for stations and opened backups; body names by name, pattern, `id:`, the groups `robot`, `links`, `tool`, `parts`, `@sel`, `@all`, with hidden, carried and shapeless parts refused by name; every check in the window in the background with progress and Cancel, whether it comes from the button, a typed line, the local API or an AI tool call; `collision.*` never runs on a backup copy; the settings in `agent::Snapshot`; station format 6 (`collision` section, written only when the settings differ from the defaults); `api::check_args`. Scenario SC-M3-02 written; 12 tests in the new `tests/collision.rs` (SC-M3-02 for a station and for an opened backup, the demo run, the matrix, a STEP assembly's bodies, a script, `--exec`, the MCP tools), three archive tests, unit tests in `api::collisioncmds`, `api::refs` and `collision`, and the window tests `collision_check_runs_in_the_background_for_every_source` (extended) and `collision_checks_from_the_api_and_ai_clients_run_in_the_background`.
  - **M8, the assistant:**
    - M8-3a5 (a library in `ai-core`, the mock sign-in server only): the sign-in profiles Sign in with ChatGPT (first registration with a host id, the issued client id afterwards, the signed identity token, plan use, the model list), OpenRouter (ends with a key), Microsoft Entra ID and any OpenID Connect server (`oauth/profiles.rs`); `sign_in_browser_with`; the ChatGPT request shape (16 fields left out, the tools in one `openstation` namespace) and the plan's stream errors; ID tokens naming other audiences or another `azp` refused (lead note L18); the presets `chatgpt` and `openrouter-signin`. `tests/oauth_profiles.rs` (19 tests) and unit tests.
    - M8-4a1: Preferences ▸ Developer with **Python extensions** (`dev.enable`, off by default; with it on the guard allows `PythonSetup`), the Python for extensions' status, **Install Python…** / **Update…** with the first-use card, **Use another Python**, **Extension runs** (`ext.mode`); `ext.python action=status|install|update|use`; the runtime (`ext.rs`, `ext/source.rs`, `ext/runtime.rs`): uv 0.14.0 pinned by version and SHA-256, downloaded through the system transport with the purpose `PythonSetup`, unpacked with `tar`, Python 3.14 and ruff 0.17.8 through uv, every later uv call offline with a contained environment; PEP 723 and `[tool.openstation]` read without running code; environments built once per block. Scenario SC-M8-20 (M8-4a1 part); tests in `ext::source`, `ext::runtime` (a scripted runner), `ext`, `settings`, `api::extcmds`, `api_engine::sc_m8_20_developer_switch_and_python_commands`, `ui_headless::sc_m8_20_developer_section_offers_the_install_card_for_every_source`.
    - M8-2a6a (small crates; one mechanical line in the app): `HttpRequest.timeout_ms` (WinHTTP's receive time-out), `Provider.timeout_s` (300 s by default, 600 s for a provider on this computer), `http::Reach` and `HttpError::Unreachable` from five WinHTTP codes, the host alone in every message, `TurnError::Offline`, a name that does not resolve tried once more instead of four times, `Offline` moving a fallback chain to another provider. Tests in `winhttp`, `http`, `providers`, `client` and `tests/winhttp_local.rs` (now `http_local.rs`).
    - M8-3c2: the no-network test `tests/network_off.rs` (one test in its own process: a 22-line session in the test's process and in the real program, every kind of site called directly and refused, the network report, `netstat -ano` on Windows); scenario SC-M8-10; CI's two "App smoke run" steps print the network report and fail when it is missing or lists an allowed attempt.
  - **Release:**
    - REL-c2: HTTPS on macOS and Linux through the system's `curl` (`ai_core::curl::Curl`; ADR-013 addendum): always `curl -q -K -`, everything on standard input, a body over 1 MiB in a private temporary file removed at the end, `globoff`, Stop within a tenth of a second, curl's exit codes 6, 7, 28 and 60 as M8-2a6a's reach errors, the head read through `codec::http1`, one guarded `Command::new`. `tests/http_local.rs` runs every test on both transports; `tests/curl_guard_off.rs`; 16 unit tests in `curl`; the local test servers close after the client.
    - REL-a1: a log per run (`diag::log::Logger` behind the `log` facade, D17; the window, `--serve` and `--mcp` write `logs/openstation-<date>-<time>-<pid>.log`, ten kept, 5 MiB each; the rest keep it in memory), every line redacted (`diag::redact`: the Redactor first, then the home, settings and temporary folders, paths cut to base names, secret arguments and bearer tokens masked); the diagnostics bundle (`diag::bundle`, names only with `names=true`, numbers then as `#`); `diagnostics`, `diagnostics.save`, `log.level`, `log.folder`; File ▸ Save diagnostics… and Open the log folder; Preferences ▸ Log detail; `SECRET_KEYS` gains `authorization` and `x-api-key`. Scenario SC-M0-03 (diagnostics half); `tests/diagnostics.rs`, `ui_headless::sc_m0_03_log_detail_and_diagnostics_in_the_window_for_every_source`, the extended `script_output` tests, unit tests in `diag`, `diag::log`, `diag::redact`, `diag::bundle`, `api::diagcmds`, `settings`.
  - **Shared test infrastructure:** ENG-2e: the shared part of the virtual controller's golden-file helper (fingerprint, machine record, holds, blessing, close comparison, deviation file) moved to `fuzzkit::golden`; `tests/common/golden.rs` keeps the report part and re-exports the rest; one machine record for the workspace; `virtual-controller` → `fuzzkit` as a test-only edge. Four new unit tests in fuzzkit; the virtual controller's tests unchanged.
  - **The lead's changes at integration:** M3-b4a, M2-b4, M8-3a5 and REL-c2 unchanged; for M2-b4 the launcher's smoke picture before (`6de884d`) and after (`95546e9`) compared, 1600 x 1000, every pixel equal, and `--smoke-shot` pictures in wireframe and shaded-edges at `95546e9` show the edges in both (the check of the lazy edges no automated test reaches); ENG-2e: the old file's name replaced by `crates/fuzzkit/src/golden.rs` in `machine.txt`'s comment lines (fingerprint untouched), `tests/golden_rules.rs`, the CI step's comment, working rule 11 and the package runner's rule; M8-4a1: both splits of `api::run` kept (`check_call` built on `check_args`, `run` uses `check_call`); M8-2a6a: the uv download request takes the fields it does not set from the default (the first build failed with E0063, missing field `timeout_ms`); M8-3c2: the session also asks for `ext.python action=install|update yes=true` and expects the Developer section's refusal (`api::DEV_OFF`) before the guard; REL-a1: `api::run` keeps its log lines around both checks, and every list several packages extended keeps every entry (18 file commands that always ask, with `diagnostics.save`). Decided by the lead: station format 6 accepted (D19); M2-b4 did L29 point 1; M8-4a1's real install, M8-3a5's live sign-ins, REL-c2's live provider, proxies and Apple's curl with HTTP/2, and M8-2a6a's `unresolvable_name_is_no_name` stay [UNVERIFIED]; REL-a1's entries stay in the File menu (no Help menu).
  - **The window half of the no-network evidence** (the lead, at `858d2ce`, with M8-3c2's commands: the launcher's smoke run with `OPENSTATION_NET_REPORT` set while `netstat -ano` was listed again and again for the smoke process): "smoke: window opened and closed cleanly", "smoke run passed"; smoke processes watched: 1; listings while one ran: 7; endpoint rows: 0; the report: `{"attempts":[]}`.
  - **CI:** run 51564723288 (commit `95546e9`: M3-b4a and M2-b4) green on Windows (2 801 tests), Linux (2 788) and macOS (2 788), in the credential-store job and in the benchmark job, the two SC-M3-02 tests passing on each system. Run 51571529713 (commit `8d2d956`) started no job: the private repository's allowance for GitHub Actions was used up ("The job was not started because recent account payments have failed or your spending limit needs to be increased"); the user made the repository public and the run was cancelled. Run 51574090562 (commit `858d2ce`, all nine packages): green on Windows (2 914 tests), Linux (2 904) and macOS (2 904), 95 test binaries on each, 0 failed; credential-store job green; benchmark job `bench_gate: parse/module_5023_lines mean=-0.01% lower_bound=-0.45% confidence=95% limit=+20% result=ok`, `parse_budget: lines=5023 median=14.65ms min=14.45ms max=15.21ms budget=100ms`; the app smoke run on each system "smoke: window opened and closed cleanly" and `network report: {"attempts":[]}`; golden files: 215 runs compared on each, the same to the last character 168 on Windows, 87 on Linux, 86 on macOS, the widest deviation 3.3e-12 of the tolerance on Windows, 9.07e-5 on Linux, 1.96e-3 on macOS; the first real run of the curl transport on Linux and macOS (`tests/http_local.rs`, 12 tests on Linux, curl's unit tests among them `no_curl_is_left_running` and `a_body_file_is_private_and_removed`, and `refused_request_starts_no_curl`); `a_full_session_with_the_assistant_and_mcp_off_opens_no_connection`, `sc_m0_03_diagnostics_bundle_is_complete_and_redacted` and the two SC-M3-02 tests green on all three systems. Nightly run 51566304422 (commit `95546e9`): every fuzz job green.
  - **The repository is public** since 2026-12-24 (the user made it public after the allowance ran out); CI minutes no longer limit pushes. The lead scanned the whole published tree with the privacy patterns again after that: nothing personal or machine-specific in it.
  - **Plan changes by the lead** (lead notes L34, L35, L36): REL-c3 split, its ai-core half is REL-c3a; M6-a4 waits for the user (`with-user`); what M4-c4 left for M4-c5; four more questions in completion-plan.md's table (what the M2 performance box is judged on, the one real install of the managed Python, the HTTPS session for OmniCore controllers, Manual mode capped at 250 mm/s); the repository's visibility moved to the decided table; the packages ENG-2f and M8-3c5 from the second reading of the merges, and REL-a6a freed from REL-b3 (L36). `packages.tsv`: 217 rows, 115 `done`.
  - **Boxes ticked** (the lead's decision, on the evidence above): M3 "Scripted interference scene reports the expected collision pair and contact time." (M3-b4a: `crates/openstation-app/tests/collision.rs::sc_m3_02_collision_check_reports_the_pair_and_contact_time` and `::sc_m3_02_on_an_opened_backup`, found at lines 382 and 428; CI runs 51564723288 and 51574090562). **M3 is complete**; M3-b4b (the collision window) is scope still being built, not a box. M8 Everywhere "With the assistant and MCP off, OpenStation opens no network connection (tested)." (M8-3c2: `crates/openstation-app/tests/network_off.rs::a_full_session_with_the_assistant_and_mcp_off_opens_no_connection`, found at line 772; CI run 51574090562 with the smoke runs' network reports; the lead's window half).
  - **Boxes advanced, still open:** M8 stage 3 **Flows.** (M8-3a5's profiles; ticked when M8-3a7 and M8-3b are done); M8 stage 4 **Setup.** (M8-4a1; the real install and the offline route, M8-4a4, left); the M2 performance box (M2-b4's work; M2-b5 judges it, with the user's answer on what it is judged on).
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 10.
- **Stubbed (honest):**
  - M2-b4: nothing.
  - M3-b4a: nothing of its list. Left to M3-b4b as the brief splits it: the highlight, `collision.live`, the event-log lines, the matrix editor window and the check after each station run. With a backup open, `rename` renames the backup's routines and data, not the station's parts (a gap of `rename` for a later package).
  - ENG-2e: nothing.
  - M8-3a5: nothing in ai-core. The app side (engine commands, Preferences cards, `assistant::sign_in` with the host id, `sign_in_browser_with` and the model list) is M8-3a7; until it lands the two presets are listed but cannot be signed in to from the app.
  - M8-4a1: nothing of its list is faked. Not built here, by the brief's split: `Runtime::ruff()` (M8-4c1), `adopt_offline` and the transfer archive (M8-4a4), the extension process (M8-4a2-1); extensions do not run yet.
  - M8-2a6a: nothing. Not here by the split (M8-2a6): capped results, `read_more`, `ai.result`, `ai.provider.add timeout=`, the panel's words and its offer of the chain's local provider.
  - REL-c2: nothing.
  - M8-3c2: nothing.
  - REL-a1: the bundle's crash section shows only the count and the newest report's time, not the thread, first line and location (REL-a2 owns the report format and its reader); no `system.info` rows (REL-c4). The assistant's session end is the end of each request.
- **[UNVERIFIED]:**
  - Settled by CI run 51574090562 (no longer open): every package's tests on Linux and macOS, including REL-c2's curl transport against local servers (the 0600 file mode and `kill -0` run only there), M8-3c2's test and the CI smoke steps' report check under Xvfb on Linux and on macOS, REL-a1's tests with the `--serve` log file found through `XDG_CONFIG_HOME` and `HOME`, ENG-2e's helper on the runners (215 golden runs compared on each). Settled at integration: the launcher's `smoke` and `doctor` for every package, M8-2a6a's app line, REL-c2's `network_sites.rs` rows as the app's own test, M8-3c2's window half with the endpoint listing (the lead, above).
  - M2-b4: the GPU memory saved for parts only ever shaded (about 36 MB of edge segments for the 1 M torus, from the code, not measured); the cost of the first frame that draws a big part's edges (not timed on its own); the autosave's time for a 1 M-triangle station (A-P6); the GPU side of the lazy edges has no automated test (checked by the smoke-shot pixel comparisons, the package's and the lead's); the speed figures are from the development PC only, macOS and Linux timing unmeasured.
  - M3-b4a: a screenshot of the card after a typed check.
  - ENG-2e: `fuzzkit::golden` from the app, shown only by fuzzkit's own test until the app's golden traces exist (M4-a3a, M4-b2).
  - M8-3a5: every live sign-in: Sign in with ChatGPT (eligibility, the plan scope, the namespace tools with `strict: false`, the `iss` callback parameter, the live keys), OpenRouter, Entra with a real tenant (the path-less localhost redirect, the scope, consent, the lower-cased tenant id in `iss`), any real OIDC server (M8-live).
  - M8-4a1: the real install (no download made; no `uv`, `python` or `ruff` run; `managed_runtime_installs_into_a_temp_folder` passed only because it returns at once without `OPENSTATION_TEST_NETWORK=1`; the lead keeps it so until the user's go-ahead), the by-hand install into the real folder with its time and size, the start of the window's background install with `yes=true` (it would download), the layout of uv's `.tar.gz` assets and the whole runtime on macOS and Linux, uv behind a PAC or authenticated proxy, the environment's interpreter layout assumed by `env_for`.
  - M8-2a6a: `unresolvable_name_is_no_name` (needs `OPENSTATION_TEST_NETWORK=1`); WinHTTP's late end of a timed-out wait is a measurement on one PC.
  - REL-c2: a live provider through curl, proxies through curl, Apple's curl (LibreSSL) with an HTTP/2 answer, a non-ASCII temporary folder on Windows.
  - M8-3c2: macOS and Linux have no endpoint listing (the guard's record, the report file and the refusals are the evidence there).
  - REL-a1: a real window run writing its log under the real settings folder and naming the graphics adapter; File ▸ Open the log folder starting the file manager.
  - Still [UNVERIFIED] across the project: every live-provider, AWS, Google Cloud, Azure and real-controller fact; the items listed in sessions (a) to (e) of 2026-12-23 and (a) to (g) of 2026-12-24.
- **Figures the packages measured** (in their own runs on the development PC with other work running, not at integration):
  - M3-b4a, the demo run's check through `collision.check` (80 positions, IRB 4600 with the default tool against the demo's table and plate, 12 cores): debug 0.0129 s, optimized 0.0022 s. SC-M3-02: `station: contact at 0.760457 s, oracle 0.760465 s`, `backup: contact at 0.759906 s, oracle 0.759915 s`.
  - M2-b4, `--perf-check` on the 1 M-triangle torus (1280 x 800, vsync off, the development PC's discrete graphics card, old and new programs run alternately): optimized, indexed: old `perf: FAIL` in both rounds, new `perf: PASS` in both (ui p50 6.4 ms against 0.6 to 0.9 ms; load 0.230 s against 0.125 to 0.232 s); unindexed: old `perf: FAIL` twice, new `perf: PASS` twice (ui p50 6.5 to 9.4 ms against 1.2 to 1.5 ms); an earlier pair run while the PC was busier showed the opposite verdicts with the new program's ui time still lower, so the p95 verdict follows the PC's load, and the ui time per frame fell in every run. Debug: indexed load 5.490 s against 0.577 s, shaded ui p50 41.3 ms against 6.7 ms; debug still misses the frame budget, which is judged on the optimized build (A-P7). Not an acceptance result: M2-b5 judges the box.
  - REL-c2 (Windows, System32's curl 8.23.0): Stop answered after 34.7 ms; a silent server timed out after 7.08 s through curl and 4.01 s through WinHTTP (asked for 1 s); a silent stream after 3.05 s through curl.
  - M8-3c2: `netstat -ano: 26 listings in 1217 ms while the session ran (46 ms apart on average), 25 of them wholly within it; the longest listing took 122 ms, the session ran 9.9 times as long`.
- **How to run what exists:**
  - The integration checks (Windows, the development PC, the golden files held exactly with `OPENSTATION_GOLDEN_EXACT=1`; `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean at every state): `cargo test --workspace` 2 801 passed, 0 failed, 91 test binaries at `95546e9`; 2 832 passed, 92 binaries at `feb8b9d`; 2 852 passed, 92 binaries at `a518d2f`; 2 887 passed, 93 binaries at `8d2d956`; 2 914 passed, 0 failed, 95 binaries at `858d2ce`. ENG-2e: `cargo test -p fuzzkit -p virtual-controller` (exact hold) 376 passed, 0 failed; `cargo test --release -p virtual-controller -p kine` 523 passed, 0 failed, 215 golden comparisons, 94 the same to the last character, the widest 2.5 % of the tolerance. Before `main`: `cargo test -p ai-core -p codec` 505 passed, 0 failed, clippy for ai-core clean for the three targets. Clippy for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` clean at `95546e9`, `8d2d956` and `858d2ce`. Launcher at those three commits: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` printed "everything needed to build and run is in place"; the smoke run's network report was `{"attempts":[]}`. CI: run 51574090562 green on the three systems (above).
  - To try (run by the packages, not at integration): run the program, then Simulation ▸ Collisions, or type `collision.check` in the Command line (Ctrl+`); `collision.check what=pose`; `collision.matrix`, `collision.matrix a=tool0 b=<part> on=false`, `collision.matrix reset=true`. Edit ▸ Preferences ▸ Developer; `dev.enable`, then `ext.python` lists the Python for extensions and the pins without downloading (`ext.python action=install yes=true` downloads: not run). File ▸ Save diagnostics…, File ▸ Open the log folder, Preferences ▸ Log detail; `openstation-app --exec "simulate; diagnostics"` prints the bundle of a headless run; `diagnostics names=true`. Tests: `cargo test -p openstation-app --test collision`, `--test ui_headless collision`, `--test network_off -- --nocapture` (prints the endpoint listings on Windows), `--test diagnostics`, `--test ui_headless sc_m0_03`, `--test script_output`, `--test api_engine sc_m8_20`, `--test ui_headless sc_m8_20`, `--lib diag`, `--lib exact_bounds`, `--lib recovery::`, `--lib guard::`, `--test ui_headless a_frame_hands_over`; `cargo test -p ai-core --test http_local -- --nocapture` (both transports on Windows), `--test oauth_profiles`, `--test curl_guard_off`; `cargo test -p fuzzkit`; `cargo test -p virtual-controller` (with `OPENSTATION_GOLDEN_EXACT=1` on the machine that wrote the files). On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Brought onto main after this round's cut, their docs follow in round 11: REL-c3a (the key stores for macOS and Linux in ai-core, commit `57c903d`), M4-c4 (the machine's services, commit `a76945e`), M4-a3a (the simulated I/O model and the `io.*` commands, SC-M4-02, commit `6a0ca51`) and M4-a3b (the I/O tab for a station and a backup, commit `e6fa76c`). The integration checks with them (the development PC, golden files held exactly; fmt and clippy clean at each state): `cargo test --workspace` 2 934 passed, 0 failed, 95 binaries at `57c903d`; 2 987 passed, 96 binaries at `a76945e`; 3 022 passed, 97 binaries at `e6fa76c`; `cargo test --release -p virtual-controller -p kine` 576 passed at `a76945e`; clippy clean for the Linux and macOS targets at `57c903d` and `a76945e`; the launcher's `smoke` and `doctor` as above at `a76945e`; the two real controller backups that are not in the repository run to the same robot times as in round 5 at `a76945e`. CI run 51578240529 (commit `a216e74`, with REL-c3a and M4-c4): green on Linux (2 978 tests) and Windows (2 987), in the credential-store job and in the benchmark job; macOS was given no runner.
  - **The second reading of the lead's merges** (two reviewers and a verifier, lead note L36): eleven of twelve findings confirmed. Three seams of the app are repaired on `main` (commit `8a317a4`: a word typed where a command's or an argument's name belongs no longer reaches the log or the diagnostics bundle; the window's collision check gives the engine's refusals first; a collision check and Python's install in the window leave the engine's log lines), with `cargo test --workspace` 3 025 passed, 0 failed, 97 binaries, `cargo test --release -p virtual-controller -p kine` 576 passed and clippy clean for the three targets. The others are the packages ENG-2f (the scan of the engine's number formats and the close hold) and M8-3c5 (the uv download off Windows). Recorded in decisions.md, "The second reading of the lead's merges of rounds 9 and 10". Left open there, for M8-3c4: a key that was never stored and is typed as the value of an argument that is not secret is kept like any other value.
  - Built in their lanes and waiting for integration (6 packages): M3-b4b (the collision window), M7-a8 (the station backup File menu entries), M2-b5 (the structural half of SC-M2-20), ENG-2f, M8-3c5 and REL-a6a (the coverage measurement). Running now (7 packages): M4-c5 then M4-b2; M8-2a5b, M8-2a8 and M8-2a9; REL-a2 then REL-b4. Ready and not started: REL-c3 (the app side of the key store) and M8-6a1; M8-4a4 waits for the real install. LIC-2 and M6-a4 wait for the user (`with-user`).
  - Confirmed by the lead: `diagnostics` stays `CmdKind::Read`, as REL-a1's brief says (AI clients read the bundle without a question; `diagnostics.save` always asks). Leftovers of the round with their places: lead note L37.
  - Open for the user (nothing waits for them except where named): the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names, the IAM Identity Center write-back (M8-3b-5b), bit-identical runs, what the M2 performance box is judged on (M2-b5), the go-ahead for the one real install of the managed Python (M8-4a1, M8-4a4), the HTTPS session for OmniCore controllers (M6-a4), Manual mode capped at 250 mm/s (M4-c5). The repository's visibility is decided: public.

### Session 2026-12-24 (g) — round 9 of the completion plan: 9 packages

Request: build the ninth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's decisions at integration: decisions.md, "Round 9 of the completion plan — 2026-12-24 (g)", and ADR-018 (`netguard`). Working rule 11 and lead note L28 hold for all of them.

- **Done:**
  - **M4, virtual controller** (engine side; no golden file changed, every one held exactly in each package's run):
    - M4-b1a: interrupts and TRAP routines. `CONNECT` (`ERR_ALRDYCNT`, `ERR_INOMAX`), `ISignalDI`, `ISignalDO` (`low`, `high`, `edge`, `\Single`, `\SingleSafe`), `ITimer` (once or cyclic), `IDelete`, `INTNO`. A TRAP is a pushed activation that runs at the virtual time its interrupt is generated: before the next statement, or in the middle of a `WaitTime`, a signal wait or a move, after which the program goes on where it was and a wait keeps its own end. Interrupts that come during a TRAP queue (at most 30, the overflow ends the run); an error that leaves a TRAP and any `RAISE` in a TRAP reach the system error handler; a TRAP may move the robot only when it stands still; a TRAP ending on a zoned move returns when the robot has finished; interrupts are dropped when the program ends. `RunReport::traps`, `LogKind::Interrupt`, the TRAP log lines. 33 tests in the new `tests/interrupts.rs`, 6 unit tests in `interrupts`, more in `rapid_sys`; `corpus_38_whole_cell_demo_runs_past_its_settings` now gets past `ISignalDI`.
    - M4-b1b: interrupt control. `ISleep` / `IWatch` (`ERR_UNKINO`, `ERR_INOISSAFE`), `IDisable` / `IEnable` (first in first out before the next statement), the queue limit pinned for the disabled case, queued interrupts dropped at the end with a note, honest not-yet errors for `ISignalAI`, `ISignalAO`, `ISignalGI`, `ISignalGO`, `IError`, `IPers`, `IVarValue` and a signal passed as a routine parameter; the committed A22 test (`a22_copy_out_overwrites_a_trap_write_documented`). `tests/interrupts.rs` grows to 48 tests, 5 new unit tests in `interrupts`.
    - M4-c7: a function nest deeper than 4 (debug) / 16 (optimized) levels continues on a scoped thread with room for the whole call depth (64 MiB debug, 16 MiB optimized); the depth limit ends a deep recursion with its message on a 512 KiB thread in both builds, also inside a TRAP and through error handlers; a returning recursion of depth 100 computes its value there; a branching recursion one level past the caller's share starts about one thread per level of that share (5 instead of 16 in a debug build, 17 instead of 65 536 in an optimized one), not one per call past it. The tests that ran on 16 MiB threads now run on 512 KiB threads. Round 5's "Found, not changed" (a) is settled.
  - **M7, backups and portability:** M7-a5: station backups through the engine. `backup.create path= [controller=]`, `backup.verify path=`, `backup.restore path= to= [replace=] [open=]` over `station_backup.rs`: the station with each mesh stored once by its SHA-256, the RAPID code, the linked controller backup from memory (`backup::irc5::Source`, `Irc5Backup::source()`, `ImportedCell::backup_source()`), the last run's settings; byte-identical split and join (a station that would not come back byte for byte is refused before anything is written); every check before the restore engine writes; atomic restore, replace only over an earlier restore; `open=true` puts the robot at the backed-up start joints; a failed open names the restored folder. The transfer package carries `station.osbackup` ("format 3"). Scenarios SC-M7-19 (first form: the demo station and the synthetic sample backup), SC-M7-20 and SC-M7-21 written; SC-M7-01 updated. Tests: 12 in `station_backup::tests`, `backup::irc5::tests::source_gives_the_tar_bytes_or_the_folder_tree`, `api_engine.rs::{backup_commands_create_verify_restore, backup_commands_always_ask, backup_restore_that_cannot_open_names_the_restored_folder}`, `e2e_scenarios.rs::{sc_m7_19_..., sc_m7_20_..., sc_m7_21_...}`.
  - **M8, the assistant:**
    - M8-3c1: the crate `netguard` (ADR-018; 13 unit tests); every connection, listener and program start of ai-core, controller-comms and the app guarded, `HttpRequest.purpose`, `HttpError::Denied`; "Use the assistant" (`Settings.ai_enabled`, off by default, providers' users migrated on and the decision written at once), `ai.enable`, `api.serve`, `net.report` (new `api/netcmds.rs`); `ai.test` / `ai.ask` refuse while off (engine and window), the window also `ai.compact` and `ai.continue`; the Assistant panel's off state with **Turn the assistant on**; Preferences ▸ AI providers' first row and "Network activity this session"; Preferences ▸ Automation through `api.serve`; dropping a `Server` joins its accept thread (a restart on the same port binds); `OPENSTATION_NET_REPORT`; the source scan `tests/network_sites.rs` (every site listed with its purpose, no network crate in `Cargo.lock`); refusals proven in processes of their own (`ai-core/tests/net_denied.rs`, `controller-comms/tests/net_denied.rs`); the window test `the_assistant_switch_and_network_activity_for_every_source` (demo station and an opened backup).
    - M8-3c3: `ai_core::secrets::{Redactor, ScrubStream}`; registration in `auth::apply`, `CredCache::put`, the OAuth `TokenCache`, the SSO token, `ai.key` and `Server::start`; scrubbing in `Client::turn` / `turn_chain` (streamed and whole, the turn, errors), `Ledger::record`, the token command's error, `save_chat`, both chat exports, `markdown`, the Command line's lines, every print of `main.rs` and the `--perf-log` lines; `Call`'s `Display` and `Debug` masked, `SECRET_KEYS` with the four token names; the `--exec` / `--script` and `--serve` leaks and the Command line's `run path=` line fixed; `AiSettings::with_store`, `keys_in_memory`, `OPENSTATION_SECRET_STORE=memory`, `secrets() -> Arc<dyn SecretStore>`, `secrets_for` removed; the app's assistant tests moved to a store in memory. No new engine command.
    - M8-2a5a (a library in `ai-core`; in the app only the field and the saved flag): `ToolSpec.deferred`, `Part::ToolRefs` with its JSON, `defers`, `loaded_tools`, `tool_refs_text`, `neutral_text`; on Anthropic's own API `defer_loading` and `tool_reference` blocks for the documented models; every other address, route and format leaves deferred tools out and names found tools as text; the meter counts deferred tools 0; chats keep the flag. Tests in `chat`, `context`, `providers::anthropic`, the new `tests/deferred_tools.rs`, and `assistant::tests::chat_tools_keep_their_deferred_flag`. Nothing uses it yet (M8-2a5b).
  - **Release:** REL-a3b: the malformed-input harness for the app (`tests/malformed_files.rs`, 39 tests: station files, JSON, settings, recent files, process templates, chats, typed commands, the assistant's settings and rate-limits files, an opened backup), `mcp` (`tests/malformed.rs`, 11: JSON-RPC, the signed request state, the HTTP request reader) and `ai-core` (`tests/malformed.rs`, 29: SSE, providers, the ledger, addresses, the AWS event stream, the AWS ini files, the kept sign-in record); `fuzzkit::oracle` for error texts; ten faults found and fixed, each with its regression test (token-count overflows, a bad byte that emptied the ledger or the recent list, slow reads of many lines or budgets, inputs copied into messages whole or with Rust's escapes, `""` as a command or argument name).
  - **Shared primitives:** ENG-2d: the MCP server's request reader and answer writer use `codec::http1` (a third rule set `Rules::LooseLf`, `read_start_line`, `read_header_lines`, `Connection`, `response_with`, the phrases of 411 and 413, a retry on an interrupted read); every answer to a request it accepted is the same, its limits and refusal sentences are the same; what reads differently (a line over 8 KiB read whole, a head ending in a lone CR refused, one refusal sentence) is listed in decisions.md. No HTTP/1.1 reader is left outside `codec`. `codec` 30 → 43 tests, `mcp::http` 4 → 15.
  - **The lead's changes at integration:** two earlier tests of a broken-off answer compare the joined text (the scrubber may split a text event; M8-3c3); the app's `Cargo.toml` keeps both `codec` and `netguard`, architecture.md both crate rows (M8-3c1); the golden-rules test that read `exec.rs` stops only at an attribute in the first column (M4-c7's test-only field had stopped it: the first full run with the three virtual-controller packages gave 2 631 passed, 1 failed; after the change all 17 tests of `golden_rules.rs` pass); REL-a3b's settings tests use `AiSettings::with_store` with a store in memory, and `Cargo.lock` keeps both new ai-core lines (`fuzzkit` for tests, `netguard`); the redaction of a turn's parts scrubs the names of a `ToolRefs` part too (`every_kind_of_part_is_scrubbed_also_inside_a_tool_result`, M8-2a5a with M8-3c3); ENG-2d and M7-a5 unchanged. Decided by the lead: the order of the execution log's times is left to M4-c4; REL-a3b's inputs built inside its tests are accepted (no corpus folder); its leftovers go to REL-a4a and REL-a4b, M7-a5's background task to M7-a8 (lead note L33); deferred tools stay out on Bedrock Converse and the cloud routes of the Anthropic format; M4-c7 settles round 5's finding (a).
  - **Plan changes by the lead** (lead notes L30 to L33): M8-2a6 split, its ai-core half is M8-2a6a so that REL-c2 (curl for macOS and Linux) does not wait for the assistant's window packages; two wave-placement dependencies removed (M4-a3a on M4-c4, M8-3a5 on M8-2a5b); the shared golden-file helper moves to `fuzzkit::golden` in the new package ENG-2e (M4-b2 and M4-d1b depend on it); this round's leftovers placed. `packages.tsv`: 214 rows, 106 `done`.
  - **Real programs** (the lead, the program built at `32ce96a`, debug, headless: open, then simulate): the two real controller backups that are not in the repository, each opened as a folder and as a `.tar`: all four runs end with exit code 0, robot times 3 001.6 s and 317.6 s, the figures round 5 recorded. So M4-a2a, M4-a2b, M3-c11, M4-b1a, M4-b1b and M4-c7 changed nothing in these two programs' cycle times; round 7's open item on the cycle times before and after M4-a2a is settled for them.
  - **The smoke run's network report** (`OPENSTATION_NET_REPORT`, read by the lead at `590dc66`, `32ce96a` and `03855e6`): `{"attempts":[]}` each time: the smoke run connects nowhere, listens nowhere and starts no program.
  - **CI:** the first six packages, commit `32ce96a`, run 51560145724: green on Linux (2 700 tests) and Windows (2 713), in the credential-store job and in the benchmark job; macOS was given no runner (the job was cancelled after 15 minutes in the queue and no step ran), which alone marks the run failed. ENG-2d, M7-a5 and M8-2a5a: run 51564723288 (commit `95546e9`, which also holds M3-b4a and M2-b4): green on Windows (2 801 tests), Linux (2 788) and macOS (2 788), in the credential-store job and in the benchmark job. Golden files on the runners (215 runs compared on each): the same to the last character 168 on Windows, 87 on Linux and 86 on macOS; the widest deviation 3.3e-12 of the tolerance on Windows, 9.07e-5 on Linux and 1.96e-3 on macOS. Benchmark job: `mean=-0.39% lower_bound=-3.82% confidence=95% limit=+20% result=ok`, `median=20.45ms` of 100 ms (run 51560145724); `mean=-0.93% lower_bound=-4.65% confidence=95% limit=+20% result=ok`, `median=20.32ms` (run 51564723288).
  - **Boxes ticked:** none (no package claims one).
  - **Boxes advanced, still open:** M7 "A tampered archive (one flipped byte) is detected and rejected with a precise message." (SC-M7-20 exists and passes on Windows) and M7's restore E2E (SC-M7-19's first form): both ticked by M7-a6 with the north-star stations and the CI run. M8 "With the assistant and MCP off, OpenStation opens no network connection (tested).": the guard and the scan are in place; the no-network test is M8-3c2's. M8 stage 3 "No secret leaks.": the redaction and the fixes are in place; the planted-secret test is M8-3c4's. M8 stage 2 **Context.**: the wire-format half of tool search (M8-2a5a); M8-2a5b's `deferred_tools_are_found_then_called` judges it. M4 box 1: the interrupts are preconditions (the north-star demo's TRAP); M4-d closes it.
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 9.
- **Stubbed (honest):**
  - M4-b1a: nothing of its list. By the brief's split, not here: `ISleep`, `IWatch`, `IDisable`, `IEnable`, the drop note, the not-yet list and the A22 test (M4-b1b, done this round); the app side (M4-a3a, M4-b2). Whether a controller lets a TRAP's last zone blend into the interrupted routine's next move is not modelled (the robot stops at the end of the TRAP's path).
  - M4-b1b: nothing of its list. Not here: the I/O tab and the `io.*` commands (M4-a3a, M4-a3b), interrupts end to end with SC-M4-03 (M4-b2). Long-jump error recovery stays not supported; the engine's handler search up the call chain differs from the kernel's long-jump search (pre-existing; decisions.md, round 9).
  - M4-c7: nothing. A recursion with more operators around the call than the thread's stack holds (about 50 in a debug build, 130 in an optimized one) can still overflow, as before the package.
  - M7-a5: nothing of its list. Not here: the File menu entries and dialogs (M7-a8), the north-star stations in SC-M7-19 (M7-a6). Known limit (the lead's decision): the commands run on the window's thread (100 MB of controller files: 0.8 s to create and 1.6 s to restore with opening in the optimized build, about 5 s in a debug build); `open=true` still builds the restored station a second time (both for M7-a8, L33).
  - M8-3c1: nothing. Not built because the commands or callers do not exist yet (their packages guard them): `ai.provider.test`, `ai.models refresh=true`, `ai.provider.signin`, `ai.auth.check`, the MCP client's servers (M8-5b4a), the skills folder opener (M8-5a1), `controller.connect`'s permit (M6-c1a). The no-network test is M8-3c2's.
  - M8-3c3: nothing. The planted-secret test is M8-3c4's.
  - M8-2a5a: nothing of its list. Not here: `ToolMode`, `tool_search`, `call_tool`, `agent::search_tools`, `ai.model tools=` (M8-2a5b); OpenAI's native client `tool_search` (M8-2a5c, optional).
  - REL-a3b: nothing. Left on purpose: the readers listed for REL-a4a and the error-text points for REL-a4b (L33); regression inputs as files under `tests/corpus/malformed/` (built in the tests instead, accepted by the lead).
  - ENG-2d: nothing.
- **[UNVERIFIED]:**
  - Linux and macOS for all nine packages: they ran their tests on Windows only in their own runs; CI run 51564723288 then ran all nine on Windows, Linux and macOS, green (under Done), which settles it except for what is Windows only by design (the locked-file step of SC-M7-21). Cross-target clippy in the packages' own runs: M8-3c1 for all its crates (Linux and macOS), M8-3c3 for ai-core only and for Linux only, the other seven none (the lead's cross-target clippy for Linux and macOS is clean at both commits).
  - M4-b1a: A-M4-U2, U8, U11, U17 and the readings R1, R2 against a controller or a RobotStudio VC (M6).
  - M4-b1b: A-M4-U10, U18, A-M4-b1b-1, A-M4-b1b-2 and A-M4-U15 (A22) against a controller or a RobotStudio VC (M6).
  - M4-c7: the stack figures are Windows x86-64 figures; other systems' frames may differ (the 512 KiB tests are the check there); that their thread stacks are reserved and taken page by page as on Windows; a Linux system with strict overcommit could refuse a 64 MiB / 16 MiB stack (the run then ends with the "could not start a thread" error; not tried); speed in a debug build not timed.
  - M7-a5: SC-M7-21 inside a folder a sync client watches (A-rename; a local check); its locked-file step is Windows only; a controller restoring a backup OpenStation writes (A29).
  - M8-3c1: the no-network proof itself (M8-3c2); the window's `restart_api` is not reached by a test (its decision `needs_restart` is).
  - M8-3c3: `script_output_never_shows_a_key` on Linux and macOS (the settings folder through `XDG_CONFIG_HOME` and `HOME`).
  - M8-2a5a: every provider live (requests are built and checked, nothing is sent); A11 and A12; whether Anthropic accepts the `tool_reference` form as built (M8-live, L33 point 5).
  - Settled at integration (no longer open): the app with the changed virtual controller (M4-b1a, M4-b1b, M4-c7) and with ENG-2d's reader (the app's HTTP tests `local_api_stop.rs` and `mcp_station.rs`); M7-a5's launcher `smoke` and `doctor`; the cycle times of the two real backups after M4-a2a (above). Settled by CI run 51564723288, where they ran green on Linux and macOS: M4-c7's small-stack tests (`deep_function_recursion_ends_with_an_error`, `a_returning_recursion_of_depth_100_computes_its_result_on_a_small_stack`, `a_recursion_inside_operators_ends_with_the_depth_error`, `a_deep_recursion_in_a_trap_routine_ends_with_the_depth_error`), M8-3c3's `script_output_never_shows_a_key`, and M7-a5's scenarios SC-M7-19 (first form), SC-M7-20 and SC-M7-21 (without its Windows-only step).
  - Still [UNVERIFIED] across the project: every live-provider, AWS, Google Cloud, Azure and real-controller fact; the items listed in sessions (a) to (e) of 2026-12-23 and (a) to (f) of 2026-12-24.
- **Figures the packages measured** (in their own runs on the development PC with other work running, not at integration):
  - M4-b1a, `examples/exec_timing.rs`, release, minimum of each round: logic-loop (800 002 instructions) base 131.5-183.6 ms against 135.5-150.6 ms; zoned-chain 4.72-7.48 against 4.63-4.92 ms; interrupt polling not measurable above the noise. M4-b1b: logic-loop median 137.973 ms, min 135.252 ms. M4-c7: function-with-motion median of medians 4.316 ms before, 4.360 ms after; calls-and-handlers 0.033 ms both; a move to the nest's thread costs about 120 µs.
  - M7-a5, the synthetic sample backup with 100 MB of extra files, through the engine: release open 0.31 s, create 0.80 s, verify 0.72 s, restore 1.36 s (`open=true` 1.60 s); debug about 5 s each.
- **How to run what exists:**
  - The integration checks (Windows, the development PC, the golden files held exactly with `OPENSTATION_GOLDEN_EXACT=1`): with the first six packages (`32ce96a`) `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean, `cargo test --workspace` 2 713 passed, 0 failed, 89 test binaries; with all nine (`a3f152b`, the same code as `03855e6`) fmt and clippy clean, `cargo test --workspace` 2 767 passed, 0 failed, 90 test binaries; `cargo test --release -p virtual-controller -p kine` 523 passed, 0 failed, 16 test binaries, 215 golden comparisons, 94 the same to the last character, the widest 2.5 % of the tolerance; clippy for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` clean at both commits. Launcher at both commits: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` printed "everything needed to build and run is in place". CI: run 51560145724 green on Linux (2 700 tests) and Windows (2 713), in the credential-store job and in the benchmark job; macOS was given no runner (the job was cancelled after 15 minutes in the queue and no step ran), which alone marks the run failed; run 51564723288 (commit `95546e9`, which also holds M3-b4a and M2-b4): green on Windows (2 801 tests), Linux (2 788) and macOS (2 788), in the credential-store job and in the benchmark job.
  - To try (run by the packages, not at integration): in the Command line, `backup.create path=<file>.osbackup`, `backup.verify path=<file>.osbackup`, `backup.restore path=<file>.osbackup to=<new folder>`; `net.report`; `ai.enable on=true`; Preferences ▸ AI providers shows the switch and the network activity. In a temporary profile, `openstation-app --exec "net.report; ai.provider.add id=x kind=anthropic url=http://127.0.0.1:9 model=m auth=none; ai.test"` prints `switches: assistant off, local API off, MCP off` and ends with `line 1: ai.test: The assistant is off (Preferences, AI, Use the assistant).` (exit 1); with `OPENSTATION_SECRET_STORE=memory`, `openstation-app --exec "ai.provider.add id=x kind=anthropic url=http://127.0.0.1:9 model=m; ai.key provider=x key=<anything>"` prints `> ai.key provider=x key=••••`. Interrupts ran through the virtual controller's own tests, not in the window (the app side is M4-b2). Tests: `cargo test -p virtual-controller --test interrupts` and `--test machine`; `cargo test -p openstation-app --test e2e_scenarios sc_m7_19`, `sc_m7_20`, `sc_m7_21`, `--test api_engine backup_commands`; `cargo test -p netguard`; `cargo test -p ai-core --test net_denied`; `cargo test -p controller-comms --test net_denied`; `cargo test -p openstation-app --test network_sites`, `--test script_output`, `--test ui_headless the_assistant_switch`, `--test ui_headless a_key_never_shows`; `cargo test -p ai-core redactor`, `--test deferred_tools`, `--test malformed`; `cargo test -p mcp --test malformed`; `cargo test -p openstation-app --test malformed_files`; `cargo test -p codec -p mcp`. On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Brought onto main after this round's cut, their docs follow in round 10: M3-b4a and M2-b4 (both in CI run 51564723288, green on the three systems), ENG-2e, M8-3a5 and M8-4a1; with all five `cargo test --workspace` on Windows: 2 852 passed, 0 failed, 92 test binaries. Finished in their lanes and next to come onto main: M8-2a6a and REL-c2. Ready and not yet started (the lead): REL-b4, and M6-a4 once REL-c2 is on main. Running now (11 packages): M8-3c2 then REL-a1; M4-c4; M4-a3a then M4-a3b; M3-b4b, M7-a8 and M2-b5; M8-2a5b, M8-2a8 and M8-2a9. LIC-2 waits for the user (`with-user`).
  - Open for the user (nothing waits for them, except the Windows switch), unchanged since round 6: the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names, whether a renewed IAM Identity Center token may be written back into the AWS CLI's cache (M8-3b-5b), and whether runs should be identical bit for bit on every computer. New in this round: what the M2 performance box is judged on (question 1 of the performance brief; the plan recommends the optimized build on the development PC's graphics card with vsync off, p95 frame time at most 16.7 ms), and the go-ahead for the one real install of the managed Python, which downloads uv, Python and ruff (M8-4a1's check by hand).

### Session 2026-12-24 (f) — round 8 of the completion plan: 6 packages

Request: build the eighth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's decisions at integration: decisions.md, "Round 8 of the completion plan — 2026-12-24 (f)". Working rule 11 and lead note L28 hold for all of them.

- **Done:**
  - **M2, 3D station:** M2-c6: a STEP assembly imports as one station part per placed part, each at its assembly placement, named after its CAD product and made unique in the station (a second import gives "SplinePlate 3", "SplinePlate 4"); parts of one shape share one mesh; one undo step; the new parts are selected together. A file whose one part is placed away from its origin is one part named after the file, at that placement. `import path= as=parts|one` (`one` keeps the old merged part) and the new `import.check path=` (faces read, faces left out by reason, notes, each placed part with its position and turn, without importing; an AI client always asks). The same through File ▸ Import, drag and drop, `--open`, the Command line, `--exec` and MCP, with the demo station or a backup open. New sample `e2e/samples/spline-assembly.step` (five placed parts of three shapes, one in inches), scenarios SC-M2-22 and SC-M2-23 (a circle-centre snap on a turned part of the assembly). The `.ostation` format is unchanged (no version taken). `station_model::testutil::compare_or_bless` replaces two copies of the golden-file helper. With it the decisions entry "STEP B-spline faces and assembly placements (ADR-010 follow-up)" is written (A42 to A48, A35 revised) and docs/references.md has a STEP item.
  - **M3, kinematics and motion:** M3-b3: the app's collision check is an adapter over `kine::collide`. Simulation ▸ Collisions checks the robot's base, links and tool (its drawn volume up to 5 mm short of the TCP; without a tool a 1 mm, 50 mm stub) against each other and every visible part, all the way between the run's positions, with the time each contact begins (never late), the pair by name and when it ends; in the background with progress and Cancel; in an opened backup too (the station's mounted tool, the station's base). The collision settings are one undo step (`Step::CollisionMatrix`); a report belongs to its run and is dropped with it. `ToolDef::pieces` gives the tool as convex pieces. No engine command yet: M3-b4a adds `collision.check`, the station-file section and SC-M3-02; until then the check runs from the window only and cannot be run through the engine. 14 tests in `collision.rs`, one in `journal.rs`, one window test (`ui_headless::collision_check_runs_in_the_background_for_every_source`).
  - **M7, backups and portability:** M7-a7: File ▸ Export transfer package writes the controller layout for a station and with a backup open: the program modules in `RAPID/TASK1/PROGMOD/` (built first, CR LF, ISO 8859-1), `<Module>.pgf`, `TRANSFER.txt` (the task, then the modules in load order), `station.ostation`, under the SHA-256 manifest, written in one step. New engine command `export.package path=` (asks in every AI mode, refuses a list of folders); `backup::package::transfer_list` (verifies the package first, then reads the list, for M6-c2's upload) and `transfer_text`; module names follow the controller client's remote file name rule. SC-M7-01 extended (layout, list, module bytes, the backup case). Beyond the package: the tool layer refuses a list of several files for any file argument (open, import, save, the exports) instead of joining it into one name.
  - **M8, the assistant** (libraries in `ai-core`, checked against scripted streams and a scripted token endpoint only):
    - M8-3b-4: a fifth wire format, Amazon Bedrock's Converse (request, cache points, adaptive thinking for Claude, the event-stream decoder, failures sorted for the fallback chain); Claude through Bedrock's InvokeModel (the Anthropic body, cache breakpoints and betas in the body, chunks read by the Anthropic decoder) and through Google Cloud's `:streamRawPredict`; `providers::Route` stored with a provider; `base_model` reads cloud model ids for thinking, server-side fallbacks and prices; model ids percent-encoded in signed addresses (checked through WinHTTP on Windows); three Bedrock presets. Tests: 14 in `providers::bedrock`, 3 in `providers::anthropic`, 3 in `providers`, one changed in `usage`, and `winhttp_local::encoded_path_reaches_the_server_unchanged`.
    - M8-3b-6: Google Application Default Credentials as a sign-in kind (`{"type": "adc"}`): the gcloud file found on every system, its refresh token exchanged at Google's token endpoint, the token kept until five minutes before it runs out, the quota-project header, the expired and service-account messages, one renewal after a 401; `vertex_host` and the two address builders; presets `vertex-claude` and `vertex-gemini`. 14 tests in `auth::google`.
  - **Shared primitives:** ENG-2c: the app's PNG writer, `backup`'s manifest hashes, `mcp`'s Base64 and the Base64 helpers in tests take their primitives from `codec`; `backup::sha256` and `mcp::b64` are door modules over it; no private copy of a hash, checksum or encoding is left (D11, L25). Nothing changed byte for byte: the PNG bytes were pinned before the change (`shot::tests::written_bytes_are_pinned`), and the old Base64 reader's answers to all 111 111 short texts (`decode_reads_every_short_text_as_it_always_did`). The HTTP/1.1 reader of `mcp/src/http.rs` is left as it is, for the lead to place (decisions.md, round 8, ENG-2c point 7).
  - **The lead's changes at integration:** the app lines M8-3b-4 listed (a provider added by kind takes the standard route; the refusal of an unknown kind lists the kinds from the code; the app's assistant tests script the four wire formats that stream server-sent events, Converse being tested in ai-core); `assistant::pictures_in_results` stays false for Converse (the cautious choice); a new chain test for an entry that answers as an event stream (`client.rs`, `an_event_stream_entry_of_a_chain_falls_back_only_before_any_word`), promised in decisions.md (e); M8-3b-6's app lines built and passed; `import.check` and `export.package` both in the tool layer's `FILE_COMMANDS` test list; every test M7-a7, M2-c6 and earlier packages appended to `tests/api_engine.rs` and `tests/e2e_scenarios.rs` kept. Decided by the lead (lead note L29, points 6 to 8): a Bedrock guardrail or content-filter decline moves a fallback chain on; the regional price premium and `Preset::fields` / `Preset::build` go to M8-3b-8; M3-b3's test keeps the 40 mm block with two stretches, and "on the surface" means within 0.005 mm. No row was added to `packages.tsv` since round 7 (211 rows).
  - **A second reader for the lead's changes of 2026-12-24** (letter (e)): two independent reviewers and a verifier read the golden-file helper of the virtual controller and the merged turn reader of ai-core. All seven findings were confirmed and fixed: one defect of the turn reader, a too lenient rule and a gap older than the change in the golden files' comparison, and missing tests. decisions.md, 2026-12-24 (e), has the detail.
  - **CI** (run ids as GitHub shows them): the run that holds this round's six packages, 51546851243 (commit 5f32e51): green in every job. Windows 2 518, Linux 2 505, macOS 2 505 passed, 0 failed; "smoke: window opened and closed cleanly" on each; `credential-store` ran its one test; `bench_gate` "parse/module_5023_lines mean=-0.84% lower_bound=-1.50% confidence=95% limit=+20% result=ok", `parse_budget` "lines=5023 median=17.72ms min=17.21ms max=28.53ms budget=100ms". The golden files' close hold with the stricter rule for printed numbers refused nothing on Linux or macOS.
  - **Boxes ticked:** none (no package claims one).
  - **Boxes advanced, still open:** M3 "Scripted interference scene reports the expected collision pair and contact time": its app half is built (M3-b3), but not through the engine; M3-b4a claims it with SC-M3-02. M8 stage 2 **Wire formats.**: the Bedrock (M8-3b-4) and Vertex (M8-3b-6) parts of "Bedrock Converse, Azure and Vertex follow in stage 3", at library level. M8 stage 3 **Flows.**: "Google ADC" and the Google halves of "The flows are tested against a mock authorization server" and "Tokens refresh before they expire" (M8-3b-6, a scripted token endpoint). Both M8 boxes are judged once SC-M8-04 (M8-3b-8) drives them through the app.
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 8.
- **Stubbed (honest):**
  - M2-c6: nothing of its steps. Left out: the tessellated-only `StepError::NoShapes` text (outside its file list); renaming the code's `ASSUMPTION (STEP ..., U<n>)` comments to A42..A48 (one later change for code and log); a single part imported twice still gives two parts of one name (as before).
  - M3-b3: no engine command, no station-file section or `.ostation` version (M3-b4a); no highlight, live mode, event-log lines, matrix editor or automatic check after a station run (M3-b4b); the card has no clearance field (`AppState::collision.clearance_mm`, 0 until M3-b4a's commands set it).
  - M7-a7: nothing.
  - M8-3b-4: nothing of its list. Not here by the brief's split: the `kind=` error text, engine commands, Preferences and SC-M8-04 (M8-3b-8); ADC and the Vertex presets (M8-3b-6, done this round). The regional price premium and `Preset::fields` / `Preset::build` are M8-3b-8's (the lead's decision): until then a regional Bedrock or Vertex id is priced 10 % low.
  - M8-3b-6: nothing else of its list. Not here: `Preset::fields` / `Preset::build` and the regional premium (M8-3b-8); the check of Vertex's `FunctionDeclaration` / `ThinkingConfig` reference pages that the brief asks for before the `vertex-gemini` preset ships (A-c15; nobody has read them yet); the engine commands (`auth=adc`, `project=`, `location=`), the Preferences fields, `ai.auth.check` and SC-M8-04's *Vertex through ADC* (M8-3b-8).
  - ENG-2c: nothing. Left on purpose: the HTTP/1.1 reader of `mcp/src/http.rs` (its decision 7).
- **[UNVERIFIED]:**
  - Linux and macOS for all six packages: they ran their tests on Windows only in their own runs, and M8-3b-4 and M8-3b-6 did not run clippy for the Linux and macOS targets; settled by the CI run that holds them (above).
  - M2-c6: A42, the direction of a placement (no assembly from a commercial CAD system with known part positions has been read; the brief's Question 4); SC-M2-22 and SC-M2-23 inherit it (the sample is written by the same reading). A screenshot of the imported assembly.
  - M3-b3: the collision geometry is the drawn shells and the cosmetic tool, not ABB CAD (A49); a screenshot of the card.
  - M7-a7: a real controller loading the modules a package lists, or reading the `.pgf` (A29, A38; the upload is M6-c2).
  - M8-3b-4: every call to Amazon Bedrock and Google Cloud (no live account; every stream built from the documented shapes); whether Bedrock accepts the cache points, `display: "summarized"` through Converse and `outputConfig.effort` on other models; Google's reading of a percent-encoded `@` (`%40`); the curl transport on Linux and macOS for the encoded path (the WinHTTP check runs on Windows only). M8-live.
  - M8-3b-6: every call to Google (the token endpoint and the model answers are scripted); A-c13, A-c14, A-c15, A-c10 and the `%40` label. M8-live.
  - ENG-2c: the cargo-fuzz workspace `crates/station-model/fuzz/`, which builds the changed `tests/malformed_inputs/mod.rs` with `#[path]`, was not built with the package (it needs nightly cargo-fuzz); the nightly CI fuzz job is the check.
  - Settled at integration (no longer open): the app with M8-3b-4's and M8-3b-6's changes, and the launcher's `smoke` and `doctor` for every package: the integration run below.
  - Carried from earlier rounds and still open: the items listed in sessions (a) to (e) of 2026-12-23 and (a) to (d) of 2026-12-24.
- **Figures the packages measured** (in their own runs on the development PC with other builds running, not at integration):
  - M3-b3, the demo run's check (80 positions, IRB 4600 with the default tool, the demo's table and plate, the 40 mm clamp): debug clear in 0.0078 s, with the clamp in 0.0204 s; optimized clear in 0.0017 s, with the clamp in 0.0034 s (12 cores).
  - M2-c6, `import_file_timed` on `spline-assembly.step` (5 parts of 3 shapes, 5 492 triangles merged), 7 runs each, before (one merged part) against after: debug parse 209.5-268.0 ms against 214.9-246.5 ms, convert 0.45-0.59 ms against 0.65-1.04 ms; optimized parse 15.7-21.2 ms against 15.9-19.2 ms, convert 0.07-0.11 ms against 0.09-0.24 ms; read below 0.5 ms and weld 0 in both (the first debug read after the change 14.3 ms). Adding the parts to the station is not in these figures.
- **How to run what exists:**
  - The integration checks on `main` with this round's six packages and the review's fixes (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`, both clean; `cargo test --workspace --no-fail-fast` with `OPENSTATION_GOLDEN_EXACT=1`: 2 518 passed, 0 failed, 0 ignored, 79 suites; `cargo test --release -p virtual-controller -p kine` (the close hold of the golden files): 456 passed, 0 failed, 15 suites. Launcher: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
  - To try (run by the packages, not at integration): File ▸ Import (or drop) `e2e/samples/spline-assembly.step`: five parts appear in the Station tree, selected; one Undo takes them away. In the Command line: `import.check path=e2e/samples/spline-assembly.step`, `import path=e2e/samples/spline-assembly.step as=one`. Run the program (Simulate), then Simulation ▸ Collisions: the status bar shows "Collision check" with its progress and Cancel, then the card lists the pairs; the same in an opened backup's Run tab. File ▸ Export transfer package, or `export.package path=<new folder>`, then look at `TRANSFER.txt`. Tests: `cargo test -p openstation-app --test e2e_scenarios sc_m2_22` and `sc_m2_23`, `sc_m7_01`; `--test api_engine import` and `export_package`; `cargo test -p openstation-app --lib collision::tests`; `cargo test -p backup` (the package and the malformed-input harness); `cargo test -p ai-core providers::bedrock`, `auth::google`; `cargo test -p mcp b64`, `cargo test -p openstation-app --lib shot::tests`. `OPENSTATION_BLESS=1 cargo test -p station-model committed_spline` writes the sample again. On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Ready and not yet started (`plan_tool.py ready`, less the packages running now): REL-a3b. Running now (not part of this round): M4-b1a, M4-b1b, M4-c7, M8-3c3, M8-3c1, M3-b4a, M2-b4, M7-a5, M8-2a5a. LIC-2 waits for the user (`with-user`).
  - Settled by the lead: the HTTP/1.1 reader of `mcp/src/http.rs` (ENG-2c, decision 7) gets a package of its own, ENG-2d (plan/eng-2.md).
  - Tried by the lead and still [UNVERIFIED]: the check of Vertex's reference pages before the `vertex-gemini` preset is offered (M8-3b-6, A-c15). The pages could not be opened in this session (the documentation moved to another host, and fetching it was not permitted). A web search showed `parametersJsonSchema` described on the `FunctionDeclaration` page of the v1beta1 reference, as an alternative to `parameters` that cannot be combined with it, and the thinking guide saying that Gemini 3 models take a thinking level; the preset calls the v1 address, and whether v1 takes `parametersJsonSchema` was not seen. A search result is not a reading of the page: lead note L29 point 9 gives the check to M8-3b-8, before the preset appears in Preferences.
  - Open for the user (nothing waits for them, except the Windows switch), unchanged since round 6: the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names, whether a renewed IAM Identity Center token may be written back into the AWS CLI's cache (M8-3b-5b), and whether runs should be identical bit for bit on every computer.

### Session 2026-12-24 (d) — round 7 of the completion plan: 6 packages

Request: build the seventh round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's decisions at integration: decisions.md, "Round 7 of the completion plan — 2026-12-24 (d)". "Golden files across machines", working rule 11 and lead note L28 hold for all of them.

- **Done:**
  - **M2, 3D station:** M2-a7: the Paths & targets tree's path, move and target menus are pure mappers (`ui/objmenu.rs`: one function per menu gives each entry's action and enabled state), so the trees, the Browser and the 3D view offer the same entries in the same states, and a test chooses an entry exactly as a click does. New engine commands `path.teach` (a new target where the robot's TCP is, added to one path as a move; station and backup, one edit and one build on a backup; the Teach buttons and Ctrl+T / Ctrl+Shift+T run it) and `path.order` (earlier / later in main for every path named, one undo step). Earlier / Later in main act on every selected path; Reverse and Called from main on several station paths are one undo step. Scenario SC-M2-17, which maps the tree's right-click actions and Teach (on the roadmap's "Still unmapped" list until now). The headless harness can choose menu entries, answer the Rename window and the delete question, and type in the Command line.
  - **M3, kinematics and motion:**
    - M3-c11: the time of a singularity minimum that a move holds is the first moment it is reached (to within 1e-9 rad for the wrist and the elbow, 1e-6 mm for the shoulder; the distance is still the lowest reading). Before, it was whichever sample rounded lowest, up to 0.37 s apart between a debug and an optimized build. 12 golden files changed in 26 lines, each a time under `closest:`, every one earlier, no distance changed. With it the close hold of the virtual controller's golden files compares the times of minima again (docs/testing.md changed by the package): point 7 of "Golden files across machines" is settled, and the optimized build agrees with the files. Four new kine tests and one replaced golden rule.
    - M3-c9: scenario SC-M3-15 "Zoned joint moves fly by" through the engine, with a synthetic backup and the demo station: a z50 zone between two joint moves is cut without stopping (closest to the corner about 15.7 mm), saves time where the axes set the pace (1.1483 s against 1.1875 s with `fine`, at v1000) and none where the speed data does (v200), and a joint/linear corner is a stop point with its note once. M3-c6's "E2E pending M3-c9" (session 2026-12-23 (e)) is cleared: the feature is green end to end, for a backup and for the station.
  - **M4, virtual controller:**
    - M4-a2a: simulated I/O on the machine. A run starts from a signal list and scripted inputs (at a time, or after another signal changes, every time, the n-th time or from the n-th time on); `SetDO` (`\SDelay`, `\Sync`), `PulseDO` (`\High`, `\PLength`), `SetAO`, `SetGO`, the six signal functions, signals read in expressions, `ErrWrite` and `Break` run; a program that writes an input or uses a signal of the wrong kind stops with a message naming both kinds; scripted inputs, delayed outputs and pulse ends happen at their exact time, also during a move; a `WaitDI` / `WaitDO` ends at the instant of the change; the I/O trace names where each change came from; `InvertDO` marks its time. A wait and a moving robot are blocked states of the routine activation. Programs without events run exactly as before (every golden file but the three the package meant to change). `ExecOptions::simulated_input_s` is replaced by `ExecOptions::io`. Station hook instructions and process templates that use `SetDO`, `PulseDO`, `SetAO`, `SetGO`, `ErrWrite` or `Break` now run where they stopped. 40 tests in the new `tests/io.rs`, more in `io`, `machine`, `rapid_sys` and `inspect`.
    - M4-a2b: the options of the waits and `WaitUntil`. `\MaxTime` on `WaitDI`, `WaitDO` and `WaitUntil` raises `ERR_WAIT_MAXTIME` for the handler (`RETRY` waits again with a new deadline), or sets `\TimeFlag`, or writes `\ErrorNumber`; `\TimeOutSignal` and `\TimeOutGOSignal` / `\TimeOutGOValue`; conditional arguments; `WaitUntil` looks at once, every `\PollRate` (0.1 s by default, at least 0.004 s) and at its deadline; errors in its condition go to the handler; the display options are noted once; `\InPos` holds at every wait. 19 tests in the new `tests/waits.rs`, more in `machine`. No golden file changed.
  - **M8, the assistant:** M8-3a4 (a library in `ai-core`, no window or command yet): OAuth sign-in as a provider's sign-in kind (`"auth": {"type": "oauth", ...}`); tokens kept in the credential store, in parts when longer than one entry holds; renewed before they run out (a tenth of the lifetime, 60 to 300 s), once more after a 401, and by one chat and one OpenStation program at a time (a lock file per provider and a re-read after taking it); a rotated refresh token replaces the old one, a refused one ends the sign-in and says how to sign in again; sign-out revokes on the server where it can and always forgets the tokens here. The mock sign-in server answers the renewal, the revocation and a chat that needs a bearer token. A new CI job, `credential-store` (windows-latest), runs the only test that uses the real Windows Credential Manager (a 6 KB value in parts). 14 tests in the new `tests/oauth_tokens.rs`, more in `oauth::store`, `oauth::cache`, `auth`, `client` and `providers`.
  - **The lead's changes at integration:** M4-a2a's three changed golden files written again on `main` with their trace summaries (against `main` they differ by the package's changes only); M4-a2a's test that runs every golden program with a queued input now compares through the new `golden::compare` instead of bit for bit (the defect of the failed CI run of 2026-12-24; working rule 11, lead note L29 point 5); one more golden line moved with M3-c11 (the fourth run of `movej_then_movel_corner_is_a_stop_point_with_a_note`, pinned after the package branched: the minima of `MoveL pB` now at 1.5999 s instead of 1.6013 s, the distances as they were); the tests of M3-c9, M2-a7 and M2-a8 all kept in `tests/api_engine.rs` and `tests/e2e_scenarios.rs`; the app's changed lines for M4-a2a (one) and M8-3a4 (three) built and passed. Lead note L29 records what no row owns: `StatusTaught` without a user (point 2), the execution log's times that can go back when an event happens during motion (point 3, for M4-c4 and M4-b1a). No row was added to `packages.tsv` since round 6 (211 rows).
  - **CI** (run ids as GitHub shows them): the run that holds this round's six packages, 51536392947 (commit 54b107a), with the new `credential-store` job: green in every job. Windows 2 427, Linux 2 415, macOS 2 415 passed, 0 failed; "smoke: window opened and closed cleanly" on each; `credential-store` ran `secrets::tests::credential_manager_round_trip_when_asked ... ok`; `bench_gate` "parse/module_5023_lines mean=+2.98% lower_bound=-1.05% confidence=95% limit=+20% result=ok", `parse_budget` "lines=5023 median=19.45ms min=18.63ms max=27.77ms budget=100ms". Golden files, with the times of minima compared again: the widest run at 0.009 % of the tolerance on Linux, 0.2 % on macOS, 3e-10 % on Windows.
  - **Boxes ticked:** none.
  - **Boxes advanced, still open:** M8 stage 3 **Flows.**: its lines "Tokens refresh before they expire" and "The flows are tested against a mock authorization server" are now done in every part (the OAuth refresh, M8-3a4); the box waits for M8-3a5, M8-3a7 and the rest of M8-3b. M4 box 1 (the north-star demo headless): M4-a2a and M4-a2b are preconditions; M4-d closes it.
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 7.
- **Stubbed (honest):**
  - M3-c11: nothing. For a later edit: `a_segment_without_a_sample_reports_inside_its_own_span` asserts the distance of the posture read at the reported time exactly; since the lowest value and the first time are kept separately, it may be relaxed to "within the kind's margin" (it passes now because its segment holds no minimum).
  - M3-c9: nothing.
  - M4-a2a: nothing of its list. Not built here, by the brief's split: the wait options and `WaitUntil` (M4-a2b, done this round), interrupts (M4-b1a, M4-b1b), the app's signal list from EIO.cfg, saving, the `io.*` commands, the golden traces in the app and SC-M4-02 (M4-a3a), the I/O tab (M4-a3b). Until M4-a3 nothing new can be set up from the window; backup runs keep the 0.5 s automatic answer and pass no signal list.
  - M4-a2b: nothing of its list. Not here: interrupts and TRAPs during waits (M4-b1a, M4-b1b), the app's signal list, the `io.*` commands, SC-M4-02 and the golden traces (M4-a3a).
  - M2-a7: nothing. The i18n text `StatusTaught` has no user (lead note L29, point 2).
  - M8-3a4: nothing of the package. The engine commands (`ai.provider.signin`, `ai.provider.signout`), the Preferences cards and the wiring of the window's and the headless `Helpers` (the lock folder) are M8-3a7's.
- **[UNVERIFIED]:**
  - Linux and macOS for all six packages: they ran their tests on Windows only in their own runs; settled by the CI run that holds them (51536392947: passed on Linux and macOS).
  - M3-c11: the close hold of the times of minima on the Linux, macOS and Windows runners until that CI run (its deviations step prints the widest lines).
  - M4-a2a: SC-M7-02's backup cycle times before and after the change, which the brief asked for: not measured by the package or at integration. The assumptions A-M4-U2, U5, U6, U7, U13, U14, U20 and A-M4-a2a-1 against a controller or a RobotStudio virtual controller (M6).
  - M4-a2b: A-M4-U3, U9, U19, A-M4-a2b-1 and A-M4-a2b-2 against a controller or a RobotStudio virtual controller (M6); its speed was not measured with `examples/exec_timing.rs`.
  - M3-c9: the corner's shape and the time it saves are OpenStation's model (A-M3-12), not compared with a controller.
  - M2-a7: pointer clicks on the drawn menu entries (the tests choose entries through the mapper the drawn menu uses and run them through `run_menu`, as a click does); the menus' look in a real window (no screenshot).
  - M8-3a4: the real Credential Manager with values in parts runs only in the new CI job (its first run is part of the CI run above; whether a hosted Windows runner's session accepts `CRED_PERSIST_LOCAL_MACHINE` writes, and that one credential refuses 6 KB, is shown there); two real OpenStation programs renewing side by side were never run (the lock is tested with two caches in one process, two threads); a lock folder that cannot be written on Linux or macOS has no test (the rule itself is checked by `a_refused_lock_file_is_busy_only_on_windows` on each system); no live provider has renewed or revoked a token.
  - Settled at integration (no longer open): the app with the changed virtual controller (M4-a2a's one line; M4-a2b changed no public item) and with the changed ai-core (M8-3a4's three lines); the app's three tests that read the times of minima (M3-c11: `motion_singularities_lists_moves_below_the_limit`, `sc_m3_13_singularities_reported_per_move`, `sc_m3_13_closest_approaches_in_both_run_tabs`); the launcher's `smoke` and `doctor` for every package: the integration run below.
  - Carried from earlier rounds and still open: the items listed in sessions (a) to (e) of 2026-12-23 and (a) to (c) of 2026-12-24.
- **Figures the packages measured** (in their own runs, not at integration):
  - M4-a2a, `examples/exec_timing.rs`, the development PC, release, other work running, minimum across rounds of 20 runs, base commit against the package: logic-loop (800 002 instructions) 125.6 ms → 131.9 ms (133.6, 132.1, 135.1 ms with the final version); zoned-chain 4.69 → 4.63 ms; zoned-chain-half-speed 6.77 → 6.77 ms; function-with-motion 4.25 → 4.17 ms; waits-loop-and-joints 0.58 → 0.57 ms. Pure logic about 5 to 8 % slower in an optimized build, motion and waits as before; debug logic-loop about +9 %.
  - M3-c11, the optimized build with `OPENSTATION_GOLDEN_DEVIATIONS` set: 174 passed, 0 failed; 197 runs, 83 the same to the last character, 0 beyond the tolerance; the six runs that differed in the time of a held minimum (0.02 to 0.372 s) now use at most 1.384e-10 of the tolerance.
- **How to run what exists:**
  - The integration checks on `main` with this round's six packages (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`, both clean; `cargo test --workspace --no-fail-fast` with `OPENSTATION_GOLDEN_EXACT=1` (the virtual controller's golden files held exactly): 2 427 passed, 0 failed, 0 ignored, 79 suites; `cargo test --release -p virtual-controller -p kine` (the close hold, as another machine takes it): 450 passed, 0 failed, 15 suites, 215 golden comparisons, the widest at 2.5 % of the tolerance. Launcher: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
  - To try (run by the packages, not at integration): jog the robot, then in the Command line (Ctrl+`) `path.teach path=Path_10 kind=j`; right-click a path ▸ Earlier in main, or `path.order paths=Path_20 up=true`. Signals, scripted inputs and the wait options were run through the virtual controller's own tests, not in the window (scripted inputs cannot be set up from the window yet). Tests: `cargo test -p virtual-controller --test io` and `--test waits` (signals, scripted inputs, wait options); `cargo test -p kine --lib path::tests` (the held-minimum tests); `cargo test -p virtual-controller` (exact hold on the development PC), `cargo test --release -p virtual-controller` (close hold, now with the times of minima); `cargo test -p openstation-app --test e2e_scenarios sc_m3_15` and `sc_m2_17`, `--test api_engine path_teach` and `path_order`; `cargo test -p ai-core --test oauth_tokens` (renewals, locks, retries and sign-out against the mock), `cargo test -p ai-core oauth::store` (the store in parts). On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Ready and not yet started (`plan_tool.py ready`, less the packages running now): M8-2a5a, REL-a3b. Running now (not part of this round): M3-b3, M2-c6, M7-a7, ENG-2c, M4-b1a, M4-b1b, M4-c7, M8-3b-4, M8-3b-6, M8-3c3, M8-3c1. LIC-2 waits for the user (`with-user`).
  - Settled by the lead (carried from round 6): M2-b3's exact weld of unindexed glTF is the project's to decide and stays as built. It follows the brief's recommendation, no coordinate changes by a bit, the order of the vertices of a file without repeats is unchanged, and what a user sees is the same model with fewer vertices; it is not a question for the user.
  - Open for the user (nothing waits for them, except the Windows switch), unchanged since round 6: the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names, whether a renewed IAM Identity Center token may be written back into the AWS CLI's cache (M8-3b-5b), and whether runs should be identical bit for bit on every computer.

### Session 2026-12-24 (c) — round 6 of the completion plan: 10 packages

Request: build the sixth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. These are the ten packages session (b) named as finished meanwhile. What each decided and assumed, and the lead's decisions at integration: decisions.md, "Round 6 of the completion plan — 2026-12-24 (c)". The golden-file change of session (b) (decisions.md, "Golden files across machines"; working rule 11 and lead note L28) holds for all of them.

- **Done:**
  - **M2, 3D station:**
    - M2-b2: large-mesh speed. A mesh's bounding box is computed once when the mesh is made; the display edges are found by sorting (one `u64` per pair) and kept with the mesh, shared by its clones; the shared triangle tree answers ray queries (`Bvh::ray_nearest`) with exactly the answer of testing every triangle (a property test over 64 seeded soups with adversarial rays, compared bit for bit), and `viewport::pick::ray_mesh` uses it above 2 048 triangles; the station holds its meshes shared (`Arc`), so undo snapshots, trial copies and background edits no longer copy every vertex. The BVH build was checked against the brief and not changed. 9 new tests.
    - M2-b3: the import path. glTF primitives without indices are welded exactly (bit-equal positions become one vertex; nothing moved or rounded; indexed files kept as written); glTF vertices are transformed once; `import_file_timed` gives the reader's phases (read, parse, weld, convert), which `perf.report` lists with add and draw; a large part's edges and pick tree are built on a background thread after an import and after a station load; the face adjacency of the snaps is built in compressed lists. 11 new tests.
    - M2-a8: playback of the last run as commands, `playback.seek t=|at=`, `playback.play [rate=]` (window only), `playback.pause`, `playback.rewind` (kind Setting; station and backup). The playback position moved into the facade (`AppAutomation::playback`), so the engine, the hook and the window share one; the window's Play/Pause, Rewind, slider and Go buttons run through the commands (a slider drag records one `playback.seek` where it is let go); a command that changes nothing no longer clears an opened backup's typed RAPID. Scenario SC-M2-18; 8 new tests.
  - **M7, backups (libraries; the station backup format and the restore of station backups have no caller in the window or the engine yet: M7-a5 and M7-a7):**
    - M7-a2: the station backup format 1 (`.osbackup`, `backup::osbackup`): strict tar (`TarArchive::parse_strict`), canonical ustar headers with a fixed time field, `OSBACKUP.txt` first, a SHA-256 manifest with its own checksum last; every single flipped byte is refused with where; frozen at version 1 and pinned byte for byte by a hand-written fixture; a fix for a path split that panicked on a non-ASCII last character; a fifth malformed-input target and the cargo-fuzz target `osbackup_open`. The backup crate now uses `codec` for SHA-256 and hex. 18 unit tests in `osbackup`, more in `tar` and the harness.
    - M7-a3: one atomic restore engine (`backup::restore`): stage, write, sync, read back, then one rename or a swap under a journal; a marker `.openstation-restore` for folders OpenStation restored, the only ones a restore may replace; `recover` undoes or finishes an interrupted restore and acts only on what the journal names; every step's fault injected and tested (old or new content, never half). A controller backup written into a folder goes through it (no marker; an empty destination is now accepted); the package restore reads each file once and writes the bytes it checked. 25 unit tests on Windows, 2 more under `cfg(unix)`, more in `package` and `irc5`.
  - **M8, the assistant:**
    - M8-2a4a: the fallback chain in `ai-core`: `FallbackTarget` (up to three per provider, in `ai.json`), `Client::turn_chain`, `FallbackReason` (when the chain goes on, after the provider's own retries), `Event::Fallback`; declines of `reasoning_extraction` and `general_harms` never move on; a server-side fallback is not repeated client-side unless the decline names a recommended model. 17 new tests.
    - M8-2a3: budgets per provider beside the total (`usage::Budgets`; the worse decides and the card names it), `ai.budget provider= clear=`, `ai.usage` with each provider's budget state, Preferences' scope combo with the token fields and a bar per limit, the spending line under the input. Scenario SC-M8-02 extended; 6 new tests.
    - M8-2a4b: fallback models in the assistant: every turn over the chain, filtered by budgets before it starts; request stickiness after an overload, chat stickiness after a decline (saved with the chat) with **Back to**; the declined turn never enters the history; `ai.fallback provider= models= reset=`, `ai.provider.add fallbacks=`; Preferences' Fallback models rows; "fallback from …" under an answer. Scenario SC-M8-03; 12 new tests.
    - M8-3b-5c: one way to run a program for credentials: `process::run` in `ai-core/src/auth/process.rs` is the only place under `auth/` that starts a program (a test scans for it); no shell, the `.cmd` lookup on Windows, Stop in every phase, kill and wait on every give-up, one wording for every source. The real start, pipes, kill and wait are now run by a test (the ai-core test binary starts itself), which was [UNVERIFIED] for M8-3b-5a and M8-3b-7.
  - **Release:** REL-a3d: import errors are OpenStation's sentences, never a reader's raw text: STL (the fault the nightly job found), OBJ and glTF say what is wrong and where; STEP, SAT and Part 21 messages stay short (numbers in exponent form, long words described, reason lists cut with a count); the harness's oracle refuses escaped dumps and messages over 300 characters, which found three more kinds in OpenStation's own readers, all fixed.
  - **The lead's changes at integration:** three places where two packages met, all kept working (decisions.md, round 6, lead note L27): the event-stream framing and the fallback chain in `client.rs`; typed keys and queued pointer events in `ui/testkit.rs`; the strings and tests of three packages in `i18n.rs` and `tests/ui_headless.rs`. New rows in `packages.tsv` since round 5: M3-c11 and M4-c7 (both open).
  - **CI** (run ids as GitHub shows them):
    - Run 51528508218 (commit 388d151: round 5's docs and the golden-file change; the first run of the close hold on the runners): Linux 2 169 passed, Windows 2 180 passed, 0 failed, "smoke: window opened and closed cleanly" on both; macOS was given no runner (for that alone the run counts as failed). Golden files: Linux's widest run used 0.009 % of the tolerance, Windows's 3e-10 %.
    - The run that holds this round's ten packages, 51531555720 (commit 5332c81): green on all three systems. Windows 2 320, Linux 2 308, macOS 2 308 passed, 0 failed; "smoke: window opened and closed cleanly" on each; `bench_gate` "parse/module_5023_lines mean=-1.02% lower_bound=-2.68% confidence=95% limit=+20% result=ok", `parse_budget` "lines=5023 median=11.43ms min=11.20ms max=16.23ms budget=100ms". The first run of the golden files on macOS: the widest run used 0.2 % of the tolerance.
    - Nightly fuzz job, started by hand after the push (the five station-model cargo-fuzz targets with REL-a3d's oracle, and the other targets): run 51531575974 (commit 5332c81), clean, 60 s per target. station-model `import_step` 77 215, `import_sat` 61 365, `import_stl` 890 273, `import_obj` 968 457, `import_gltf` 1 217 098 runs; backup `irc5_from_tar` 1 021 474, `cfg_parse` 1 832 070, `osbackup_open` 885 500 runs; rapid-core `lex` 53 791, `parse` 6 041, `roundtrip` 4 108 runs.
  - **Boxes ticked:** none.
  - **Boxes advanced, still open:** M8 stage 2 usage (budgets per provider, M8-2a3: every part is now built; the box is ticked once its 2026-12-21 parts are recorded in the milestone file with their tests); M8 stage 2 chat (a fallback model for every provider, M8-2a4a and M8-2a4b: the same condition, and a live refusal and hand-over stay [UNVERIFIED]); M7 tamper (the format's unit-level proof, M7-a2; the box is SC-M7-20's, M7-a5 and M7-a6); M2 performance (M2-b2, M2-b3; judged by M2-b5).
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 6.
- **Stubbed (honest):**
  - M2-b2: `Mesh::display_edges()` still returns a `Vec` (a copy of the cache); the shared form is `display_edges_shared()`. Switching the return type needs `step/assembly.rs` (`merge_parts`) to move to the shared form first, which a later package does. The holders of `mesh_arc` (background prewarm, renderer, collision scene) are M2-b3 (done), M2-b4 and M3-b3.
  - M2-b3: nothing.
  - M2-a8: nothing.
  - M7-a2: nothing; the app's station backup module and its commands (M7-a5) and the window (M7-a8) are other packages. M7-a2's notes hold a user-guide paragraph about the file itself, ready for M7-a5's section "Station backups: what is in one, and what is not": `git show 7374989:docs/plan/notes/M7-a2.md`, section "User guide".
  - M7-a3: nothing; SC-M7-21 (a restore completes or leaves everything as it was) is M7-a5's scenario.
  - M8-2a4a: nothing (the assistant's use of the chain is M8-2a4b, done).
  - M8-2a3: nothing.
  - M8-2a4b: nothing; not built, by the brief's own recommendation: a one-click "Add a fallback" suggestion in Preferences.
  - M8-3b-5c: nothing.
  - REL-a3d: nothing of the brief's list. The OBJ face and index errors are described without a line (finding it exactly would mean re-implementing tobj's face parser).
  - Libraries with no caller in the window or the engine yet: the station backup format and the restore engine for station backups (M7-a5, M7-a7), the package restore (the window offers no restore).
- **[UNVERIFIED]:**
  - Linux and macOS for all ten packages: they ran their tests on Windows only in their own runs; settled by the CI run that holds them (51531555720: passed on Linux and macOS).
  - REL-a3d: the nightly cargo-fuzz job over the five station-model targets with the stricter oracle (it cannot be built on the development PC): settled by nightly run 51531575974, all five clean (`import_stl` 890 273 runs).
  - M8-3b-5c: the AWS and Azure CLIs themselves (the real `az.cmd`; neither CLI is on the development PC); a `.cmd` program that hangs or floods was not tried; on Windows killing a `.cmd` program ends `cmd.exe`, and programs it started may run on until they end.
  - M7-a3: `open_file_in_dest_does_not_block_replace_on_unix` and `symlinks_are_never_followed` (`cfg(unix)`) were not run here (they compile and pass clippy for the Linux and macOS targets); whether `mklink /J` works on CI's Windows runner (the junction test prints its skip reason if not) and how the lock test behaves there; A-rename's retry inside a folder a sync client watches; the power-loss case after a rename (directory entries are not synced) is not tested. On the development PC the lock test took its refusal branch ("Access is denied. (os error 5)" after the retries) and the junction test made real junctions.
  - M7-a2: the cargo-fuzz target `osbackup_open` was not built or run (it needs the nightly compiler; it runs in nightly CI): settled by nightly run 51531575974, where it was built and ran 885 500 times, clean. Its source is formatted and the fuzz workspace's lock matches its manifest.
  - A controller restoring anything (A29), unchanged.
  - M8-2a4a, M8-2a3, M8-2a4b: no live provider; the overload, quota, 404 and refusal answers and the hand-over are scripted from the documented shapes (M8-live). M8-2a4b: in Preferences the add row (combo box, model field, Add fallback) is driven by scripted pointer and keyboard events in the headless window; **Move up**, **Move down** and × were checked through their command only, not clicked; no screenshot of the Preferences scene was taken.
  - M8-2a3: `--demo-menu assistantauto --sample-cell` opened the backup but did not start the assistant scene (an existing limit of the scene flags); the backup case is covered by the window test.
  - M2-a8: the Play/Pause button, the slider (a drag in particular) and the Space / Shift+F5 shortcuts were not pressed by pointer or key in a test (the tests run the calls they build); no screenshot.
  - M2-b2: the time of one pick on the 1M torus (before and after; `perf.report` holds it, `--perf-check` does not print it); the speed figures below were taken with other builds running. The launcher's `perf` was not run, neither in the package's own run nor at integration (M2-b5's acceptance run uses it).
  - M2-b3: the weld's and the prewarm's time on the 1M-triangle torus (optimized build); the acceptance run (M2-b5) measures the load with these changes.
  - Settled at integration (no longer open): the app's tests that show import errors (REL-a3d), the app with the changed backup crate (M7-a2, M7-a3), the app with the changed ai-core (M8-3b-5c), and the launcher's `smoke` and `doctor` for every package: the integration run below.
  - Carried from earlier rounds and still open: the items listed in sessions (a) to (e) of 2026-12-23 and 2026-12-24 (a) and (b).
- **Figures the packages measured** (in their own runs, not at integration):
  - M2-b2 (the development PC, Windows, a discrete GPU with the Vulkan backend, window 1280x800, the optimized program run with `--perf-check`; "before" from the package's base commit, "after" from the package; 2 to 5 other cargo/rustc processes during the "before" runs, 0 to 1 during the "after" runs, so part of the gain may be the lighter load; not an acceptance result). Indexed 1M torus (1 002 528 triangles, 501 264 vertices): load 0.364 s → 0.254 s; p50 per mode 12.4 to 13.9 ms → 7.7 to 8.2 ms, every mode passing both times. Unindexed (3 007 584 vertices): load 0.921 s → 0.656 s; p50 62.6 to 71.3 ms → 36.3 to 36.9 ms, every mode still missing. Empty-scene floor in all four runs p50 1.6 to 1.8 ms, not capped. What is left per frame is mostly the focused part's exact world bounds and the scripted-pointer marks (M2-b4).
  - REL-a3d, the stable fuzzer, optimized build, 60 s per reader after the fixes: stl 1 860 076 runs, obj 1 465 376, gltf 1 537 925, step 238 904, part21 503 614, sat 234 449 (again after the last SAT change: 188 685), each with `crashes=0 hangs=0`.
  - M7-a2, the stable fuzzer on the new target, 20 s optimized: `backup_fuzz: seed=641085279618659149 secs=20.0 execs=422169 (21108/s) jobs=2 corpus=1 crashes=0 hangs=0 max_len=14946`.
- **How to run what exists:**
  - The integration checks on `main` with this round's ten packages (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`, both clean; `cargo test --workspace --no-fail-fast` with `OPENSTATION_GOLDEN_EXACT=1` (the virtual controller's golden files held exactly): 2 320 passed, 0 failed, 0 ignored, 76 suites. Launcher: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
  - To try (run by the packages, not at integration): in the window, simulate, then type `playback.seek at=0.5`, `playback.play rate=2`, `playback.pause`, `playback.rewind` in the Command line (Ctrl+`); Preferences ▸ AI providers ▸ Budget (the scope combo) and a provider's **Fallback models**; on the Command line `ai.budget provider=anthropic day_usd=1`, `ai.fallback provider=anthropic models=openai:gpt-6.2-sol`, `ai.fallback`, `ai.fallback reset=true`; import an unindexed glTF (`perf.model file=t.glb indexed=false`, then import it) and read `perf.report`. Tests: `cargo test -p station-model --test malformed` (the harness with the stricter oracle), `cargo run --release -p station-model --example import_fuzz -- --secs 60 --format stl`; `cargo test -p backup` (`osbackup`, `restore`, `tar`, `package`, `irc5`), `cargo run --release -p backup --example backup_fuzz -- --secs 20 --format osbackup`; `cargo test -p ai-core auth::process` (the limited run over a pretend and a real program, and the scan for the one place a program starts), `cargo test -p ai-core client::tests` (the chain); `cargo test -p openstation-app --test assistant_chat`, `--test ui_headless sc_m8_03`, `--test api_engine playback`, `--test e2e_scenarios sc_m2_18`; `cargo test -p station-model -p viewport` (the BVH ray query, mesh caches, weld, adjacency); `openstation.cmd perf` (a real GPU, a quiet computer). On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Ready and not yet started (`plan_tool.py ready`, less the packages running now): ENG-2c, M7-a7, M8-2a5a, M8-3c1, REL-a3b. Running now (not part of this round): M4-a2a, M4-a2b, M3-c9, M2-a7, M3-c11, M8-3a4, M3-b3, M2-c6. LIC-2 waits for the user (`with-user`).
  - Open with the lead: whether M2-b3's exact weld of unindexed glTF (plan/m2-perf.md, question 2, part of Q22; built as the brief recommends) is the project's to settle or needs the user's answer (decisions.md, round 6, M2-b3).
  - Open for the user (nothing waits for them, except the Windows switch): the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names, whether a renewed IAM Identity Center token may be written back into the AWS CLI's cache (M8-3b-5b), and, new from the golden-file change: whether runs should be identical bit for bit on every computer (they agree to about a millionth of a second today; that needs OpenStation's own versions of the math functions in the motion code, a package of medium size, not planned unless asked for).

### Session 2026-12-24 (b) — CI run 12 failed: the virtual controller's golden files across machines

No new request: the completion program went on, and CI run 51520280677 (commit 46b8cde, ten of round 5's packages) came back red, so this came first.

- **Done:**
  - **Cause.** 52 failing tests (17 on Windows, 35 on Linux), all one thing: M4-c2's golden files pinned every number of a run to the last bit. That holds only on the machine that wrote them, because the Rust standard library leaves the rounding of `sin`, `cos`, `atan2`, `powi` and their like to the platform's C library. The Windows runner differed from the development PC in fingerprints of sampled traces; Linux also in the last digits of cycle times and final joints, and in one run in the seventh digit of a cycle time. Nothing else failed in that run.
  - **Change** (decisions.md, "Golden files across machines"): the files are held exactly on the machine that wrote them (recorded in `tests/golden/machine.txt` by a fingerprint of its floating-point library; debug build) and closely everywhere else: text and whole numbers agree, other numbers within 0.002 plus 0.1 % of their size, a trace by its length (give or take one sample) and a new summary per axis (lowest, highest, travel) instead of its fingerprint. The 99 files were written again with those summaries: 1 182 added lines, no line removed or changed. Blessing is refused on another machine. An optimized test run now compares (closely) where it compared nothing. CI prints, per system, how much of the tolerance the widest runs used.
  - **A finding about the engine:** the time reported for a singularity minimum that a move holds for a while is that of whichever sample rounds lowest; a debug and an optimized build on one machine put it 0.02 to 0.37 s apart in six runs. The close hold compares the distance, not the time. New package M3-c11 makes the time the first moment the minimum is reached. (Later the same day: M3-c11 made the time the first moment the minimum is reached; the close hold compares it again.)
  - **For every package from now on** (working rule 11, lead note L28): no test compares a computed floating-point result with a stored value bit for bit, as text with all its digits, or through a hash.
- **Stubbed (honest):** nothing new. M4-c2's two runs without golden text (`NOT_PINNED`) are still to pin now that M3-c10 has landed. (Later the same day: both are pinned, and the list of unpinned runs is empty.)
- **[UNVERIFIED]:** the close hold on the CI runners beyond each failing run's first difference, and on macOS: the CI run after this change shows it. Until that run is green, `main` is red on GitHub. (Later the same day: settled. Run 51528508218 passed on Linux and Windows, run 51531555720 on all three systems; the figures are in session (c).)
- **How to run what exists (verified this session, Windows):** `cargo test -p virtual-controller` (174 passed with `OPENSTATION_GOLDEN_EXACT=1` set, which demands the exact hold); `cargo test --release -p virtual-controller` (174 passed, close hold); `cargo test -p virtual-controller --test golden_rules` (the rules, 11 tests). To see how far a build or a machine is from the files: set `OPENSTATION_GOLDEN_DEVIATIONS` to a file path, run the crate's tests, and sort the file (the first column is the share of the tolerance; in the optimized build the widest is 0.025).
- **Next:** read the CI run of this change on the three systems; pin the two `NOT_PINNED` runs; integrate the ten packages that finished meanwhile (REL-a3d, M8-3b-5c, M7-a2, M7-a3, M8-2a4a, M8-2a3, M8-2a4b, M2-b2, M2-b3, M2-a8).

### Session 2026-12-24 (a) — round 5 of the completion plan: 14 packages

Request: build the fifth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. M8-3b-2, M8-2a2, M2-b1 and REL-a3c were on `main` already at the end of round 4 (session (e) counted their tests); they are written up here. What each decided and assumed, and the lead's decisions at integration: decisions.md, "Round 5 of the completion plan — 2026-12-24 (a)".

- **Done:**
  - **M2, 3D station:**
    - M2-b1: the performance harness. `perf.model` writes a generated torus as a `.glb` of about the triangles asked for, indexed or not (`station_model::gltf_sample`); `perf.orbit` turns the 3D view in each display mode with vsync off for that run only (`eframe::Frame::set_wgpu_surface_config`, put back at the end and on Esc) and records every frame interval, after an empty-scene floor; `perf.report` lists the last import's load time with its phases (read, add, draw), the last pick and the last orbit; `--perf-check` and the launcher command `perf` run the whole check on the optimized program for the indexed and the unindexed 1M-triangle torus and end with PASS or FAIL. Its baseline (below) does not meet the M2 performance box, as expected before M2-b2 to M2-b4; the box is judged by M2-b5. 22 new tests (structure only: timing is not a cargo test). Scenario file SC-M2-20 (the structural half).
    - M2-a4: the station's target RobotWare is editable after creation: Controller tab ▸ Virtual controller card (field, Apply, Enter), `station.robotware version=` (kind Edit, one undo step, saved), `station.new robotware=`, the verification lines of ADR-009 under the card's rows; read-only with a backup open. Versions are stored as the manuals write releases and compared as versions. The RAPID tab drops a Check result made for another RobotWare. New `Headless` methods `type_into`, `click_text`. Scenario SC-M2-19.
    - M2-c8: round STEP faces refined to the tolerance, not beyond. Three causes measured and fixed: the Delaunay flips judged triangles in millimetres while the splits worked in surface steps (they fought on thin tori), the first triangulation of a band ran in strips, and the cut line along which a closed round face is opened was a straight chord through the surface (1.29 mm on a NIST fillet, 5 mm on a sphere zone). Now spheres and tori get a lattice of points, flips in steps, edge- and triangle-middle distance tests, and a sampled cut line; cylinder, cone and plane faces mesh as before; B-spline faces keep their refinement rule (a chord test per edge), but a closed B-spline face whose cut line is curved now gets points along that line; every plane, cylinder, cone and B-spline face of the two NIST parts is unchanged bit for bit (checked face by face). A NIST fillet of 58 936 triangles (budget-capped) is 2 968 within 0.0496 mm.
  - **M4, virtual controller:**
    - M4-c2: the resumable machine. 99 golden files were written by the engine as it was (hashes taken then, never re-blessed), then `virtual_controller::machine::Machine` replaced the Rust-stack interpreter: routine activations on an explicit stack, one instruction at a time, as far as an observer's clock allows (`advance_to_us`, `advance_to_end`). Every run reports what it did before, to the last bit of every trajectory sample; logic now waits for the robot (a signal after a zoned chain is seen when the robot arrives, in every cut of the time). `exec::execute_shared`; the bodies of `TPWrite`, `Stop`, `ResetRetryCount` and `BookErrNo` and the handler messages moved into `rapid_sys.rs` (ADR-017's sentence corrected). A function inside an expression still runs to its return in one step (S10). The golden files hold for debug builds only (an optimized build computes some motion a last bit differently, decision 10). 14 new tests in `tests/machine.rs` and 4 unit tests, and every unit test of `exec.rs` now compares each run with its golden file and with the same program run in steps.
    - M4-c3: the execution log. Every run carries `RunReport::exec_log`: one record per executed statement and one per line of the report log, with integer-microsecond virtual times, routine and source range; `canonical_text` gives the same bytes however the time was cut, from whatever folder; `SourceMap` gives `Module:line:col` (columns count bytes, A-M4-c3-1); `ExecOptions::max_exec_records` caps the statement records (default 1 000 000) with one note. The report log is unchanged. 9 new tests in `tests/execlog.rs` and 6 unit tests.
  - **M7, backups:**
    - M7-a1: extraction hardening. One path checker (`backup::safe_path`) before any write of a backup folder or package: Windows-reserved characters and names, case collisions, file-and-folder clashes, 240 bytes and 32 levels; links and junctions refused in packages; size and count caps on folders, `.tar` bytes and manifests counted on the bytes really read; unique staging that never reuses or deletes what was there; missing parent folders created; `fsutil::write_atomic`; the 1 GiB `.ostation` load cap. 10 unit tests in `safe_path` and more in `irc5`, `package`, `fsutil` and `archive`.
    - M7-a4: an opened backup's robot base is read from its `SYSPAR/MOC.cfg` (`backup::cfg::robot_base_frames`; position in metres, the quaternion with u0 the scalar; notes for the default, unusable values, several robots, a base moved by another unit and settings not read). The MoveAbsJ end pose and auto-configure's start after a MoveAbsJ now include the base (they ignored it). A32 narrowed; new assumption A-moc. Scenario SC-M7-22.
  - **M8, the assistant:**
    - M8-2a2: each answer in the Assistant panel shows its tokens, cost and model (kept with the chat and exported); server-side fallback turns billed per model that ran (`usage.iterations`); OpenAI and Anthropic rate-limit headers in the panel and in `ai.usage` (with `days=` and `provider=`); a 429 names the limit used up; `Retry-After` as an HTTP date (all three forms of RFC 9110); Opus 5.6 and Sonnet 5.6 priced; Pin needs text.
    - M8-3b-2: AWS Signature Version 4 (`auth::sigv4`, the 16 cases of AWS's published suite) and the single sign-in step `auth::apply` on the finished request; one retry with a fresh credential after a refused cached one; an injected environment (`Env`, `SystemEnv`, `MapEnv`), so verification runs read no variable or home folder and run no program.
    - M8-3b-3: the AWS binary event stream decoder (`ai_core::eventstream`; prelude CRC first, no allocation by an announced length, the published Transcribe message as test vector) and the client's choice of framing per provider (all SSE for now).
    - M8-3b-5a: AWS credential sources: environment, profiles of both shared files (static keys, `credential_process`), the AWS CLI (`aws configure export-credentials`), the stored pair; role and `aws login` profiles point to the AWS CLI route; programs run without a shell, with a 60 s limit and a 64 KiB cap, and their output never reaches a message (`auth/process.rs`); the AWS INI reader (`auth::ini`).
    - M8-3b-5b: IAM Identity Center profiles (session and legacy forms): the `aws sso login` cache file, refresh 15 minutes before expiry (session form only), write-back with exactly botocore's fields through a new `write_atomic` (create-new temporary file, mode 0600 on Unix, `fsync`, rename), the portal's role credentials, the expired-sign-in sentence; the write-back can be switched to memory only (`WRITE_BACK`), the brief's Question 1 to the user.
    - M8-3b-7: the presets `azure-openai` and `foundry-claude` and the Azure CLI token source (`az account get-access-token`, started without a shell, 60 s limit, 64 KiB cap, Stop honoured and reported as stopped; nothing it prints is shown); `Env::run_limited` with `RunLimits`.
  - **Release:** REL-a3c: cargo-fuzz workspaces for station-model (five targets: `import_step`, `import_sat`, `import_stl`, `import_obj`, `import_gltf`) and backup (`irc5_from_tar`, `cfg_parse`), each with its own lock seeded from the root lock; `stable-fuzz` also runs `import_fuzz` and `backup_fuzz` on Linux; generated seeds and dictionaries with a drift test (`tests/fuzz_files.rs`) that also ties the targets to `nightly.yml` and the locks to the root lock; `fuzzkit::libfuzzer`.
  - **The lead's changes at integration:** package refusals name the entry and stay short (commit `e1c4a7d`: the malformed-input harness takes a refusal that names the entry and refuses any package error longer than 600 characters; a refused name or a bad manifest line longer than 96 characters is shown by its start and its length; two REL-a3a package tests had failed once M7-a1 was on `main`); the speed of the machine and the execution log measured on two real backups (below); M8-3b-5a's and M8-3b-7's two program runners both kept in `auth/mod.rs`, to be made one by M8-3b-5c; new rows in `packages.tsv`: REL-a3d and M8-3b-5c (both running); LIC-2 marked `with-user`.
  - **CI** (run ids as GitHub shows them):
    - Run 11 (51513274831, commit 6df98fa: M8-3b-2, M8-2a2, M2-b1, REL-a3c) was green on all three systems: 2 023 tests passed on Windows, 2 012 on Linux, 2 012 on macOS, 0 failed, "smoke: window opened and closed cleanly" on each; `bench_gate: parse/module_5023_lines mean=+3.32% lower_bound=+0.93% confidence=95% limit=+20% result=ok`, `parse_budget: lines=5023 median=12.24ms min=11.95ms max=13.58ms budget=100ms`.
    - Nightly run 4 (51513292585, started by hand on commit 6df98fa), the first with REL-a3c's rows. Stable fuzzers, 60 s each, clean: rapid-core on Linux `rapid_fuzz: seed=15312518158475022592 secs=60.0 execs=47352 (789/s) jobs=2 corpus=999 crashes=0 hangs=0 max_len=34535` and on Windows `rapid_fuzz: seed=12240637475276906264 secs=60.0 execs=41138 (686/s) jobs=2 corpus=960 crashes=0 hangs=0 max_len=37831`; `import_fuzz: seed=1309599780100791409 secs=60.0 execs=392996 (6550/s) jobs=2 corpus=18 crashes=0 hangs=0 max_len=10072`; `backup_fuzz: seed=13388275227304809981 secs=60.0 execs=1445254 (24088/s) jobs=2 corpus=6 crashes=0 hangs=0 max_len=11037`. cargo-fuzz, 60 s per target: rapid-core `lex` 31 064, `parse` 4 152, `roundtrip` 2 356 runs, clean; backup `irc5_from_tar` 715 765 and `cfg_parse` 1 248 853 runs, clean; station-model `import_step` 80 967, `import_sat` 42 496, `import_obj` 1 161 446, `import_gltf` 1 473 699 runs, clean; **`import_stl` stopped by the harness's own rule**: the import error for a damaged ASCII STL carries a debug print of the file's tokens, a real fault (an error a user reads must be a sentence), now the subject of REL-a3d (running).
    - Run 51520280677 (commit 46b8cde: the other ten packages): failed. Windows 2 152 passed, 17 failed; Linux 2 123 passed, 35 failed; macOS was given no runner; the smoke steps did not run (they come after the tests). Every failure is a golden file of the virtual controller compared on a machine that did not write it; nothing else failed. The session entry 2026-12-24 (b) has the cause and the change.
  - **Boxes ticked:** none (no package claims a whole box).
  - **Boxes advanced, still open:** M8 stage 2 wire formats (rate limits, M8-2a2: every part is now built and tested; the box is ticked once its 2026-12-21 parts are recorded with their tests); M8 stage 2 usage (cost per message, M8-2a2; budgets per provider are M8-2a3); M8 stage 3 flows (the SigV4 half of "SigV4 and PKCE are checked against the published test vectors", M8-3b-2, so both halves of that line are done; SigV4 profiles, `credential_process` and SSO, M8-3b-5a and M8-3b-5b; the Azure CLI, M8-3b-7; refresh before expiry for process, CLI, SSO and Azure CLI credentials; the SSO token endpoint and portal against a scripted transport; the box needs the remaining M8-3a and M8-3b packages and SC-M8-04); M8 stage 2's "Azure follows in stage 3" (the two Azure presets, M8-3b-7); M2 performance (the harness, M2-b1; judged by M2-b5); M4 identical execution log (the log in the engine, M4-c3; the box is M4-e's, through M4-c5's host).
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output, M4-c2's SHA-256 of every golden file) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`, with the commits listed in decisions.md, round 5.
- **Stubbed (honest):**
  - M2-b1: `PerfResults::last_station_load` is filled by M2-b6; the per-frame CPU budget test is M2-b5's (L16); the headless import test covers the window's synchronous import branch only (the background branch, used by the user's import and `--perf-check`, calls the same code and runs only in a window).
  - M2-a4: nothing.
  - M2-c8: B-spline faces curved both ways keep the per-edge chord rule (a triangle's middle can lie up to 4/3 of the tolerance off: 0.0529 mm on the spline torus band), on purpose; a sphere or torus face whose lattice would pass the face's triangle budget (only very large tori) gets no lattice and is refined as before.
  - M4-c2: no stop and resume, steps, PP moves, motion pointer as a service, speed override, watch or full execution log (M4-c3, M4-c4); no polling grid and no blocked states (M4-a2); no engine command (nothing is reachable from the application except through `simulate`, which runs as before); the two unit-test runs at a zoned straight reversal are not pinned yet (bless them now that M3-c10 has landed); a function calling itself very deep in expressions can overflow a debug build's thread stack (older than the package; a fix needs a decision).
  - M4-c3: control records and `RunReport::overrides` (M4-c4); `controller.execlog` and the hash in the app (M4-c5).
  - M7-a1: nothing; no engine command or scenario (hardening of existing flows).
  - M7-a4: nothing; with several robots the first is used; a base moved by another unit does not follow it.
  - M8-2a2: nothing.
  - M8-3b-2: AWS profiles, `credential_process` and the AWS CLI (done by M8-3b-5a), IAM Identity Center (done by M8-3b-5b), Google ADC (M8-3b-6), the Azure CLI (done by M8-3b-7), the OAuth arm (M8-3a4), presets, engine commands, Preferences fields and SC-M8-04 (M8-3b-4, M8-3b-8).
  - M8-3b-3: no provider chooses the event-stream framing yet (M8-3b-4's Bedrock decoders).
  - M8-3b-5a, M8-3b-5b: presets, `ai.provider.add` words, `ai.aws.profiles`, `ai.auth.check`, Preferences fields and SC-M8-04 (M8-3b-4, M8-3b-8).
  - M8-3b-7: `ai.provider.add` `resource=` and `auth=azure-cli`, the Preferences sign-in picker and Check sign-in, `Preset::fields`/`build` (until then a preset added without `url=` points at `my-resource` and fails without saying the resource name is missing), SC-M8-04 (M8-3b-8).
  - REL-a3c: no `tar_parse`, backinfo or Part 21 target of their own (covered through `irc5_from_tar` and `import_step`); one 60 s stable run per example on Linux instead of per format on Linux and Windows (the CI allowance).
  - Libraries with no caller in the app yet: the AWS sign-in sources and SigV4 (reachable only by writing the provider by hand into `ai.json`), the event-stream decoder, the execution log's canonical text and source map.
- **[UNVERIFIED]:**
  - Linux and macOS for the ten packages integrated after round 4's docs: they ran their tests on Windows only in their own runs; CI run 51520280677 (commit 46b8cde) holds them: their tests passed there on Windows and on Linux, except the virtual controller's golden files (M4-c2, M4-c3), which failed on both; macOS did not run (no runner), so macOS is open for all ten until the next run. M8-3b-2, M8-2a2, M2-b1 and REL-a3c ran green on all three systems in run 11.
  - M8-3b-2, M8-3b-3, M8-3b-5a, M8-3b-5b, M8-3b-7: no live call to AWS or Azure; every statement about those services rests on their published documents and suites. M8-3b-5a: the real program start in `process::run_limited` (spawn, pipes, kill) is run by no test; a `.cmd` `credential_process` through the standard library's batch-file handling and a real `aws configure export-credentials` were not tried (no AWS CLI on the development PC). M8-3b-5b: the write-back with the real AWS CLI (A-c6); the Unix file mode 0600 (asserted under `cfg(unix)`, so only in CI on Linux and macOS); two windows refreshing the same session at once (the later write wins) not tested. M8-3b-7: `SystemEnv::run_limited` with a real program (no test starts one, no Azure CLI here); on Windows killing a `.cmd` program stops `cmd.exe` and the CLI's own process may run on (the job-object helper D13 is out of ai-core's reach); a console window may flash when the CLI is started from the window app.
  - M8-2a2: rate-limit headers and `usage.iterations` from a live provider (read from the documented names and shapes); the `--demo-menu assistant` screenshot not taken (the window test drives the same scene headless).
  - M2-b1: `openstation.cmd perf` and `./openstation.sh perf` themselves were not run (the program was run with the same `--perf-check` flags); `openstation.sh` was not run or syntax-checked (no `sh` on the development PC; the `.ps1` was parsed with 0 errors); the baseline was taken under load from other builds and before the floor left the vertex scans out (the floor without them was not measured); on-screen 60 fps at a 60 Hz display, other GPUs, and macOS/Linux timing.
  - M2-a4: the Apply button clicked by a pointer (the window test presses Enter in the field, which runs the same call); the card's look in a real window (no screenshot).
  - M2-c8: the NIST check in CI (the files are not committed, so CI prints "NIST check did not run"; its passing line there is not evidence); last bits of meshes on other systems (`sin`/`cos`; the tests compare with tolerances); how the new meshes look on screen (no screenshot).
  - M4-c2: S10 against a controller; the deep-recursion stack figures were measured on Windows x86-64 only; the golden files were written on Windows x86-64 in a debug build: if CI differs on another system, the output is recorded and the user asked, no blessing per system.
  - M4-c3: the memory of the log on a real backup run (the lead measured the speed, below; M4-c5 decides the cap with a measurement); A-M4-c3-1 against a controller (M6 fixtures).
  - M7-a1: opening the private real backups after the change (the reading path is unchanged except for the caps; a folder export could refuse a real backup holding a path over 240 bytes or a name Windows forbids, and names it); the `cfg(unix)` link tests run only in CI on Linux and macOS; whether `mklink /J` works on CI's Windows runner (the junction test prints its skip reason if not).
  - M7-a4: A-moc (every MOC.cfg in the tests is hand-written from the documented layout); the MultiMove chain from task to robot (the first ROBOT is used); the 90° twin's log equality depends on the planner's noise staying far from a 3-decimal rounding boundary (about 0.3 ms margin).
  - REL-a3c: settled by nightly run 4 except `import_stl` (a real fault, REL-a3d); its rows' 60 s per target are the CI allowance's choice.
  - Carried from earlier rounds and still open: the items listed in sessions (c), (d) and (e).
- **Figures the packages measured** (in their own runs, not at integration, unless marked):
  - **The lead, at integration (M4-c2 and M4-c3 on real programs):** open and simulate through the headless engine with the optimized program, two real controller backups not in the repository (3 001.6 s and 317.6 s of robot time), five runs at a time, before and after in turns, other builds running. The long program: medians 0.964 s and 0.928 s before, 1.034 s and 0.969 s after, about 5 % slower; the short one: 0.14 to 0.17 s before and after, no difference outside the noise. So the machine and the log together stay at the edge of M4-c2's 5 % budget on real programs; M4-c3's logic-loop cost (+25 % per interpreted instruction, up to about 56 MB per kept report at the default cap) is M4-c5's to settle.
  - M2-b1 baseline (development PC, a discrete GPU with the Vulkan backend, window 1280x800, the program run directly with `--perf-check`, 5 to 6 other cargo/rustc processes running; a baseline, not a verdict): optimized, indexed (1 002 528 triangles, 501 264 vertices): load 0.757 s (read 0.124, add 0.000, draw 0.633), pass; p95 shaded 17.0, shaded_edges 26.4, wireframe 20.1, points 16.3, bounding_box 23.8 ms (p50 13.5 to 15.6 ms), so FAIL on four modes; empty-scene floor p50 14.2 ms, not capped (taken while the floor still ran the scene's vertex scans; the floor without them was not measured). Optimized, unindexed (3 007 584 vertices): load 1.754 s, every mode p50 68 to 78 ms, FAIL. Debug: indexed load 5.597 s, unindexed 7.065 s (over the 5 s budget). `--perf-log` during the indexed optimized run: a typical frame `12.5 ms | viewport 9.8, vp.marks 8.1, vp.exact_bounds 6.5, panels 2.1, panel.properties 1.8, vp.scene_radius 1.6`: the per-frame vertex scans that M2-b4 removes. The debug first frame after the import: 4.49 s, of which `vp.build_frame` 4.35 s (M2-b4's lazy edges).
  - M2-c8 (Windows, other builds running; the NIST files present locally): before, ftc_11 98 792 triangles read in 1 186 ms debug, 206 ms release; ctc_05 71 678 triangles, 1 964 ms and 229 ms. After: `nist_ftc_11_asme1_rb.stp: 6 faces, 0 skipped, 5622 triangles, 6 circles, 1 mm per unit, closed shell #188 6 faces watertight, volume 5119 mm3`, torus faces #175 2968 (0.0496 mm), #187 2268 (0.0495 mm); `nist_ctc_05_asme1_rd.stp: 209 faces, 0 skipped, 30628 triangles, 131 circles, 25.4 mm per unit, closed shell #6492 208 faces watertight, volume 12693814 mm3`, seven torus faces 268 to 1 400 triangles within 0.0499 mm. The NIST check alone: ftc_11 read in 183 ms debug and 29 ms release, ctc_05 1 121 ms and 129 ms. Synthetic parts (in CI): the fillet ring's faces 1.00 to 1.75 x a uniform grid within 0.0496 mm; the sphere zone r 25 2.22 x within 0.0497 mm; r 1 700 1.85 x within 0.3446 mm (allowed 0.3452).
  - M4-c2 (Windows x86-64, other builds running, old and new engine in turns, best of 24 optimized and 12 debug rounds): optimized zoned-chain 5.023 → 5.038 ms (+0.3 %), zoned-chain-half-speed +1.1 %, function-with-motion +1.9 %, logic-loop 111.2 → 110.7 ms (-0.4 %), waits-loop-and-joints +4.4 %; the two smallest programs (5 and 48 instructions) +21 % and +94 %, which is the copy `execute` makes per run (8 to 22 µs; `execute_shared` runs without it). Debug: zoned-chain -2.4 %, logic-loop -13.2 %. About 1 170 times real time for zoned-chain optimized, about 220 debug; one instruction of pure logic about 138 ns optimized, 610 ns debug. `exec_timing: program=zoned-chain runs=20 median=6.734ms min=5.235ms max=7.778ms instructions=24 virtual=5.895s virtual_per_wall=875` (under load, before the package's later fixes; not run again after them).
  - M4-c3 (same example, optimized): a record 56 bytes; logic-loop 700 005 records, 39 200 280 bytes; logic-loop 103.0 → 128.3 ms median (+25 % per interpreted instruction), zoned-chain 5.09 → 4.96 ms, calls-and-handlers 0.033 → 0.034 ms; `exec_timing: program=zoned-chain runs=20 median=4.955ms min=4.875ms max=5.046ms instructions=24 virtual=5.895s virtual_per_wall=1190 log_records=51 log_record_bytes=2856`.
  - M8-3b-3: 200 000 distinct header names in a 1 MB block read in well under a second in a debug build (the first, quadratic check took 577 s).
- **How to run what exists:**
  - The integration checks on `main` with this round's fourteen packages (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`, both clean; `cargo test --workspace --no-fail-fast`: 2 169 passed, 0 failed, 75 suites. Launcher: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
  - To try (run by the packages, not at integration): in the window, Controller tab ▸ RobotWare field (type `8.3`, Enter), or `station.robotware version=8.3`; `perf.model file=torus.glb triangles=200000` then import it, `perf.orbit` and `perf.report` in the window's Command line; `openstation.cmd perf` (a real GPU, a quiet computer); open a backup whose `SYSPAR/MOC.cfg` has a `ROBOT` with base-frame attributes (the Backup panel's base note); `ai.usage days=7`. Tests: `cargo test -p virtual-controller` (the machine, the golden files, the execution log; bless a new unit test's file with `OPENSTATION_BLESS=1 cargo test -p virtual-controller exec::tests::<name>` in a debug build), `cargo run --release -p virtual-controller --example exec_timing`; `cargo test -p station-model refined_to_the_tolerance -- --nocapture`, `cargo test -p station-model nist -- --nocapture` (with the NIST files in `e2e/external/`); `cargo test -p station-model --test fuzz_files` and `cargo test -p backup --test fuzz_files` (rewrite with `OPENSTATION_BLESS=1`); `cargo test -p backup` (`safe_path`, `cfg::moc`); `cargo test -p ai-core --test sigv4_vectors`, `cargo test -p ai-core auth` (SigV4, AWS sources, IAM Identity Center, Azure CLI), `cargo test -p ai-core eventstream`; `cargo test -p openstation-app --test e2e_scenarios sc_m7_22`, `--test ui_headless`, `--test assistant_chat`. On the development PC each takes `--target x86_64-pc-windows-msvc`. The nightly jobs: Actions > Nightly > Run workflow; the cargo-fuzz commands are in each fuzz folder's README.
- **Next:**
  - Ready and not yet started (`plan_tool.py ready`, less the packages running now): ENG-2c, M2-a7, M3-c9, M8-3c1, REL-a3b. Running now (not part of this round): M4-a2a, M4-a2b, M7-a2, M7-a3, M8-3b-5c, REL-a3d, M8-2a4a, M8-2a3, M8-2a4b, M2-b2, M2-b3, M2-a8. LIC-2 waits for the user (`with-user`).
  - Open for the user (nothing waits for them, except the Windows switch): the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names (unchanged); and whether OpenStation may write a renewed IAM Identity Center token into the AWS CLI's cache (M8-3b-5b; built on, with a one-line switch).

### Session 2026-12-23 (e) — round 4 of the completion plan: 15 packages; M1 complete

Request: build the fourth round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. M3-c6, M4-a1, M1-a3, M6-a3 and M6-b2 were on `main` already at the end of round 3 (session (d) counted their tests); they are written up here. What each decided and assumed, and the lead's decisions at integration: decisions.md, "Round 4 of the completion plan — 2026-12-23 (e)", ADR-017 and "ADR-005 correction: the cause of the windows-gnu crash (LIC-3)".

- **Done:**
  - **M1, RAPID toolchain — complete:**
    - M1-a3: nightly CI fuzzing, `.github/workflows/nightly.yml` (every night at 03:17 UTC and by hand): job `stable-fuzz` runs OpenStation's own fuzzer 60 s on Linux and Windows; job `fuzz` runs the cargo-fuzz (libFuzzer) targets `lex`, `parse` and `roundtrip` of the new workspace `crates/rapid-core/fuzz/` 60 s each on Linux under AddressSanitizer and LeakSanitizer, reusing the stable fuzzer's invariants and dictionary. `libfuzzer-sys` is used only there (the root workspace does not reach it). A failing input is printed in base64 into the job log (no artifact upload, L21). Three new tests in `tests/fuzz_smoke.rs` (the dictionary file, libFuzzer entries, the oracle's stages).
    - M1-a7: the leak the nightly cargo-fuzz job found. Every parse (each build of each module, each check in the editor) kept about 1.9 KB in eight allocations until the program closed: the parser's call-argument grammar was declared, cloned strongly into the expression grammar and defined later, a reference cycle chumsky's `Recursive::declare` cannot free. The grammar is now a helper built twice (`call_args_parser`); the language accepted, diagnostics and spans are unchanged. New tests: `parse_no_leak.rs` (a counting global allocator, `unsafe` in that test file only) and `parser_source_declares_no_recursive_parser`.
    - **The M1 fuzz box is ticked** by the lead on the nightly runs 51493109484 and 51505601905 (quoted in the milestone file and in decisions.md, round 4). **Every M1 acceptance box is ticked; the roadmap's M1 row reads done.**
  - **M2, 3D station:**
    - M2-c5: STEP assemblies put together in `station-model` (`step::assembly`): placements by transformation and by mapped items, sub-assemblies composed, a part used several times read once, each part in its own units and with the accuracy stated for it; notes for what cannot be placed; a cap of 100 000 parts and sub-assemblies; "Unplaced shapes" for shells no part uses. The app still gets one merged part ("N parts merged with their assembly placements"); one station part per leaf is M2-c6. Files with one part read bit for bit as before. 22 new tests.
    - M2-c7: cone faces whose boundary runs through the tip read cleanly (`through_apex`; zero-area triangles at one exact 3D point left out on every surface); a check against two public NIST exporter files (`step::nist`), run where the files are in the git-ignored `e2e/external/` (its README says where to fetch them). It found torus fillets refined far beyond the tolerance (65 842 triangles for one fillet); the lead made that the new package M2-c8 (running).
  - **M3, kinematics and motion:**
    - M3-c6: fly-by on joint moves: `kine::motion::{JointLeg, JointChain, plan_joint_chain}` and a joint queue in the virtual controller. Corners between two joint moves are rounded inside the TCP zone at one pace; a corner between a joint move and a linear or circular move stays a stop point with one note (D26); a zoned `\T` move in a chain keeps its time; programs without such a zone move exactly as before. A-M3-12 and A-M3-16; A18 now covers only mixed corners. 9 new tests in kine, 9 in the virtual controller.
    - M3-c10: the planner keeps the tool's angular acceleration within the planning value at fly-by points that turn by more than 150° (the turning rate and its change read from the blend's own cubic there); with a low programmed reorientation speed the tool no longer turns up to 4 % too fast at such points. Every other path is planned bit for bit as before (20 000 fixed-seed paths compared). The property test leaves no region out; the two reproduction cases are regression tests. **The M3 limits box is ticked; lead note L24 is closed.**
    - M3-a2: golden trajectory fixtures (`crates/kine/tests/golden_trajectories.rs`, eight `.traj` files), blessed once with `OPENSTATION_BLESS=1` after M3-c6 and M3-c10; TCP pose within 0.01 mm and 0.01°, times within 1e-9 s, the same confdata. docs/testing.md names kine's bless command.
    - M3-b2: the collision scene, matrix (default exclusions with reasons), the check of one pose and of a whole run in `kine::collide` (contact time by conservative advancement, exit times, near misses within a clearance, chunks on several threads equal to one pass), the scripted interference scene at the core level (`tests/collide_scene.rs`) and a bench (`examples/collide_bench.rs`). 44 new unit tests and 7 scene tests. Its finding stays in view: advancement gives up on rare slow approaches; those events are marked approximate and counted (2 of 300 battery cases), and "never late" holds for the events not marked approximate.
  - **M4, virtual controller:** M4-a1: the error model. All 182 `ERR_*` names of the manual (and `ERR_MAXINTVAL`) with OpenStation's own numbers; division by zero, `DIV`/`MOD` on a non-integer, an index out of range, an absent optional parameter and a function without `RETURN` raise their `ERR_*` error for an `ERROR` handler; `RAISE` range check, `BookErrNo`, `ResetRetryCount`; the manual's retry limit of 4 with `ERR_EXCRTYMAX`; errors inside a handler stop the run; `TRYNEXT` after an error in a condition stops with a message; `errnum`/`dionum` default to 0; TPWrite prints numbers in the RAPID format and honours conditional optional arguments such as `\Num ? p`; a log line per handled error. New modules `faults.rs` (public) and `rapid_sys.rs`; ADR-017 (D3). 41 new tests: 34 unit tests and 7 from RAPID text (`tests/error_model.rs`).
  - **M6, real controller (libraries):**
    - M6-a3: a WebSocket client (RFC 6455) and the event stream with a polling fallback; `Link`, a worker thread that keeps one connection, never holds a caller past its time, keeps the session alive and logs out; `Link::stop_now`, a stop on a connection of its own that a start asked before it can never overtake; `Stopper`; `RwsController`, a real controller behind the controller services trait with OpenStation's start checks (automatic mode, motors on, a speed cap). 21 new unit tests and 17 in `tests/rws6_link.rs`.
    - M6-b2: the mock RWS controller backed by any `RobotController` (`MockOptions::backend`), with virtual time in an OpenStation-only `os-vtime` span the client reads into `Event::vtime` and `ControllerState::virtual_time_s`. 5 new unit tests and 5 in `tests/rws6_mock.rs` with a scripted fake controller.
  - **Release:** REL-a3a: malformed-input tests for every file reader of `station-model` (STEP, Part 21, SAT, STL, OBJ, glTF; 32 tests) and `backup` (tar, controller backups as `.tar` and as a folder, `*.cfg`, `backinfo.txt`, transfer packages; 24 tests), two time-boxed fuzzers (`import_fuzz`, `backup_fuzz`), fuzzkit generators. It found and fixed these problems in station-model: 6 panic paths in front of the gltf crate (3 found by the harness, 3 by reading its sources), a tobj index overflow, a SAT slow loop and 2 hangs on coordinates near 1e308; error texts now name the format and where. No panic or hang found in `backup`.
  - **Licences:**
    - LIC-1: the licence rule as a test: `packaging/licence-policy.txt` (the allowed list, the owner's exceptions with their scopes, the side taken of each licence choice, the fonts and the LGPL-marked Wayland file pinned by SHA-256, one feature that must stay off) and `crates/openstation-app/tests/licence_rule.rs` (16 tests), which checks the crate graphs of Windows, Linux and macOS on every run. docs/conventions.md names it.
    - LIC-3: the experiment. The workspace builds for `x86_64-pc-windows-gnullvm` with no Microsoft library linked, the app starts, the tests pass, the optimized program is 32.1 MB against 27.2 MB, start-up and CPU work equal the msvc build; a new test `windows_imports.rs` keeps the program to Windows' own DLLs. It also found the cause of the old windows-gnu crash (llvm-dlltool import libraries linked by GNU ld), recorded as a correction of ADR-005. **No default changed:** launchers, CI and every build still use `x86_64-pc-windows-msvc`. The user guide has the experimental steps ("Building by hand").
  - **Shared primitives:** ENG-2b: `codec::http1`, one HTTP/1.1 reader with two named rule sets (`Strict`, `Loose`); the RWS transport, its mock, the WebSocket handshake, the sign-in's loopback listener and the mock sign-in server read through it; every message a user can see is word for word what it was, and the same 364 tests of `ai-core` and `controller-comms` passed in the package's lane before and after the change, with their names unchanged. 30 new tests in `codec`.
  - **The lead's changes at integration:** the M1 fuzz box ticked on CI (above); new rows in `packages.tsv` since round 3: M1-a7 (in this round) and M2-c8 (running); ENG-2b's third reader (`mcp/src/http.rs`) goes to ENG-2c; LIC-1 checked against the real fuzz workspace (the lead fetched its crates; 16 passed). Process: code comments no longer point at notes files (working rule 6), and at one integration git could not write its index file once and the step was repeated cleanly.
  - **CI** (run ids as GitHub shows them):
    - Run 8 (51496026919, commit 605c338) was green on all three systems: 1 750 tests passed on Windows, 1 745 on Linux, 1 745 on macOS, 0 failed, "smoke: window opened and closed cleanly" on each; `bench_gate` "mean=+6.05% lower_bound=+3.02% ... result=ok", `parse_budget` "median=15.05ms". That run holds every package of round 3, so **round 3's "macOS [UNVERIFIED]" remarks (session (d)) are settled by it.**
    - Nightly runs: 51493109484 (stable fuzzer clean on Linux and Windows; the cargo-fuzz job did not build), 51496045080 (the cargo-fuzz targets built; `lex` clean; LeakSanitizer stopped `parse` and `roundtrip`: M1-a7's leak), 51505601905 (commit 5a434d5, with M1-a7's fix: `lex` "Done 33149 runs in 61 second(s)", `parse` "Done 3976 runs in 61 second(s)", `roundtrip` "Done 2410 runs in 61 second(s)", success).
    - Run 9 (51505582727, commit 5a434d5: M1-a7, M3-c10, M3-a2, LIC-3, LIC-1, ENG-2b): green on all three systems. 1 819 tests passed on Windows, 1 808 on Linux, 1 808 on macOS, 0 failed, and "smoke: window opened and closed cleanly" on each; `bench_gate: parse/module_5023_lines mean=-0.60% lower_bound=-2.49% confidence=95% limit=+20% result=ok`, `parse_budget: lines=5023 median=14.63ms min=13.88ms max=21.15ms budget=100ms`.
    - Run 10 (51508121084, commit 08bfaca: M3-b2, M2-c5, M2-c7, REL-a3a): green on all three systems. 1 947 tests passed on Windows, 1 936 on Linux, 1 936 on macOS, 0 failed, and the smoke line on each; `bench_gate: parse/module_5023_lines mean=+1.32% lower_bound=-0.11% confidence=95% limit=+20% result=ok`, `parse_budget: lines=5023 median=20.40ms min=19.93ms max=23.74ms budget=100ms`.
  - **Boxes ticked:** M1 "Fuzz targets run clean for 60 s." (the nightly runs above; targets `crates/rapid-core/fuzz/fuzz_targets/{lex,parse,roundtrip}.rs`, jobs in `.github/workflows/nightly.yml`); M3 "Property test: blended paths never exceed programmed speed/acceleration limits (velocity continuity)." (`blended_paths_respect_programmed_limits`, `fixed_seed_paths_respect_programmed_limits`, `joint_moves_respect_axis_limits`, `near_reversal_reproduction_keeps_the_angular_acceleration`, `near_reversal_worst_seen_keeps_the_angular_acceleration` in `crates/kine/tests/motion_limits.rs`, found there at integration; the release soak was run in the package's lane).
  - **Boxes advanced, still open:** M3 golden trajectories are no longer open: the lead ticked the box at integration (CI run 51505582727 (commit 5a434d5): the 11 tests of `golden_trajectories` passed on `windows-latest`, `ubuntu-latest` and `macos-latest` (`test result: ok. 11 passed; 0 failed` on each), so the comparison holds on all three systems' maths libraries); M3 scripted interference scene (proven at the core level by M3-b2; closed through the app by M3-b3 and M3-b4a); M6 E2E and failure-injection boxes (the streaming client and the controller-backed mock exist; closed through the app by M6-c2); M4 box 1, the north-star demo (M4-a1's error handler with RETRY is a precondition; its E2E is SC-M4-02, M4-a3a).
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them (LIC-1: two breaks run; for the new assertions of three fixture tests the failure was read from the earlier code, not run). Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`.
- **Stubbed (honest):**
  - M3-c6: **E2E pending M3-c9** (SC-M3-15); until that scenario is green the feature is not done end to end. Limits of the model a user can meet: a zone between joint moves that the speed data paces does not shorten the cycle; a large zone between a fast and a much slower joint move can lengthen it; the reorientation part of a zone is not used on joint moves.
  - M4-a1: the bodies of `TPWrite`, `Stop`, `ResetRetryCount` and `BookErrNo` stay `Engine` methods in `exec.rs` (their names and texts are in `rapid_sys.rs`; they move with M4-c2); `TRYNEXT` after an error in a condition is an honest "not supported yet" error (it would need a statement-end marker the IR does not carry); long-jump recovery is not modelled; wait timeouts, signal limits and interrupt errors have their constants but are raised only by M4-a2a, M4-a2b, M4-b1a and M4-b1b; the E2E proof is SC-M4-02 (M4-a3a). The handler search up the call chain (Kernel p. 100) is unchanged; its decisions entry is M4-b1b's.
  - M2-c5: one merged station part per assembly until M2-c6; a `CARTESIAN_TRANSFORMATION_OPERATOR_3D` placement is not applied (U7); notes about repeated parts name the part without its " 2"; the tessellated-only error text is not done (left for M2-c6 or later); the cap counts parts and sub-assemblies, not triangles, so `step::read` can still merge up to 100 000 moved copies of a large part before an index overflow is reported.
  - M2-c7: the two NIST files are not committed (the user's answer is open), so the check does not run in CI; A35's "holes at the CAD's coordinates" half is open.
  - M3-b2: the window and the commands come with M3-b3 to M3-b4b; parts whose faces do not share their vertices count as open, so a piece wholly inside such a part is not reported.
  - M6-a3: `os-vtime` was M6-b2's (done); RobotWare 7 and HTTPS (M6-a4); everything in the app (M6-c). M6-b2: the virtual controller behind the mock and SC-M6-03 are M6-c2's.
  - REL-a3a: the examples save a crash and its description but do not shrink it with fuzzkit's ddmin (not asked); the backup folder and package entry points are covered by the tests only, not by `backup_fuzz`.
  - LIC-3, steps of the brief left out: the time of a frame with the window open, gnullvm against msvc (only `--version` and `--smoke` were run); the Cephes question for the gnu route's 57 math objects.
  - LIC-1: nothing of its steps; the fuzz-workspace path is covered by fixtures and, at integration, by the real workspace.
  - Libraries with no caller in the app yet: `kine::collide`'s scene and sweep, `plan_joint_chain` beyond the virtual controller, `RwsController`, `Link`, the controller-backed mock, `step::assembly` beyond `step::read`.
- **[UNVERIFIED]:**
  - Linux and macOS for this round's packages: the packages ran their tests on Windows only (ENG-2b and M1-a3 also ran cross-target clippy for Linux and macOS). CI run 8 (51496026919, commit 605c338) already ran M3-c6, M4-a1, M1-a3, M6-a3 and M6-b2 green on Windows, Linux and macOS (see CI above). The other ten ran green on all three systems in runs 9 and 10 (see CI above).
  - M1-a3: the workflow file was not parsed by a YAML tool, only by eye; whether 60 s per target with `-timeout=1` stays clear of false timeouts under AddressSanitizer is read from the runs above; `fixed_seed_smoke`'s CI time not read.
  - M1-a7: the CI `bench` job's comparison after the change (the package's local runs were on a busy PC).
  - M3-c6: A-M3-12 and A-M3-16 against a controller (M6 traces); "a zone at the axis limits saves time" is usual, not guaranteed (a random search found one chain slower with its zone, 1.284 s against 1.224 s); speed beyond the suites' own times not measured.
  - M3-c10: whether a controller slows down at such a point at all (the planning accelerations are OpenStation's model, A24, A-M3-2); the soak ran locally only.
  - M3-a2: settled, kept here for the record: the tolerance absorbs the three systems' maths libraries (CI run 51505582727, 11 passed on each). A fixture is never blessed from a CI result; if a system fails one day, the difference is investigated.
  - M3-b2: real programs and real parts (the bench is synthetic; M3-b3 measures with `--perf-log`); the stop flag flipped from another thread in the middle of a range; the two property tests at 200 000 cases each ran before the last fixes to the chunk merge, not after (those fixes do not touch the advancement); whether imported parts share their vertices (if they do not, a piece wholly inside such a part is not reported) was not checked.
  - M4-a1: A-M4-U1, U4, U16, U21 and U22 against a controller (M6, or a RobotStudio VC).
  - M6-a3: everything against a real controller, in particular whether a controller answers a stop on the second connection while the first is busy (checklist step 12), its WebSocket keep-alive (R6), which event log domain holds what, the word for the event log's language, and what it answers to a stop while no program runs (the mock answers 204); the gap between publishing an ask's cancel flag and the look at the stop counter is closed by the order of two statements, which no test can hit; the 25 s ping interval itself is not waited for in a test.
  - M6-b2: the virtual controller behind the mock and SC-M6-03's trace and timing over RWS (M6-c2); the risk that a backend which builds on load refuses the first, incomplete program of a multi-module load (not tested; the fake does not build).
  - M2-c5: U1 (the direction of a placement) against a commercial CAD assembly; no real exporter assembly was read; the per-shape uncertainty against a real exporter assembly with mixed accuracies; speed for assemblies not measured.
  - M2-c7: the NIST check in CI ("NIST check did not run" there is not evidence); A35's holes half.
  - REL-a3a: the fuzzers' coverage is blind (no coverage feedback, as fuzzkit is).
  - LIC-1: the crate folders of Linux-only crates being downloaded by `cargo metadata` on a fresh macOS or Windows runner (seen on the development PC from its cache only).
  - LIC-3: the time of a frame; the gnullvm program on another PC and on Windows 10 (one Windows 11 PC only, including the eleven API sets of the import list); CI for this target; the linker named in a user's cargo configuration file (every build used the variable); the exact versions of `addr2line`, `object`, `miniz_oxide` and `adler2` inside Rust's standard library for this target; the workspace tests on the gnu target linked with rust-lld; the optimized gnu program; which MinGW-w64 version the Rust tool chain's `rust-mingw` libraries are; why GNU ld leaves the import descriptors out (not traced inside GNU ld); the two routes that need no llvm-mingw download (the `rust-mingw` component for gnullvm, the gnullvm host tool chain).
  - ENG-2b: the tests ran on Windows only (cross-target clippy for Linux and macOS was clean).
  - Carried from earlier rounds and still open: real-controller shapes (R1, R3, R4, R13, R19) and the mock's and client's assumptions; A-M3-1, A-M3-2, A-M3-3 and A-M3-13 against controller traces; the items listed in sessions (c) and (d) for earlier packages, except round 3's macOS remarks, settled by CI run 8.
- **Figures the packages measured** (in their own runs, not at integration):
  - M1-a3, the `stable-fuzz` command locally with other builds running: `rapid_fuzz: seed=4976264562755708466 secs=60.0 execs=10566 (176/s) jobs=2 corpus=672 crashes=0 hangs=0 max_len=33534` (the rate is not a measurement).
  - M3-c10, release soak run in the package's lane, 8 x 5 000 random paths (`PROPTEST_RNG_SEED` 1 to 8): eight of eight `test result: ok. 1 passed; 0 failed`; seed 8 in full: `random blended paths: 5000 planned, 20 out of reach, 16719420 samples, 173397.5 s of path`; `worst, as a share of each bound: 1 profile speed 1.000000, TCP speed 1.000000; 2 reorientation speed 0.874647; 3 axis speed 0.999999; 4 acceleration along the path 1.000000; 5 TCP acceleration 1.000000 of planning, 0.306122 of the verified maximum; 6 angular acceleration 1.000000`; `near reversals: 2020 fly-by points turning more than 150° (up to 179.2°), angular acceleration in their reorientation zones at most 1.000000 of the planning value`. Over the 6 410 changed fixed-seed paths +25.2 s on 135 196 s (+0.019 %). Hairpin zig-zag (L15), release: 28.4 ms with the rule against 27.7 ms without it.
  - M3-c6: three `MoveJ` at v1000 with z50 at the middle point 1.549 s, with `fine` 1.588 s; at v200 the same time to 1e-9 s.
  - M3-b2, bench (optimized, 12 threads, other builds running): a 300 s run against 10 plates of 195 200 triangles in 0.84 to 1.29 s with no clearance (168 contacts, 0 approximate, advancement gave up 0 times) and 1.27 to 1.84 s with 5 mm (169 events, 0 approximate, gave up 2 times); 0.07 s with the plates out of reach; one pose 0.15 ms; triangle tree 45.8 ms; "same report: true" for chunked against single runs.
  - M2-c7, debug: ftc_11 6 faces, 0 skipped, 108 278 triangles, watertight, 5 095 mm³, read in 5 986 ms; ctc_05 209 faces, 0 skipped, 71 678 triangles, watertight, 12 693 892 mm³, 2 459 ms (release 1 478 ms and 378 ms).
  - REL-a3a, release: `import_fuzz: seed=7504992778173664119 secs=60.0 execs=247264 (4121/s) jobs=2 corpus=18 crashes=0 hangs=0 max_len=10209`; `backup_fuzz: seed=6968051599446699465 secs=60.0 execs=1099982 (18333/s) jobs=2 corpus=6 crashes=0 hangs=0 max_len=11053`; before the fixes, with overflow checks and debug assertions on: `import_fuzz: seed=1 secs=6.0 execs=21932 (3665/s) jobs=2 corpus=18 crashes=28 hangs=2 max_len=10006`.
  - LIC-3: release build 485 s (gnullvm) against 642 s (msvc) on a busy PC; gnullvm workspace tests 1 225 passed (clang driver) and 1 227 (rust-lld); gnu target with GNU dlltool 1 226 passed, 1 failed (the expected import-list refusal).
  - LIC-1: `x86_64-pc-windows-msvc: 225 crates reached, 151 third-party crates linked`, `x86_64-unknown-linux-gnu: 298 crates reached, 212 third-party crates linked`, `aarch64-apple-darwin: 234 crates reached, 162 third-party crates linked`.
- **How to run what exists:**
  - The integration checks on `main` after this round (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`; both clean; `cargo test --workspace --no-fail-fast`: 1 947 passed, 0 failed, 70 suites. With the four packages integrated right after this round (M8-3b-2, M8-2a2, M2-b1, REL-a3c; described in the next entry): 2 023 passed, 0 failed, 73 suites. Launcher, on that later commit: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
  - To try (run by the packages, not at integration): `cargo test -p kine --test golden_trajectories` (bless with `OPENSTATION_BLESS=1`); `cargo test -p kine --test motion_limits -- --nocapture` (the report names the near reversals; the soak: `PROPTEST_CASES=5000 PROPTEST_RNG_SEED=<1 to 8> cargo test -p kine --release --test motion_limits blended_paths -- --nocapture`); `cargo test -p kine collide`, `cargo test -p kine --test collide_scene`, `cargo run --release -p kine --example collide_bench`; `cargo test -p kine -p virtual-controller` (joint fly-by, the error model, `tests/error_model.rs`); `cargo test -p rapid-core --test parse_no_leak` and `--test fuzz_smoke`; `cargo test -p station-model step::assembly`, `cargo test -p station-model nist -- --nocapture` (with the NIST files in `e2e/external/`); `cargo test -p station-model --test malformed`, `cargo test -p backup --test malformed`, `cargo run --release -p station-model --example import_fuzz -- --secs 60`, `cargo run --release -p backup --example backup_fuzz -- --secs 60`; `cargo test -p controller-comms` (the link, the stream, the controller-backed mock); `cargo test -p codec`; `cargo test -p openstation-app --test licence_rule` and `--test windows_imports`. On the development PC each takes `--target x86_64-pc-windows-msvc`. The nightly jobs: Actions > Nightly > Run workflow; the cargo-fuzz commands are in `crates/rapid-core/fuzz/README.md`. The gnullvm build: docs/USER_GUIDE.md, "Building by hand".
- **Next:**
  - Ready and not yet started (`plan_tool.py ready`, less the packages running now): ENG-2c, M2-a7, M2-a8, M3-c9, REL-a3b; LIC-2 is ready by its dependencies, but the switch it carries waits for the user's three answers. Running now (not part of this round): M4-c2, M4-c3, M8-3b-2, M8-2a2, M2-b1, M2-a4, M7-a4, M7-a1, M2-c8, REL-a3c.
  - Open for the user (nothing waits for them, except the Windows switch, which waits for its three answers): the two NIST STEP files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3: the ZPL-2.1 exception, the 18 % larger program, DWARF debugging), Linux packaging and installer names (unchanged).

### Session 2026-12-23 (d) — round 3 of the completion plan: 13 packages

Request: build the third round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. M2-c3, M6-b1 and M6-a2 were on `main` already at the end of round 2 (session (c) counted their tests); they are written up here. What each decided and assumed, and the lead's decisions at integration (lead notes L23 to L25): decisions.md, "Round 3 of the completion plan — 2026-12-23 (d)" and ADR-016.

- **Done:**
  - **M1, RAPID toolchain:** M1-a2b: OpenStation's own RAPID fuzzer on stable Rust over `fuzzkit` (`crates/rapid-core/tests/fuzz/`, the example `rapid_fuzz`, the in-process `tests/fuzz_smoke.rs` with 500 mutated inputs from seed 1 and a replay of `tests/corpus/fuzz/`): six invariants, a RAPID dictionary, token and structure mutations, nesting up to 600 levels, crashes shrunk and saved. It found four crashes, all fixed with regression files: lowering (and checking) of about 500 nested levels overflowed a debug thread's stack (both now run on a 64 MiB thread, like the parser); the formatter wrote `p. 2` as `p.2`, and `p. 2P` as `p.2P`; the formatter joined the line after an unterminated string onto it. No public item of rapid-core changed. The commit message names the four fixes (reworded by the lead at integration).
  - **M2, 3D station:**
    - M2-c3: STEP faces on B-spline surfaces (rational or not, one record or a complex instance, listed or default knots) drawn on their exact surface, refined to 0.05 mm, with tubes, rings and poles read from the surface's data; a face whose boundary is off its surface is left out with the distance; edges whose vertex is off their B-spline curve or polyline, and closed edges on curves that do not close, are refused with the distance; the same file always gives the same triangles. 16 new tests (two added after checking); the `expect(dead_code)` list in `station-model` is empty.
    - M2-a5: the headless window harness `ui::testkit::Headless` (the real window, real egui events, no GPU and no native window; `SmokeMode::Headless`); Open recent moved into the engine (`recent.list`, `recent.open`, `recent.clear`, `CmdKind::File`, always asked of AI clients; `open`, `save` and `import` add their file); the window's `open` and `recent.open` refuse a file that fails to load at once; scenarios SC-M2-15 and SC-M2-16; `display_mode_change_reaches_the_frame`. `docs/testing.md` names the harness as the window-test level.
  - **M3, kinematics and motion:**
    - M3-c7: scenarios SC-M3-10 (a near-singular stretch slows only its own move), SC-M3-11 (a large tool turn starts at the reorientation zone's edge) and SC-M3-12 (`AccSet`, `\T`, `\V` change a backup run; defaults again in the next run), through the app headless. **This closes round 2's "E2E pending M3-c7" for M3-c1, M3-c2 and M3-c3**, and the wave 1 line "E2E still owed: SC-M3-10 and SC-M3-11". The brief asked for a run of SC-M3-10 on the code before M3-c1 to be quoted if one was recorded; none was, and the package's mutation that turns off the local axis-speed cap stands in for it (SC-M3-10 then fails with "held back by joint speed +5.67 s").
    - M3-c8: Closest approaches in both Run tabs from one piece of code (`ui/closest.rs`), with shoulder and elbow rows and "Moves near a singularity: n of m"; the command `motion.singularities` (`CmdKind::Read`); a station run keeps its own statistics (`Simulation::path_stats`); scenario SC-M3-13 (engine and window). **This closes M3-c4's "reporting in the app pending M3-c8".**
    - M3-a3: the property test `crates/kine/tests/motion_limits.rs` (96 random blended paths, 96 fixed seeds, 256 random joint moves per run; seven assertions on the profile and on forward kinematics of the samples). It found a planner defect (decisions.md, round 3, M3-a3 decision 4): near a reversal the tool's angular acceleration reaches up to 1.94 times the planning value. The lead decided that M3-c10 fixes it (L24); the test exempts that region behind a flag that cannot outlive the bug.
    - M3-b1a: one triangle tree per mesh in `station-model` (`bvh::Bvh`, box and nearest-first queries), cached on `Mesh` (D5; the built signature stands, L23). 9 new tests, two of them property tests against brute force.
    - M3-b1b: `kine::collide` (boxes, convex polytopes, placed shapes, triangles, a signed-volumes GJK with upper and lower bounds and witness points, `TriMesh` over the mesh's own tree with a box query, a closedness flag and an inside test). 41 new tests, seven property tests against a brute-force oracle that shares no code with GJK; 300 000 cases per property passed once.
  - **M6, real controller (libraries):**
    - M6-b1: `MockController`, a Robot Web Services server on 127.0.0.1 with digest sign-in checked by the mock itself, the session cookies, every RobotWare 6 resource the client needs with the manual's example documents, a WebSocket for subscriptions, a small state machine (mastership, motors, a run that walks main's lines), seven injectable faults, a secret-free exchange log, bounds on everything, and a clean end when dropped. 29 integration tests over real loopback connections and 11 unit tests.
    - M6-a2: the typed client `Rws` for RobotWare 6 (every endpoint OpenStation needs; mastership guards; remote access in manual mode with cancel and the 120 s limit; a module checked in the task's list after a load; a 50 ms pace with a stop that goes out at once; return codes looked up and cached); the mock gained `/rw/retcode`, `end_sessions` and three faults. 41 new integration tests and 21 unit tests; every message the package specifies is compared letter for letter.
  - **M8, the assistant (libraries):**
    - M8-3a3: sign-in with a code (RFC 8628 device authorization grant: `ai_core::oauth::sign_in_device`), polling with `slow_down`, expiry, refusal and Stop within about 50 ms; the mock gained the device routes. 8 flow tests and 5 unit tests.
    - M8-3a6: the RS256 identity-token check (`jwt::verify_rs256`, `jwt::verify_signature`) with OpenStation's own RSA arithmetic (`oauth/rsa.rs`, crate-private, public values only), bounded key sets, a second fetch only for an unknown key name; the mock signs its tokens with RFC 7515 A.2's key and publishes `/jwks.json`. Not yet called by any flow (M8-3a5 wires it).
  - **Shared primitives:** ENG-2a: the crate `codec` (ADR-016; SHA-256, HMAC-SHA-256, SHA-1, MD5, CRC-32, Adler-32, hex, Base64 standard and URL-safe; two standard decoders because the old copies differed); `ai-core`, `controller-comms` and `mcp` use it through their door modules. 22 tests in `codec`; 23 test functions before, 27 after, every assertion kept.
  - **The lead's changes at integration:** L23 (the BVH as built stands), L24 (M3-c10 fixes the planner defect; the M3 limits box waits for it), L25 (the copies of shared primitives ENG-2a found go to ENG-2c); the settled marker comment on ai-core's RSA code removed; four new rows in `packages.tsv` (ENG-2a, ENG-2b, ENG-2c, M3-c10; only ENG-2a is done). Process: a package once wrote into the main checkout through a relative path in a script (the file's content was unchanged), so working rule 10 in plan/README.md now asks for absolute paths only.
  - **CI** (run ids as GitHub shows them):
    - Runs 3, 4 and 5 are in session (c). M2-c3, M6-b1 and M6-a2 were in runs 4 and 5 (commit b011917 onwards).
    - Run 6 (51487219106, commit b9e9d72, with M8-3a3, M8-3a6 and M1-a2b): 1 552 tests passed on Linux and 1 557 on Windows, 0 failed, and "smoke: window opened and closed cleanly" on both; the `parse-bench` job passed. The macOS job was never given a runner by the service (as in run 2) and was started again.
    - Run 6's macOS job was started again and was again not given a runner; GitHub's note on the job says macOS arm64 runners are short of capacity.
    - Run 7 (51493090681, commit 6c8f3b2: this round's packages, plus M3-c6, M4-a1 and M1-a3 integrated right after it): 1 697 tests passed on Linux and 1 702 on Windows, 0 failed, and "smoke: window opened and closed cleanly" on both. `bench_gate: parse/module_5023_lines mean=-1.54% lower_bound=-4.76% confidence=95% limit=+20% result=ok`; `parse_budget: lines=5023 median=18.67ms min=18.11ms max=21.55ms budget=100ms`. Its macOS job was not given a runner either, so **this round's packages are [UNVERIFIED] on macOS**; the last run with a macOS result is run 5 (green).
    - The first run of the nightly workflow (51493109484, started by hand): the stable fuzzer ran clean for 60 s on Linux, `rapid_fuzz: seed=8907229416494252845 secs=60.0 execs=54108 (902/s) jobs=2 corpus=1095 crashes=0 hangs=0 max_len=45579`, and on Windows, `rapid_fuzz: seed=16020676128681156869 secs=60.0 execs=44214 (737/s) jobs=2 corpus=1034 crashes=0 hangs=0 max_len=41968`. The cargo-fuzz job stopped at its build: `rust-toolchain.toml` pins stable for every cargo call inside the checkout. The two cargo-fuzz commands now ask for nightly; that job has not run to its end yet, and the M1 fuzz box waits for it.
  - **Boxes ticked:** M2 "Every display mode toggles live, per object and globally." (`display_mode_change_reaches_the_frame`, `crates/openstation-app/tests/ui_headless.rs`, with M2-a3's SC-M2-13 and M2-a2's engine tests; it passes in the lead's integration run).
  - **Boxes advanced, still open:** M3 "Property test: blended paths never exceed programmed speed/acceleration limits" (the test exists and passes, with one region exempt, in the package's lane run and in the lead's integration run of this round (1 640 passed, 0 failed in the workspace); ticked by M3-c10, L24); M1 "Fuzz targets run clean for 60 s" (the stable fuzzer's 60 s run is clean in the package's lane; closed by M1-a3's nightly CI jobs, running now); M8 stage 3 Flows (the device-code part of "tested against a mock authorization server"; the refresh is M8-3a4; the RS256 check waits for M8-3a5 to call it); M3 collision box (the core is built; closed by M3-b2 at the core level and M3-b4a's scenario); M6 E2E and failure-injection boxes (the mock and the client exist; closed through the app by M6-c2).
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`.
- **Stubbed (honest):**
  - M2-c3, known limits (said plainly by the package): no test reaches four of the new reasons ("a boundary point could not be placed on the spline surface", "a face wrapping around both directions of its surface", "a boundary loop lies in one point of its surface", "two poles of its surface follow each other on its boundary"); a tip vertex written more than 0.01 mm off its pole, in a direction where the surface comes clearly nearer than the pole, is still read as a place beside the pole and that face comes out torn with nothing said (it takes a file stating more than 0.005 mm, or a part larger than 10 m); the uncertainty of a context that holds no geometry widens the tolerance of the whole file until M2-c5; a boundary with few samples next to a pole gets more small triangles than it needs; a spline surface whose rim is sampled at the 2-degree floor (a `CIRCLE` of more than about 330 mm radius) is refined finer inside than on its rim; straight `LINE` edges on a curved spline face keep their two samples, so the chord in the parameter plane need not follow the line's true image; on an analytic torus a band across the v = ±π seam is still unrolled the long way; each face builds its surface again. Assembly placements are M2-c5.
  - M6-b1: `MockOptions::dialect`, the RobotWare 7 routes and their `;v=2.0` header checks (M6-a4), `MockOptions::backend` and `signal_unit` with `os-vtime` (M6-b2, D21). The mock does not run RAPID and does not expire idle sessions.
  - M6-a2: left to later packages by the brief: the WebSocket client, the event stream, the worker thread and `stop_now` (M6-a3); RobotWare 7 and HTTPS (M6-a4); the Latin-1 encoding of module text and the start checks (automatic mode, motors on, speed cap: M6-a3, M6-c1a). A refused mastership release is not passed to the caller (left to the session's end).
  - M8-3a3, M8-3a6: store, cache, refresh, revoke, `Auth::OAuth` (M8-3a4); the ChatGPT, OpenRouter and Entra rules and presets, and the call of the RS256 check from the ChatGPT profile (M8-3a5); the app, the commands (`ai.provider.signin flow=device`) and the device-code card (M8-3a7). The keys are not kept between sign-ins.
  - M3-a3: assertion 6 (tool angular acceleration) leaves out the reorientation zone of fly-by points turning more than 150° while `KNOWN_OPEN_SHORT_REORIENTATION_ZONE` is set (M3-c10 fixes the planner); fixed seed 71 is still slowed as a whole by an axis speed limit where the joint solution changes configuration (known since M3-c1).
  - M3-b1a: the ray query, the picking switch, the `bounds` and `edges` caches and `Arc<Mesh>` in `Station` are M2-b2's.
  - M3-b1b: the scene, the collision matrix, contact times and the window come with M3-b2 to M3-b4b.
  - ENG-2a: the copies in `mcp/src/b64.rs`, `backup/src/sha256.rs`, the app's `shot.rs` and `station-model/src/import.rs` move with ENG-2c; the HTTP/1.1 readers with ENG-2b.
  - M1-a2b: the 60 s run in nightly CI arrives with M1-a3; `ast::normalize::strip_spans` and the AST's derived `Clone` / `PartialEq` still recurse on the caller's stack (test and comparison helpers).
  - Libraries with no caller in the app yet: the mock controller and `Rws`, the device sign-in and the RS256 check, the BVH (picking switches with M2-b2) and `kine::collide`.
- **[UNVERIFIED]:**
  - Linux and macOS: M2-c3, M6-b1 and M6-a2 passed in CI runs 4 and 5; M8-3a3, M8-3a6 and M1-a2b passed on Linux in run 6 (macOS: see **CI** above); the other seven packages: see **CI** above. Nothing was run on a real Linux or macOS desktop.
  - M6-b1, M6-a2: everything about a real controller. The mock follows the documented shapes and every R15 behaviour is OpenStation's choice; the client follows the documented shapes and each of its assumptions is OpenStation's. Only the live checklist can compare.
  - M8-3a3: no real device authorization server was contacted (Microsoft Entra ID's in particular).
  - M8-3a6: OpenAI's live key set was not contacted (RSA keys of 2048 to 4096 bits with exponent 65537, and tokens that name their key, are not confirmed until a real sign-in); whether a cache between OpenStation and a real server honours `Cache-Control: no-cache` on the second request.
  - M2-c3: no real exporter file with B-spline faces was read (M2-c7); every sample is written by the project's own writer. The shading of the pillow near straight edges on curved faces was not looked at (no screenshots).
  - M2-a5: pixels (the hover tint and the menus' look) are not checked by the harness; not clicked by a pointer script: an entry of File ▸ Open recent, Clear the list, and the right-click menu's Show only and Show everything (they run the same calls the tests make). The harness rests on eframe's `#[doc(hidden)]` test constructors.
  - M3-c7: the tolerances chosen for CI on three systems (1e-4 mm on the line, 1e-6° against angle noise of about 1e-14°, 1 % on speeds, 0.01 s on a 0.02 s difference) hold on Windows; the other systems as CI says.
  - M3-c8: pixels (colours, wrapping in a narrow panel); speed: `PathStats::of` now computes one wrist-centre forward kinematics per sample of a MoveL/MoveC, not measured on a long backup run; the distances and limits against a controller (A-M3-6).
  - M3-a3: the 5 000-path soaks ran locally only; the first version's 8 000-path soak and its mutations were not re-run after the fixes found in checking.
  - M3-b1a: the budget "BVH build for 200 000 triangles: <= 100 ms optimized" is not measured (M3-b2, M3-b3).
  - M3-b1b: nothing measured in an optimized build (M3-b2's bench); the robustness of the sub-algorithm rests on the oracle tests (300 000 random cases per property, shapes up to 58 vertices): evidence, not a proof.
  - M1-a2b: `fixed_seed_smoke`'s time on the CI runners was not read from the logs (about 10 s in a local debug run).
  - Carried from rounds 1 and 2 and still open: real-controller shapes (R1, R3, R4, R13, R19); A-M3-1, A-M3-2, A-M3-3 and A-M3-13 against controller traces; A-sig and A-sig-modes; `StdioConn::from_child` with a real process; the items listed in session (c) for M3-c3, M3-c4, M2-d3, M8-2a0, M8-2a1, M8-3a1, M8-3a2, M8-5b3b, M4-c1, M5-b1, M1-a5, M1-a6 and REL-c1. M2-a3's "that the window's frame follows a display change" is settled by M2-a5.
- **Figures the packages measured** (in their own runs, not at integration):
  - M1-a2b, release, Windows, with other builds on the PC (rates are not a measurement of the fuzzer): the first 60 s run before the fixes found one crash (`I4: the formatted text of a lex-clean input is not a fixpoint of the formatter`, shrunk from 1054 to 4 bytes, `p. 2`): `rapid_fuzz: seed=1 secs=60.0 execs=21930 (365/s) jobs=2 corpus=4065 crashes=1 hangs=0 max_len=44877`; after all fixes: `rapid_fuzz: seed=1011898639372861497 secs=60.0 execs=35568 (593/s) jobs=2 corpus=932 crashes=0 hangs=0 max_len=43113`; in-process `fixed_seed_smoke: execs=500 corpus=203 features=123 max_len=28008 in 7.9 s` (debug).
  - M2-c3, one local run each (not a benchmark): pillow read in 141.9 ms debug / 15.8 ms release (2 088 triangles); plate with spline hole walls 32.7 to 34.5 ms debug / 4.7 to 5.7 ms release (652 triangles, the same as with cylinder walls).
  - M3-c7 (debug): SC-M3-10 A and C peak 1000.000 mm/s, B's slowest 97.2 mm/s in its middle 80 %, B's smallest |axis 5| 0.4255°, "held back by joint speed +0.48 s" on B alone; SC-M3-11 162 samples 77 mm or more before P2 within 1e-6° of P1's orientation, 0.019° turned at 68.5 mm; SC-M3-12 timed move 5.0100 s (default) and 5.0138 s (AccSet 50), `\V` move 1.6867 s and 1.7067 s, 300.000 mm/s in the middle half.
  - M3-c8 (debug): B's wrist minimum 0.4254° at t=4.022 s, D's shoulder minimum 30.011 mm at t=8.463 s; the run log's notes "note: MoveL pM313B: near the wrist singularity (axis 5 at 0.4°) at t=4.022 s" and "note: MoveL pM313D: near the shoulder singularity (wrist centre 30 mm from axis 1) at t=8.463 s".
  - M3-a3 (debug report of the fixed seeds): `96 planned, 0 out of reach, 271276 samples, 5456.4 s of path`; worst shares of each bound 1.000000 (profile and TCP speed, path and TCP acceleration, angular acceleration outside the exempt region), 0.770923 (reorientation speed), 0.999999 (axis speed); `known-open reproduction: angular acceleration 26.203 rad/s² (1.310 of the planning value) … turning 173.1°`, `known-open, worst seen: … 38.706 rad/s² (1.935 of the planning value) … turning 175.0°`; the file runs in 9.92 s (debug).
  - M3-b1b (debug): 12 000 GJK queries, the longest 18 support evaluations (cap 64), worst lower bound 1.4e-9 relative under the distance; a 58-vertex frustum against 400 triangles within 2.8e-13 mm of the oracle.
- **How to run what exists:**
  - The integration checks on `main` after this round (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace --no-fail-fast`: 1 640 passed, 0 failed, 61 suites. With the five packages integrated right after this round (M3-c6, M4-a1, M1-a3, M6-a3, M6-b2; described in the next entry): 1 750 passed, 0 failed, 63 suites. Launcher, on the commit that holds this round and the first three of those five: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
  - To try (run by the packages, not at integration): `cargo test -p openstation-app --test api_engine motion_singularities` (the command on a station and a backup, its limits and refusals); `cargo test -p openstation-app --test ui_headless` (the window driven headless: display frame, SC-M2-15, SC-M2-16, SC-M3-13); `cargo test -p openstation-app --test e2e_scenarios sc_m3_1` (SC-M3-10 to SC-M3-13) and `sc_m2_15`, `sc_m2_16`; `cargo test -p station-model --lib step::tests` (the spline faces); `cargo test -p kine --test motion_limits -- --nocapture` (the property test with its report lines; `PROPTEST_CASES=8000` with `--release` for a soak); `cargo test -p kine collide` and `cargo test -p station-model bvh`; `cargo test -p controller-comms` (the mock and the client over loopback); `cargo test -p ai-core --test oauth_flows device` and `cargo test -p ai-core --test oauth_flows mock_signed_token_verifies`, `cargo test -p ai-core rsa`; `cargo test -p codec`; `cargo test -p rapid-core --test fuzz_smoke -- --nocapture` and `cargo run --release -p rapid-core --example rapid_fuzz -- --secs 60 --jobs 2`. On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Ready and not yet started (`plan_tool.py ready`, less the packages running now): ENG-2c, M2-a4, M2-a7, M2-a8, M7-a1, M7-a4. Running now: M3-c6, M4-a1, LIC-3, LIC-1, M1-a3, M6-a3, M6-b2, M2-c5, M2-c7, REL-a3a, M3-b2, M8-3b-2, M8-2a2, M2-b1. M3-c10 (the planner fix) follows M3-c6.
  - Open for the user (nothing waits for them): the two NIST STEP files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), and when the repository becomes public (CI allowance).

### Session 2026-12-23 (c) — round 2 of the completion plan: 16 packages

Request: build the second round of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built separately, checked and fixed; its one commit is on `main`. What each decided and assumed, and the lead's decisions at integration (lead notes L18 to L21): decisions.md, "Round 2 of the completion plan — 2026-12-23 (c)", ADR-014 and ADR-015.

- **Done:**
  - **M1, RAPID toolchain:**
    - M1-a6: scenario SC-M1-01 (`sc_m1_01_builtin_arguments_are_checked_against_the_manual`): in a station `rapid.write` refuses a module whose `MoveL` puts `\ID` before its target, naming the rule and "syntax p. 466", and keeps the code and the undo history; in the sample backup the text is kept and `program.check` reports exactly one error until the line is corrected. Shown able to fail by discarding the checker's result in `check_call`. Its full app run also settles M1-a4's [UNVERIFIED] "the app with this checker".
    - M1-a5: `parse_budget` (median of 30 parses of the generated 5,000-line module against 100 ms), `bench_gate` (the 20 % gate on the lower bound of criterion's 95 % interval, exit 2 on anything it cannot judge), the CI job `bench` (base and head on one runner; actions as lead note L21 sets them), `scripts/coverage.ps1`. 14 new example tests.
    - M1-a2a: the dev-only crate `fuzzkit` (ADR-014): SplitMix64, mutators, ddmin, guarded runs, the worker-process pool, crash files, the common CLI; 36 unit tests and 8 pool tests against the real `fuzzkit-selftest` worker.
  - **M2, 3D station:**
    - M2-a3: the M2 vocabulary in `automation-api` (display ops and probes, snap mode, place on a ray); `snap.mode` and `target.snap` (station and backup); the window's snap controls through `snap.mode`; `AppAutomation::trial_copy`; scenario SC-M2-13. 17 new tests.
    - M2-a6: scenario SC-M2-14 with hand-written STL, OBJ and glTF samples; the `import` error names the file; `i18n::fill`.
    - M2-d3: every catalog robot in New station, `.ostation` (version 5 for robots other than the IRB 4600-40/2.55, the version-4 line fixed), backups by their robot line, the Controller tab, `robot.models`, `station.new robot=`; scenario SC-M2-21. The IRB 4600-40/2.55 now draws the generated shells. 16 new tests.
  - **M3, kinematics and motion:**
    - M3-c3: AccSet, `\V`, `\T`, `\Z` and ConfJ `\Off` in the virtual controller; VelSet, PathAccLim, SingArea `\Wrist` / `\LockAxis4`, AccSet's ramps and ConfL recorded with a note (plan decision D24, L3); settings reset at run start; corpus files 04, 19 and 38 run past their settings. 29 new tests; three mutation sets fail them.
    - M3-c4: singularity distances (wrist, shoulder, elbow) in `kine::ik`, per-segment minima in `PathPlan::closest`, `RunReport::closest` and one run-log note per kind for MoveL and MoveC; the old one-time wrist note removed. 14 new tests.
  - **M4, virtual controller:** M4-c1: the zero-dependency crate `controller-api` with `RobotController` and its vocabulary (ADR-015); three contract tests.
  - **M5, visual programming:** M5-b1: `rapid_core::target::palette`, the palette's metadata on M1-a4's one signature table (29 instructions, six statement rows, forms read and written back), after a generator review that reproduced the committed table byte for byte. 18 new tests (one in `lower::tests`).
  - **M8, the assistant (libraries and the assistant session):**
    - M8-2a0: declined turns run nothing and leave no trace (every provider), the request goes back to the input box, a declined summary keeps the history; Anthropic server-side fallback turns kept as Anthropic says to send them back, the beta with every history that holds one, ten models take `fallbacks`. 19 new tests.
    - M8-2a1: parallel tool calls tested on all four wire formats from fixtures built from the documented shapes; the Chat Completions decoder no longer merges calls without `index`, reads `function.index`, and does not double a repeated name. 10 new tests.
    - M8-3a1: `ai_core::oauth` core (random from the OS, PKCE, base64url, the one request constructor, token parsing, claim checks), form posts, query parsing and `fetch`; `redacted()` hides sign-in secrets in addresses and form bodies. 30 new tests.
    - M8-3a2: the browser sign-in (loopback listener, browser opener, discovery, the flow) and the mock authorization server with `PlainHttp` and `MockBrowser`; `OAuthError::Local`. 22 new unit tests and 17 flow tests.
    - M8-5b3b: `mcp::HttpConn` over Streamable HTTP for 2026-07-28 and 2025 servers (headers, sessions, event streams, resumption, cancel, `x-mcp-header`, progress). 18 new tests.
  - **Release:** REL-c1: the workspace (then 12 crates, every target) clippy-clean with warnings denied for `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` from Windows, no code change needed (an early run).
  - **The lead's changes at integration:** the `bench` job uses `actions/checkout@v7` and `actions/cache@v6` (L21; since run 5 the downloads-only cache of L22); L18 (ID-token audiences), L19 (statement-row pages) and L20 (the test-only edge `virtual-controller` → `rapid-core`) decided. Before this round, two tests that failed in the first CI run on Linux and macOS were corrected (a Windows path split with `Path::file_name`; an IK angle measured with an arc cosine); the lesson is in testing.md.
  - **CI** (the repository's first runs happened on 2026-12-23; the numbers are the run ids GitHub shows):
    - Run 3 (51475565364, commit 8fcb641, before this round's packages) was the first green on all three systems. `build-test-lint`: 1 221 tests passed on `windows-latest`, 1 217 on `ubuntu-latest`, 1 217 on `macos-latest`, 0 failed. `app-smoke` printed "smoke: window opened and closed cleanly" on all three (Linux under a virtual X display with Mesa's software Vulkan driver). **Both open M0 boxes are ticked on it: M0 is complete.**
    - Run 4 (51480583233, commit b011917: this round's packages and the three integrated right after it): 1 505 passed on Windows, 1 500 on macOS, 0 failed. On Linux every step up to and including the tests succeeded; then the job failed while the build folder was packed for the cache ("No space left on device"), its log was lost, and the smoke jobs that depended on it did not start. The first run of the `bench` job: `parse_budget: lines=5023 median=19.22ms min=18.67ms max=26.47ms budget=100ms` and `bench_gate: parse/module_5023_lines mean=+1.01% lower_bound=-0.99% confidence=95% limit=+20% result=ok`. **The M1 benchmark box is ticked on it.**
    - The lead's fix (lead note L22; decisions.md, "CI on three systems …"): only cargo's downloads are cached, jobs build with `CARGO_INCREMENTAL=0` and line-table debug information, and the app smoke run is the last steps of the `check` job.
    - Run 5 (51483455368, commit 3416011, the first with that shape): green. 1 505 passed on Windows, 1 500 on Linux, 1 500 on macOS, 0 failed, and "smoke: window opened and closed cleanly" on each. `bench_gate: parse/module_5023_lines mean=+0.27% lower_bound=-0.27% confidence=95% limit=+20% result=ok`; `parse_budget: lines=5023 median=14.73ms min=14.15ms max=16.68ms budget=100ms`. The jobs took 11, 13 and 7 minutes (Linux, Windows, macOS); in run 4 the Windows job took 18.
    - So this round's Linux and macOS code (the browser opener, the `/dev/urandom` path, `fuzzkit`'s worker pool with its 8 pool tests) compiles and passes its tests on those systems in CI. The lead also ran REL-c1's two cross-target clippy lines again on commit b011917: both exit 0.
  - **Boxes ticked:** M2 "E2E via the M0 test hook: load a sample station, toggle each display mode, create three targets on a mesh using three different snap modes, assert their exact poses." (`sc_m2_13_display_modes_toggle_and_three_snaps_give_exact_poses`, `crates/openstation-app/tests/e2e_scenarios.rs`). By the lead, on CI evidence (see **CI** above): M0 "`cargo build && cargo test` green on all three OSes in CI" and M0 "Blank application window opens on all three OSes" (run 3); M1 "`criterion` benchmark: parse a 5,000-line module in under 100 ms on CI hardware" (run 4's `bench` job).
  - **Boxes advanced, still open:** M2 "Every display mode toggles live" (through the hook; the window's frame waits for M2-a5); M8 Chat (M8-2a0, one of the three fallback packages); M8 Wire formats (parallel tool calls done by M8-2a1; rate limits wait for M8-2a2); M8 Flows (the PKCE half of "SigV4 and PKCE" by M8-3a1; the browser part of "tested against a mock authorization server" by M8-3a2); M1 benchmark (waits for a quoted CI `bench` run); M1 fuzz (the engine; M1-a2b and M1-a3 close it).
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`.
- **Stubbed (honest):**
  - M3-c3: VelSet, PathAccLim, SingArea `\Wrist` / `\LockAxis4`, AccSet's two ramp values and ConfL are recorded and do not change the run (plan decision; the log and the guide say so). E2E pending M3-c7 (SC-M3-12): until that scenario is green the feature is not done end to end. None of the three corpus files runs to its end, for reasons outside the package: `04-motion-basic` stops at its `MoveC` (the circle point is the start point), `19-pick-place-cell` at a jointtarget the module does not declare, `38-whole-cell-demo` at `ISignalDI` (not built yet). A move with speed data of almost zero is still planned and sampled in full before the time limit is looked at (only `\T` got the early check).
  - M3-c4: the app side (Closest approaches in both Run tabs, `motion.singularities`, SC-M3-13) is M3-c8's: reporting in the app pending M3-c8.
  - M2-d3: the headless test of the New station window waits for `ui::testkit` (not landed); the window is checked by screenshot. The window's Jog "Home" button still sets all axes to 0 (equal to `home_deg` for every catalog robot).
  - M8-2a0: the client-side fallback chain and the hand-over after a refusal (M8-2a4a, M8-2a4b); per-attempt usage (M8-2a2).
  - M8-3a1, M8-3a2: only the browser sign-in exists. Device code (M8-3a3); store, refresh, revoke, `Auth::OAuth` (M8-3a4); the ChatGPT, OpenRouter and Entra rules and presets (M8-3a5; `sign_in_browser` refuses ChatGPT and OpenRouter until then); the RS256 check (M8-3a6); the app, commands and window (M8-3a7). `check_claims` still accepts other audiences beside the client id until M8-3a5 builds L18.
  - M8-5b3b: `ai_core::http::Transport` drops the status and headers of an answer whose read was stopped, so a 2025 `Mcp-Session-Id` sent with an event-stream answer to `initialize` is lost (the connection says so; fixing the transport is M8-5b4a's). Listening for 2026-07-28 change notifications is deferred.
  - M4-c1: nothing implements the trait yet (M4-c5, M6-a3).
  - M5-b1: its consumers (`instr.list`, `instr.describe`, `steps.*`, the palette window) are M5-b2a and M5-b2b.
  - M1-a2a: nothing uses `fuzzkit` yet (M1-a2b is the first); the truncation and hostile-number generators are REL-a3's.
  - M1-a5: the mitigations for a gate that flakes on shared runners are not built (REL-b3 if needed).
  - M1-a6, found and not fixed: in a backup, `rapid.write` answers "module … written (… lines) and built" even when the module does not build.
  - REL-c1: an early run only; the launcher command `xcheck` and the doctor row `cross targets` are REL-c5's.
  - Libraries with no caller in the app yet: `controller-api`, `fuzzkit`, `ai_core::oauth`, `mcp::HttpConn`, `rapid_core::target::palette`.
- **[UNVERIFIED]:**
  - Linux and macOS for this round's packages: as the CI results above say, and no more: the tests ran on GitHub's runners; nothing was run on a real Linux or macOS desktop.
  - M3-c3: every assumption above against a controller (M6 traces); the early `\T` check was not tested by taking it out (that run would sample a move of 1e9 s).
  - M3-c4: the distances and limits against a controller (A-M3-6; ABB's singular-area definitions are not on file); speed: one distance per output sample, the virtual-controller unit suite took 0.39 to 0.44 s against 0.37 s before (debug), not measured further; the `elbow_singular` test on other platforms is reasoned, not run there.
  - M2-a3: pointer clicks on the snap bar, the ribbon's snap buttons and the Geometry tab's Snap list (they call one helper; no pointer clicked them); that the window's frame follows a display change (M2-a5's `display_mode_change_reaches_the_frame`).
  - M2-a6: the window's own import (File ▸ Import, drag-drop) is not driven by the scenario; it shares the reader, the naming and the error text.
  - M2-d3: A41 (how a real backup names an IRB 1200 or another IRB 4600 variant); A14, A16, A17 and A25 for every catalog robot; the IRB 4600-40/2.55's new look: picking and hover tests pass (in the package's own run), the `--demo-menu` screenshots were not taken again.
  - M8-2a0: a real refusal and a real server-side handover (the feature is in beta); A14; the panel moving the declined words into the input box (session side and text helper tested, the window not driven).
  - M8-2a1: live multi-call streams from OpenAI Responses, a Chat Completions server and Gemini (brief A3 to A5).
  - M8-3a1: the `/dev/urandom` path of `random::fill` was not compiled or run by the package; no real provider contacted.
  - M8-3a2: the browser actually opening through `ShellExecuteW`, `open` or `xdg-open` (never run; tests use `MockBrowser`; to be checked by hand with M8-3a7's Sign in button); the `cfg(not(windows))` code of `browser.rs` was not compiled by the package; the branch for a computer without IPv6 (one listener on `127.0.0.1`) was not run; no real sign-in server.
  - M8-5b3b: a real Streamable HTTP server and the real transport (WinHTTP behind a `Poster`, M8-5b4a); real third-party MCP servers (A-S5-6), including the probe rule A-S5-8; how a real deprecated HTTP+SSE server answers a POST.
  - M4-c1: S8 (1-based RWS positions) until M6-b fixtures from a real controller.
  - M5-b1: the `'='` spelling of the Wait* time-out arguments; the generator review ran locally only (the manual is not in the repository). Its help text for VelSet and SingArea `\Wrist` states the behaviour of lead note L3, which M3-c3 built in this same round; the two have not been checked against each other.
  - M1-a5: whether the lower-bound gate stays quiet on shared runners over time (two CI runs so far, both `result=ok`; a busy PC already gave a false `REGRESSION`); coverage of kine, virtual-controller and backup not measured.
  - M1-a6: the window itself (Code tab Check, Code ▸ To station) was not opened; the scenario drives the engine commands the window runs.
  - REL-c1: the run predates this round's later packages and the `cfg(not(windows))` code of REL-c2..c5, so neither is cross-checked by it (the closing run comes after REL-c5); linking, running and testing on Linux and macOS cannot be done from the development PC; Intel macOS (`x86_64-apple-darwin`) was not checked.
  - Carried from wave 1 and still open: real-controller shapes (R1, R3, R4, R13, R19); A-M3-1, A-M3-2, A-M3-3 and A-M3-13 against controller traces; A-sig and A-sig-modes; `StdioConn::from_child` with a real process.
- **Figures the packages measured** (in their own runs, not at integration):
  - M1-a5: `parse_budget: lines=5023 median=22.00ms min=21.08ms max=27.59ms budget=100ms` (release, development PC); gate on unchanged code `mean=-0.07% lower_bound=-4.77% … result=ok`, with the benchmark made to parse twice `mean=+98.81% lower_bound=+89.28% … result=REGRESSION` (exit 1, while criterion itself exited 0); `coverage: crate=rapid-core lines=8221/8579 95.83% minimum=85% files=12`.
  - M3-c3, a fine `MoveL` of 500 mm: `\T:=5` takes between 5.0 s and 5.03 s; `\V:=300` takes 500/300 + 300/15 000 s within 5 ms and holds 300 mm/s within 1 % in the middle half; `AccSet 50` doubles the ramp time within 2 %.
  - REL-c1: each cross-target clippy run took 2 to 3 minutes in an empty build folder (`Finished … in 2m 51s` for Linux, `2m 00s` for macOS).
- **How to run what exists:**
  - The integration checks on `main` after this round (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace --no-fail-fast`: 1 387 passed, 0 failed, 55 suites. With M2-c3, M6-b1 and M6-a2, integrated right after this round and described in the next entry: 1 505 passed, 0 failed, 56 suites. Launcher, on that later commit: `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
  - To try (run by the packages, not at integration): `openstation-app --exec "robot.models; station.new name=PickCell robot=irb1200-7-0.7 table=true; robot.models"` lists the six robots, makes the station, and marks the IRB 1200-7/0.7 `current`; `openstation-app --exec "station.new name=Demo; shape kind=box size=300,200,10 at=1450,-100,720; robot.joints deg=-90,0,0,0,0,0; snap.mode mode=edge; target.snap at=1550,-40,730 name=pEdge; target.snap at=1700,50,730 mode=face name=pFace"` places `pEdge` at [1600.00, -100.00, 730.00] and `pFace` at [1600.00, 0.00, 730.00] on Box_1; `cargo test -p openstation-app --test e2e_scenarios sc_m1_01` (and `sc_m2_13`, `sc_m2_14`, `sc_m2_21`); `cargo test -p openstation-app --test assistant_chat` (the scripted refusal, handover and parallel-call flows); `cargo test -p ai-core --test oauth_flows` (the whole browser sign-in against the mock server); `cargo test -p ai-core --test parallel_calls`; `cargo test -p mcp`; `cargo test -p controller-api`; `cargo test -p fuzzkit`; `cargo test -p rapid-core --lib -- palette move_params_agree`; `cargo run --release -p rapid-core --example parse_budget`. On the development PC each takes `--target x86_64-pc-windows-msvc`.
- **Next:**
  - Integrated right after this round, described in the next entry: M2-c3 (STEP B-spline faces), M6-b1 and M6-a2 (the mock RWS controller and the typed RWS 6 client). Built and waiting for integration: M8-3a3, M8-3a6, M1-a2b.
  - Ready and not yet started (`plan_tool.py ready`, less the packages running now): M2-a4, M2-a8, M2-b1, M7-a1, M7-a4, M8-2a2, M8-3b-2 (all build the app; two app builds fit this PC at a time). Running now: M3-c6, M4-a1, M3-a3, M3-b1a, M3-b1b, M2-a5, M3-c7, M3-c8, LIC-3, LIC-1, M6-a3, M6-b2, M2-c5, M2-c7, REL-a3a.
  - The CI `bench` gate has run twice without a false failure (runs 4 and 5); keep watching it (REL-b3 holds the mitigations if it flakes).
  - Open for the user (nothing waits for them): whether two small NIST STEP files may go into the repository (M2-c7 reads them from a git-ignored folder until then); whether the IRB 1200 specification, fetched from ABB's public library, may be treated like the manuals on file, and whether an IRB 1200 cell uses an IRC5 Compact (M2-d1); when the repository becomes public (while it is private, CI draws on a monthly allowance, so pushes are batched).
  - Settled since wave 1: the quiet side of the reorientation zone (kept as built: the user's decision 6 in decisions.md, "User decisions on the plan") and the hairpin speed budget of M3-c1 (lead note L15: the planning-time target is read per sample).

### Session 2026-12-23 (b) — wave 1 of the completion plan: 16 packages

Request: build the first wave of packages from [plan/packages.tsv](plan/packages.tsv). Each package was built in its own checkout, reviewed by a second agent and fixed; its one commit is on `main` (16 commits after `499353d`). What each decided and assumed: decisions.md, "Wave 1 of the completion plan — 2026-12-23".

- **Done:**
  - **Engine (ENG-1):** every engine command declares its kind (`api::CmdKind`: Read, Edit, Setting, File, Controller); `agent::always_asks`, `is_reading` and `tried_on_copy` follow from it instead of lists of names. Nothing a user or an AI client sees changes. Five new tests, each shown to fail with a wrong kind.
  - **M1, RAPID toolchain:**
    - M1-a1: the public span stripper `rapid_core::ast::normalize`; the caret line of `Diagnostic::render` fixed for tabs and wide characters; every diagnostic of every stage checked for its span and caret over the whole corpus; the invalid files' diagnostics pinned in `tests/golden/invalid-diagnostics.txt`; `whole_corpus_round_trips` over valid and invalid files (its reading waits for the user's OK); the `\Continue` message made independent of formatting (it broke the round trip on corpus file 108).
    - M1-a4: builtin argument checks for RobotWare 6 up to 6.16.04, from the instructions manual's Syntax blocks: one generated table of 500 signatures (88 blocks skipped, each with a reason), the generator and a script that runs the manual's own examples, corpus files 109 to 116, and `valid_corpus_passes_rw6_builtin_signatures`.
  - **M2, 3D station:**
    - M2-a1: Vertex and Edge-midpoint snaps take the outlined face, not the triangle under the pointer (`AppState::snap_hit`; four tests).
    - M2-a2: display modes through the engine: one render plan, `display.set|global|list|show-only`, `object.hide|show` as undo steps, all six choices in the ribbon and a new View menu, every selected part, `id:<n>` in `objects=`, display changes on the AI change cards. 33 new tests.
    - M2-c1: STEP complex-instance accessors and the NURBS core (knots, basis functions, rational evaluation, closure and poles, nearest point). 18 new tests.
    - M2-c2: STEP edges on B-spline curves, polylines, intersection and bounded surface curves; the round-edge note; the `HoleStyle::SplineRims` sample. Six new tests.
    - M2-d1: the robot catalog in `station_model::robots` (six robots, every number with its page), `RobotModel::from_description`, inverse kinematics on axes whose range goes beyond ±180°.
    - M2-d2: approximate link shells generated from the description, as convex pieces and merged per link. 11 new tests.
  - **M3, kinematics and motion:**
    - M3-a1: the acceptance proptest `crates/kine/tests/ik_conf.rs` (ten tests, 4096 cases per property, every catalogue robot, a tool, a far seed).
    - M3-c1: planner limits: samples on the real line, arc or corner curve; local speed caps (axis speeds on a check grid, curvature, change of the reorientation rate); one acceleration budget shared with the turn; `Segment::accel_scale`; the per-move "held back by joint speed" note; a zone on a straight reversal planned as a stop (A-M3-13).
    - M3-c2: reorientation zones (`pzone_ori`, `zone_ori` decoded and validated), a smooth turn of the tool inside them, the "almost no movement" rule, and the angular-acceleration budget as a sum (A-M3-2 corrected).
  - **M6, controller communication (library only):**
    - M6-a1a: in `controller-comms`, private hashes and base64, form and path spelling, the XHTML reader, `RwsError` with the messages a user will see, and the return-code table.
    - M6-a1b: HTTP/1.1 over a kept connection (`TcpTransport`), digest sign-in (and Basic over HTTPS only), cookies, `Session`, and every socket opened in `net.rs` behind a `Gate`.
  - **M8, assistant groundwork (library only):**
    - M8-3b-1: `ai-core` crate-private hashes, CRC-32 and base64; public `timefmt`; `http::form_urlencode`. 18 new tests.
    - M8-5b3a: `mcp::client` over stdio: which spec generation a server speaks, the 2025 handshake, tools, input-required rounds, cancel on time-out or Stop, a writer thread. 30 new tests.
  - **Boxes ticked:** M1 "Entire corpus passes; every diagnostic carries a span and caret snippet."; M3 "Proptest: … honoring the requested configuration." The M1 round-trip box stays open: met under a stated reading, pending the user's OK.
  - Every package showed that its new tests can fail, by breaking the code on purpose and running them. Each package's full notes (test lists, those mutations, its own test output) stay in git history: `git show <package commit>:docs/plan/notes/<id>.md`.
- **Stubbed (honest):**
  - M3-c1: the speed budget on a hairpin zig-zag is 2.55 times the old planning time in release, over the "at most 2 times" target. It needs a decision (table below).
  - M3-c1: the whole path is still slowed in two cases the 0.5 mm grid cannot follow: a pass closer than about 0.1° to the wrist singularity, and a line that jumps to another configuration (seed 71). The run log now shows it on every move; refusing the jump or refining the grid is a behaviour decision for a later package.
  - M2-c1 / M2-c2: faces on B-spline surfaces are still skipped and listed (M2-c3). Open for M2-c3: the vertex-on-curve tolerance, and a closed edge on a curve whose ends miss each other is drawn from the curve's start, not from its vertex (left open on purpose).
  - M2-a2: Delete still names parts by plain name (two parts of one name are both deleted); the AI change snapshot's pose maps are still keyed by name alone.
  - M2-d1 / M2-d2: nothing in the window yet; the app draws its hand-made IRB 4600 shells until M2-d3.
  - M6, M8-3b-1, M8-5b3a: libraries with no caller in the app yet; nothing reaches a controller, a sign-in or an outside MCP server.
  - M3-a1: the follow-up for singular postures (accept either value of a `cfx` bit the posture leaves undefined) is open and unowned.
  - E2E still owed: SC-M2-13 (M2-a3), SC-M3-10 and SC-M3-11 (M3-c7), SC-M1-01 (M1-a6), SC-M2-21 (M2-d3), SC-M8-08 (M8-5b4a, M8-5b4b).
  - Known, from before this wave: `cargo doc -p station-model` prints two warnings (`curves.rs` l. 52, `scene.rs` l. 172).
- **[UNVERIFIED]:**
  - The push and the CI run on Windows, Linux and macOS: pending the first push. macOS and Linux have never compiled this code. No package ran the cross-target clippy of D9.
  - Real controllers: that RWS shapes hold on RobotWare 6.10 (R1), the form and path spelling (R13), the digest challenge (R3), the cookie alone keeping the session (R4), a 503 inside a session (R19), the bytes of a password outside ASCII; Basic sign-in on OmniCore (M6-a4).
  - A-M3-1, A-M3-2, A-M3-3 and A-M3-13 against controller traces; A17 on a controller; A14, A16, A17 and A25 for every catalog robot; A41.
  - A-sig and A-sig-modes: supported by the run on the private programs below, not retired (no controller asked).
  - M2-a2's window controls clicked by a pointer (ribbon list, View menu, the Properties mode list, Visible box and colour picker, the Browser's box, right-click Display and Show only, the multi-selection's buttons): only the opacity drag, `--demo-menu hide`, the local API and `--exec` were run, by the package (screenshots not committed). That `build_frame` follows a display change is shown by screenshots only (M2-a5 writes the test).
  - The generated robot shapes have not been looked at in 3D (M2-d3 is the first look).
  - `StdioConn::from_child` with a real process; real third-party MCP servers.
  - M3-c2's random-path tables were measured before its last fix for arcs and not run again.
  - The user guide's wording for the builtin argument checks is to be confirmed against the window with M1-a6 (SC-M1-01).
  - The M3-c1 commit message quotes "near-singular chain at v200: 29.252 s -> 7.283 s" and "96 fixed-seed blended paths: 81 / 89 / 23". They came from a first harness whose generator was not kept and cannot be reproduced; the reproducible record is the one below.
- **Measurement records** (measured by the packages in their own lanes, not at integration; kept here as the notes asked):
  - **Random blended paths (M3-c1, M3-c2).** Generator, one case per seed:
    - SplitMix64 with the seed as its state: `state += 0x9E3779B97F4A7C15; z = state; z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9; z = (z ^ (z >> 27)) * 0x94D049BB133111EB; next = z ^ (z >> 31)` (wrapping). `unit = (next >> 11) / 2^53`, `range(lo, hi) = lo + (hi - lo) * unit`, `pick(n) = next mod n`.
    - A pose takes six draws in this order: x in [900, 1700], y in [-600, 600], z in [700, 1500] mm, a tilt direction in [0, 2 pi), a tilt in [0, 30°], a spin in [-90°, 90°]; orientation = Ry(pi) * R((cos dir, sin dir, 0), tilt) * Rz(spin).
    - A case: `2 + pick(4)` segments; the start pose; then per segment, in this order: the end pose; the speed `pick(12)` of 50, 100, 150, 200, 300, 400, 500, 600, 800, 1000, 1500, 2000 mm/s (500°/s); the zone `pick(7)` of fine, 1, 5, 10, 20, 50, 100 mm (the last segment is always fine); an arc when `pick(4) == 0`, and then two more draws: an offset in [30, 150] mm and an angle in [0, 2 pi). The circle point is the chord midpoint plus `offset * (cos(angle) * u + sin(angle) * w)` with `c` the chord direction, `u = normalize(c x X)` (`c x Y` when `|c.x| >= 0.9`) and `w = c x u`; its orientation is halfway between the two ends.
    - Tool (0, 0, 200) mm, 4 ms samples, default planner options, start joints = the solution nearest `[0, 0.3, -0.2, 0, 0.6, 0]` for the first pose. Assertions as numbered in the brief (m3-tests-motion.md, section 3), on FK of the samples; the active segment of a sample pair comes from `seg_end_times`, and a pair that straddles an apex is checked against the larger of the two programmed speeds. A scratch harness, not committed; M3-a3 writes the committed test.
  - **M3-c1, seeds 1 to 96, before (`499353d`) and after** (all 96 planned on both):

    | Assertion | Before: failing seeds | After: failing seeds |
    |---|---|---|
    | 1. TCP speed <= 1.01 x programmed | 77 (worst 1.208 x): 2-3, 5-8, 11-12, 14-19, 21-27, 29-31, 34-42, 44-50, 52-59, 62-63, 65-66, 68-70, 72-80, 82, 84, 86-96 | none (worst 1.000 x) |
    | 2. Reorientation speed <= 1.01 x programmed | none (worst 0.839 x) | none (worst 0.772 x) |
    | 3. Axis speed <= limit | none (worst 1.000 x) | none (worst 1.000 x) |
    | 5. TCP acceleration <= 1.10 x planning | 90 (worst 30.4 x): all but 4, 59, 60, 71, 76, 81 | none (worst 1.000 x) |
    | 5. TCP acceleration <= 49 m/s² | 34 (worst 9.31 x): 1, 8, 17, 21, 23, 25, 28, 30, 32-33, 36, 41-42, 46-47, 50-51, 53, 61, 67-69, 72-74, 77, 83, 87-89, 91-94 | none (worst 0.306 x) |
    | 6. Angular acceleration <= 1.15 x planning | 93 (worst 61.9 x): all but 55, 59, 71 | 77 (worst 4.89 x): 2-8, 10-19, 21-27, 29-32, 34-35, 38-48, 50-54, 56-58, 60, 62, 64-65, 68-70, 72-77, 79-82, 85-93, 95-96 |
    | 7. Endpoints | 5: 16, 71, 72, 85, 87 | 6: 16, 71, 72, 85, 87, 92 |
    | (whole-path stretch <= 1.001) | 8 (worst 240.07): 4, 10, 13, 43, 60, 64, 71, 81 | 1 (240.00): 71 |

    For M3-a3: assertion 6 needed M3-c2 (below). Assertion 7 fails on both versions, always the same way: a fly-by point came within 0.2 of its zone radius; M3-a3 settles whether the strategy or the bound changes. Seed 71 is the jump to another configuration; it passes assertion 3 only because the whole path is slowed 240 times.
  - **M3-c1, single cases** (IRB 4600-40/2.55, 4 ms samples, accelerations read from three consecutive samples):

    | Case | Before | After |
    |---|---|---|
    | Fine MoveL from rest, v1000 | 1.468 x planning acceleration | 1.000 x |
    | 90° z10 corner at v2000 | 16.36 x (245 404 mm/s²) | 1.000 x |
    | v1000 into v100 through z50: speed after the apex | 105.5 mm/s | 100.0 mm/s |
    | z50 corner between two v200 moves: peak speed | 210.95 mm/s | 200.00 mm/s |
    | The SC-M3-10 chain at v1000 | 14.948 s, stretch 10.256, A at 97.5 mm/s | 2.064 s, stretch 1.000, A at 1000.0 mm/s |
    | Out, back and out on one 100 mm line, z100 at both turns, tool turned 0.35 rad between the ends | whole-path stretch 13.9 | stretch 1.000, three full moves |

    The SC-M3-10 chain: posture `[-0.5, 0, -0.2, 2.6, 0.5°, 0.2]` rad, B 200 mm along world x through it, A and C 600 mm along world +y, one tool orientation, z10. Its virtual-controller log reads `MoveL pA: 0.663 s (t=2.063 s), fly-by`, `MoveL pB: 0.738 s (t=2.800 s), fly-by, held back by joint speed +0.48 s`, `MoveL pC: 0.663 s (t=3.463 s)`.
  - **M3-c1, the whole path still slowed:** of 14 148 near-singular plans (the 4 716 chains of the recipe scan, each at v1000, v1500 and v2000), the 12 213 that stay 0.1° or more from the singularity have a stretch of at most 1.0059 in 12 168 cases and more than 1.1 in 45 (worst 262; the six looked at all jump to another configuration where axis 4 reaches the end of its range); of the 1 935 that pass closer than 0.1°, 597 are stretched by more than 1.01 (worst 252).
  - **M3-c1, speed budget** (`plan_path`, release, best of 40 runs, two runs agreeing within 3 %; debug in brackets, best of 5; tool0, flange along world +x, 4 ms samples):

    | Case | Before | After | Ratio (release) |
    |---|---|---|---|
    | Hairpin zig-zag: 200 segments of 40.3 mm (x 1300, y from -500 in 5 mm steps, z 1300 / 1340), z10, v500 | 9.50 ms, 2348 samples [41.7 ms] | 24.2 ms, 4620 samples [108.8 ms] | 2.55 (per sample 5.25 against 4.05 µs: 1.30) |
    | Square wave: 200 segments, 100 mm up or down then 10 mm sideways, z10, v500 | 20.3 ms, 5280 samples [90.1 ms] | 34.9 ms, 6411 samples [153.6 ms] | 1.72 |
    | 1000 mm line, v1000 | 1.08 ms [4.60 ms] | 1.82 ms [7.88 ms] | 1.69 |
    | 1000 mm line, v100 | 8.36 ms [35.6 ms] | 9.16 ms [39.8 ms] | 1.10 |
    | Virtual-controller test suite | 0.05 s (41 tests) | 0.05 s (43 tests) | 1.0 |

    Where the hairpin's 25 ms go (release, one run with timers): curve and grid 1.0 ms, reorientation rates 0.95 ms, joint checks 4.7 ms (1200 solves), caps and the two passes 1.0 ms, samples 16.9 ms (4620 solves), the rest 0.4 ms. The path lasts 18.5 s where it lasted 9.4 s, because each hairpin now nearly stops. A check spacing of 16 mm in place of 8 mm saved about 3 % at most, so it stays at 8 mm. With it, 200 seeded fast paths (the generator above with speeds 2000, 3000, 5000 and 7000 mm/s, seeds 1 to 200) keep the leftover stretch within 1.001 and the busiest axis at 0.999999 of its limit, seed 71 aside.
  - **M3-c2, the same generator** (release; "Before" is M3-c1):

    | 96 paths, seeds 1 to 96 | Before | After, zones as position zones | After, full zone rows |
    |---|---|---|---|
    | 6. Angular acceleration <= 1.15 x planning | 77 fail, worst 4.892 x | none, worst 1.000 x | none, worst 1.000 x |
    | 1. TCP speed <= 1.01 x programmed | none, worst 1.000 x | none, worst 1.000 x | none, worst 1.000 x |
    | 2. Reorientation speed <= 1.01 x programmed | none, worst 0.772 x | none, worst 0.771 x | none, worst 0.771 x |
    | 3. Axis speed <= limit | none, worst 1.000 x | none, worst 1.000 x | none, worst 1.000 x |
    | 5. TCP acceleration <= 1.10 x planning | none, worst 1.000 x | none, worst 1.000 x | none, worst 1.000 x |
    | 5. TCP acceleration <= 49 m/s² | none, worst 0.306 x | none, worst 0.306 x | none, worst 0.306 x |
    | Whole-path stretch <= 1.001 | seed 71 (240.0) | seed 71 (240.0) | seed 71 (240.0) |
    | Total path time | 5 462.7 s | 5 456.0 s | 5 456.5 s |
    | Planning time for the 96 paths (two runs) | 1.13 to 1.15 s | 1.19 to 1.21 s | 1.17 to 1.22 s |

    | 1000 paths, seeds 1 to 1000 | Before | After, full zone rows |
    |---|---|---|
    | Planned | 998 (seeds 377 and 674: no in-limit configuration) | 998 (the same two) |
    | 6. Angular acceleration <= 1.15 x planning | 721 fail, worst 5.985 x | none, worst 1.000 x |
    | 1, 2, 3, 5 | none fail | none fail |
    | Whole-path stretch <= 1.001 | seeds 71, 256, 269 | seeds 71, 256, 269 |
    | Total path time | 22 120.9 s | 21 834.9 s |
    | Planning time (one run each) | 10.7 s | 10.8 s (11.8 s in the run with zones as position zones) |

    The "before" column reproduces M3-c1's 77 failing seeds (worst 4.89) and seed 71, so the generator is the same. With the blend alone and the angular budget still a circle, assertion 6 failed on 46 (position zones) and 42 (full rows) of the 96 paths, worst 1.39 and 1.40 times; that led to the summed budget. Both tables were measured before the fix that counts the angle of an arc as the turn the tool performs, and were not run again: every MoveL is unchanged by it, and it can only make a MoveC's `zone_ori` share the same or smaller.
  - **Other figures the packages measured:**
    - M1-a1 (`--nocapture`, before M1-a4): `round-trip: complete 88, recovered 13, lex-error 6 (files x targets)`; `round-trip: 100 files, 94 lex clean, 6 with a lexical error`; `diagnostics: 71 checked over 107 files x targets (53 of them invalid files)`. After M1-a4's eight files: `round-trip: complete 96, recovered 13, lex-error 6 (files x targets)`; `round-trip: 108 files, 102 lex clean, 6 with a lexical error`; `builtin signatures: 96 checked, 0 without a module (files x targets)`.
    - M1-a4 generator: `blocks: 588 rows: 500 skipped: 88 (data-type blocks left out: 8; Syntax headings outside a catalog section: 3)`, byte-identical on a second run; the manual's 1,205 example statements gave 1,104 files with `0 error(s)` and one "syntax p." diagnostic (`SetupCyclicBool m1, 5;`, which the manual calls wrong).
    - M3-a1 soak (`PROPTEST_CASES=100000`, debug): `test result: ok. 10 passed; 0 failed; … finished in 59.10s`. M2-d1's two IK round-trip proptests at 200 000 cases each: `test result: ok. 2 passed; 0 failed; … finished in 9.48s`.
    - M2-c1, debug build: 8 000 inversions of points 1e-6 mm off a bicubic patch took 0.235 s, against 2.75 s with the look-around forced on for every one. M2-c2, debug build, one run: the plate with spline rims read in 51 ms (1 052 triangles), the same plate with circle rims in 23 ms (652 triangles).
- **How to run what exists (verified at integration, 2026-12-23, on the integrated `main`, Windows, `x86_64-pc-windows-msvc`):**
  - `cargo fmt --all --check`: clean (exit 0).
  - `cargo clippy --workspace --all-targets -- -D warnings`: clean (exit 0).
  - `cargo test --workspace`: 1113 passed, 0 failed, 0 ignored, 44 suites (806 before this wave).
  - The RAPID checker for RobotWare 6.10.01 over the private real programs (counts only): 18 files in two samples, 0 errors, 0 warnings, 0 format failures, and no line from the new builtin-argument check.
  - `openstation.cmd smoke` passed ("smoke: window opened and closed cleanly") and `doctor` was all ok, on the integrated `main`.
  - Not yet run: the push and CI on Windows, Linux and macOS (pending the first push).
  - To try (run by the packages in their lanes, not at integration): `cargo run -p rapid-core --example rapid_check -- --robotware 6.10.01 crates/rapid-core/tests/corpus/invalid/109-rw6-movel-id-before-topoint.mod` prints the MoveL order error ending "(kernel §3.11; instructions manual 3HAC050917-001 rev AC, syntax p. 466)" with its caret line, then `TOTAL files=1 errors=1 warnings=0 format_failures=0`; `openstation-app --exec "station.new name=Demo; shape kind=box size=300,200,10 at=1450,-100,720; select objects=Box*; display.set mode=points opacity=0.5 color=ff8800; display.global mode=wireframe; display.list objects=@all"` prints the display of the box; after a change to an invalid corpus file or a message, `OPENSTATION_BLESS=1 cargo test -p rapid-core --test diagnostics` re-blesses the snapshot (read the diff and say why).
- **Next:**
  - The user's answers: the quiet side of the reorientation zone (decisions.md, A-M3-3 item 5); the reading of the round-trip box (M1); the hairpin speed budget (M3-c1); whether the IRB 1200 specification may be treated like the manuals on file, and whether the cell has an IRC5 Compact (M2-d1).
  - Before M8-5b1: settle whether `simulate` is reading (ENG-1's brief against `m8-s5-extras.md`).
  - The first push and CI on the three systems; the cross-target clippy of D9.
  - The next ready packages in `plan/packages.tsv`, among them the ones these notes hand work to: M2-a3 (SC-M2-13), M2-c3 (B-spline faces), M2-d3 (robots in the window, SC-M2-21), M3-a3 (the blended-path property test), M3-c7 (SC-M3-10, SC-M3-11), M1-a6 (SC-M1-01), M6-a2 (the typed RWS client).

### Session 2026-12-23 — the plan to finish every milestone, research briefs, publication

Request: plan what is left and how to do it, research the best approach with as many agents as needed, then build it. During the session the user also gave a GitHub repository for CI.

- **Done (plan and research):**
  - [completion-plan.md](completion-plan.md): what is open (45 acceptance boxes), what needs a person, 198 work packages and their order. [plan/packages.tsv](plan/packages.tsv) holds every package with its dependencies and status.
  - 22 briefs in `docs/plan/`, one per area. Each was written by a researcher with sourced facts, re-checked by a second agent against the sources (about 480 facts confirmed, about 160 corrected), compared with the others by a critic (26 conflicts, 11 uncovered items), and brought in line with one list of decisions ([plan/README.md](plan/README.md)).
  - Two findings worth knowing now: the virtual controller notes `CONNECT` but interrupts never fire (M4-b), and the UI library's fonts and Unicode data carry licences outside the allowed list (decisions.md, 2026-12-23).
- **Done (publication):**
  - Every tracked file read in full by auditing agents before going public; the reference log of the user's cell sample generalised further; verbatim quotations of chat messages replaced by paraphrases; `README.md` rewritten for the program; licence texts added.
  - The history is published as one commit under the GitHub no-reply address. The local history before it stays offline.
- **Stubbed (honest):** nothing built in this entry; it is plan, research and publication only.
- **[UNVERIFIED]:**
  - The briefs' facts are checked against documentation, not against a running controller, provider or account.
  - macOS and Linux have never compiled this code; the first CI runs will show what fails.
- **How to run what exists (verified this session):**
  - `cargo fmt --all --check` clean and `cargo check --workspace --all-targets` finished without errors after the documentation and comment edits (no behaviour changed since the 806-test run of 2026-12-21).
- **Next:** the first waves of packages from `plan/packages.tsv` (ready first: ENG-1, M1-a1, M2-d1, M3-c1, M6-a1a, M2-c1, M8-3b-1), and the user's answers to "Decisions waiting for the user" in completion-plan.md.
### Session 2026-12-21 (b) — M8 stage 2: the assistant and its providers

User: continue developing the harness and the assistant integration, researching and choosing the best approaches available.

- **Done:**
  - **`ai-core` crate** (UI-agnostic; `serde_json` plus the existing `windows-sys`, no new third-party crate).
    - Four wire formats: Anthropic Messages, OpenAI Responses, OpenAI Chat Completions (also for Ollama, LM Studio, OpenRouter and gateways), Gemini `streamGenerateContent`.
    - SSE parsing; HTTPS through WinHTTP (system proxy; local servers skip it).
    - Keys in Windows Credential Manager, from environment variables, or from token commands (`ant auth print-credentials`).
    - Retries honouring `Retry-After-Ms` / `Retry-After`; money 429s and `x-should-retry: false` are not retried.
    - Context estimates calibrated by the provider's counts; compaction requests.
    - A dated price table with the user's `prices.json`; the usage ledger (JSON lines, CSV); budgets.
  - **`assistant::Session`.**
    - One model turn at a time on a worker thread; Stop drops it at once.
    - The tool round goes through the MCP tool layer; the window answers with its change and question cards.
    - Budget check before every request (`ai.continue` goes past it).
    - Automatic compaction only between tool rounds. The summary keeps the pins and the last two requests with their answers, word for word.
    - The headless `ai.ask` runs on the same engine.
  - **Assistant panel** (dock section, Ctrl+L, the new AI ribbon tab):
    - provider, Plan / Ask / Auto, and a context meter with its parts, the chat's tokens and cost, and Compact;
    - streamed answers with thinking summaries, and tool rows showing their arguments as commands;
    - the `@` completion of station names; pins, leave-out and copy;
    - the budget card; kept chats; Export chat.
  - **Preferences ▸ AI providers:** presets, Add, key (password field), Test on a thread, default, Remove, budgets, compact share, usage.
  - **Engine commands:** `ai.mode`, `ai.new`, `ai.stop`, `ai.continue`, `ai.pin`, `ai.chat.open`. Window-only ones refuse without a window. `ai.ask` now uses the assistant's own mode, not the MCP mode. Keys are masked in the Command line and its history.
  - **E2E SC-M8-02** (`tests/assistant_chat.rs`, 11 tests, scripted provider):
    - the worked example in Auto, and Plan;
    - budgets; the small tool set;
    - automatic compaction, and a 30-round chat summarized repeatedly with every tool pair intact;
    - Stop mid-round; Compact with a focus, then resume;
    - parallel tool calls; the `ai.*` commands.
  - Three verification scenes: `--demo-menu assistant`, `assistantauto`, `aiproviders`. They use a scripted provider and never touch real settings.
- **Stubbed (honest):**
  - Budgets per provider; tool search; a fallback model beyond Anthropic's server-side one; parallel-call tests for OpenAI and Gemini; cost shown per message (it is in the ledger).
  - All of these are noted unticked in [milestones/m8-ai.md](milestones/m8-ai.md).
- **[UNVERIFIED]:**
  - A live chat with any real provider (no key or local model server available). HTTPS itself was checked: api.anthropic.com answered the expected 401 without a key.
  - macOS/Linux (no HTTPS transport yet); CI.
  - A Claude Code session using OpenStation's MCP tools (still pending from stage 1).
- **How to run what exists (verified this session):**
  - `cargo test --workspace`: 806 passed / 0 failed (41 suites).
  - `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check` clean.
  - Screenshots with `--smoke-shot`:
    - `--demo-menu assistant`: a change card waiting in Ask;
    - `--demo-menu assistantauto`: done in Auto, the plate on the table;
    - `--demo-menu aiproviders`: Preferences.
  - `openstation.cmd smoke` passed and `doctor` was all ok.
  - To try it for real: Preferences ▸ AI providers ▸ Add (for example Ollama with a pulled tool-capable model, or Anthropic with a key) ▸ Test, then Ctrl+L and ask.
- **Next:**
  - A live check with a provider once the user gives a key or runs a local model.
  - Close the stage 2 gaps: budgets per provider, a fallback model, parallel-call tests, tool search.
  - Stage 3: sign-in breadth (OAuth PKCE, device code, cloud accounts), and HTTPS on macOS/Linux.
### Session 2026-12-21 — M8 designed with the user; stage 1: the station tool layer and the MCP server

User: a full harness for any LLM provider (auth, compaction, context and usage control), users building their own features inside OpenStation (a Developer section), and an MCP server so other AI applications build robot programs in the station (fully practical, asking for the user's input when required). The user asked to be questioned thoroughly before the design was settled.

- **Done (design):**
  - Three rounds of questions. The answers are in [milestones/m8-ai.md](milestones/m8-ai.md) and ADR-013 (approved).
  - M0–M7 milestone status lines brought in line with the roadmap.
- **Done (stage 1):**
  - **`mcp` crate.** Both spec generations: 2026-07-28 stateless with `server/discover`, `input_required` and a signed `requestState`; the 2025 `initialize`, `elicitation/create` and HTTP sessions. Transports: stdio and Streamable HTTP (key, `Origin`, header checks).
  - **The tool layer (`agent`).**
    - Every engine command is a tool, plus `view`.
    - Every change is tried on a copy (`AppState::scratch`) and the difference listed.
    - Plan / Ask / Auto; files always ask.
    - Misspelt names and missing values become questions.
    - Resources, prompts and a primer.
  - **New engine commands:** `overview`, `find`, `describe`, `rapid.read`, `rapid.write`, `preview`, `apply`, `mcp.serve`, `mcp.mode`, `mcp.setup`.
  - **Face frames** (`Part.top` …) in every frame argument.
  - **The window side.**
    - MCP on the local API's port: the line bridge for `--mcp`, and `POST /mcp`.
    - AI request and AI question cards, with see-through ends in the 3D view.
    - `view` pictures, compressed by a new deflate PNG writer: 760 × 801 in 235 KB.
    - Preferences ▸ AI applications (on/off, mode, who called, *Add OpenStation to* five applications); a status-bar chip.
  - **Microsoft Copilot section** (added at the user's request) in Preferences and `mcp.setup`:
    - GitHub Copilot in VS Code and CLI, and in Visual Studio (`%USERPROFILE%\.mcp.json`);
    - Windows agents: an MCPB manifest with the server's own `initialize` and `tools/list` answers, registered by `odr.exe mcp add`;
    - Microsoft 365 Copilot / Copilot Studio removed at the user's request: the only workaround (a tunnel exposing OpenStation online, plus a published tenant agent) breaks the user's decision to keep the server on this computer only.

    Screenshot `--demo-menu aisetup`; 775 tests after it. ODR registration is [UNVERIFIED]: no `odr.exe` on this PC.
  - **Claude Code** (with the user's OK): `openstation` added to its user settings. The registered binary answered a 2026-07-28 handshake directly. The CLI's health check was skipped because the folder is not trusted. Using it in a Claude Code session is still to be done.
  - **`--mcp`**: forwards to the open window, else serves headless (`--open`, `--headless`, `--api-file`). `--serve` serves MCP too.
  - **E2E SC-M8-01** (`tests/mcp_station.rs`, 7 tests), 16 tests in `mcp`, and unit tests in the new modules.
  - The existing `local_api_stop.rs` refusal test updated: HTTP on the port now gets 404 instead of a JSON line. It also checks with MCP on.
- **Stubbed (honest):**
  - `view` without a window says it needs the window (no offscreen renderer yet).
  - Questions to a 2025 client over HTTP are not carried; the window asks, or text does.
- **[UNVERIFIED]:**
  - A live session with Claude Code (needs the user's OK to add the server to its settings), Claude Desktop, VS Code, Codex and Cursor.
  - *Write its settings* into real user files (unit-tested merge only).
  - Cursor's settings format (documentation not reachable, so shown only).
  - macOS/Linux; CI.
- **How to run what exists (verified this session):**
  - `cargo test --workspace`: 774 passed / 0 failed (37 suites).
  - `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check` clean.
  - Screenshots with `--smoke-shot`: `--demo-menu aicard`, `--demo-menu aiask --theme light`, `--preferences-ai`.
  - A live bridge: a window with `--mcp-window --api 0 --api-file <f>`, and `openstation-app --mcp --api-file <f>` fed 2025 JSON lines. It answered `find`, and `view` returned the 3D view as a PNG.
  - `openstation.cmd smoke` passed and `doctor` was all ok.
  - Two of the user's own OpenStation windows (optimized build) were running and were left alone.
- **Next:**
  - The live check with Claude Code once the user agrees.
  - Stage 2: `ai-core` and the assistant (Windows HTTPS through WinHTTP, Anthropic / OpenAI / Gemini / compatible, streaming, tools through this layer, context meter, compaction, budgets).
### Session 2026-12-18 — Rename in place and many at once, with the targets of the paths

User: a slow second click on a tree item's name should start renaming;
rename several selected items at once with a template and prefixes /
suffixes, iterating through them; rename sub-items too (several paths
and the move instructions inside them); research it; smooth, fast,
flawless; the command engine updated too.
- Done:
  - **Research** (decisions entry): Explorer's slow click and Tab-to-next,
    PowerRename's counter, RobotStudio users' "rename targets" limits.
  - **Domain** (`rename.rs`): `Pattern` (tokens `{name}` `{num}` `{n}`
    `{n:K}` `{path}` `{wobj}`, prefix/suffix, find/replace), `Batch`,
    `Plan` with per-row problems and notes, one `name_problem` for every
    way in (RAPID name, reserved words, RW6 instruction/function/type
    names as an OpenStation choice, `main`, in use, given twice),
    `rename_plan` (paths' targets in move order, counted again per path),
    `apply_rename_plan` (simultaneous, swaps, one `Step::Batch`; a
    backup: `ImportedCell::rename_many`, one edit, one build). Single
    `rename` goes through the same plan (a path could be renamed `MoveL`
    before).
  - **Engine**: `rename` takes lists, patterns, `@sel`, moves,
    `path:`/`wobj:`, `to=` lists, `template=` … `targets=` …, `dry=true`
    (`api/renaming.rs`); `api::rename_preview` for the window.
  - **In place** (`ui/inline_rename.rs`): slow click (double-click time,
    cancelled by any press/drag), F2, Enter / click away / Esc / Tab /
    Shift+Tab, red problem under the field; hooked into the station tree
    (paths incl. call rows, moves, work objects, targets), the Browser
    (parts, work objects, targets) and the backup tree (routines incl.
    call rows, moves with a named target, targets, work objects); the
    typed text starts where the label did (egui 0.38 ignores
    `TextEdit::margin` once a frame is given: the margin is in the frame). Focus
    followed by id in egui memory (`Response::has_focus` needs the OS
    window focused — the scripted run caught Tab being missed).
  - **Rename window** (`ui/rename.rs`, rewritten): template with token and
    preset menus, counter, before/after, find/replace, their targets,
    preview table sized to the room left, Rename N; menus: Rename N…,
    Rename targets… (path), Rename its target(s)… (moves), Rename its
    targets… (work object); Properties of several: Rename N….
  - Picking a backup work object clears the selection (it is the one
    thing selected); the path tree's dead rename field removed.
  - Demo steps Wait / Type / Key / ClickName for real scripted pointer and
    key events; scenes `inlinerename`, `inlinebad`, `batchrename`.
  - E2E **SC-M7-18** (`tests/batch_rename.rs`, 5 tests) + 3 new unit tests
    in `rename.rs`, 2 in `ui/inline_rename.rs`.
- Stubbed (honest): nothing reported done that is not.
- [UNVERIFIED]: a person's slow click with the system's own double-click
  time (egui's 0.3 s is used; the scripted run sends real pointer events
  through the same input path); renaming in place inside a docked-out OS
  window; macOS/Linux; CI (no remote).
- How to run what exists (verified this session): `cargo test
  --workspace` 744 passed / 0 failed (34 suites); `cargo clippy
  --workspace --all-targets -- -D warnings` and `cargo fmt --all --check`
  clean; `--smoke-shot` with `--demo-menu inlinerename` (station: Cut_A
  renamed by slow click + typing + Tab, Cut_B open with the next name),
  `--demo-menu inlinerename --sample-cell` (GoHome renamed everywhere in
  the background, Seam_1 open), `--demo-menu inlinebad` (light, red
  problem), `--demo-menu batchrename` (station and `--sample-cell
  --theme light`), `--demo-menu multitargets` (Rename 3…), `--demo-menu
  pathmenu` (Rename…, Rename targets…); 1 200 backup targets renamed in
  0.96 s (debug test build) and 0.117 s (`--release`); `openstation.cmd smoke` passed
  and `doctor` all ok.
- Next: Paste 3D preview; remaining single-item editors into the engine;
  launcher guard against two concurrent builds.
### Session 2026-12-17 (b) — Clear 3D lines and a measuring tool

User: lines, targets and paths are hard to see — every 3D line's stroke
customizable in Preferences, preset thicknesses and colours on the View
tab, the selected thing bold, a clearer 3D view; and a fully fledged
measuring tool (units by hotkeys, measured relative to any frame, the
station's own frame by default, scaling relative to a frame's axes,
and impressive overall).
- Done:
  - **Lines**: wide instanced screen-space lines with an outline and a
    behind-solids pass in place of one-pixel `LineList` hairlines
    (`render/mod.rs`, `scene.wgsl`, `render/geometry.rs`); 14 pens
    (width, behind solids) and 18 colour roles, weights, colour sets
    incl. colour-blind safe (`look.rs`); the selection drawn bold over
    the rest; View ▸ Lines group (`ui/linesview.rs`); Preferences ▸ 3D
    lines (sliders with a draft, committed on release); `view.lines`.
  - **Measure tool** (D, Geometry ▸ Measure, right-click ▸ Measure):
    `measure.rs` (units, anchors that follow parts and frames, seven
    kinds, readings in a frame, the book of kept measurements, CSV,
    scaling) and `ui/measurewin.rs` (window, live drawing with X/Y/Z
    legs, labels that step aside, keys D/L/A/C/P/T/N, X/Y/Z, U/V, R/W,
    Enter, Backspace, Ctrl+C, Esc; Pick a frame in 3D; Scale by
    measuring); Preferences ▸ Measuring; commands `measure`,
    `measure.list|delete|show|frame|units|export`, `frame.work`, `scale`
    (`api/measuring.rs`).
  - **The station's work frame** (`AppState::work_frame`): teaching's "In
    frame" and the measuring default are one; saved in the `.ostation`
    with the kept measurements and the measuring frame (optional keys).
  - `FrameChoice::{RobotBase, Tcp}`; Align's 3D pick offers them while
    measuring.
  - Ribbon: Geometry ▸ Measure one button, Geometry's View group gone
    (overflow at 1600 px), View ▸ 3D view Gradient toggle + Fit.
  - E2E **SC-M7-17** (`tests/lines_measure.rs`, 7 tests incl. an exact
    hole of the STEP sample) + 5 unit tests in `measure.rs`.
- Stubbed (honest): nothing reported done that is not; the Measure
  window's CSV dialog is skipped in smoke mode (the command is tested).
- [UNVERIFIED]: picking every kind with a real mouse (the demo drives the
  tool's pick functions; screenshots show the result); line widths on
  macOS/Linux GPUs; CI (no remote).
- How to run what exists (verified this session): `cargo test
  --workspace` 734 passed / 0 failed (33 suites); `cargo clippy
  --workspace --all-targets -- -D warnings` and `cargo fmt --all --check`
  clean; screenshots with `--smoke-shot` for `--demo-menu measure`
  (dark and `--theme light`), `--demo-menu lines`, `--demo-menu context`
  (the Measure submenu), `--preferences`; `openstation.cmd smoke` passed
  (debug build, 50 s, window opened and closed cleanly);
  `openstation.cmd doctor` all ok.
- Next: the Paste window's 3D preview; the remaining single-item editors
  into the engine; a launcher guard against two concurrent builds; the
  user trying every measuring kind by hand.

### Session 2026-12-17 — Everything selected acted on, patterns with copies left out, one Rename, mouse modes, tidier Properties

User: Select its targets must really select them (they could only be
edited after a box selection); Repeat path should leave out copies, seen
from above; a unified rename; dragging several paths onto main made one
call — such mistakes must never happen for other features either; every
feature in the command engine (a rule); more turning/panning/zooming
modes; a tidier right pane without losing features.
- Done:
  - **Selection after commands**: `select …` ends in the box selection's
    sync (`apply_selection_sync`); station "Selection (4 targets)" and
    backup "Selection (5 targets)" with the batch section, through the
    menu's own action (screenshots).
  - **The first-item-only class audited and fixed**: tree drags of paths,
    routines, targets and moves carry the whole selection (station and
    backup) and run engine commands; `path.call to=` and `path.add
    target=` take lists (one undo step / one backup edit); `steps.move`,
    `moves.move`; several backup routines copy/paste (`CellClip::Routines`);
    `robot.to` refuses several; self-calls left out.
  - **Pattern**: `Pattern::skip`, `path.repeat … skip=`, the Repeat
    window's top view with click-to-leave-out, Keep all / Invert.
  - **Rename** (F2, Edit menu, every per-kind menu, Properties cards;
    `rename.rs`, `ui/rename.rs`, `ImportedCell::rename`, journal
    `TargetName`/`ObjectName`, command `rename`).
  - **Mouse modes** (`settings::NavMode`, `ui/navigation.rs`,
    `Camera::orbit_about`, Preferences ▸ Mouse, `settings.navigation`).
  - **Tidier UI**: Properties cards (backup target/routine/frame/move,
    station part/target), less used sections closed, Units menu, one
    Program a plate in the 3D part menu, Preferences scrolls and puts
    short choices in rows, Repeat layout smaller.
  - **Launchers**: the transfer archive leaves out an optimized program
    older than the sources (a debug-only build left it behind) and says
    so (`openstation.ps1`, `openstation.sh`).
  - Demo scenes `--demo-menu selecttargets|rename|dragcalls`; `repeat`
    shows a copy left out. E2E **SC-M7-16** (`tests/multi_rename_pattern.rs`,
    4 tests).
- Stubbed (honest): no RobotStudio-named mouse preset (its mapping could
  not be checked, decisions.md).
- [UNVERIFIED]: each mouse mode with a real mouse (mapping unit-tested,
  scripted drags use the left button only); a person's F2 / Rename typing
  (driven through the same `rename` call); `openstation.sh` guard not run
  (no POSIX shell here); CI (no remote).
- How to run what exists (verified this session): `cargo test --workspace`
  718 passed / 0 failed (32 suites); clippy -D and fmt clean; screenshots
  with `--smoke-shot` for `--demo-menu selecttargets|dragcalls|repeat|rename`
  (station and `--sample-cell`), `--preferences`, `--select Plate|Target_20`;
  `openstation.cmd smoke` passed (debug, 55 s); `openstation.cmd doctor`
  all ok; `openstation.cmd pack` with a scratch target folder holding an
  old exe printed the leave-out line; the user's own `openstation.cmd`
  start (11:53) built the optimized app from these sources, wrote the
  archive (343 entries, 10 MB, exe 11:54, nothing private) and started it.
  My concurrent `openstation.cmd run -- --smoke` raced with theirs and
  reported the exe missing while theirs relinked it (not a build fault).
- Next: the Paste window's 3D preview; the remaining single-item editors
  into the engine; a guard in the launcher against two runs building at
  once.

### Session 2026-12-15 (b) — Stopping simulations, the local API, the transfer archive, a self-contained Windows program

User, to the two open questions (a cancel hook inside the virtual
controller; an API other programs can call while the window is open):
left the choice to us, aiming at making the creation of robot
programs as easy as possible without limiting the
features; and after each successful build put the latest of everything
in an archive to transfer to another system and run it, cross-platform.
- Done:
  - **Stop in the virtual controller** (`ExecOptions::{stop,
    progress_ms}`, `exec::STOPPED`, unit test): Simulations ▸ Stop / Stop
    all end a backup's computation at its next instruction (no thread left
    running), each row shows the robot time reached; the station's
    Simulate runs in the background (`program::run_source`,
    `RunControls`) with the robot time and Cancel.
  - **The local API** (`server.rs`): 127.0.0.1 only, off by default
    (Preferences ▸ Automation, port 47815), a 128-bit key in `api.txt`
    beside the settings, one command line in → one JSON line out, commands
    through `run_call` (Command line, one undo step); `--serve` headless;
    `--api`/`--api-file` for verification; `scripts/openstation_client.py`
    (stdlib); Copy a Python example.
  - **Self-contained Windows program**: `.cargo/config.toml`
    (`crt-static`, LNK4099 silenced): the optimized exe imports no
    VCRUNTIME/UCRT DLL (checked) — full rebuilds: release 4m 17s, debug
    2m 53s in the launcher's folder.
  - **Transfer archive** after every successful app build and with
    `pack` (`openstation.cmd` → `dist/OpenStation-transfer.zip`,
    `openstation.sh` → `.tar.gz`): 338 entries, 9.9 MB, forward slashes,
    LF scripts, `bin/windows-x64/openstation-app.exe`, `TRANSFER.md`; no
    private samples, build output or archives; skipped when up to date;
    `--offline-sources` adds `cargo vendor` (468 MB measured);
    `OPENSTATION_NO_PACK=1`.
  - E2E **SC-M7-15** (`tests/local_api_stop.rs`, 3 tests).
- Stubbed (honest): a long motion plan between two instructions cannot be
  interrupted (the next instruction stops); the station's single-path
  Simulate still runs on the window's thread; the API answers commands one
  at a time on the window's thread (a backup's long edit there is not
  backgrounded); doctor still reports the debug app.
- [UNVERIFIED]: `openstation.sh pack` and the archive built on Linux /
  macOS; the packed exe on a second, fresh Windows PC (it ran here from a
  folder outside the checkout); a person ticking Automation by hand.
- How to run what exists (verified this session): `openstation.cmd run --
  --smoke` (static optimized build, then the archive written, app ok);
  `openstation.cmd pack` ("up to date"); `openstation.cmd smoke` passed;
  `openstation.cmd doctor` all ok; the archive extracted to %TEMP% and its
  exe run with `--smoke-shot` (exit 0) and `--version`;
  `openstation-app --serve 47911 --api-file …` +
  `python scripts/openstation_client.py --api-file …` (8 commands, a path
  built, "builds"); the window with `--api 47913 … --smoke-shot` driven by
  the Python client (screenshot shows PyPath); `cargo test --workspace`
  710 passed / 0 failed (31 suites); clippy -D and fmt clean.
- Next: the Paste window's 3D preview; the remaining editors into the
  engine; a background path for long API commands on a backup.

### Session 2026-12-15 — Speed (optimized launcher build, one edit for many, all cores, background), delete questions, what uses what, Paste placed onto frames, plate target alignment

User: OpenStation still too slow (deleting 50+ targets took over two
minutes, plate programs slow) and no progress for long work; make every
feature as fast as possible (threads or whatever fits); deleting a path
main calls should ask — its calls, the path, its targets, each optional;
select the targets a path uses and vice versa; copy/paste for every
kind of object, asking where it goes; plate programs with optional
target alignment; never forget the command engine.
- Done:
  - **Measured first** (throwaway probes, deleted): the launcher ran the
    *debug* build — a backup rebuild 0.46 s there, 0.06 s optimized
    (parser ~30 ms of it); every backup delete was its own build.
    50 used targets of the user's large backup deleted one by one:
    22.8 s debug / 2.7 s optimized; now in one edit: **0.46 s / 0.055 s**.
    Real SAT plate programmed: 134 ms debug / 30 ms optimized. With the
    large backup open, no optimized frame ≥ 12 ms (`--perf-log`, new).
  - **Launcher starts the optimized app** (`openstation.cmd` verified:
    `run -- --smoke` built release in 53 s and ran; `--debug` opts out).
  - **One edit for many** (`imported/delete.rs`, `bulk.rs`):
    `delete_targets(…, with_moves)`, `delete_routines(…, calls,
    targets)`, `remove_calls_to`, `reverse_routines`; station
    `delete_targets`, `delete_paths`, `remove_calls_to`,
    `delete_objects` — one build / one undo step each.
  - **Every command that edits a backup runs in the background** with
    the progress bar (rule instead of a list; `ui/tasks.rs`).
  - **All cores**: `jobs::par_map` (std scoped threads) for the
    optimizer's turn map (1200 × 72: 36 ms optimized) and the reach
    pre-check; a plate program plans once (was twice).
  - **Delete questions** (`ui/delete.rs`): a called path — remove its
    calls / delete the path / delete its own targets (ticks); used
    targets — with their moves, or only the unused. Delete key and menus.
  - **What uses what**: path menu Select its targets; target menu Select
    paths / moves using it; `using:` in references.
  - **Paste window** (`ui/pastewin.rs`, `clipboard::PasteOptions`,
    `ImportedCell::{paste_targets, paste_routine_placed}`): new/shared
    targets; where it was / from one frame onto another / offset in a
    frame; several paths, backup targets and routines copyable; clip in
    `AppAutomation`.
  - **Plate alignment** (`process::TargetAlign`, `program_plate_aligned`,
    window section): tool X template / along path / ±X ±Y / toward /
    away from the robot; turns about tool Y, X, Z; before the reach
    check; one undo step.
  - **Engine**: `copy`, `paste`, `path.uncall`, `plate.program`;
    `target.delete moves=`, `path.delete calls= targets=` (backup too),
    `path.reverse` one edit, `object.delete` one step.
  - E2E **SC-M7-14** (`tests/delete_paste_plate.rs`, 5 tests).
- Stubbed (honest): the Paste window has no 3D preview of where things
  land; plate alignment's "like a target" X is not offered (world
  directions and the robot are); the parser itself was not made faster
  (chumsky ~30 ms per rebuild of a 240 KB task optimized — fine for one
  edit, the reason many edits must be one); the trees still cost
  10–20 ms per frame in the debug build (fine optimized). Earlier stubs
  stand (engine commands missing for: renaming a backup routine, display
  colour, process templates' editing, paths from edges, the optimizer's
  apply, code edits, I/O and controller tabs; no localhost API; no
  virtual-controller cancel hook).
- [UNVERIFIED]: a person clicking the delete questions, Paste window and
  plate alignment (screenshots + engine tests); `openstation.sh` (no
  POSIX shell here); CI / macOS / Linux.
- How to run what exists (verified this session): `openstation.cmd`
  (now optimized; `openstation.cmd run -- --smoke` ran clean),
  `openstation.cmd smoke` passed, `openstation.cmd doctor` all ok;
  `cargo test --workspace` 704 passed / 0 failed (30 suites); clippy
  `--workspace --all-targets -D warnings` clean; `cargo fmt --check`
  clean; screenshots `--demo-menu delpath|paste|platealign`,
  `--sample-cell --demo-menu delpath|deltargets|paste|pathmenu`;
  `openstation-app --script x.oscmd` with `station.new`, `import`,
  `plate.program part=… x=robot lead=5`, `save` ran in 0.2 s (debug).
- Next: a 3D preview in the Paste window; engine commands for the
  remaining editors; ask the user about the virtual-controller cancel
  hook and a localhost API (both still open).

### Session 2026-12-14 (b) — The OpenStation API, one menu per kind of thing, background edits with progress, Repeat/Duplicate for backups, Align to targets, arithmetic in fields

User: the UI is messy — every feature of a kind of thing where the thing
is (right-click a path for path features; the same for every kind); Align
of a part onto another object could not take targets; edit common
properties of several selected things (speed of several instructions);
long work (orientation of 1200 targets) in the background with a progress
bar; everything the UI does doable through an OpenStation API (a command
engine); arithmetic in every number field; where did path nesting /
multiplying go; Duplicate of a path should ask new targets or shared.
- Done:
  - **Command engine** `openstation_app::api` (`api.rs`, `api/commands.rs`,
    `api/refs.rs`): ~50 commands (help/list/get, select, undo/redo,
    station.new/open/save/import/export.*, move/place/align,
    target.create/flip/spin/standoff/delete/conf, robot.to/joints/home,
    path.new/add/repeat/duplicate/reverse/delete/rename/main/call/orient/
    from-targets, moves.set/delete, shape, workobject.create, object.*,
    program.sync/check, simulate, reach.check, autoconf, settings.trace);
    names with wildcards, `@sel`, `@all`, `path:`, `wobj:`, move positions;
    arithmetic in values. Used by the menus, multi-selection Properties,
    Repeat, Duplicate and the Move window's Apply (`run_call`, shown in the
    **Command line** panel `ui/console.rs`: Ctrl+`, Tab completion,
    history, `help`, `run path=…`, window commands by shortcut id). CLI
    without a window: `--script file.oscmd`, `--exec "…"` (`main.rs`).
  - **Background tasks** (`jobs::Progress`, `ui/tasks.rs`): status-bar bar
    (percentage or moving), phase, Cancel; a backup command that can be
    long runs on a clone of the backup, swapped in if the backup did not
    change; others wait / queue. Opening a backup and reading a part file
    in the background (at once in `--smoke`).
  - **One edit for many backup targets** (`ImportedCell::set_targets_world`;
    `apply_move` no longer makes one build per target): 100 targets turned
    about their own axes 6.7 s → 71 ms (release, timed in a throwaway probe
    this session); 1200 in 0.54 s in the debug test (`api_engine`).
  - **Repeat path for backup routines** (`ImportedCell::repeat_routine`,
    `AppState::{repeat_path, pattern_preview}`, one undo step, two builds),
    with see-through copies in 3D (station too); back in the ribbon in both
    modes (Home ▸ Path programming), in every path menu.
  - **Duplicate path asks** new targets (copies) or same targets (shared)
    (`AppState::duplicate_path`, `ImportedCell::duplicate_routine_*`,
    `path.duplicate`, the question window in `ui/clip.rs`).
  - **Per-kind right-click menus** (`ui/objmenu.rs`): path, move, target,
    work object, part, module; in the station tree, a backup's tree, the
    Browser and 3D (`menu_for_keys`), acting on the selection.
  - **Batch properties**: Targets (n) — Flip Z, Spin, Along tool Z, one
    configuration for all of a backup's targets with "(mixed)"; moves and
    paths through the engine.
  - **Align picks targets / work objects** in 3D (`frame_at`), ringed with
    their name before the click.
  - **Arithmetic** (`calc.rs`) in every `DragValue`/`Slider`
    (`kit::{num, slider}`; a test fails on one made directly).
  - Ribbon Home regrouped so Export fits (Run, Export, To RAPID, Reach
    check, Configure under Program; Repeat, Work object, Optimize under
    Path programming).
  - E2E **SC-M7-13** (`tests/api_engine.rs`, 5 tests).
- Stubbed (honest): not every older single-item editor goes through the
  engine yet (they call `AppState` directly; each has an engine command
  with the same effect, except those below); engine commands missing for:
  renaming a backup routine, a backup target's or work object's typed
  pose in a picked frame, display colour, process templates, Program a
  plate, paths from edges, the optimizer's apply, the code editor's text
  edits, the I/O and controller tabs. No API for other processes while
  the window is open (no socket server: who may connect is the user's to
  decide). Simulations still cannot be cancelled mid-computation (no
  cancel hook in `virtual-controller`; Cancel/Stop abandons). Auto-
  configure and the optimizer compute on the window's thread (fast on the
  samples; not measured on 1200-target routines).
- [UNVERIFIED]: a person's clicks on the new menus, Cancel during a real
  long task, the Command line typed by hand (all driven programmatically
  or by scripted pointer events); CI / macOS / Linux.
- Screenshots verified (Windows, local, 1600×1000, `--smoke-shot`):
  `--demo-work calls --demo-menu pathmenu` (station path menu; ribbon with
  Export visible), `--sample-cell --demo-menu pathmenu` (routine menu; the
  call tree main → GoHome / Seam_1 / GoHome), `console` (four commands and
  their results), `repeat` (5 see-through copies, window beside the view),
  `dupask`, `multitargets` (Selection (3 targets), Targets (3) section,
  configuration fields), `tasks` (a staged task at 45 % with Cancel).
- Tests: **689 passed, 0 failed** (workspace, 29 suites,
  `--target x86_64-pc-windows-msvc`); clippy `--workspace --all-targets
  -D warnings` clean; `cargo fmt --all --check` clean.
- How to run what exists (verified this session): `openstation.cmd`
  starts the app; Ctrl+` opens the Command line, `help` lists the
  commands. Without a window:
  `target\…\openstation-app.exe --exec "station.new; target.create name=a at=1500,0,800; list what=targets"`
  or `--script file.oscmd` (a file of commands; exit 1 at the first that
  fails).
- Next: route the remaining single-item editors through the engine; ask
  the user about a localhost API for other programs and about the
  `virtual-controller` cancel hook; measure auto-configure/optimizer on a
  1200-target routine and thread them if slow.

### Session 2026-12-14 — Tree selection like a file list, properties of everything selected, the Move window with previews, configuration previews, Simulations manager, trace modes

User: Shift+click range selection did not work in the tree view — make
every select/deselect/change-properties feature work everywhere, and let
several selected items' properties be changed; a preview before applying
for configurations, AutoPath and moving objects; the robot's trace should
fade, stay, or be cleared by a click (in settings); the Simulation tab
should manage, stop and resume every simulation; every move / translate /
orient feature in one window that adapts to what is selected, with fewer
clicks.
- Done:
  - One selection model for every tree (`selection::{SelKey, tree_click}`,
    `ui/treesel.rs`; `ui/work.rs`, `ui/browser.rs`, `ui/cell.rs`): click,
    Shift (range of the same kind, anchor kept), Ctrl (toggle),
    Ctrl+Shift (add range); paths and backup routines selectable; the rows'
    drawing order is collected per frame. `station_targets` /
    `backup_targets` include MoveC circle points.
  - Properties for several: moves (and paths' / routines' moves) speed,
    zone, MoveJ/MoveL with "(mixed)" (`ImportedCell::{set_moves_kind,
    declared_data_names}`); paths: called from main, reverse each,
    simulate, delete (`ui/selectview.rs`).
  - The Move window (`align::{MoveItem, MoveChange, plan_move,
    apply_move}`, `ui/movewin.rs`, Ctrl+M, Home ▸ Freehand icon,
    Geometry ▸ Move…, Edit menu, right-click menus, Properties): Offset &
    position (frame, pose in it, typed offsets, Opposite, steps and turns
    in one grid, tool axis) and Align (folded in; "the selection" as a
    subject). See-through copies for typed values, typed pose and the
    button under the pointer; children of a moved work object/part and its
    targets follow in the preview. Replaces `ui/offset.rs` (deleted), the
    multi grid/tool buttons, the backup target pose fields/nudges.
  - Previews: see-through robot (`movewin::push_robot_ghost`) for the conf
    chooser rows, auto-configure rows (`AutoConfRow::{arrives_joints,
    programmed_joints}`) and the reach check's Give … buttons
    (`AppState::station_conf_joints`); plate face outline + numbered holes
    under the pointer before the click (`ui/process.rs`). AutoPath (From
    edges) already previewed live.
  - Simulations manager (`ui/simman.rs`, station and backup): active run
    with play/pause/stop and progress, up to 6 earlier runs (play again,
    remove), up to 3 backup runs computed at once with Stop (abandon),
    Pause all / Resume / Stop all. Station run callers no longer reset
    playback before a build (a failed build leaves the run playing).
  - Trace: `settings::TraceMode` (Stays / Fades N s / Until cleared,
    saved), in the card and Edit ▸ Preferences; Clear trace.
  - Details found on screenshots: "→"/"✕" boxes fixed and the glyph test
    extended to all UI literals; backup ribbon no longer cuts Export .tar
    ("Configure"); a single item's pose shown read-only above the Move
    button; "-0.00" never shown; the Move window opens over the right
    panel so the preview stays visible.
  - E2E SC-M7-12 (`e2e/scenarios/SC-M7-12-selection-move-window-previews-simulations.md`).
- Stubbed (honest): Stop of a backup computation abandons the thread (it
  runs to its own end, result dropped) — a real cancel needs a hook in
  `virtual-controller::exec` (cross-crate: ask). Instruction and call
  rows of the station tree are not part of the multi-selection. The
  station's Escape does not close the Move window.
- [UNVERIFIED]: a person's mouse on Shift/Ctrl clicks and hover previews
  (screens driven programmatically / by `--demo-menu` setup); CI / macOS /
  Linux (no remote).
- Screenshots verified (Windows, local, 1600×1000): `--demo-menu movewin`
  (plate + 2 targets, offset typed, light-blue copy), `confghost` (green
  see-through robot in another configuration at Target_10), `treeshift`
  (3 moves highlighted, Moves (3) Speed/Zone (mixed)), `simman` (run
  paused at 1.1/1.8 s, earlier run, Fades 2 s), `--sample-cell --tab run`
  (same card in a backup; ribbon fits).
- Tests: **674 passed, 0 failed** (28 suites,
  `cargo test --workspace --target x86_64-pc-windows-msvc`); clippy
  `-D warnings` and `cargo fmt --check` clean.
- How to run what exists (verified this session): `openstation.cmd smoke`
  and `openstation.cmd doctor` (with `CARGO_TARGET_DIR` =
  `%LOCALAPPDATA%\openstation-target-verify`, the user's app being open)
  passed; `openstation-app --demo-menu movewin` opens the station with the
  Move window and its preview.
- Next: a cancel hook for backup runs (ask: crosses into
  virtual-controller); the robot base question (A32); edge picking on the
  user's real parts.
### Session 2026-12-11 — Offset in a chosen frame, orthographic view, tree fix, process templates, one-click plate programs

User: offset targets by typed values relative to a coordinate system they
choose (work object, local, another target…) and see the pose in it;
orthographic camera; tree rows in Paths & targets could not be expanded
(move cursor) — keep dragging but allow expand/collapse and editing; program
templates (a speed per section of a program, e.g. fast travel, slow near the
tool, plasma cut speed by plate thickness); the same program for another
plate with a single click on its face.
- Done:
  - Committed the 2026-12-10 a–c work first as found (cd73bf0; 659/0
    tests, clippy, fmt, privacy grep clean before committing).
  - Tree: rows sense click-and-drag on one response (`ui/tree.rs`,
    `ui/work.rs`, `ui/cell.rs`, 7 drag overlays): the triangle / double
    click toggles, a click selects, a drag moves. A move's right-click menu
    sets Move type, Speed, Zone, **Speed for this section**
    (`ProgramPath::section_of`: between instructions and calls).
  - Offset card (`ui/offset.rs`, `align::{OffsetFrame, offset_in_frame,
    relative_to}`, `AppState::offset_targets`): Relative to work object /
    world / own axes / any scene frame; pose fields in that frame; X/Y/Z,
    Rx/Ry/Rz offset, Opposite, Clear, steps; station (one undo step) and
    backup targets; replaces the old target editor in Properties and in the
    multi-selection.
  - Orthographic camera (`viewport::camera`: projection, rays, clip planes;
    View ribbon toggle, key 5, Views submenu).
  - Process templates + one-click plate (`process.rs`, `ui/process.rs`):
    library file, editor window, plate face → loops/holes/thickness, path
    with roles, table speed as custom `speeddata` (`Program::speeds`,
    `.ostation` 4), reach-check configurations pinned, Apply to its paths;
    Home ▸ Plate (new painted icon), Ctrl+Shift+K, part right-click
    **Program this plate** (programs the right-clicked face directly); with
    a backup open a routine in the backup (`create_multi_edge_path_in_backup_with`,
    speed declared once).
  - Code → Station keeps a declared speeddata's name/value (`codesync`).
  - Selection and snap bars moved to the windows' layer (they drew over
    open windows).
  - E2E SC-M2-12 (`e2e/scenarios/SC-M2-12-offset-ortho-templates-plate.md`).
- Stubbed (honest): "Speed for this section" and the template tag are for
  station paths; a backup routine made by Program a plate is not re-applied
  by Apply to its paths (it has no tag) and its configurations are not
  pinned (the station reach check does not walk backup routines).
- [UNVERIFIED]: a person clicking by hand (screens were driven by scripted
  pointer events); the plasma example's numbers (A40 placeholders, not a
  cutter chart); CI / macOS / Linux (no remote).
- Screenshots verified (Windows, local, 1280×800 at 125 %):
  `--demo-menu plate` (window + a real scripted click: "Path_20: 4 hole(s) +
  outline, 10.0 mm thick, cut at vCut25, 46 moves"), `platemenu` (Program
  this plate, Ctrl+Shift+K), `ortho`, `treetoggle` (Path_10 collapsed by a
  click on its triangle), `dragcall` (drag still nests a call), the offset
  card (Target_20: 250, 150, 0 / Rx 180 in wobj_plate). Home ribbon with
  Plate still fits 1280 points.
- Tests: **668 passed, 0 failed** (28 suites,
  `cargo test --workspace --target x86_64-pc-windows-msvc`); clippy
  `-D warnings` and `cargo fmt --check` clean.
- How to run what exists (verified this session): `openstation.cmd smoke`
  and `openstation.cmd doctor` (with `CARGO_TARGET_DIR` =
  `%LOCALAPPDATA%\openstation-target-verify`, the user's app being open)
  passed; `openstation-app --demo-menu plate` opens the station with the
  STEP plate, Program a plate armed, and clicks it.
- Next: template tags and Apply for backup routines; a plate's
  configurations in a backup; the user's own cutter chart and signal names;
  A32 robot base; MoveC arcs vs CAD circles.

### Session 2026-12-10 (c) — Multi-edge single path + hook instructions, polished icon tree, fixed-width panes & dockable OS windows

User: asked to select multiple straight/circular edges into ONE single path
where each edge has its own lead-in/out and full properties plus extra
instructions/calls from other modules before/after lead-in/out or approach;
make the left tree view look cleaner and more professional; fix the left pane
moving on its own when the main window is resized; and make all sections
dockable with their own window when undocked.
- Done:
  - `program.rs` & `archive.rs`: added `PathInstruction`, `PathStep::Instr`,
    and `StepRef::Instr` to `ProgramPath` with `.ostation` v4 persistence and
    verbatim RAPID statement emission in `push_path` (plus clipboard/paths/reach
    support).
  - `edgepath.rs`: added `HookPoint` (7 ordered injection hooks:
    `BeforeApproach`, `AfterApproach`, `BeforeLeadIn`, `AfterLeadIn`,
    `BeforeLeadOut`, `AfterLeadOut`, `AfterDepart`), `EdgeInstruction`,
    `EdgeSegmentSpec`, `MultiEdgePathPlan`, `available_module_procs`,
    `edge_segment_summary`, `plan_multi_edge_path_with`,
    `create_multi_edge_path` (station), and `create_multi_edge_path_in_backup`
    (backup cross-module procedure calls + RAPID instructions, one undo step),
    with 2 new unit tests.
  - `ui/edges.rs`: upgraded **From edges** with `Single edge | Face loop`
    mode, `Keep adding edges`, numbered **Picked edges** card (`^`, `v`, `×`,
    `Apply to all`), per-edge leads/direction/approximation/speeds/offsets
    editor, **Module instructions & calls** UI (`From module…` dropdown
    listing every `PROC` across all backup modules / station paths + custom
    RAPID statement box + hook-point selector), and numbered `#1`, `#2`, … 3D
    overlay pills with active gold edge highlighting.
  - `ui/tree.rs`, `ui/work.rs`, `ui/cell.rs`, `ui/browser.rs`: upgraded to a
    clean icon-driven tree with painted vector icons (`Program`, `Path`,
    `Call`, `J`/`L`/`C` motion pills, amber instruction chevron, RGB 3-axis
    WorkObject triad, reach-tinted Target crosshairs, `Module`, `Robot`,
    `Part`), full-width 22 px rows with subtle accent bar on selection,
    vertical hierarchy guide lines, right-aligned metadata badges clamped to
    the inner clip rect, compact backup status header card, and `?` drag-help
    tooltip button.
  - `ui/dock.rs`, `ui.rs`, `ui/ribbon.rs`, `ui/cell.rs`: built a full
    dockable layout manager (`DockPanel`: `PathsTargets`, `Station`,
    `Properties`, `Geometry`, `Program`, `Simulation`, `Robot`, `Controller`;
    `DockSlot`: `Left`, `Right`, `Bottom`, `Window`, `Hidden`). Fixed the
    left-pane drift bug by replacing shifting `size_range` panels with
    `exact_size` panels + custom interactive splitters whose stored widths
    (`left_width`, `right_width`, `bottom_height`) never change when resizing
    the main OS window. Undocked sections open in their own independent native
    OS windows (`show_viewport_immediate`) with one-click re-dock controls,
    close-to-redock behavior, and **View ▸ Panels ▸ Reset layout**.
  - E2E scenario `SC-M2-11` (`e2e/scenarios/SC-M2-11-multi-edge-hooks-and-docking.md`,
    `crates/openstation-app/tests/e2e_scenarios.rs`).
- Stubbed (honest): none.
- [UNVERIFIED]: live interactive dragging of undocked OS windows across
  monitors and interactive main-window corner resizing by hand; CI / macOS /
  Linux (no remote).
- Screenshots verified (Windows, local):
  - `--demo-work edges`: multi-edge `#1` / `#2` pills in 3D, `Picked edges (2)` card with `^ v ×` and `Apply to all`, `Editing #2 (Arc · 251.2 mm)`, full right-dock tab names unclipped.
  - `--demo-work calls --demo-menu dragcall`: polished station tree with painted icons, vertical guide lines, right-aligned badges (`19 · 2.12 m`, `×1`), no triangles on empty paths.
  - `--sample-cell`: compact `sample-cell` green-dot card, `Call tree | By module`, painted icons, vertical guides, zero duplicate widget IDs.
  - `--ribbon view`: View ribbon with `Reset layout` + `Overlays`, `[J]`/`[L]`/`[C]` move pills with right-aligned speed/zone badges, dock headers (`Undock` + `...`).
- Tests: **659 passed, 0 failed, 0 ignored** (`cargo test --workspace --target x86_64-pc-windows-msvc`),
  `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
  and `cargo fmt --check` clean.
- How to run what exists (verified this session):
  `cargo test --workspace --target x86_64-pc-windows-msvc` (659/0),
  `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`,
  `cargo run -p openstation-app --target x86_64-pc-windows-msvc` (or `openstation.cmd`).
- Next: interactive testing with the user's real RobotStudio backups and
  multi-monitor undocking; A32 robot base frame; MoveC arcs vs CAD circles.

### Session 2026-12-10 (b) — Hierarchical Paths & targets tree, empty-node fix, and OLP productivity tools

User: reported that the Paths & targets tree view was messy — paths and
processes should be nested under their parent tree, collapsible/expandable,
with no misleading disclosure triangle on empty nodes — and asked us to
research and proactively add useful OLP features.
- Done:
  - `ui/tree.rs`: shared tree widget primitives (`tree_node`, `section_header`,
    `tree_toolbar`, `paint_triangle`, `ExpandCmd`) that omit the disclosure
    triangle whenever a node has no children (keeping clean 14 px column
    alignment), plus live search filter + Expand all (`+`) / Collapse all (`−`)
    controls across every browser tree.
  - `program_ops.rs` (UI-agnostic domain module): cycle-safe call-tree builders
    (`station_call_roots`, `cell_call_roots`, `cell_routine_callees`), path
    length computation (`station_path_length_mm`, `cell_routine_length_mm`,
    `format_length`), and atomic one-undo-step OLP operations:
    `transform_targets_local`, `flip_targets_z`, `spin_targets_z`,
    `offset_targets_local_z`, `orient_path_along_tangent`,
    `create_path_from_targets` (with optional nearest-neighbor greedy sort),
    and `set_station_moves_props`.
  - `imported.rs` & `imported/pathedit.rs`: `ImportedCell::transform_targets_local`
    and `ImportedCell::set_moves_motion` for atomic multi-target local-frame
    transforms and bulk speed/zone updates on backup programs.
  - `ui/work.rs`, `ui/cell.rs`, `ui/browser.rs`: rebuilt Paths & targets
    (station & backup) and Station browsers with hierarchical parent→callee
    nesting (`main (Program)` → called paths → nested `PathCall` children →
    moves + `Other paths`; backup `Call tree` / `By module` toggle with
    recursive routine nesting and unique call-site IDs when a routine is
    called multiple times; collapsible work objects under `Targets` omitting
    triangles when empty; path length badges in `mm` / `m`; `Orient along path`
    in Path right-click menu; single-target **Tool orientation & standoff**
    controls in Properties).
  - `ui/selectview.rs`: expanded multi-selection Properties panel with bulk
    Flip Z (180°), Spin Z, Local tool-Z standoff shift (station & backup),
    Create path from targets (with nearest-neighbor option), bulk move
    speed/zone/`MoveJ`/`MoveL` (station & backup), and bulk 3D shape display
    mode.
  - `ui/ribbon.rs` & `ui.rs`: added **View ▸ Overlays** group (**Targets**,
    **Paths**, **Work objects**, **Grid**, **Reach envelope** from verified
    `kine::model::OffsetWristParams` shoulder height `d1` and max wrist reach,
    and **Follow robot** auto-IK on click); compacted `Panels` & `Settings`
    groups so the View ribbon fits cleanly at 1280 px.
  - E2E scenario `SC-M2-10` (`e2e/scenarios/SC-M2-10-hierarchical-tree-and-olp-tools.md`,
    `crates/openstation-app/tests/e2e_scenarios.rs`).
- Stubbed (honest): none.
- [UNVERIFIED]: live interactive clicking/expanding/filtering and clicking
  Overlay toggles by hand in the desktop window; CI / macOS / Linux (no remote).
- Screenshots verified (Windows, local):
  - Station nested calls (`--demo-work calls` & `--demo-work calls --demo-menu dragcall`): confirmed `main (Program)` → child paths, nested `Path_20` inside `Path_30`, NO triangles on empty `Path_10`/`Path_30`, length badges (`2.12 m`), collapsible `World` work object.
  - Backup call tree (`--sample-cell`): confirmed `Call tree | By module`, `main` → `GoHome`, `Seam_1` (`6 · 1.07 m · +2`), `GoHome` with zero duplicate widget IDs, collapsible `wobj0` / `wTable`.
  - View ribbon (`--ribbon view`): confirmed all groups including `Overlays` and `Settings` fit cleanly at 1280 px.
  - Target Properties (`--select Target_10`): confirmed **Tool orientation & standoff** controls (`Flip Z (180°)`, `-90°`/`-15°`/`+15°`/`+90°`, `Shift tool Z`).
- Tests: **655 passed, 0 failed, 0 ignored** (`cargo test --workspace --target x86_64-pc-windows-msvc`),
  `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
  and `cargo fmt --check` clean.
- How to run what exists (verified this session):
  `cargo test --workspace --target x86_64-pc-windows-msvc` (655/0),
  `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`,
  `cargo run -p openstation-app --target x86_64-pc-windows-msvc` (or `openstation.cmd`).
- Next: interactive testing with the user's real RobotStudio backups; A32
  robot base frame; MoveC arcs vs CAD circles.

### Session 2026-12-10 — 3D box selection, selection modes, and separate station vs robot program saving

User: wanted to drag-select targets/paths/3D shapes in the 3D viewport, choose
a selection mode (e.g. only paths / targets / 3D shapes), and save a station
file (`.ostation`) separately from exporting a robot program / controller
backup (`.tar`).
- Done:
  - `selection.rs` (UI-agnostic domain module): `SelectionFilter` (`All`,
    `Shapes`, `Targets`, `Paths`), `SelectionSet` (multi-selection across
    station objects, station targets, station path moves, backup targets,
    backup moves), `station_move_polylines` (shared between 3D drawing and
    picking), `pick_station_move`, `pick_shape`, exact 2D Liang-Barsky
    segment-rect intersection and `box_select` (left-to-right Window vs
    right-to-left Crossing), plus bulk `translate_objects`,
    `translate_targets` (one `Step::Batch` undo step), `delete_path_moves`,
    `hide_objects`, and `multi_selection_bounds`.
  - `ui/selectview.rs` + viewport/shell/ribbon/browser/cell/clip/context
    integration: `Tool::BoxSelect` (`B`, `Icon::BoxSelect` in Home ▸ Freehand
    and floating top-of-viewport **Selection bar**), `Ctrl+left-drag`
    marquee in Select tool, `Shift`/`Alt` add/remove, live Window/Crossing
    overlay with count badge, `Command::CycleSelectFilter` (`M`), clickable
    Selection mode filter in the viewport bar, Edit menu and status bar,
    `Ctrl+click` multi-select in 3D and browser, multi-selection highlighting
    in 3D for shapes/targets/paths (station and backup), and a
    Multi-selection Properties panel (Move by offset, Fit, Copy, Hide,
    Delete, item list).
  - Station vs robot program separation: `Command::Save` (`Ctrl+S`) and
    `Command::SaveAs` (`Ctrl+Shift+S`) always save `.ostation` station files
    even when a controller backup is open (never redirecting to `.tar`
    export); File menu clearly separates Station save from Robot backup /
    program export; `archive.rs` persists an optional `"backup"` block
    (`origin` + edited modules via `ImportedCell::restore_module_texts`) so
    reopening `.ostation` restores both 3D station geometry and the linked
    backup with unsaved RAPID edits (or falls back cleanly with a load note
    if the backup moved); `guard.rs` saves `.ostation` cleanly on leave.
  - E2E scenario `SC-M2-09` (`e2e/scenarios/SC-M2-09-box-select-and-station-save.md`,
    `crates/openstation-app/tests/e2e_scenarios.rs`).
- Stubbed (honest): none.
- [UNVERIFIED]: live interactive mouse dragging and native OS Save dialogs by
  hand; CI / macOS / Linux (no remote).
- Tests: **649 passed, 0 failed, 0 ignored** (`cargo test --workspace --target x86_64-pc-windows-msvc`),
  `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
  and `cargo fmt --check` clean; smoke screenshot verified.
- How to run what exists (verified this session):
  `cargo test --workspace --target x86_64-pc-windows-msvc` (649/0),
  `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`,
  `cargo run -p openstation-app --target x86_64-pc-windows-msvc` (or `openstation.cmd`).
  In the app: use the top Selection bar (`All` / `3D shapes` / `Targets` / `Paths`
  + `Box select` or `B` / `Ctrl+drag`), and `File ▸ Save station` (`Ctrl+S`)
  independently from `File ▸ Export robot backup…` / `Export program (.tar)…`.
- Next: interactive mouse verification with the user's real backups; A32
  robot base frame; MoveC arcs vs CAD circles.

### Session 2026-12-09 (e) — a backup opens in the station's window

User: a program imported from a RobotStudio backup could not be edited and
the window switched to a different UI; the UI should be the same
whatever the source is — and asked for speed.
- Done: the backup panel uses the station's tabs, order and names
  (Properties, Geometry, Program, Simulation, Robot; Backup became Program ▸
  Backup), and opens on Properties (`CellTab` default Edit, was Run); the
  Browser tab is "Paths & targets" in both; the backup tree lists every
  routine flat as "name · n moves" with numbered moves like station rows
  (open when the task has at most 8 routines), modules in their own section,
  targets under their work objects in the virtualized list (the separate
  Work objects section folded into it); no idle banner over the 3D view;
  Sync to RAPID in the ribbon in both modes (with a backup it says its RAPID
  is written as edits are made); Auto-configure takes Repeat path's slot with
  a backup, so the Home ribbon keeps its width.
- Screenshots reviewed (sample backup): the window after opening
  (Properties, the Paths tree), Program ▸ Paths with a move selected, the
  Home ribbon fitting 1280 points.
- Tests: 642 passed, 0 failed; clippy `-D warnings`, `fmt --check` clean.
- [UNVERIFIED]: the user's own RobotStudio backups in the new layout by
  hand (they open and build in tests of earlier sessions; the layout is
  shared code). Edits a backup cannot take (an expression target, a
  stationary tool) stay refused as before, with the reason.
- Next: Repeat path for a backup's routine; the Station tab's contents
  with a backup.

### Session 2026-12-09 (d) — code to station, align to a frame, where a click snaps

User: sync from the Code (virtual controller) side to the station, not
only station to code; move and align geometry relative to a custom frame
(a target, a work object, …) in position and orientation — e.g. a vertex
of a part onto a target in the target's orientation — and the same for
paths; the 3D view shows no snapping indicator (the user wants to see,
before clicking, exactly where the object will snap).
- Done: `codesync` (`AppState::sync_from_rapid` / `sync_from_code`: the
  module built by the backup toolchain — `imported::build_texts`, new —
  into work objects, targets, the robot tool with its `tload`, paths from
  procedures with calls (`CellRoutine::order`, new), `main`'s order or a
  `MainPath`, pinned configurations where the station would write others
  (`program::written_target_confs`, shared with `generate_source`), one
  undo step (`Step::TargetFrame`, `Station::set_target_frame`), a report of
  what stays in the code; `RapidCode::station_from` so the status reads in
  sync, saved as an optional `.ostation` key). UI: Code ▸ To station,
  Controller ▸ Synchronize, Program ▸ RAPID button, Ctrl+Shift+U, a report
  card. `align` (frame maths: position / orientation / both, flip, turn,
  offset; `FrameChoice` over world, objects, targets, backup targets and
  work objects, picked points; `align_object_to`; `transform_path` moves a
  station path as one body) and `ui::align` (window, Pick in 3D with axes,
  preview of both frames and the landed box / path line; Geometry ▸ Align,
  Ctrl+Shift+G, right-click on parts, paths, backup routines). `ui::snapview`
  (the snap computed under the pointer each move while a point is picked:
  face outline, corner / edge / hole rim taken, snapped point, target frame,
  label; snap-mode bar at the top of the view; `viewport::snap::
  {face_outline, snapped_circle}`, `AppState::snap_face_outline`). E2E
  SC-M7-11.
- Found and fixed on review: the interface font has no `▸`, `→`, `●` —
  eight older messages, my new texts and the call-loop message showed
  boxes, the backup target list's reach dot too; a test now checks every
  interface character against egui's bundled fonts. Scripted pointer runs
  lost the pointer to the real mouse once the window opened under it (and a
  first fix that filtered pointer events dropped the script's own events
  when eframe carries input over) — the script now re-sends its position
  each frame. The Geometry ribbon ran off 1280 px with Align: its View
  group keeps Fit only (the rest is on the View tab).
- M5 acceptance 1 ticked: SC-M5-02 (four targets on the table fixture, a
  path, Synchronize to RAPID, v200 → v50 in the text, To station: the
  rows read v1000/v200/v50/v200, no target moved, the run is longer, code
  and station in sync). Conflicts now ask which side wins (Synchronize to
  RAPID over hand-edited code; To station over a changed station).
- Tests: 642 passed, 0 failed (`cargo test --workspace`, Windows, this
  session; 627 before); clippy `-D warnings` and `fmt --check` clean.
- Screenshots reviewed (debug build, verify folder, scripted pointer): the
  Place tool over the plate's corner (Vertex: outline, corner, frame,
  "Vertex · Plate [1750.00, 100.00, 730.00] mm"), over the STEP plate beside
  a hole (Circle centre: the rim, the exact centre [1600, 250, 730]), the
  Align window with the plate's corner onto Target_40 (flip, 30°: "moves
  158.11 mm and turns 30.00°", both frames, the landed box), a path aligned
  onto a picked frame (90°), Code to station after an edit in the Code tab
  (report: 1 target changed, a WaitTime stays in the code), the Controller
  and Geometry ribbons at 1280 points.
- [UNVERIFIED]: a person clicking Pick in 3D and Apply with the mouse
  (the scripted runs hover only; the picking and applying logic is covered
  by unit and E2E tests); Code to station on a hand-written module with
  several tools or robot-held work objects beyond the unit tests' cases.
- How to run (verified this session): `openstation.cmd` — `test` 641/0
  (before SC-M5-02 was added; `cargo test --workspace` 642/0 after),
  `smoke` passed (window opened and closed), `doctor` all ok (sources).
  In the app: Code ▸ To station; Geometry ▸ Align; the Place tool (T) shows
  the snap preview.
- Next: arm-link collisions; parameter hints in the Code tab; Code to
  station for robot-held work objects and stationary tools; A32 from the
  user.

### Session 2026-12-09 (c) — copy/paste everywhere, calls and drag and drop, reach check, dialogs, unsaved work, View tab

User: copy and paste paths, targets and any objects; drag and drop
process and path shortcuts into each other in the Program section; file
dialogs instead of text boxes; a follow-up on the theming and UI tidying
still missing; features an industrial user needs; and (mid-session) an automatic
check in the simulation phase that the robot reaches and follows each path
with the best configurations, trying earlier targets' configurations and
suggesting configurations where it cannot.
- Done: system clipboard on Windows (`osclip`, ADR-012 — eframe's
  clipboard feature refused: BSL-1.0 crates; first `unsafe` code, one
  module, SAFETY comments, real-clipboard round-trip test); `clipboard`
  (copy/cut/paste/duplicate of objects, targets, paths, steps, within and
  between stations; a backup's moves/routines/targets as RAPID text, build
  checked; RAPID from other programs pastes into a backup); `PathCall`
  (calls between paths in the model, RAPID, reverse, rename, delete, loop
  refusal, `.ostation` 4); drag and drop in the Paths & targets tree, the
  path editor and a backup's Program tree; `reach` (the check made with
  every station simulation and on Reach check; ConfL rule VERIFIED from
  the RW 6 manual §1.55 and §3.20 p. 1651; A39; written robconfs now from
  the same walk; Apply pins configurations) and the backup Run tab's check
  (auto-configure over the run's routines); file dialogs (backup Export
  tab, Export window, Open path, Save view image, Export geometry STL/OBJ
  — `station_model::export` —, Code Open/Save module); unsaved-work
  question, `*` title, autosave and recovery (`recovery`, `ui::guard`);
  View ribbon tab, theme button, Edit menu, Home ▸ Clipboard, Undo/Redo
  icons, one-line panel tabs, a Home ribbon that fits 1280 px, a 3D
  gradient background. E2E SC-M7-10.
- Tests: 627 passed, 0 failed (`cargo test --workspace`, Windows, this
  session; 601 before); clippy `-D warnings` and `fmt --check` clean.
- Screenshots reviewed (debug build, verify folder): the tree after a
  scripted drag of a path onto a path (dark and light: "Path_30 now calls
  Path_20", `→ Path_20` in the tree and the editor), the reach card (19 of
  19 as planned on the edge path; first version flagged an axis-1
  quadrant change as "arm turns over" — fixed to compare cfx only), the
  backup Run tab's check (Seam_1: pStart, pEdge reached in another
  configuration), the View tab, the unsaved-changes question, a copy-paste
  of the demo plate (Plate_2, selected). Fixed on review: the Home ribbon
  ran off a 1280-pixel window; panel tabs were shortened to "Prop…".
- [UNVERIFIED]: copy/paste with other programs on macOS/Linux (in-app
  only there); autosave's left-behind detection off Windows; the native
  dialogs and a person dragging with the mouse (scripted pointer events
  and the hook cover the logic); a controller running a program whose
  robconfs came from the walk (A29-like: confirm on a RobotStudio VC).
- How to run (verified this session): `openstation.cmd` — see the
  launcher check at the end of this entry.
- Next: arm-link collisions; parameter hints in the Code tab; the same
  clipboard bridge for macOS/Linux (or BSL-1.0 approval); A32 from the user.

### Session 2026-12-09 (b) — launch failed on a stale build cache; launcher guard

User: `openstation.cmd` failed with 12 errors (E0432/E0433: `curves`,
`toolpath`, `shapes` not in `station_model`, `edges` not in `viewport`)
right after the ribbon commit. Cause (decisions.md, "Launcher: sources put
back with older dates"): the launcher's debug cache held station-model and
viewport compiled at 08:48 from older files, and the current files, dated
2026-12-07/08, looked older than that build to cargo. Done: cleared the
debug cache of the ten workspace crates (third-party crates kept) and
rebuilt exactly as the launcher does (71 s, all nine crates of the app
compiled); the debug app starts with the ribbon (screenshot). Launcher
guard in `scripts/openstation.ps1`: a SHA-256 record of every file under
`crates\` after every build attempt; before the next, the packages of files
changed with an older date are cleaned; `doctor` row `sources`; help note.
Verified through `openstation.cmd` in a separate build folder (the user's
OpenStation was running from the default one): the morning situation
(cache from other content, file back with its old date) is caught and the
build succeeds; plain cargo reports Fresh for a changed file kept at its
old date (negative control); a build failing at its last step (exe locked)
followed by a restore is caught; repeat builds compile nothing (3-5 s);
`openstation.cmd smoke` passes (Code tab screenshot); `openstation.cmd
test`: 601 passed, 0 failed. The first design wrote the record only
after successful builds; the test showed a build failing at its last step
then hid a later restore, so it was changed before commit. A slip in my
test harness (a `[string]` parameter turned `$null` into '') wrote an empty
lib.rs twice during the test; the harness restored the original bytes and
date, and git shows the file unchanged. Not done / [UNVERIFIED]: the same
guard in `openstation.sh` (no POSIX shell here). station-model was cleared
from the user's debug cache once more after an early test run, so the next
launch compiles it again (about a minute).
Also found while checking the docs: text written by my PowerShell doc
scripts was garbled (UTF-8 read as Windows-1252, so an em dash became three
other characters), because Windows PowerShell 5.1 reads a .ps1 saved without
a byte-order mark in the ANSI code page. Repaired in the docs of 027397e
(c017ec7: 36 lines, each exactly its garbled line repaired) and, from an
earlier session, in the comments of kine/src/path.rs (4eeae62: comments only;
clippy and the kine tests pass). A scan of every tracked text file finds no
other case. Doc scripts are now kept ASCII-only or read as UTF-8 explicitly.
### Session 2026-12-09 (a) — ribbon interface, Code tab with IntelliSense, Controller tab

User: it should look like finished end-user software — a ribbon with Home,
Geometry, Controller and Code, the Code tab with IntelliSense recommending
routines from other modules — and at least four or five more useful
features. Done: ribbon (`ui/ribbon.rs`, painted icons `ui/icons.rs`, menu
row in `ui/shell.rs`); Code tab (`ui/code.rs`, `codeassist.rs`: index over
every module, completion with module and line, F12 definition, Ctrl+F
find, format, check with a problems list, apply, run, outline;
`rapid_core::target::rw6_catalog`); Controller tab (`ui/controller.rs`:
motors, Auto/Manual, speed override, program pointer, Start/Stop, event
log); Simulation panel (`ui/simview.rs`); extras: tool collision check
(`collision.rs`), measure distance, save view image, event log, problems
list. E2E SC-M7-09. Tests: 601 passed, 0 failed (`cargo test
--workspace`, Windows, this session); clippy `-D warnings`, `fmt --check`
clean. Screenshots reviewed: every ribbon tab on the demo station, Code
and Controller on the sample cell, the completion list (`--demo-menu
complete`: TorchOn/TorchOff from Service.sys offered in MainModule),
Measure (`--demo-menu measure`, two scripted clicks: 297.82 mm), Tool
collisions (`--demo-menu collisions`: none in 938 positions). Fixed on
review: ribbon groups took the full width (only one showed), code wrapped
under the line numbers, the controller panel overlapped the 3D view, the
Motors button showed the action instead of the state, the completion list
was see-through. [UNVERIFIED]: Save view image (click only, no test);
collisions of the arm's links (not built). Not done: parameter hints in
the editor; a real controller behind the Controller tab (M6). Next: A32
from the user; arm-link collisions; parameter hints.
### Session 2026-12-08 (z) — RobotMaster-style orientation optimizer, 3-point work object, modern look

Done: `optimize.rs` (turn map, DP profile, verdict, station and backup
plans, apply in one undo step with robconf for backups); `workflow::
frame_from_points` + `AppState::work_object_from_points` +
`ImportedCell::add_work_object`; UI `ui/optimizer.rs` (map, pins, verdict,
joints chart), 3-point window, `ui/kit.rs` and the refreshed theme
(segmented tabs, cards, toolbar groups, accent Run). E2E SC-M7-08. Tests:
594 passed, 0 failed (`cargo test --workspace`, Windows, this session); clippy `-D warnings`, `fmt
--check` clean. Screenshots reviewed: optimizer (station, backup, light
theme), 3-point window. Not done: tool tilt (lead/lag) optimization,
collision checking, external axes. Next: collision check along paths;
tool geometry from a part; A32 from the user.
### Session 2026-12-08 (y) — program package .tar without a backup, tidier panels

User 2026-12-08: create the .tar file on its own, without needing an old
.tar file, and the UI looked too messy. Done: `AppState::write_program_tar`
(program package: module, .pgf, index, README; reopens in OpenStation,
builds, runs) as the Export window's default; Browser **+ Add** menu;
one-line move lists with a selected-move form (station and backup alike);
toolbar with a View menu, steps only when snapping. E2E SC-M2-08 extended
(package written with no backup, reopened, built, simulated). Tests: 587
passed, 0 failed (`cargo test --workspace`, Windows, this session); clippy
`-D warnings`, `fmt --check` clean. Screenshots reviewed: Paths tab,
Export window. [UNVERIFIED]: a FlexPendant loading the .pgf (A38), a
controller restoring an edited backup (A29). Next: tool geometry from a
part; Repeat path for backup routines; A32 from the user.
### Session 2026-12-08 (x) — robot tool, program from scratch to a controller .tar

User request 2026-12-08: a customizable robot tool (saved, drawn in 3D),
and the RobotStudio-style flow: empty station → geometry → targets
(Create target, AutoPath with its options) → visual programming with
nesting → Synchronize to RAPID → export to a .tar. Design: decisions.md
"Robot tool, program-from-scratch flow, export into a controller backup —
2026-12-08". No new dependency; `backup` gains a public tar builder.

- Done: `robot::ToolDef` + `RobotInstance::{set_tool, tcp_world,
  flange_for_target}`, tool in New station / Robot tab / archive / RAPID /
  simulation / teach / edge paths; New station empty by default;
  `workflow.rs` (`create_target`, `pattern_path`, `sync_to_rapid`,
  `rapid_status`, `write_into_backup`); `toolpath` start/end offset and
  Linear/Constant approximation; `Irc5Backup::without_files`, folder → tar
  export, `tar::build`; `ImportedCell::only_program_module`; UI
  `ui/programming.rs`, RAPID tab as code section; shortcuts Ctrl+Shift+A /
  Ctrl+Shift+P / Ctrl+Shift+Y / Ctrl+E. E2E SC-M2-08; SC-M7-02 now checks
  the folder → .tar export it used to refuse; SC-M2-07 asks for the table.
- Tests: 586 passed, 0 failed (`cargo test --workspace`, Windows, this
  session); clippy `-D warnings`, `fmt --check` clean.
- Screenshots reviewed (release): New station with tool, Robot tab with the
  tool drawn, Create target, Repeat path, Export, From edges options.
- Stubbed / not done: Repeat path for a backup's routine (station paths
  only); tool geometry from an imported part (a generic shape is drawn).
- [UNVERIFIED]: a controller loading the written .tar (A29, A37); CI.
- How to run (verified this session): `openstation.cmd`, File ▸ New station.
- Next: tool geometry from a part; Repeat for backup routines; A32 (robot
  base) from the user.
### Session 2026-12-07 (w) — editing a backup's paths, themes, changeable shortcuts, target orientation fix

The user asked for a tidier UI, themes, shortcuts, and could not edit,
add targets to or move paths of an imported ABB backup. Mid-session they
reported that the robot matched a target's position but not its
orientation. Design: decisions.md "Backup path editing, themes,
changeable shortcuts, targets are tool frames — 2026-12-07". No new crate,
no new dependency.

- Done:
  - **Target orientation fix**: a station target is now the tool frame
    (as a robtarget); the robot's TCP takes its whole pose. Root cause:
    targets stored Z-out-of-surface and the flange put on target ∘ Rx(π)
    (frames flipped). Station format v3; v1/v2 targets turned on load
    (same RAPID). Tests `state::the_robot_takes_each_targets_position_and_orientation`,
    `archive::targets_of_older_files_are_turned_into_tool_frames`.
  - **Backup path editing** (`imported/pathedit.rs`, `cellpaths.rs`,
    `ui/cell/path.rs`): insert/teach/place/remove/reorder moves,
    MoveJ↔MoveL, split/join MoveC, retarget, reverse, speed/zone for all,
    move/turn the whole path (panel and gizmo `Subject::CellRoutine`),
    add/delete a path, add a call; Browser right-click menus. E2E SC-M7-07.
  - **Themes** (dark/light/high contrast, accent, size) and **changeable
    shortcuts** (`settings.rs`, `ui/keys.rs`), Path menu, grouped tabs.
- Tests: 579 passed, 0 failed (`cargo test --workspace`, Windows, this
  session); clippy `-D warnings` and `fmt --check` clean.
- Screenshots reviewed (release): Paths tab dark and light, Preferences in
  high contrast, Keyboard shortcuts window, demo robot on Target_40.
- [UNVERIFIED]: a controller loading an edited backup (A29); CI and
  macOS/Linux (no remote).
- How to run what exists (verified this session): `openstation.cmd`, or
  `cargo run --release -p openstation-app --target x86_64-pc-windows-msvc
  -- --sample-cell --select pEdge --tab path` to open the sample backup on
  its path editor.
- Next: ask the user about the robot base (A32); edge picking on the
  user's real parts; SetDO/PulseDO lowering.
### Session 2026-12-07 (v) — programming from scratch: New station, several paths, Geometry tab, paths from part edges

This session answers the user's 2026-12-07 request. The Geometry tab
needed shapes and basic moving and aligning. The Program side needed a
tree of every path, paths made from the edges of parts in 3D (targets
made automatically, lead-in/out, direction), and the same features with a
backup open or in a new station. **File ▸ New station** was also missing:
it asks for the robot. Design: decisions.md "Programming from scratch:
new station, paths, shapes, paths from part edges — 2026-12-07". No new
crate, no new dependency.

- Done:
  - **File ▸ New station (Ctrl+N)** (`modeling::NewStation`,
    `AppState::new_station`): name, robot (verified models only: IRB
    4600-40/2.55), RobotWare, base, optional table; one empty path; the
    name is in the title and the archive.
  - **Several paths** (`program::ProgramPath`; `paths.rs`):
    - one PROC per path, called from main in order;
    - add, rename, delete (with unused targets), reverse, reorder, in/out
      of main, one speed/zone for all moves, add a move, teach MoveJ/MoveL
      in a work object;
    - simulate one path or main;
    - all journaled (`Step::Program`, `Step::Batch`).
  - **`.ostation` 2.0**: paths and the station name; 1.0 still loads (its
    rows become Path_10).
  - **Geometry tab** (`modeling.rs`, `ui/shapes.rs`, `station_model::shapes`):
    - box/cylinder/cone/sphere with exact rims;
    - work objects;
    - move/rotate by amounts;
    - align per axis on exact bounds (`exact_world_bounds`: mesh vertices
      in f64 widened to full circles' true extent), with presets and a
      default reference of the part underneath;
    - place point to point with face mating.
  - **Paths from part edges** (`edgepath.rs`, `ui/edges.rs`,
    `station_model::{curves, toolpath}`, `viewport::edges`):
    - picking: edge picking with hover, one-click face loops,
      Shift/Ctrl picking;
    - geometry: chaining into contours; exact arcs from CAD circles;
    - options: direction/start, line/arc leads in or out, overlap,
      approach/depart, speeds/zones, tool turn, work object;
    - preview: live 3D preview with arrows, stops and unreachable rings,
      with a reach check for the backup's own tool when a backup is open;
    - Create is one undo step.
  - **Into a backup**: `ImportedCell::{name_free, add_routine}` and
    `AppState::create_edge_path_in_backup`:
    - robtargets before the module's first routine, the PROC before
      ENDMODULE (kernel A8), lines ending as the module's do;
    - refused if the build breaks;
    - module/tool/work object default to what the backup's moves use most
      (`backup_defaults`).
  - **UI**:
    - Browser **Paths & targets** tree with context menus;
    - Program ▸ Paths / From edges / RAPID;
    - the Edges tool (P);
    - the backup panel gains Geometry and From edges;
    - `--demo-work new|geometry|edges|path`;
    - 211 new UI strings (`WorkText`).
  - **Fixed**: targets placed by clicking were stored as the tool frame,
    so the program's tool pointed out of the part. SC-M2-03 now asserts the
    tool frame.
  - Tests: 14 new unit tests (paths 4, modeling 5, edgepath 3, archive 1,
    arc helper 1), plus new tests in `station_model::{shapes, curves,
    toolpath}` and `viewport::edges`. E2E **SC-M2-07** (new station →
    shapes → align → edges path with leads → build → simulate →
    save/reopen → undo) and **SC-M7-06** (sample backup → plate on wTable →
    edges path into Seams.mod with tTorch → build → run the new PROC →
    export adds lines only, CRLF → reopen → undo). A wrong expectation in
    the new program test (a path run alone is not always faster than
    main) was corrected to check which moves ran.
- Verified (real output, local Windows):
  - `cargo test --workspace` **555 passed, 0 failed** (e2e_scenarios 14
    passed). It ran in a separate target folder: the user's running debug
    app held the default one's exe.
  - `cargo clippy --workspace --all-targets -- -D warnings` exit 0;
    `cargo fmt --all -- --check` exit 0.
  - Release screenshots (scratchpad, not committed):
    - `--demo-work new`: the New station dialog;
    - `--demo-work geometry`: the Geometry tab with Align defaulting to the
      plate under the boss;
    - `--demo-work edges`: 2 contours, 19 moves, 1651.3 mm, "The robot
      reaches every move", arrows on plate and rim;
    - `--demo-work path`: Path_20 with 19 moves in the tree and the editor,
      robot mid-path, "Simulation finished: 18.95 s virtual cycle time";
    - `--sample-cell --tool edges --tab edges`: backup panel defaulting to
      Seams.mod and tTorch.
- [UNVERIFIED]:
  - A person clicking edges and the Geometry buttons with a mouse: the
    screenshots are driven by `--demo-work`, which calls the same
    functions the buttons call; real pointer picking of edges was not
    scripted.
  - A controller loading a backup with an added procedure (A29, as for
    every exported backup).
  - Edge picking on the user's real SAT/STEP parts (only shapes and the
    synthetic plate tested).
  - CI and macOS/Linux (no remote).
- How to run what exists (verified this session): `openstation.cmd`. Then:
  - File ▸ New station → Create;
  - Geometry tab → Create shape (a box on the table);
  - press P, click the box's top edge → Create path;
  - Browser ▸ Paths & targets → right-click the path → Simulate this path.

  Or see it at once:
  `openstation-app --demo-work path --smoke-shot shot.png` (release exe).
- Next:
  - Ask the user about the robot base (A32).
  - Edge picking on the user's real parts.
  - A move's tool/work object per path.
  - MoveC arcs vs CAD circles.
  - SetDO/PulseDO lowering.

### Session 2026-12-05 (u) — shell conveniences: Open recent, right-click menu in 3D, hover highlight

This session continues the user's request to make it industry-ready software, with no need to ask for permission. Design: decisions.md "Shell conveniences: Open recent, right-click menu, hover — 2026-12-05". No new crate, no new dependency.

- Done:
  - **File ▸ Open recent** (`openstation_app::recent::RecentFiles`):
    - the last 10 backups, stations and parts opened, saved or imported, newest first, without duplicates;
    - numbered entries with the full path on hover, and Clear the list;
    - a missing file is dropped, with a status message, when picked;
    - stored in the per-user settings folder; smoke runs keep the list in memory.
  - **Right-click in the 3D view** (`ui/context.rs`). It selects what is under the pointer, then opens its menu:
    - parts: Move/Rotate/Scale, Fit selected, Display ▸ mode, Hide, Show only this, Delete;
    - station targets: Move/Rotate, Move the robot here, Fit selected, Delete;
    - a backup's targets and work objects: Move/Rotate, Fit selected;
    - empty space: Fit all, Views ▸, Import part, Place target;
    - Show everything, whenever something is hidden.
    Entries show their shortcuts and go through `run_command`. Visibility actions are `AppState::{hide_object, show_only, show_all}`. Left- and right-click share one `select_at`. "Move the robot here" shares `move_robot_to` with the Robot tab.
  - **Hover highlight.** A hovered part is tinted toward light blue; a hovered station target gets a bigger triad and a light-blue cross. The name label is drawn beside the pointer.
  - **`--demo-menu context|recent|hover|hide`** (dev): real pointer events through the input hook, at places the UI reports while laying out.
  - Tests: 4 `recent` unit tests (order, dedupe, cap, persistence; relative paths and junk lines; an unwritable store; the store's location) and 1 `state` test (hide / show only / show everything, and what picking then hits).
- Verified (real output, local Windows):
  - Gate: `cargo test --workspace` **519 passed, 0 failed**; `cargo clippy --workspace --all-targets -- -D warnings` exit 0; `cargo fmt --all --check` exit 0.
  - Release screenshots, all from the final build:
    - `--select Plate --demo-menu context`: the Plate menu with W/E/R/F/Delete shortcuts.
    - `--demo-menu hide`: right-click, then Hide; the Plate is gone, its Browser box unticked, the status reads "Hid Plate (Show everything brings it back).", and nothing is selected.
    - `--demo-menu hover`: the Table tinted, with its name at the pointer.
    - `--open …step --open …sat --demo-menu recent`: Open recent lists the SAT, then the STEP, then Clear the list.
  - After those runs, `%APPDATA%\OpenStation\recent.txt` did not exist: smoke runs did not write the user's list.
- [UNVERIFIED]:
  - The list saved and read back across two real (non-smoke) runs. That is unit-tested against a temp folder only; I did not start the app interactively.
  - The menu on a backup's target, and on a station target, which were not screenshotted (same code path as a part's, different entries).
  - macOS/Linux settings paths (no machine).
- How to run what exists (verified this session): `openstation-app --select Plate --demo-menu context --smoke-shot shot.png` (the release exe) shows the menu. In normal use, right-click a part in the 3D view, or open **File ▸ Open recent**.
- Next:
  - Ask the user about the robot base (A32).
  - MoveC arcs vs CAD circles.
  - SetDO/PulseDO lowering.
  - A Show/Hide entry for backup work objects.

### Session 2026-12-05 (t) — SAT 7.x exact-CAD import (ADR-010 decision 2)

The third of the next parts the user approved, which they made conditional: skip SAT if reading or editing it needs a licence. Licence check: the public SAT 7.0 chapter calls the format open to applications not based on ACIS and carries no licence notice, so reading needs none as far as found. OpenStation only reads SAT. Design and evidence: decisions.md "Exact-CAD SAT reader (ADR-010 decision 2); reference log — SAT 7.0; A36". No new crate, no new dependency.

- Done:
  - **`station_model::sat::read`** (own reader):
    - Tokenizer: pointers, counted strings, subtypes, sequence numbers, end and history markers.
    - Header: versions 700–799 only, unit in mm.
    - Topology walked along guarded `next` chains; body transforms applied.
    - Faces on planes, cylinders and circular cones, bounded by lines, circles and ellipses.
    - Every face's boundary is checked against its surface; anything else is skipped with its reason.
    - Reads both the chapter's record layout and AutoCAD's (A36).
  - **Shared tessellation.** The STEP module exposes, inside the crate only, its surface and curve types, `tessellate`, `sample_edge` and `assemble`, so SAT faces become the same watertight mesh, CAD outline and exact circles. STEP's behaviour is unchanged.
  - **`station_model::sat::sample`**: a synthetic plate writer in three layouts, with tweaks for tests. `e2e/samples/plasma-plate.sat` is the north-star plate in AutoCAD's layout.
  - **Import wiring:**
    - `import::Format::Sat` (`.sat`);
    - the File ▸ Open / Import filters, drag-drop and `--open`;
    - texts now say "exact CAD" (STEP or SAT) instead of STEP only.
  - Tests:
    - 8 unit tests: three layouts give one mesh, closed and outward with bit-exact circles; inch units; the chapter's transform; a mirroring transform refused; an unknown unit noted; versions and broken files refused; a spline face skipped; a boundary off its surface skipped; the tokenizer; the committed sample.
    - 1 importer test (SAT and STEP give the same circles).
    - E2E **SC-M2-06** (bit-exact hole-centre snaps from the SAT file).
- Verified (real output, local Windows):
  - Gate: `cargo test --workspace` **514 passed, 0 failed** (28 suites); `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo fmt --all --check` exit 0.
  - E2E suite: 12 passed.
  - The user's real AutoCAD SAT part, by a local probe deleted before commit (counts only): 14 of 14 faces, 0 skipped, 16 exact full circles, every mesh edge used once each way, positive volume, 41 ms.
  - Release screenshots (scratchpad):
    - the user's part opened with `--open`: "Exact CAD: 16 circular edges";
    - the committed sample: 652 triangles and 8 exact circles, the same as its STEP twin.
- [UNVERIFIED]:
  - SAT files from writers other than this one AutoCAD (A36).
  - SAT versions other than 700, which are refused by design.
  - Dropping a `.sat` by hand: it goes through the same `import_path` as `--open`.
- How to run what exists (verified this session): `openstation-app --open e2e\samples\plasma-plate.sat --place 1450,100,720` (the release exe; I verified it with `--smoke-shot`). The same arguments after `openstation.cmd run --release --` should work, but I did not re-run the script this session. Then pick **Place target** (T) and the **Circle centre** snap, and click beside a hole.
- Next: a recent-files list; viewport right-click menu; hover highlight; MoveC arcs vs CAD circles. Ask the user about the robot base (A32): the 149 axis-1 offsets point at it.

### Session 2026-12-05 (s) — auto-configure a routine (preview, one undo step)

The second of the next parts the user approved. Design: decisions.md "Auto-configure a routine — 2026-12-05". No new crate, no new dependency.

- Done:
  - **`ImportedCell::auto_configure(routine, seed)`**:
    - Walks the routine's moves in written order: MoveJ to the written configuration; MoveL/MoveC followed in 5 mm / 2° steps from the current axes; MoveAbsJ from its written axes (new `CellMove::joints`). The start pose comes from forward kinematics with the current tool.
    - One row per target whose arrival differs, with: class (arm / axis 1 / wrist / unreadable), the move it is reached from, blocked (arrives differently / also a MoveJ destination / not a literal), whether the model can stand in the written configuration, whether other routines share the target, and `suggested`.
    - Counts: followed, to declared targets, arriving as written, MoveJ mismatches. Skipped moves carry a reason.
  - **`ImportedCell::set_target_confs`**: a batch robconf write, one undo step. `set_target_conf` (the chooser's Use) now uses it.
  - **UI**: Tools ▸ Auto-configure routine (Ctrl+K; listed in F1) or the routine section in Properties. It contains:
    - Preview, a summary, the model warning (A32), and skipped moves (hover for reasons);
    - Select suggested / all / none;
    - rows with a checkbox, a name link that selects the move, written vs arriving conf, and details;
    - Write N.
    The section opens scrolled into view. `--auto-conf` flag for verification shots.
  - **Fix**: fixed-height lists inside the side panel collapsed to 64 px near the bottom of a long panel (egui sizes a nested scroll area from the visible remainder). Every one now sets `min_scrolled_height`.
  - E2E **SC-M7-05**; unit tests `auto_configure_proposes_the_arrivals_and_writes_them_in_one_step` and `auto_configure_goes_on_from_a_move_abs_j`. `cell_report --auto-conf` probe (counts only).
- Verified (real output, local Windows):
  - Gate: `cargo test --workspace` **504 passed, 0 failed** (28 suites); `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo fmt --all --check` exit 0.
  - E2E suite: 11 passed.
  - Release screenshot (scratchpad) of `--sample-cell --select pEdge --auto-conf`: "5 linear/circular moves followed, 4 of them to declared targets: 2 arrive as written; 2 targets reached in another configuration (0 suggested)". Rows: pStart and pEdge `[0, 0, 0, 0] to [-1, 0, -1, 0]`. The model warning is shown. The Run tab was re-checked after the list-height fix.
  - Probe on the user's backups (counts only):
    - Larger: 730 followed, 581 as written. 149 proposals, all axis-1 where the model cannot stand in the written configuration, so none is pre-selected. 25 of 122 MoveJ do not match exactly.
    - Smaller: 31 followed, 30 as written, 1 wrist-only row, 9 routine-first MoveL skipped.
- [UNVERIFIED]:
  - Clicking Write by hand. The click path is the same `set_target_confs` call SC-M7-05 drives.
  - Whether a controller accepts the configurations OpenStation would write (A29; A32 for the model's base frame).
- How to run what exists (verified this session): `openstation.cmd run --release -- --sample-cell`. Click pEdge in 3D and press **Ctrl+K**; the Auto-configure section opens with its preview. Tick rows and press **Write**; **Ctrl+Z** undoes. I verified it with `--select pEdge --auto-conf --smoke-shot`, not by hand.
- Next: SAT parts (ADR-010 #2, skipped if reading SAT needs a license); a recent-files list; viewport right-click menu; MoveC arcs vs CAD circles. Ask the user about the robot base (A32): the 149 axis-1 offsets point at it.

### Session 2026-12-05 (r) — transform gizmo, one undo history, industry UI shell

The user asked for the next parts (drag targets in 3D, auto-configure a routine with a preview, SAT parts unless a license is needed), and for a modern, less messy, industry-ready UI where 3D objects can be moved, rotated and scaled by dragging. They gave me autonomy over how. This session built the drag-and-undo foundation and the shell. Design in decisions.md **ADR-011**. One new dependency: `rfd` (native file dialogs).

- Done:
  - **`viewport::gizmo`** (UI-agnostic math): Move (arrows, plane squares, view-plane centre), Rotate (axis rings with front/back halves, view ring, edge-on tangent fallback), Scale (axis boxes, uniform centre). Screen-constant size, hit testing, snapping steps, World/Local axes. 9 unit tests.
  - **`openstation_app::transform`**: one drag model for station parts and targets (live) and a backup's targets and work objects (ghost preview, then one minimal text patch on release through `set_target_world` / `set_frame_user`). Refusals come with a reason (robot links, non-literal targets, robot-held work objects, scaling non-parts). Scale is baked into a new mesh (`Mesh::scaled`), and exact circles are kept where they stay round (`CircleFeature::scaled`).
  - **`openstation_app::journal`**: one undo/redo history for moves, rotations, scales, imports, placed and deleted targets and parts. Backup text edits are interleaved as `CellUndo`/`CellRedo` and kept in step with `ImportedCell`'s depth, which gained `redo()`. Number-field drags fold into one step. `Station` gained remove/insert/mesh-swap operations with `InUse`/`DuplicateId` errors.
  - **UI shell** (`ui/shell.rs`, `ui/browser.rs`, `ui/handles.rs`):
    - menu bar with native dialogs;
    - toolbar: tools Q/W/E/R/T, World/Local, Snap with steps, Undo/Redo, views, Fit, Run;
    - status bar with chips;
    - Browser (backup: Program/Station tabs; station tree with visibility and context menus);
    - Properties (placement, size and scale with unit presets, display; target editor);
    - keyboard shortcuts with the F1 window built from the same table;
    - camera: right-drag pan, zoom toward the pointer (`Camera::zoom_at`), corner axis triad;
    - dark theme.
    The old toolbar, Display panel and jog-panel target editor are gone; their functions moved into menus, toolbar and Properties.
  - Clicking a station target's triad selects it. Imports and placed targets are selected, so the next drag needs no extra click.
  - Fixes found by screenshot: the UI font has no "→" or "▶" (the change report and edit log read "to"); stale text pointing at "Objects" and "Place targets"; the shortcuts window was cut at egui's 420 px default window height.
  - `--tool`, `--shortcuts`, `--demo-drag` (scripted pointer events through eframe's `raw_input_hook`). E2E **SC-M2-05**.
- Verified (real output, local Windows):
  - Gate: `cargo test --workspace` **501 passed, 0 failed**; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo fmt --all --check` exit 0.
  - Release screenshots, scratchpad only, all driven by `--demo-drag`:
    - Move on the demo Plate: "Move Plate by [96.2, 0.0, 0.0] mm", X 1450 → 1546.21, Undo enabled.
    - Rotate: "Rotate Plate by 48.7° about Z", Rz 48.690°.
    - Scale: "× [1.699, 1.000, 1.000]", size 300 → 509.6 mm.
    - Move on the sample backup's pEdge: declaration patched, "1 edit(s) not written yet" in the title.
  - Also screenshotted: the shortcuts window (grouped, complete) and the station and cell layouts at 1280×800.
- [UNVERIFIED]:
  - A person dragging with a real mouse. The pointer path is verified with injected events, not by hand.
  - The native dialogs: they open only on a click, so no screenshot shows them. On Linux they need an XDG portal (no Linux machine).
  - Work-object drags in a backup are covered by the `set_frame_user` path's existing tests and by `transform` unit tests, not by a screenshot.
- How to run what exists (verified this session): `openstation.cmd run --release -- --sample-cell` opens the sample backup. Click a target, press **W** and drag an arrow; **Ctrl+Z** undoes it. Without flags the demo station opens: click the plate, press **E** or **R**. **F1** lists every shortcut. I ran these with `--smoke-shot` / `--demo-drag`, not by hand.
- Next: auto-configure a routine (preview list, one undo step; mind the 222 `cf1` disagreements and quadrant-only arrivals on the larger backup); SAT parts (ADR-010 #2; check whether reading SAT needs a license first); a recent-files list; MoveC arcs vs CAD circles.

### Session 2026-12-04 (q) — configuration chooser; station targets editable; programmed path before simulating

The user asked: is `openstation.cmd` the latest version, how do I move targets or choose the robot's configuration at a target, and why is no path shown in the station? Findings:
- `openstation.cmd` rebuilds the current source every time. It is a debug build unless `--release` is given.
- Backup targets were already movable (Edit tab).
- Station targets could not be moved after placing.
- There was no configuration choice anywhere.
- The demo station drew no programmed path until Simulate, and then only the TCP trace.
- Backups did draw paths. On the smaller backup the moves are short and spread out, so they need **Fit selected**.

Built all three gaps. Design in decisions.md "Configuration chooser; station targets editable; programmed path". No new dependency.

- Done:
  - **Configuration chooser** (backup Edit tab, under the selected target): `ImportedCell::conf_options` lists every in-limit IK solution (whole turns of axes 4/6 on request) with its `confdata`, the axes, the largest change from the previous point, A5-near-0 and near-limit flags (10°, ours). Tags:
    - **programmed**;
    - **MoveJ uses this** (`solve_with_conf`, A31);
    - **arrives here by MoveL/MoveC from …**: the move is followed from the previous point in 5 mm / 2° steps with `kine::path::Segment`, keeping the nearest branch.

    When a linear approach arrives in a non-programmed configuration, the panel shows either an orange warning (another arm configuration; §1.55) or a grey note (same `cfx`, quadrants off by one). The two levels come from a counts-only probe on the user's backups: on the larger one, 149 of 686 linear-approach targets of a working program arrive one quadrant off. The tolerance is not modeled. **Show** sets the robot's joints. **Use** → `ImportedCell::set_target_conf` patches only the robconf aggregate (one undo step, in the change report).
  - **kine fix**: `ik::quadrant` counts an angle within 1e-9 quadrant below a boundary as on it. Axis 4 at −1e-12 for a tool pointing straight down read as `cf4 = −1`. `cell_report --conf-analysis` on both real backups gives the same counts as before (774 exact / 222 other arm; 49 / 2 / 1; counts only).
  - **Station targets editable after placing**:
    - `Station::set_target_world_pose` keeps the target in its work object.
    - Jog panel: the selected target gets world X/Y/Z and rotation fields, Apply/Reset and ±X/Y/Z nudges, and a yellow cross in 3D.
    - The hook's `SetEntityPose` accepts a station target by name.
    - Editing drops the old run's trace.
  - **Station programmed path before simulating**: from the flange through each row's target (MoveJ grey, MoveL cyan, MoveC violet along the executor's arc).
  - **UI fix found by screenshot**: the pose editor grid (row labels beside three fields, 422 px) hid the Z field at the panel's default width. It also widened the layout, so every later label ran past the panel's edge (egui widens a `Ui` to its widest child inside a both-ways scroll area). The fix:
    - labels now sit above X/Y/Z fields;
    - panel text is capped at the visible width;
    - the station panel defaults to 340 px.
  - Flag `--sample-cell`.
  - E2E **SC-M7-04** (pEdge: other arm → arrived option → Show → Use → reach "programmed", MoveL arrives in it, builds, runs; export changes one line, the robconf only). E2E **SC-M2-04** (Target_20 +20 mm X through the hook → reads back, generated RAPID changes in its declaration only, builds, run differs).
- Verified (real output, local Windows):
  - Gate: `cargo test --workspace` **28 suites, 481 passed, 0 failed**; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo fmt --all --check` exit 0.
  - New tests: `configurations_at_a_target_are_listed_and_one_is_written_back`; the quadrant boundary cases in `quadrants_match_manual_examples`; `set_target_world_pose` in `targets_resolve_through_their_work_object`; the hook station-target test; SC-M7-04 and SC-M2-04.
  - Release screenshots (scratchpad only):
    - the sample cell's Edit tab for pEdge shows X/Y/Z, "Configurations (4)", the orange arrives-in note and rows with Show/Use;
    - the demo station shows the grey MoveJ from the flange and the cyan MoveL and violet MoveC arc on the plate before any run, with Target_10 highlighted and its editor;
    - the larger real backup (private, scratchpad only): the Edit tab of a target shows "Configurations (4)" with the programmed one tagged "programmed · MoveJ uses this".
- [UNVERIFIED]:
  - The Show / Use / Apply / Nudge clicks were not scripted in the UI; their state calls are tested.
  - The chooser was looked at on one target of one real backup only. The arrival counts come from a local probe (not committed).
  - Configurations written for a cell whose robot base is not at the world origin (A32).
  - Whether a controller's `ConfL` tolerance accepts a given arrival.
- How to run what exists (verified this session): `openstation.cmd run --release -- --sample-cell --select pEdge --tab edit` opens the sample backup with pEdge's configurations. Add `--smoke-shot <png>` to only take a screenshot; that is what I ran. Plain `openstation.cmd --release` starts the demo station with the programmed path drawn. Pick a target next to **Move to** to edit it.
- Next: SAT fallback (ADR-010 #2) for the user's AutoCAD parts; MoveC arcs vs CAD circles; a 3D drag handle for targets; "auto-configure a routine" (write the arrived configuration for each linear target, with a preview — mind the 222 `cf1` disagreements on the larger backup); SetDO/PulseDO lowering; the user restores an export to settle A29.

### Session 2026-12-04 (p) — exact-CAD STEP import (hole-centre snapping, CAD edges, placement); CAD holes in opened backups

Wow layer continued (the backup directive asked to go beyond the minimum; next item from session (o): cell geometry). ADR-010 decision 1 built; design, STEP reference log and A35 in decisions.md "Exact-CAD STEP reader". No new dependency. Commits: `64a0e1a` (STEP import), then this session's CAD-holes commit.

- Done (part 2) — **CAD holes in an opened backup** (decisions.md "CAD holes in an opened backup"):
  - `holes`: each cell target against the visible parts' exact circles. It is on a centre (≤ 0.01 mm), near a centre (in plane ± 0.5 mm, inside half the radius), or on a rim (± 0.5 mm of the radius). These are OpenStation's tolerances, labeled. `Station::world_circles`.
  - Edit tab **CAD holes** section (summary, "Snap N near targets", near/rim lists with **Snap** and selection). The selected target's line ("0.854 mm from the centre of a Ø30 mm CAD hole" + Snap). 3D marks: magenta halo, the way to the centre and a flag through the hole for near targets; a green halo for targets on a centre.
  - `ImportedCell::move_targets_to`: world points → each target's work object, position-only patches, one undo step. `AppState::{hole_matches, snap_targets_to_holes, align_object_to_frame}`. **Put on work object…** in the placement editor; **+ STEP plate** also with a backup open.
  - `--open` repeats (a backup, then parts); dev flag `--place x,y,z`.
  - E2E **SC-M7-03**: sample backup + STEP plate with a hole 0.854 mm beside pStart → near → Snap → on the centre through the hook → export changes exactly one line (`pStart:=[[100.8,99.7,0],[0,0,1,0],…`) → reload on the centre.
  - Verified (real output): gate **28 suites, 476 passed, 0 failed**, clippy/fmt clean. New tests: `holes` (2), `world_circles` (1), `move_targets_to` in a turned work object (1), state flow incl. hide + align (1), E2E SC-M7-03. Release screenshots (scratchpad): the selected pStart's magenta line + Snap; the CAD holes section ("0 on a centre · 1 near · 0 on a rim", pStart Ø30 0.854 mm); the 3D halo and flag. The first shot showed the halo dashed against the face, so it is now drawn 0.5 mm off both sides.
  - [UNVERIFIED]: the Snap and **Put on work object…** clicks were not scripted in the UI (their state functions are tested); the check has only been run on the synthetic sample. The user's real backups have not been paired with a CAD part, since their part is SAT and private.
- Done (part 1):
  - **`station_model::step`**: Part 21 parser (`part21`), B-rep reader for planes, cylinders, cones, spheres and tori bounded by lines, circles, ellipses and seam/surface curves, with units from the file. Faces are tessellated in parameter space (ear clipping with hole bridges in `triangulate`, Lawson flips in the surface metric, interior-only refinement), watertight and outward. Unsupported faces are skipped and listed; assembly placements are noted. Output: mesh + real CAD edges (`Mesh::outline`) + exact `CircleFeature`s (f64).
  - **Circle centre snap** (`viewport::snap`): exact hole centre in the clicked face, tool Z into the hole.
  - **App**: `.step`/`.stp` by drag-drop and `--open`; the imported part opens selected with a **placement editor** (x/y/z, rotation about Z); **+ STEP plate** demo button; **Fit selected**; CAD edges in Shaded + edges / Wireframe; the part's exact-circle count under Objects; `.ostation` keeps outline and circles.
  - **Fix found by screenshot**: the first import reported 101 060 triangles for the 4-hole plate. Ear-clipping fans on each hole wall were refined again and again (78 → 25 180 per wall). Lawson flips in the surface metric make each wall a 78-triangle strip: the plate is now **652 triangles**, with a test bound (≤ 700).
  - Sample `e2e/samples/plasma-plate.step` (synthetic, generated; a test keeps it equal to `step::sample::plate_step`, `OPENSTATION_BLESS=1` rewrites it). Scenario **SC-M2-03**; M2's STEP acceptance box ticked.
- Verified this session (real output, local Windows):
  - Gate: `cargo test --workspace` **28 suites, 470 passed, 0 failed**; clippy `--workspace --all-targets -D warnings` clean; `cargo fmt --all --check` exit 0.
  - New tests: part21 (3), triangulate (5), step reader (7: every hole style exact and watertight, inch units, cone/apex, torus/sphere cap, unsupported and broken entities, committed sample), mesh outline (1), import (1), snap (2), state (1, incl. Fit selected), archive (1), E2E SC-M2-03.
  - Release screenshots (640×480, scratchpad only): `--open e2e/samples/plasma-plate.step` reports "652 triangles, 8 exact circles", with the part's entry open; a station with the plate on the table and four Circle-centre targets, framed by `--select PlasmaPlate`, in Wireframe shows only the CAD edges (outline + 8 rims, no diagonals), with each target triad at a hole centre and Z down the hole.
- Found while testing: `.ostation` loading renumbers object ids (by design; parents are remapped), so a station saved after adding a part is byte-identical only from its first reload on. The new archive test checks that fixed point.
- [UNVERIFIED]: a STEP file from a commercial CAD exporter (A35; only the project's own synthetic files have been read); B-spline faces (refused, by design); the placement editor and Fit selected buttons are verified through their state functions and screenshots, not scripted clicks. Everything in session (o)'s list still stands.
- How to run what exists (verified this session): `openstation-app.exe --open e2e\samples\plasma-plate.step --select plasma-plate --demo-mode wireframe` imports the plate at the station origin (under the robot base), selected and framed, with only its CAD edges drawn and "652 triangles, 8 exact circles" in the status line. In the app, place it with its Position fields, or press **+ STEP plate** to get it on the table. Then set **Snap → Circle centre**, turn on **Place targets**, and click beside a hole. The click path is the one SC-M2-03 drives; the click itself was not scripted in the UI.
- How to run part 2 (verified this session): `openstation-app.exe --open <sample backup folder> --open e2e\samples\plasma-plate.step --place 1340.8,-205.3,490 --select plasma-plate --tab edit` shows the CAD holes section with pStart 0.854 mm from a hole centre. I ran it on the copy of the sample backup that SC-M7-03 writes; **Sample cell** writes the same files to `%TEMP%\OpenStation\sample-cell`. In the app: **Sample cell**, **+ STEP plate**, place it, then use the Edit tab.
- Next: the SAT fallback (ADR-010 decision 2) so the user's own AutoCAD parts can be checked, or MoveC arcs checked against CAD circles (the hole-cutting paths); lower `SetDO`/`PulseDO`; the user restores an export to settle A29.

### Session 2026-12-04 (o) — wow layer 1: run insights (closest approaches, speed heat map, slow moves, warm start)

Continuing the backup directive: go beyond the minimum. Design notes: decisions.md "Run insights" and "I/O check against EIO.cfg". Commits: `3ca0722` (closest approaches + heat map), `ba338c0` (slow moves + warm start), then this session's I/O commit.

- Done (part 3):
  - **I/O check + I/O tab**: `backup::cfg` reads `SYSPAR/EIO.cfg` (A33: syntax as observed in the user's RW 6.10 files); the program's `Set`/`Reset`/`InvertDO`/`WaitDI`/`WaitDO` are checked for signals missing from EIO.cfg and for type mismatches (A34); the tab lists every signal (type, device, users, "not used") with its value at the playback time; problems open the RAPID tab. Dev flag `--tab`.
  - **Narrow-window layout fix** (found while screenshotting at 640 px — the desktop session was disconnected): right panel scrolls both ways, side panels capped by window share, status line truncates.
  - Verified (real output): gate **28 suites, 448 passed, 0 failed**, clippy/fmt clean; new tests `backup::cfg` (2) and `signals_are_checked_against_the_io_configuration` (missing signal, DI/DO mismatch, no EIO.cfg). Release screenshots (640×480, local only): sample I/O tab mid-seam (doTorch DO = 1, diArcOk "1 (answered)"); both real backups: 5 signals each, 5 / 7 signal instructions, 0 problems, one configured output "not used" in each, no unreadable EIO.cfg lines. Panel rects logged before/after the layout fix: right panel [501.5–770.3] (past the 640 px window) → [371.2–640.0].
- Done (part 2):
  - **Slower than their speed data** in the Run tab: MoveL/MoveC that took > 2× what their speed data allows and ≥ 0.5 s longer (OpenStation thresholds, labeled), most time lost first, each with **Go**; `imported::slow_moves`, `CellMove::speed_data`.
  - **Start from**: robot's pose now / where a cycle ends (warm start: run once, measure the second run; `RunStart` says which happened); "Run again from where a cycle ends" beside a slow-move warning; dev flag `--warm-start`.
  - Verified (real output): gate **28 suites, 445 passed, 0 failed**, clippy/fmt clean. Local probe + release screenshots on backup #2: cold 292.2 s with 1 move flagged (140.0 s vs 7.8 s allowed, 132.2 s over) and the button shown; warm 152.2 s, labeled, nothing flagged. Backup #1: nothing flagged (3001.6 s cold / 2998.5 s warm).
- Done (part 1):
  - Run tab **Closest approaches**: peak TCP speed (overall and in MoveL/MoveC), A5's nearest approach to 0° in MoveL/MoveC, every axis's smallest limit margin — each with **Go** (jumps playback there; the running line follows). Under-5° lines highlighted (OpenStation's display threshold, labeled).
  - **Speed heat map** of the TCP trace (blue → red; grey where the traced point jumps between tools).
  - `imported::{MotionSpan, PathStats, tcp_speeds}`; `RunInsights::{path, tcp_speed}`. Speed counts only motion of one tool — the screenshot of the first version showed a 14 962 mm/s "peak" that was the tool length over one sample; fixed and tested.
  - `ui::Startup` replaces six positional startup arguments; dev flag `--speed-colors`.
- Verified this session (real output, local Windows):
  - Gate: fmt `--check` exit 0; clippy `--workspace --all-targets -D warnings` clean; `cargo test --workspace` **28 suites, 443 passed, 0 failed**.
  - Release screenshots (local only): sample cell (overall peak 2755 mm/s in the first MoveJ, 500 mm/s in MoveL/MoveC = the program's v500, A5 51.8°); both real backups (panel and heat map drawn; backup #1 peak in MoveL/MoveC 150 mm/s = its programmed speed; backup #2's v1000 MoveL peaks at 744 mm/s over a 0.11 s move).
  - A local probe (not committed) found that backup #2's first MoveL, started from the all-zero pose (A5 = 0), crawls at ≈17 mm/s for ≈140 s of its 292 s simulated cycle — documented in USER_GUIDE; a start-pose choice is next.
- [UNVERIFIED]: Go buttons and the checkbox verified via screenshots of their state (`--speed-colors`, `--demo-sim`), not scripted clicks. Everything in session (n)'s list still stands.
- How to run what exists (verified this session): `openstation-app.exe --open "<backup>" --demo-sim 0.4 --speed-colors` shows the panel and heat map at startup (add `--warm-start` for a warm-start run); in the app, set **Start from**, **Simulate**, then read **Closest approaches** in the Run tab.
- Next: cell geometry (SAT/STEP, ADR-010) so fixtures and parts appear; lower `SetDO`/`PulseDO` once their signatures are verified (today they run as calls, unchecked); the user restores an export on a RobotStudio VC to settle A29.

### Session 2026-12-04 (n) — the controller-backup loop: import → 3D → edit → simulate → export

User directive (decisions.md "fourth round"): import the two extracted IRC5 backups, see paths and targets in 3D, edit them, simulate on the virtual controller, write a controller-ready backup — the bare minimum, to be surpassed. Commits: `bae4894` (backup read/re-emit), `65f8d9e` (task image, MoveJ robconf, simulated inputs), `4d69136` (imported-cell model + hook + E2E SC-M7-02), and this session's UI commit.

- Done:
  - **Read and re-emit backups** (`bae4894`): `backup::irc5` reads a RobotWare 6 backup folder or `.tar` (index, tasks, modules, every file; system id parsed, never shown) and writes it again with chosen files replaced, every other byte unchanged; `backup::tar` is an own classic-tar reader/patcher (V7 + ustar) preserving header layout — an unedited export of both user archives is byte-identical.
  - **Whole tasks run** (`65f8d9e`): `rapid_core::task` links a task's modules (types → data → routines, verbatim, with a map back to each file); `MoveJ` honors the programmed configuration (§1.54 verified; A31 for "close"); simulated cell inputs (A30); execution marks; `inspect::outline`.
  - **Imported cell** (`4d69136`): `openstation_app::imported` — build for the backup's RobotWare, place work objects/tools/targets/moves in world coordinates, minimal text-patch edits with undo, reach pre-flight, runs with statistics and a located program pointer, export gated on clean build + per-module checks with a change report; hook `load_station` opens backups, `SetEntityPose` edits targets, `simulate` runs any procedure; E2E SC-M7-02.
  - **Application UI** (this commit): toolbar Backup box / drag-drop / `--open` / Sample cell; left panel tree (modules → routines → moves, work objects, reach-colored target list with filter, located diagnostics); 3D work objects, reach-colored targets with approach axes, colored paths, selection, running move, tool on the flange; click-to-pick targets and paths; Run tab (background thread, entry, speed override, A30 response time, statistics, outputs table, time per routine, playback rate, running line, log), Edit tab (speed/zone, target pose in work object/world, nudge, Move robot here, work-object frame, routine shift, undo/revert), RAPID tab (module text + diagnostics), Export tab (backup / changed modules, change report). Viewport overlay with virtual time and the running line. Patch edits that would break the build are rolled back. Fixed: meshes lost on egui discard passes (robot vanished after opening a backup).
  - Counts-only evidence on the user's two backups (decisions.md "Imported cells"): backup #1 — 5 modules, 996 targets, 852 moves, 30 routines, builds clean, `main` simulates 3001.6 s virtual in ~0.5 s; backup #2 — 7 modules, 52 targets, 44 moves, 22 routines, builds clean, 292.2 s. `cfx` agrees with the model on all 1,046 targets (A17 supported); cf1 differences characterized, cause open (A32).
- Verified this session (real output, local Windows):
  - Gate: `cargo fmt --all --check` exit 0; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace` **28 suites, 442 passed, 0 failed** (incl. 15 imported-cell unit tests and 5 E2E scenarios).
  - `cell_report --edit-check` on both folders and both `.tar` files: one module changed, every edited target read back, build clean.
  - Release binary screenshots (`--smoke-shot`, kept local, never committed): sample cell with `--demo-sim 0.55` (Run tab, program pointer, outputs table, robot mid-arc); sample cell with `--select pEdge` (Edit tab: move and target editors, routine shift); both real backups with `--demo-sim 0.4` (all targets/paths drawn with reach colors, robot mid-program, running line in the overlay).
- Stubbed (honest):
  - No cell geometry (the station's SAT/`.rsstn` is not read; ADR-010 STEP reader still open) — the 3D view shows robot, frames, targets and paths only.
  - Text → structured view is rebuild-only (the RAPID tab replaces a module's text; no syntax highlighting).
  - `ConfL` monitoring and the `ConfJ`/`ConfL` instructions are not modeled (neither user backup uses them).
- [UNVERIFIED]:
  - **A controller restoring an edited backup (A29)** — the export is byte-faithful except the edited modules, but no controller has restored one. Advice in the app, the change report and USER_GUIDE: restore on a RobotStudio virtual controller first.
  - Robot base frame from `MOC.cfg` not read (A32).
  - The UI's click paths (Edit/Export/Run buttons) were verified by screenshots of their panels and by the hook E2E driving the same `ImportedCell` calls, not by scripted clicks.
  - CI / macOS / Linux (no remote).
- How to run what exists (verified this session): `cargo build --release -p openstation-app --target x86_64-pc-windows-msvc`, then `openstation-app.exe --open "<backup folder or .tar>"` (add `--demo-sim 0.4` to simulate at startup, `--select <target>` to open a target's editor); or start the app normally and paste the path into the toolbar's **Backup:** box / drop the folder into the window. `cargo run --release -p openstation-app --target x86_64-pc-windows-msvc --example cell_report -- <backup> [--edit-check] [--conf-analysis]` prints a counts-only report.
- Next: the wow layer — read the cell's geometry (SAT/STEP, ADR-010) so fixtures and parts appear; check program signals against `EIO.cfg`; path-quality analytics (speed/accel heatmap, near-singularity and axis-limit margins along the run); the user restores an exported backup on a RobotStudio VC to settle A29.

### Session 2026-12-04 (m) — cross-platform setup-and-run scripts

User request: a cross-platform setup-and-run script. Design notes: decisions.md "Setup-and-run scripts — provisioning strategy".

- Done:
  - `openstation.cmd` + `scripts/openstation.ps1` (Windows; PowerShell 5.1-compatible, ASCII) and `openstation.sh` (POSIX sh). Same command set: *(none)* = set up if needed, build, start; `setup` (`--dry-run`, `--yes`, `--linker vs|xwin`, `--accept-microsoft-license`), `run`, `build`, `test`, `check`, `smoke`, `doctor`, `help`; `--release`; `--` passes arguments to the app or cargo.
  - Readiness = a **link probe** (hello-world built with the real cargo configuration) + a stamp in the build folder; Rust via rustup (checksum-checked `rustup-init.exe` on Windows); Windows linker via VS Build Tools (winget) or the ADR-005 no-admin kit (pinned xwin 0.10.0, SHA-256 of archive and exe pinned; user-level cargo `[target]` table appended with a backup, foreign tables never touched); Microsoft license shown and accepted only by the user; `RUSTUP_AUTO_INSTALL=0` so nothing downloads silently.
  - App starts in `Documents/OpenStation` (`OPENSTATION_WORKDIR`); OneDrive checkouts build into `%LOCALAPPDATA%\openstation-target`.
  - `.gitattributes`: `*.cmd`/`*.bat` are CRLF. USER_GUIDE "Setting up and running" rewritten around the launchers.
- Verified this session (Windows 11, real output):
  - `openstation.cmd help` exit 0; unknown command / `run --dry-run` / `--linker foo` exit 2 with the right message.
  - `openstation.cmd doctor` exit 0 in 4 s: rustup 1.29.3, rustc 1.100.1 (GNU host), components, target std, link probe, linker from the user cargo config, app binary, work folder all reported.
  - `setup --dry-run` on this (already provisioned) machine: "ready … setup would change nothing". With a deliberately broken linker override (`CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=no-such-linker.exe`): dry-runs print the VS command / the xwin plan; non-interactive `setup` refuses without `--linker`; `--linker vs` refuses without consent; `doctor` exits 1 with `MISSING link probe  error: linker 'no-such-linker.exe' not found`; `run` stops before any long build.
  - `openstation.cmd build` exit 0; `smoke -- --demo-sim 0.75` exit 0 with a 4 MB screenshot written and "smoke: window opened and closed cleanly"; `test -p kine` → 37 passed; `openstation.cmd check` → format ok, clippy ok, tests ok, **394 passed**, exit 0.
  - No-admin kit end to end in isolation (script copied outside the user profile, `CARGO_HOME` pointed at a throwaway folder holding an unrelated config): probe fails with "linker `link.exe` not found" → `setup --linker xwin` reuses the libraries already on disk, backs up the config, appends the `[target.x86_64-pc-windows-msvc]` table, and the probe then links; a second run changes nothing (still one table).
  - `openstation.sh`: `dash -n` and `bash -n` clean; under Git's `sh` it forwards to PowerShell (help 0, unknown 2, doctor 0); with the test-only `OPENSTATION_PLATFORM=linux` the Linux code paths run under dash and bash (help, usage errors, `doctor`, `setup --dry-run`) — on a Windows machine, so that proves the script logic, not Linux itself.
- [UNVERIFIED]:
  - Every **install** branch: the rustup download+install (Windows and Unix), `winget install` of the Build Tools, a fresh xwin download + `xwin splat` driven by the script, including the typed license acceptance (the recipe itself is ADR-005-verified and the pinned hashes were checked against the published release, but the script reused the libraries already on this machine).
  - `openstation.sh` on real Linux and macOS, including the apt/dnf/pacman package lists and the run-time library names (marked `ASSUMPTION` in the script and in decisions.md), `xcode-select` handling, and `xvfb-run` smoke.
  - Windows-on-ARM (the script builds the x64 program and notes it runs under emulation).
- How to run what exists (verified this session): double-click `openstation.cmd`, or in a terminal `.\openstation.cmd` (start), `.\openstation.cmd doctor`, `.\openstation.cmd check`, `.\openstation.cmd run -- --demo-sim 0.75`.
- Next: the user's backup-import directive (import the two extracted IRC5 backups → paths/targets in 3D → edit → simulate → export a controller-ready backup).

### Session 2026-12-04 (l) — real motion (trapezoids, fly-by zones, MoveC) + MoveC rows, RAPID text tab, TCP trace, cylinder robot shells

User directive this round (decisions.md "third round"): roadmap order advisory, wow factors encouraged, solution choice delegated. Commits: `79b6778` (kine motion/path + executor queue), `824cc1f` (app layer: MoveC rows, RAPID tab, trace), plus the robot-visuals commit.

- Done:
  - **Real motion model** (`79b6778`, all semantics manual-verified first — decisions.md "Reference log — motion realism"): `kine::motion` rewritten around trapezoidal speed profiles (per-axis-synchronized joint moves, uniform stretch for TCP caps); new `kine::path` — multi-segment cartesian paths: lines, exact circumcircle arcs with the documented MoveC orientation behavior (§1.145: path-relative reorientation, circle-point orientation only disambiguates, collinear → linear, 0.1 mm minimums, restrict-placing warnings), tangent-matched corner blends capped at the zone radius and half-segment lengths (zonedata §3.102: blending starts at `pzone_tcp`, the via point is never attained), forward/backward velocity passes (accel-, v_ori- and stop-limited), IK sampling with joint-speed stretch; `RobotModel` stores the verified 49 m/s² max TCP accel (PS §1.5.5); working accelerations/corner shape are A24–A28. Executor: cartesian moves queue (look-ahead 50) and plan as one blended path; I/O, waits, logs, joint moves, tool changes, fine zones and program end flush in order; A18 narrowed to joint moves; `RunReport::tcp_trace` added.
  - **MoveC end-to-end + RAPID tab + trace** (this commit): `ProgramRow.kind: MoveKind{Joint,Linear,Circular{via}}`; Program panel rows pick MoveJ/MoveL/MoveC with a circle-point combo (RAPID argument order), + MoveC button; generation emits `MoveC Cir, To, …` and refuses cross-wobj circle points by name; `.ostation` rows store `kind`/`via` (still format 1; legacy `linear` loads); demo program is 3 rows ending in a half-circle arc entered through a z10 corner (demo cycle 1.82 s); Program panel gains **Rows / RAPID tabs** — the RAPID tab edits module text (prefilled), **Generate from rows / Check / Simulate text** run the real pipeline via new `program::build_source`/`simulate_source`; the **TCP trace** draws in the viewport (traversed bright / remainder dim, follows playback); dev flag `--demo-sim [fraction]` simulates at startup for headless screenshots.
  - **Robot visuals** (third commit): new `Mesh::capped_cylinder` in station-model (watertight capped cylinder / cone frustum, 3–256 segments, degenerate input sanitized; tests assert closedness via edge counts and outward winding via signed volume) and `robot::link_shells` rebuilt from cylinders/frustums/boxes at the verified p. 16 anchors — pedestal + turret, axis-2/-3 housings with nested hubs, tapered lower arm, elbow riser, upper-arm tube, wrist yoke with tilting drum, flange disc. Still a marked approximation (module doc), not CAD.
  - **Gates** (run this session, real output): workspace tests **394 passed / 0 failed** after the visuals commit (kine 37, virtual-controller 36, openstation-app lib 50 + 4 E2E, station-model 22, rapid-core 184, backup 8, rest unchanged); `cargo clippy --workspace --all-targets -- -D warnings` exit 0; `cargo fmt --check` exit 0; `--smoke-shot` screenshots visually confirmed after each commit (3-row panel with MoveC row; `--demo-sim 0.75` shows the orange/dim TCP trace with the robot parked mid-MoveL on the programmed line; the cylinder-shell robot posed correctly by FK).
- Stubbed (honest):
  - RAPID tab is text-only: no text→rows import, no syntax highlighting; entry fixed to `main`.
  - Reorientation zones (A27), prefetch timing (A28), AccSet, WaitSignal scripting, ERR_* table (A19) unchanged.
  - Trace colors fixed (not yet configurable); trace is TCP-only (no per-axis speed overlay).
- [UNVERIFIED]: CI-shaped checks (no remote, user-deferred); real-controller comparison of the motion timing (A24/A25 are assumptions — cycle times are plausible, not calibrated).
- How to run what exists (verified this session): `cargo run -p openstation-app --target x86_64-pc-windows-msvc` — the Program panel now has Rows/RAPID tabs; row 3 of the demo is `MoveC | Target_30 | Target_40 | v500 | fine`; Simulate then Play animates the robot along the blended path with the TCP trace in orange. `cargo run -p openstation-app --target x86_64-pc-windows-msvc -- --smoke-shot shot.png --demo-sim 0.75` captures that state headless. Tests: `cargo test --workspace --target x86_64-pc-windows-msvc`.
- Next: M2 close-out (transform gizmos, STEP reader ADR-010, perf box) or M6 RWS groundwork (the user has a real IRC5 cell); WaitSignal scripting + ERR_* table on the M4 backlog.

### Session 2026-12-04 (k) — user-approved vertical slice: robot in the station (M3), virtual controller (M4), program panel (M5), .ostation archive + transfer package (M2+M7 slice), E2E scenario suite

User directive: create a robot program, create a backup of it, simulate it in the virtual controller and so on, and go ahead with it — explicit approval to cut across milestones. Four commits: `a32b107` (M3 slice), `26593f2` (M4 executor), `2a88675` (M5 program slice), `4ad7107` (archive + package), plus this session-close commit (E2E suite + docs).

- Done:
  - **M3 slice — `kine` crate + robot in the station** (`a32b107`): IRB 4600-40/2.55 model (axes, limits, lengths from the product specification per references.md), FK, closed-form IK with confdata (cf1/cf4/cf6/cfx) and singularity flags, joint-move and linear-move planning (speeddata-scaled); `openstation-app::robot` spawns base+6 links in the station, jog panel (sliders, Home, Move to target via IK nearest-to-seed), flange/conf readout.
  - **M4 slice — `virtual-controller` crate** (`26593f2`): `value`/`sysdata` (typed RAPID values, vN/zN/fine/tool0/wobj0 decoding) and `exec` — an IR interpreter: expressions per kernel §3.12 operator table (ADR-008 semantics), routine calls with positional/optional/switch parameters and ByRef copy-in/copy-out, slot init order, **error handling per kernel §7.1** (handler entry sets ERRNO, RETRY (≤64)/TRYNEXT/RETURN/RAISE, handler fall-through = system error handler stops the run), I/O trace with virtual time, motion through `kine` (MoveJ/MoveL/MoveAbsJ; per-axis limit checks naming the axis; MoveC is an honest error), engine guards (2M instructions / 600 s virtual / depth 128). Assumptions A18–A23 logged in decisions.md (A21 retired — settled from the kernel text).
  - **M5 slice — Program panel** (`2a88675`): rows (MoveJ/MoveL × target × speed × zone) → generated RAPID module (wobj-relative robtargets, IK-seeded confdata) → **the real M1 toolchain checks it against the station's RobotWare (6.10.01)** → lowers → runs on the M4 executor → sampled trajectory animates the viewport robot (Play/Pause). Hook: `build_program`, `simulate` (drives the robot to the final joints), ExecutionLog/Signal probes. Demo program ends on Target_20 with flange error < 0.1 mm (asserted in tests).
  - **M2 archive + M7 slice** (`4ad7107`): `.ostation` format 1 (own minimal JSON in `jsonio` — rule-6 dependency gate, no serde), save→load→save byte-identical, **simulation identical across the archive**; `backup` crate — own SHA-256 (FIPS 180-4, NIST known-answer tests), package create/verify/restore (tamper names the file, restore stages then renames, manifest paths confined); toolbar **Save station / Export package**, drop a `.ostation` to load it; hook `load_station` loads real archives; renderer drops resident meshes on station swap.
  - **E2E scenario suite** (this commit): `crates/openstation-app/tests/e2e_scenarios.rs` drives the app through `Box<dyn AutomationHook>` only; scenarios SC-M2-02 (archive round-trip), SC-M3-01 (jog within limits), SC-M5-01 (deterministic build+simulate), SC-M7-01 (package export→verify→restore→identical log; flipped byte caught by name). Scenario files added under `e2e/scenarios/`; feature↔scenario mapping updated in roadmap.md.
  - **Gates** (all run this session, real output): workspace tests **367 passed / 0 failed** (27 suites) before the E2E suite, **+4 E2E** after (`cargo test -p openstation-app --test e2e_scenarios`: 4 passed); `cargo clippy --workspace --all-targets -- -D warnings` exit 0; `cargo fmt --check` exit 0; toolbar screenshot with the new buttons visually verified (`--smoke-shot`).
- Stubbed (honest):
  - MoveC parses/lowers but the executor refuses it with a named error.
  - Zones execute as fine (A18 — warning emitted); no acceleration model (A20/A15); conf is checked but not enforced on MoveJ (warning).
  - ERR_* constants are unknown names to the executor (A19): runtime faults end the run unless a handler RAISEs; making them ERRNO-recoverable needs the verified ERR_* table.
  - The transfer package is **not** a RobotWare .backup (label says so); nothing talks to a controller yet (M6).
  - Program panel is one-way (rows → RAPID); no text→rows sync; tool0/wobj-of-target only.
  - Signal forcing via the hook answers Unsupported (no WaitSignal scripting yet).
- [UNVERIFIED]:
  - Everything CI-shaped: 3-OS builds, xvfb smoke, coverage gate, corpus bench on CI hardware, 60 s fuzz (no GitHub remote — user-deferred).
  - IK against the real controller's solutions (verified against own FK round-trips + geometry only).
- How to run what exists (verified this session):
  - `cargo run -p openstation-app --target x86_64-pc-windows-msvc` — 3D window: demo station (table, plate, work object, IRB 4600, 2 targets, 2-row program). Jog the robot in the Robot panel; edit rows in the Program panel; **Simulate** builds+runs and reports cycle time; **Play** animates the run. **Save station** writes `station.ostation` beside the exe's working directory (drop the file back in to load); **Export package** writes `MainModule_package/` with the hashed manifest. Drop `.gltf/.glb/.stl/.obj` to import geometry.
  - `cargo test --workspace --target x86_64-pc-windows-msvc` — all suites incl. the E2E scenarios; `cargo run -p rapid_check -- --robotware 6.10.01 <file.mod>` still checks RAPID files standalone.
- Next:
  - M2 close-out: transform gizmos, STEP reader (ADR-010), IRB link meshes (visual), 1M-triangle perf box, display-mode E2E, RobotWare field editable in UI.
  - M4/M5 backlog: MoveC, WaitSignal + signal forcing, ERR_* table (A19 upgrade), builtin argument-order check (M1 gap), acceleration model.
  - M6/M7 real loop: RWS client, then controller-loadable backups; the history before publication is never pushed.

### Session 2026-12-04 (j) — M2 3D window live: wgpu renderer, Display Modes panel, camera, pick/snap; ADR-010 accepted; identifier redaction

- Done:
  - **Second-round user decisions** recorded (decisions.md "User decisions — 2026-12-04, second round"): ADR-010 **accepted** (STEP primary; the user said STEP is fine for the demo test); their AutoCAD's STEP ability unknown → SAT 7.0 fallback stays planned; corpus stays **fully synthetic** (delegated call); RW 7/8 deferred until the initial version runs; identifier cleanup delegated → the user-authored names in the cell reference log (4 signals, 1 task, 2 robtargets) are **redacted in place**; ABB-default names stay. **Publication note** logged: the history before publication is never pushed (old commits still carry the names). north-star scenario 2 plate = synthetic STEP; M2 exact-CAD acceptance bullet now binding.
  - **M2 3D window** (commit this session): the app opens on a live scene.
    - `openstation-app` restructured as lib + bin: `state` (headless domain state), `hook` (automation facade over that state), `render` (wgpu renderer + CPU geometry), `ui` (egui shell), `i18n` (every UI string), `shot` (dependency-free PNG writer).
    - Renderer inside egui's pass (paint callback, Depth32Float from `depth_buffer: 32`): pipelines for shaded fills (flat normals via screen-space derivatives — no normal attribute), shaded+edges, wireframe (unique mesh edges), vertices (instanced screen-space quads), colored world-space lines (grid, world axes, wobj/target triads, bounding boxes); opacity via a separate blend pipeline, transparent items sorted far-to-near; per-object uniforms with dynamic offsets; gamma-encode flag for non-sRGB surfaces; wgpu 30 forbids depth bias on line topology → edge bias lives in the shader.
    - Display Modes panel (global override + per-object mode/visibility/opacity/color), toolbar (7 view presets, Fit, snap-mode picker, Place-targets toggle), status bar, drag-drop import of glTF/STL/OBJ, demo station (Table, Plate, wobj_plate, Target_10).
    - Hook now drives the real state headless: Select, SetEntityPose (world→local re-expression, quaternion validated), EntityList (objects + targets), EntityPose (objects, then targets); later features still answer `Unsupported` naming their milestone.
    - Dev flags: `--smoke-shot <png>` (screenshot of the live window via egui `request_screenshot` + our PNG writer) and `--demo-mode <mode>`.
- Stubbed (honest): station archive (load_station → Unsupported), transform gizmos, M2 E2E scenarios (the hook vocabulary for display modes/snapping is not extended yet), STEP import (ADR-010 implementation not started), IRB 1200/4600 models, 1M-triangle performance check. The `--demo-mode`/`--smoke-shot` flags are dev aids, not the E2E suite.
- [UNVERIFIED]:
  - opacity blending (`mesh_blend` pipeline) renders but no screenshot exercised opacity < 1;
  - Shaded+edges combined mode (both its pipelines verified separately: shaded in the default shot, edges in the wireframe shot);
  - point-sprite pixel size on high-DPI scales (logical vs physical px);
  - macOS/Linux behaviour (no CI yet, user-waived).
- Test evidence (this session, quoted from logs in the scratchpad):
  - `cargo fmt --all --check` exit 0; `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings` exit 0.
  - `cargo test --workspace --target x86_64-pc-windows-msvc --no-fail-fast` exit 0: 27 `test result:` lines, **279 passed**, 0 FAILED (19 new in openstation-app: i18n 1, geometry 5, shot 4, state 4, hook 5).
  - `--smoke-shot` runs exit 0 and print `smoke: window opened and closed cleanly` for default, `--demo-mode wireframe`, `points`, `bbox`; all four PNGs read back and visually confirmed (scene, panel, toolbar, grid, triads, correct mode rendering).
  - wgpu validation error found and fixed this session: depth bias on LineList rejected → shader-side bias.
- How to run what exists (verified this session): `cargo run -p openstation-app --target x86_64-pc-windows-msvc` opens the demo station (drag = orbit, middle/Shift-drag = pan, scroll = zoom, toolbar = views/snap, left panel = display modes, drop mesh files to import). `cargo run -p openstation-app --target x86_64-pc-windows-msvc -- --smoke-shot shot.png` saves a screenshot and exits. rapid_check as in session (i).
- Next: extend the automation vocabulary (display-mode/snap/import ops + probes) and write the SC-M2 E2E scenarios; transform gizmos with numeric readout; station archive with target-RobotWare field (ADR-009 step 2); STEP reader start (ADR-010); IRB 1200/4600 descriptions from the cited PS; 1M-triangle perf check; builtin argument-order check (M1 follow-up).

### Session 2026-12-04 (i) — ADR-009 accepted and phase 1 built: RAPID checks per target RobotWare; RW 6 manuals verified; ADR-010 proposed (exact-CAD format)

- Done:
  - **User decisions recorded** (decisions.md, "User decisions — 2026-12-04"):
    - ADR-009 is accepted. IRC5 + RobotWare 6.10 comes first, and newer RobotWare (7/8, OmniCore) is required too.
    - Exact-CAD import is approved in principle, with the format left open; that question is ADR-010.
    - `.rsstn` stays unread unless it becomes necessary.
    - North-star scenario 2 is approved.
    - Corpus excerpts from the user's sample: no answer yet, so none were added.
  - **ADR-009 phase 1** (decisions.md, "ADR-009 phase 1"): the new module `rapid_core::target`, and a target-aware variant of each stage (`parse_module_for`, `check_module_for`, `format_source_for`).
    - **Reserved words per line:** RW 5/6 allow `Break;` and a name `continue`.
    - **Cited language rules:** BREAK/CONTINUE, pos division, comments in RECORD, character set, and persistents sharing a line.
    - **Builtins:** the 690-section RW 6 catalog with each section's option, plus the additions, removals and new optional arguments from the revision table (assumption A13).
    - **Three answers:** available; not available, reported as an error naming the release; unverified, reported as a warning naming the missing manual.
    - **`rapid_check`** gains `--robotware <version>` and `--option <name>`.
  - **Manuals read** (the user's links):
    - RW 6 kernel 3HAC050946-001 rev L, diffed against the RW 8 kernel (7 language differences, each now handled in `target.rs` or the lexer);
    - RW 6 instructions 3HAC050917-001 rev AC: **`\TLoad` verified** (MoveL syntax, p. 466);
    - IRB 4600 product specification 3HAC032885-001 rev AK: the axis ranges on p. 62 match the backup's MOC.cfg axis by axis.

    Each has a reference log in decisions.md, and references.md now lists them.
  - **Corpus 89 → 100** (48 valid / 52 invalid). Files name their targets in `! target:` lines and run once per target. Corpus 04's `\ID`, which stood before ToPoint against the RW 6 MoveL syntax, is fixed.
  - **Manual tools** committed in `crates/rapid-core/tools/` (README there). The catalog pipeline was re-run from ABB's PDF and reproduced the committed catalog byte for byte, apart from the two header lines that now point to the README. These are dev-time Python scripts, using pypdf, with the justification in decisions.md.
  - **ADR-010, proposed:** the exact-CAD format.
    - STEP is the primary format, read by our own reader.
    - A narrow SAT 7.0 reader is the fallback, if the user's AutoCAD cannot write STEP.
    - OCCT is an escape hatch only, needing legal review.
    - IGES is skipped.

    The research facts are listed there with 53 sources, marked [UNVERIFIED].
  - **Docs:**
    - north-star.md gains scenario 2, "PlasmaCut-01": a synthetic IRB 4600 plasma cell, with no data from the user's cell;
    - m2-3d-station.md: status, plus the exact-CAD scope, pending ADR-010, with its proposed acceptance criterion marked not binding;
    - the architecture.md crate line.
- Stubbed (honest):
  - **RobotWare 8 builtins are not judged.** The RW 7/8 instructions manual (3HAC098387-001) is not on file. Only `DebugBreak` and RaiseToUser `\Resume`, which the RW 8 kernel defines, are checked.
  - **RobotWare 7** is entirely unverified: every rule there is reported as such.
  - **RobotWare 5 builtins are not judged** (no tables have been built from rev J yet). RW 5 reserved words follow RW 6, an inference documented in `target.rs`.
  - **ADR-009 step 2**, the station's target field and the target selector, is not started. It comes with M2's station archive.
  - **Exact-CAD import:** nothing is built.
  - **Known gap found this session:** the order of a builtin's arguments is not checked. `MoveL \ID:=11, p20, v500 \T:=4, fine, gripper \WObj:=fixture1;` passes with 0 diagnostics (a probe run this session), although the RW 6 syntax puts `\ID` after ToPoint.
- [UNVERIFIED]:
  - ADR-010's research facts: a subagent's web research, not re-checked.
  - Assumption A13, the reading of ABB's revision tables as release history.
  - No version profile has been tried against a real controller.
  - Still open: A10, and whether RobotWare 6.10 loads LF-only modules.
- Test evidence (this session, on the final code):
  - `cargo fmt --all --check`: exit 0.
  - `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`: exit 0.
  - `cargo test --workspace --target x86_64-pc-windows-msvc --no-fail-fast`: exit 0. There were 25 `test result: ok` lines, **262 passed**, 0 `FAILED` lines and 0 `panicked` lines.
    - rapid-core: unit tests 184, corpus_lex 4, corpus_parse 3, format_roundtrip 6, lexer_properties 2, lowering 5, parser_properties 2.
    - The corpus counts valid=48, invalid=52, total=100.
  - `rapid_check` on the backup's 8 files printed `TOTAL files=8 errors=0 warnings=0 format_failures=0` and exit 0 in each of four runs: for 6.10.01, for 6.10.01 with two `--option`s, for 8.3, and with no target.
  - Negative runs:
    - invalid/103 (StrFormat) for 6.10.01 exits 1 with "the function StrFormat is not supported by RobotWare 6.10.01 (IRC5): RobotWare 6 adds it in 6.11 (instructions manual 3HAC050917-001 rev AC, revision table p. 23)";
    - the same file for 8.3 exits 0;
    - `--robotware 6.x` exits 2 with a usage message.
  - Catalog regeneration printed `pages: 1848`, `sections: 690`, `rows: 690`; the text and TSV are identical to the session's first extraction.
- How to run what exists (verified this session, Windows PowerShell):

      $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\openstation-tools;$env:PATH"
      $env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\openstation-target"   # keeps target/ out of OneDrive sync
      cargo test --workspace --target x86_64-pc-windows-msvc --no-fail-fast
      cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
      cargo fmt --all --check
      # Check RAPID files for a target RobotWare; leave out --robotware to check for "any RobotWare":
      cargo run --release -p rapid-core --example rapid_check --target x86_64-pc-windows-msvc -- --robotware 6.10.01 <file.mod|file.sys>...
      # Name each installed option (--option "608-1 World Zones" ...) so option-gated builtins can be judged.

  The catalog regeneration steps are in `crates/rapid-core/tools/README.md`.
- Next:
  1. **User:**
     - Does your AutoCAD have STEPOUT (the Mechanical toolset)?
     - Do you approve ADR-010, or adjust it?
     - Corpus excerpts: permission still open.
     - For the newer-version profiles: the RW 7/8 instructions manual (3HAC098387-001), and a RobotWare 7 kernel if RW 7 matters.
  2. Resume M2:
     1. wgpu renderer;
     2. Display Modes panel and i18n;
     3. camera input and view cube;
     4. pick/snap targets and gizmos;
     5. AutomationHook ops and the SC-M2 E2E scenario;
     6. the station archive, with its target-RobotWare field (ADR-009 step 2);
     7. IRB 1200/4600 descriptions from cited ABB data;
     8. the 1M-triangle performance check.
  3. M1 follow-up: check the argument order of builtins against cited syntax (the `\ID` gap above).

### Session 2026-12-04 (h) — the user's cell sample (IRC5, RW 6.10.01, IRB 4600): a real RAPID program validated; `rapid_check` example

- Done:
  - **Inspected the user's three sample files:** a RobotStudio virtual-controller backup (`.tar`), the RobotStudio station (`.rsstn`) and the part's CAD (`.sat`).
    - They were read as data in an isolated scratch folder; nothing in them was run, and license files and DLLs were not extracted.
    - They are kept out of git (`.gitignore`, commit 5e1e5b8) because they carry serial numbers, personal paths, network addresses and license files.
    - The anonymous facts are in decisions.md, "Reference log — user cell sample": RobotWare 6.10.01 on IRC5, IRB 4600-40/2.55 Type C, the options, tasks and backup layout, the station's container and contents, and the SAT geometry.
  - **First validation on a real program.** All 8 RAPID files of the backup (2,259 lines; the main program module alone has 991 robtargets and 847 motion instructions):
    - 0 errors and 0 warnings;
    - every file lowers to IR;
    - formatting is idempotent and leaves the IR unchanged.

    The program uses only the motion-and-data subset RobotStudio generates (no IF/WHILE/FOR/TEST, functions, error handlers or interrupts), so this complements the corpus and does not replace it.
  - **New developer tool, `crates/rapid-core/examples/rapid_check.rs`.** For each file given on the command line it:
    - parses, checks and lowers the file;
    - checks that formatting is idempotent and preserves the IR;
    - prints diagnostics and a summary line.

    Exit status: 0 clean, 1 on any error, 2 on a usage error. It reads files as data, and a file that is not UTF-8 is decoded as ISO-8859-1 and flagged. There is no new dependency or library change.
  - **Cross-checks:**
    - every signal the program uses is configured in EIO.cfg with the type its instruction needs;
    - two SAT hole centres equal pierce targets in the main program module to within 0.0005 mm, so the user programs from exact CAD features.
- Stubbed (honest): nothing new. SAT import, any `.rsstn` reading, ADR-009 and a second north-star scenario are proposals only (decisions.md, the reference log's "Consequences").
- [UNVERIFIED]:
  - whether RobotWare 6.10 loads LF-only module files (our formatter writes LF; RobotStudio writes CRLF with no final newline);
  - the role of the backup's second, non-motion task (name redacted 2026-12-04; decisions.md reference log);
  - SAT units are inferred (header scale 1, which matches the program's mm coordinates), not taken from a format specification.
- Test evidence (this session, on the committed code plus the new example):
  - `cargo fmt --check`: exit 0.
  - `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`: exit 0, with rapid-core re-checked.
  - `cargo test --workspace --target x86_64-pc-windows-msvc --no-fail-fast`: exit 0; 25 `test result: ok` lines, 242 passed, 0 `FAILED`, 0 panicked.
  - `rapid_check` on the backup's 8 files: exit 0, `TOTAL files=8 errors=0 warnings=0 format_failures=0`.
  - Negative runs: invalid corpus files 57 and 58 exit 1 with their expected diagnostics; no arguments exits 2; a missing file exits 1.
- How to run what exists (verified this session): the session (f) commands are unchanged. To check any RAPID files, for example a controller backup's `RAPID\TASK1\PROGMOD\*.mod`:

      cargo run --release -p rapid-core --example rapid_check --target x86_64-pc-windows-msvc -- <file.mod|file.sys>...
- Next:
  1. **User decisions:**
     - ADR-009, now with a concrete first profile: IRC5 + RW 6.10;
     - native SAT import added to M2's scope (proposal);
     - confirm that the `.rsstn` format stays unread;
     - a second north-star scenario based on the plasma cell;
     - permission to put minimized, anonymized excerpts of the sample into the corpus.
  2. Manuals for the RW 6.10 profile: 3HAC050917-001 and 3HAC050946-001 at a revision covering 6.10.
  3. Then resume M2 (the wgpu renderer comes next).

### Session 2026-12-03 (g) — System parameters manual (RW 6.16.03) reviewed; ADR-009 proposed: user-selectable target RobotWare

- Done:
  - **Read the user-supplied *System parameters* manual** (3HAC050948-001 rev AD, RobotWare 6.16.03; all 940 pages, in layout mode because the default extraction drops tables).
    - It configures the controller through its `.cfg` files and does **not** define RAPID data types; it points to 3HAC050917-001 for those.
    - Facts logged in decisions.md with page cites: the I/O signal types and naming rules (which confirm A9's premise), task settings (Type, Main Entry, Check Unresolved References), installed and shared modules, NoOfRetry, the six configuration files, and the rule that configurations and backups must never go to an older RobotWare.
  - **Feasibility study: a user-selectable target RobotWare.** Evidence from all three manuals on file:
    - each RobotWare line has its own manual set;
    - features are gated by minor version (IOBusState `\Phys`, RW 5.09) and by installed option (Wrist Move, Multitasking, MultiMove);
    - configurations and backups are not compatible across major versions.

    A web check on RWS generations completes the picture (RWS 1.0 is not in RW 7, which ships RWS 2.0). Verdict: feasible. Written up as **ADR-009, status proposed**; it needs the user's approval because it spans crates and milestones.
  - **references.md:** the System parameters manual is added, along with a table of manual-set IDs per RobotWare line (RW 5.x, 6.x, 7/8), each ID taken from a manual's own reference table.
  - **Citation audit:** page numbers re-derived from hard page markers. The IOBusState cite is corrected to rev J p. 157; last session's rev J cites (131, 198, 205, 662, 1080) are confirmed.
- Stubbed (honest): nothing of ADR-009 is implemented. This session produced a design and documentation only; no code changed.
- [UNVERIFIED]:
  - The RWS 1.0 / 2.0 split comes from ABB's downloads page and the `abb_librws` README via web search, not from an RWS reference. Verify at M6.
  - The RW 6 and RW 7/8 instruction manuals (3HAC050917-001, 3HAC098387-001) and the RW 6 kernel (3HAC050946-001) are still not on file.
- Test evidence: no code changed since commit 5571bde. The gates quoted in session (f) were run this session on that code: `cargo test` exit 0 (242 passed), clippy and fmt exit 0.
- How to run what exists: unchanged from session (f).
- Next:
  1. **User decision on ADR-009:** approve or adjust it, and say which RobotWare versions to verify first.
  2. If approved: build phase 1 in `rapid-core` (the target type, cited tables for the facts already on file, the conformance pass, `! target:` lines in the corpus), then resume M2, with the target field going into the station archive.
  3. Manuals that would turn "unverified" profiles into verified ones:
     - RW 6: 3HAC050917-001 and 3HAC050946-001;
     - RW 7/8: 3HAC098387-001.

### Session 2026-12-03 (f) — M1 kernel verification (3HAC098388-001 rev C, RW 8.3); M2 paused for it

- Done:
  - **The kernel manual arrived** (user link: *Technical reference manual — RAPID kernel*, 3HAC098388-001 rev C, RobotWare 8.3). Every open M1 assumption was settled against it. Verdicts: A1 corrected (59 reserved words; BREAK/CONTINUE added; TASK not reserved), A2 verified and extended (Latin-1 letters), A3/A5/A6/A7/A11/A12 verified, A4 corrected (prefixed integers `0x`/`0o`/`0b`/`0d` exist), A8 verified with corrections, A9 tightened. Full table, rules and gaps are in decisions.md, "M1 verification log — RAPID kernel 3HAC098388-001"; the source is added to references.md.
  - **Lexer:** the manual's exact reserved-word list; Latin-1 identifier letters; every numeric-literal form of §2.5, including prefixed integers and out-of-range errors; "a number runs straight into a name" (§2.2).
  - **Parser:** BREAK / CONTINUE; ALIAS definitions; contextual TASK; named arguments (`Signal := do1`); conditional arguments (`\Name ? param`); the 32-character name limit, now actually reported.
    - **Missing-token recovery** names the missing word where it belongs, for example "missing ENDIF … (kernel §4.16) — found 'ENDPROC'", and leaves error markers, so a recovered parse is still refused by lowering.
  - **Checker:** new manual-cited rules across module, data, routine, statement and call checks, each with its § in the `check` module doc; the list is in decisions.md.
    - Types compare by §2.17, and only between types the checker knows. This removed false errors on dnum literals (§2.13) and on types declared in other modules.
    - A rejected ALIAS no longer cascades into one error per use.
  - **IR (ADR-008):**
    - `ArgIr::Conditional` and `ModuleIr.aliases`;
    - an AND/OR short-circuit evaluation contract (§3.1);
    - BREAK/CONTINUE lowering; CONTINUE in a FOR steps the counter (§4.9's own example);
    - named required arguments lowered positionally;
    - a conditional `\WObj` on motion is refused, not dropped.
  - **Formatter and property tests:** the new tokens and constructs (BREAK, CONTINUE, ALIAS, TASK, `?`, prefixed numbers) are added to the token-soup proptests.
  - **Corpus 63 → 89** (46 valid / 43 invalid). Every invalid file now carries `! expect: <text>` lines, and `corpus_parse.rs` fails any file rejected for a different reason than the one it was written for. That stricter test exposed the false positives and misplaced parser diagnostics fixed above.
  - **Corpus signature audit:** every instruction and function the valid corpus calls was matched against the manuals. One unverified call turned up: `SpeedLimAxis 1, 90;` in corpus 04, from the first session, which is not in rev J. It is replaced by the manual's own `VelSet 50, 800;`. Incr, ISleep, IWatch and VectMagn are now verified, and the `\TLoad` line carries an `! ASSUMPTION:` comment.
- Stubbed (honest), each a logged gap rather than a silent misparse:
  - RAPID placeholders (§2.9) fail with a generic parse error, not a dedicated "not supported" one.
  - Comment placement (§2.10) is accepted anywhere (a superset).
  - Not enforced: the "PERS alone on its line" rule, the 80-byte string limit, switch-parameter use outside `Present` and calls, and errno/intno read-only.
  - A conditional `\WObj` on motion is refused at lowering.
  - Late-binding calls still fail with a generic `found '%'` message.
- [UNVERIFIED]:
  - **A10** (TEST evaluates its subject once): the manual is silent.
  - **`\TLoad`**: needs the RW 6+ *Instructions, Functions and Data types* volume.
  - **RobotWare-version differences:** the kernel manual is RW 8.3, the instruction volume predates RW 6, and RW 6/7 controllers may differ; for example, comments in records were limited before RW 8.3.
  - The corpus has never run on a real controller.
  - Everything that needs the GitHub remote (CI bench, fuzz, mac/linux).
- Test evidence (ran this session, quoted):
  - `cargo fmt --check` → exit 0.
  - `cargo test --workspace --target x86_64-pc-windows-msvc --no-fail-fast` → exit 0, both before and after the final corpus-04 edit. **25 suites, `test result: ok` ×25, 242 passed, 0 uppercase `FAILED` lines, 0 `panicked` lines.**
    - rapid-core unit **165 passed**: check 57, lower 39, parser 32, lexer 24, format 9, diag 3, version 1.
    - corpus_lex 4, corpus_parse 3, format_roundtrip 5, lexer_properties 2, lowering 5, parser_properties 2.
    - program-ir 7 (validate 5, text 1, version 1), station-model 20, viewport 19, automation-api 4, openstation-app 2, skeletons 1 each.
  - `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings` → exit 0. It was re-run after touching `rapid-core`/`program-ir` to force a re-check: `Checking program-ir … Checking rapid-core … Finished`.
  - `cargo test -p rapid-core --target x86_64-pc-windows-msvc --test corpus_parse` → `test result: ok. 3 passed`; the corpus counts valid=46 invalid=43 total=89.
- How to run what exists (verified this session, Windows PowerShell): use the environment lines from session (d), then

      cargo test --workspace --target x86_64-pc-windows-msvc --no-fail-fast
      cargo test -p rapid-core --target x86_64-pc-windows-msvc --test corpus_parse   # corpus: valid clean, invalid for the stated reason
      cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
      cargo fmt --check

- Next:
  1. Resume M2: wgpu renderer → Display Modes panel + i18n → camera input + view cube → pick/snap targets + gizmos → AutomationHook ops + SC-M2 E2E → station archive → IRB 1200/4600 from verified ABB data → 1M-triangle perf check.
  2. Waiting on the user (no action until provided):
     - the RW 6+ instructions volume (settles `\TLoad`);
     - the RobotWare version of the target controller (decides whether pre-8.3 rules such as the record-comment limitation matter);
     - real exported RAPID modules for the corpus;
     - the GitHub remote.

### Session 2026-12-03 (e) — M2 started (user waiver); geometry core: station-model + viewport

- Done:
  - **User decisions recorded:** M2 may start with M1's two CI-only boxes open (gate waiver in decisions.md); ADR-007 approved — new `viewport` crate + deps `glam`, `gltf`, `stl_io`, `tobj` (justified in decisions.md; architecture.md crate map updated).
  - `station-model::mesh` — validated indexed triangle `Mesh` (mm, f32): bounds, face/vertex normals, sorted unique edges (wireframe/edges modes), transformed append, `cuboid` helper; `Aabb` with corners/edges.
  - `station-model::import` — glTF 2.0 (`.gltf`/`.glb`, embedded or external buffers; textures never decoded; node hierarchy baked via an explicit stack; strips/fans converted; points/lines counted and skipped), STL (ASCII + binary), OBJ (triangulated, materials ignored) → one mesh per file in station convention **mm, Z-up**. glTF defaults follow its spec's fixed units/axes (metres, +Y up → ×1000, rotate to Z-up); STL/OBJ default to mm, Z-up (overridable). Every failure is a typed error, never a panic.
  - `station-model::scene` — `Station` scene graph: objects (kind, `f64` pose, parent link, mesh ref, display props), reparenting that preserves world pose and refuses cycles, world poses/bounds, targets relative to work objects, per-object `DisplayProps` (5 modes, visibility, clamped opacity, colour) and a global display-mode override.
  - `viewport` (new) — orbit `Camera` (Z-up; basis derived from yaw/pitch so straight-down views have no singularity; pan scaled to the viewport, zoom clamps, fit-to-bounds on the narrower FOV, 7 view-cube presets, scene-aware near/far), hand-written view/projection matrices (glam 0.34 dropped its matrix constructors) with depth 0..1 for wgpu, picking rays, `project`; `pick` (two-sided Möller–Trumbore, slab test, nearest visible object with world point + viewer-facing normal); `snap` — Vertex / EdgeMidpoint / FaceOrigin / Free on the **planar face outline** (coplanar flood fill), so CAD triangulation diagonals never attract snaps (caught by reviewing my own test expectations before the first run), and a deterministic target orientation (Z into the surface; documented as a UI convention, not a robot fact).
- Stubbed (honest): nothing in the app yet — renderer, Display Modes panel, i18n strings, camera input, gizmos, test-hook ops, station archive format, robot descriptions (IRB 1200/4600 need verified ABB product data first) are all still to do. No M2 acceptance criterion is met yet.
- [UNVERIFIED]: performance on a ≥1M-triangle glTF (no such file loaded yet; brute-force picking is O(triangles) per click and may need a BVH).
- Test evidence (ran this session, quoted): `cargo test --workspace --target x86_64-pc-windows-msvc` → exit 0, **25 suites, 0 not-ok** — station-model unit **20 passed** (mesh 6, import 6 incl. glTF mm/Z-up conversion and binary STL, scene 7, version 1), viewport unit **19 passed** (camera 8 incl. depth-range and project→ray round trip, pick 5 incl. a proptest, snap 6). `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings` → exit 0; `cargo fmt --check` → exit 0.
- How to run what exists (verified this session): same commands as session (d); the new crates run with `cargo test -p station-model -p viewport --target x86_64-pc-windows-msvc`.
- Next: wgpu renderer inside the egui app (shaded / edges / wireframe / points / bbox passes) → Display Modes panel + i18n string table → camera input + view cube → pick/snap target creation → test-hook ops + SC-M2 E2E scenario → station archive → robot descriptions from verified ABB data → 1M-triangle perf check.

### Session 2026-12-03 (d) — M1 parser: chumsky AST, diagnostics, recovery; corpus 21

- Done:
  - `rapid-core::diag` — `Diagnostic` (severity/span/message), `LineIndex` (byte offset → 1-based line/char-column), and `render()` producing `file:line:col: severity: message` plus a caret `^~~~` snippet (M1 diagnostic bar).
  - `rapid-core::ast` — full-fidelity spanned AST: module (attributes), data/record/routine declarations (params with optional groups `\p | p`, dims), all verified statements (block+compact IF, WHILE, FOR..STEP, TEST/CASE/DEFAULT, GOTO/label, RETURN, RAISE, RETRY, TRYNEXT, EXIT, CONNECT), expressions (nums/strings/bools, refs, calls, `{}` indexing, `.` components, unary/binary ops, aggregates, parens) + explicit `Error` nodes for recovered regions.
  - `rapid-core::parser` — chumsky 0.14.2 (`default-features = false`, `features = ["std","pratt"]`; the default `stacker` needs `cl.exe` we don't have, ADR-005). `parse_module(&str) -> ParseOutcome { module, diagnostics }` is **total**: lexer error tokens become diagnostics; a token pre-scan rejects >512-deep nesting; the parse runs on a 64 MiB-stack thread with panic-to-diagnostic at `join`. Statement-level and declaration-level error recovery (skip to `;`/sync keyword → `Stmt::Error`/`Decl::Error`, rest of the file keeps parsing). Operator priority = assumption **A7**, encoded once in the pratt table with gapped strengths (unary ops bind strictly between rows); declaration/parameter grammar = assumption **A8** — both logged in decisions.md with the statement-grammar page citations (Compact IF p. 60, block IF p. 132, FOR p. 111, WHILE p. 707, TEST p. 551, RETURN p. 368, RAISE p. 338, CONNECT p. 66, module attrs p. 330).
  - Corpus 15 → 21: +4 valid (records+attributes, BACKWARD/UNDO, nested control, compact-IF variants), +2 invalid at *parse* level (missing ENDIF, broken declaration). `corpus_lex.rs` now pins the four lex-invalid files by name; new `corpus_parse.rs` asserts **every valid file parses with zero diagnostics** and every invalid file reports ≥1.
  - Found & fixed during corpus design: declaration recovery originally refused to consume a leading declaration keyword, so `VAR num := 5;` (broken after its own starter) killed the whole module; recovery now consumes the first token unconditionally (except `ENDMODULE`).
  - **Parse benchmark (criterion 0.7, `benches/parse_bench.rs`):** a generated, realistic, clean-parsing **5,023-line module parses in ≈ 21 ms** on this machine (criterion `[20.3, 21.1, 22.7] ms`, release, msvc target) — 5× inside the 100 ms budget. criterion 0.8 was rejected: its `alloca` dep compiles C via the missing `cl.exe` (pattern logged in decisions.md).
  - **Semantic checker v1 (`rapid-core::check`, same session):** single-module analysis — duplicate names per scope (module/record/routine, case-insensitive) · GOTO/label resolution (routine-wide, duplicates flagged) · same-module call checks (PROC/FUNC/TRAP misuse, positional arity = required params, switch names ∈ optional params, VAR/PERS/INOUT arguments must be lvalues) · assignment to CONST · CONNECT target must be a TRAP · declaration-initializer, assignment and condition type checks where both sides are trivially known (literals, direct refs, unary ops, known-FUNC returns) · `CONST num` folding with division-by-zero, variable-reference and cycle diagnostics. Unknown names are deliberately tolerated (assumption A9 in decisions.md — signals/builtins/other modules). 20 unit tests; the valid corpus must now parse **and check** clean (`corpus_parse.rs` extended).
  - **Formatter v1 (`rapid-core::format`, same session):** token-stream-driven (no token added/dropped/reordered ⇒ parse preserved by construction; comments and blank lines survive; total on any input). Style: 4-space indent, one statement/line, UPPERCASE keywords, spaced operators and `:=`, tight `\Switch:=value`, blank runs collapse to one. Tests: **round-trip** — every valid corpus file formats, reparses clean, and yields a span-stripped-identical AST (the M1 acceptance property); idempotence over the whole corpus (valid + invalid) and over token soup (proptest); hand-reviewed golden snapshots of 05/06 pin exact layout (a golden eyeball caught `ENDIF y := 2;` line-joining that structural tests cannot see — fixed, regression-tested).
  - **IR v1 + lowering (`program-ir::ir/validate/text` + `rapid-core::lower`, same session; ADR-006):** the language-neutral node set is real — per-routine **flat instruction arrays** (pc-indexed, `Jump`/`JumpIfNot` + fallthrough; `RETRY` = re-run failing pc) with first-class neutral `Motion`/`SetSignal`/`InvertSignal`/`WaitSignal`/`WaitTime`/`BindInterrupt` instructions and a symbolic `External` escape for link-time names (M4). FOR lowers to the **manual-verified** scaffold (p. 108–109: bounds evaluated once, default step 1/−1, inclusive between-bounds test); TEST stores its subject once (A10); GOTO backpatches within its section (A12); Move\*/Set/Reset/InvertDO/WaitDI/WaitDO/WaitTime lower only on their verified shapes — wrong shapes are **errors**, never silent. Lowering is total; recovered ASTs are refused with diagnostics. `program-ir` ships a structural validator (all indices + jump targets in range) and a deterministic text dump; a hand-reviewed golden IR dump of 05-control-flow pins resolution and jump layout. New deps: none external — `rapid-core` now depends on `program-ir` (the architecture's stated direction).
  - **Corpus 21 → 63 (same session; M1 floor of 60 met and asserted):** 24 new valid files (16–39: WaitUntil, realistic palletize/pick-place/weld cells, optional-parameter groups, conformant arrays, nested records, ERROR filters, BACKWARD/UNDO motion, GOTO state machines, TEST on strings, deep nesting, numeric literal forms, lowercase keywords, comment torture, LOCAL shadowing, SYSMODULE attrs, minimal shapes) and 18 new invalid files split by pipeline stage (96–99 parse, 70–79 checker, 80–83 lowering — incl. late-binding `%name%` as a diagnosed-unsupported construct). 21 new instruction/function signatures verified verbatim first (decisions.md "M1 corpus session"). `corpus_parse.rs` invalid test now exercises parse → check → lower and `corpus_has_at_least_60_files` pins the floor. Found: checker v1 lacks alias types (`VAR errnum x := 0` false-positive) — next increment.
  - **Checker: alias data types (same session):** the complete 29-entry alias table extracted verbatim from rev J ("… is an alias data type for …" — 28 → num, errstr → string) now resolves before every type comparison (initializers, assignments, conditions), so `VAR errnum e := 0` and the manual's own `CONST dionum close := 1` check clean while `VAR dionum x := TRUE` still errors. 2 new unit tests; corpus 17 exercises both forms.
- Stubbed (honest): task linking (multi-module name resolution, `External` → real targets) and IR execution are M4 by design. IR value-level neutrality (canonical pose/speed vocabulary) deferred until a second frontend exists — ADR-006 records the debt. Element/component access on a *computed* value (e.g. `f(x).y`) is refused with a diagnostic, not lowered. Checker is v1: no record-component type lookup, no builtin-instruction registry (unknown callees unchecked), no whole-program (multi-module) resolution — scope policy in A9. Late-binding calls (`%"name"%`) lex but do not parse (no grammar rule yet). cargo-fuzz targets not set up — libFuzzer wants clang/nightly this no-admin box lacks; they belong in nightly CI once the GitHub remote exists. `Expr::Num` stores the parsed `f64` only; exact literal text stays recoverable via the span.
- [UNVERIFIED]: A7 operator priority and A8 declaration/parameter grammar against the kernel manual (3HAC050946) — implemented per standard RAPID and pinned by unit tests either way; new **A10** (TEST subject evaluated once), **A11** (IN params by-value), **A12** (GOTO stays in its section) — same manual dependency; corpus files 12–15 not run on a real controller; everything listed in session (c) that needs the GitHub remote.
- Test evidence (ran this session, quoted): `cargo test --workspace --target x86_64-pc-windows-msvc` → exit 0, all **23 suites ok, 0 not-ok** (re-run clean after the corpus grew to 63) — rapid-core unit **106 passed** (lexer 20, diag 3, parser 22, checker 22, formatter 9, **lower 29**, version 1), program-ir unit **6 passed** (validate 4, text dump 1, version 1), **lowering 5 passed** (all 39 valid files parse→check→lower→validate clean, refusal of recovered parses, golden IR dump, 2 totality/soundness proptests), corpus_lex 4, **corpus_parse 3** (60-file floor, valid parse+check, invalid full-pipeline), format_roundtrip 5 (round-trip + idempotence over all 63 files), lexer/parser properties 2+2, automation-api 4, openstation-app 2, skeletons 5×1. `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings` → exit 0 (one `large_enum_variant` finding fixed by boxing `Motion`). `cargo fmt --check` → exit 0. Bench (earlier this session): `parse/module_5023_lines time: [20.288 ms 21.143 ms 22.710 ms]`.
- How to run what exists (verified this session, Windows PowerShell):

      $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\openstation-tools;$env:PATH"
      $env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\openstation-target"   # keeps target/ out of OneDrive sync
      cargo test --workspace --target x86_64-pc-windows-msvc
      cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
      cargo run -p openstation-app --target x86_64-pc-windows-msvc    # blank window; add --smoke for the self-test

- Next:
  1. **M1 gate decision for the user:** everything locally doable is done (corpus 63 ✓, round-trip ✓, bench 21 ms local ✓); the two remaining acceptance boxes — bench on CI hardware, 60 s fuzz — need the deferred GitHub remote. Either provide the remote to close M1, or approve starting M2 with those two boxes outstanding (CLAUDE.md rule 2 requires your call).
  2. **Waiting on user (no action until provided):** GitHub remote (CI + mac/linux SC-M0-01 + nightly fuzz job + bench-on-CI-hardware checkbox); RAPID kernel/overview manual excerpt (closes A1–A3, A6–A12; `\TLoad` RW6 signature); real exported RAPID modules to grow the corpus further.

### Session 2026-12-03 (c) — MSVC toolchain landed; window VERIFIED on Windows

- Done:
  - User authorized xwin. Working no-admin MSVC setup (full recipe in ADR-005 resolution): xwin 0.10.0 `splat --disable-symlinks` into `%LOCALAPPDATA%\xwin` (include-alias symlink fails without privileges — harmless, libs complete: crt 41 / um 482 / ucrt files verified incl. msvcrt.lib, kernel32.lib, ucrt.lib); `rust-lld.exe` copied to `%LOCALAPPDATA%\openstation-tools\lld-link.exe`; `~/.cargo/config.toml` (user-level, outside repo) points `[target.x86_64-pc-windows-msvc]` at that linker + the three `-Lnative` lib dirs.
  - **SC-M0-01 verified on Windows (quoted from this session):** `--version` → `openstation 0.0.1` exit 0 · `--smoke` → `smoke: window opened and closed cleanly` exit 0 · windowed launch → process alive with OS `MainWindowTitle = 'OpenStation'`.
  - **Full workspace suite on `--target x86_64-pc-windows-msvc`, no exclusions:** all crates ok — automation-api 4, openstation-app 2, lexer 20, corpus 3, properties 2, skeletons 6×1; 0 failed. Clippy `-D warnings` on the msvc target: Finished clean.
  - GNU incident root-cause confirmed toolchain-specific (same code runs under msvc). The `--exclude openstation-app` caveat is retired; local work now uses the msvc target for everything.
  - Failed detours, for the record: `cargo install xwin` cannot build here (its `ring` dep needs a real C compiler; the rustup gnu `gcc` is link-only) — the official release binary was used instead, per user authorization.
- Stubbed (honest): unchanged from session (b) — window intentionally blank until M2; hook impl answers not-yet-supported.
- [UNVERIFIED]: window on macOS + Linux and the whole CI matrix (needs the deferred GitHub remote); A1–A3 + A6 lexical facts (need kernel/overview manual); `\TLoad` RW6+ signature.
- How to run what exists (verified this session, Windows PowerShell):

      $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\openstation-tools;$env:PATH"
      $env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\openstation-target"   # keeps target/ out of OneDrive sync
      cargo run  --target x86_64-pc-windows-msvc -p openstation-app            # opens the OpenStation window
      cargo test --target x86_64-pc-windows-msvc --workspace                   # full suite, no exclusions
      cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
      cargo fmt --all --check

- Next: parser session (chumsky AST over the token stream, corpus → 60, criterion bench, fuzz targets); kernel/overview manual excerpt when available; GitHub remote whenever you want CI + mac/linux verification.

### Session 2026-12-03 (b) — ADR-001 approved; app shell; manual verification

- Done:
  - **ADR-001 accepted** (explicit approval by the user) → UI crate `openstation-app` built on eframe 0.38/egui/wgpu: blank window, `--smoke` (open → render → self-close → marker line) and `--version` flags, and the app-side `AutomationHook` implementation answering honestly with "lands in M<n>" errors. Crate map updated (architecture.md); pins + caveats in ADR-005.
  - **ADR-004**: user direction recorded — multi-brand (non-ABB) support is a product goal; IR/schema neutrality is now a review criterion (RoboDK-style breadth, RAPID first).
  - **Official manual verified** (user-supplied 3HAC16581-1 rev J, downloaded + text-extracted): string rules (§3.57) → **lexer corrected** (`\\` doubling enforced, `BadStringEscape` error, `\xx` hex escapes as new assumption A6); num literal forms (§3.34) partially verify A4; all corpus-used instruction signatures verified verbatim (Move*/WaitDI/WaitTime/SetDO/CONNECT/ISignal*/ITimer/AccSet, ERR_ constants). Finding: `\TLoad` does not exist in rev J Move* — RW6+ addition, kept as assumption. Full log: decisions.md "M1 verification log". Corpus now 15 files (11-string-escapes, 93-bad-string-escape added).
  - CI: `e2e-smoke` job added (runs the real app with `--smoke` on 3 OSes; Linux under xvfb + mesa-vulkan). Scenario `e2e/scenarios/SC-M0-01-app-launches.md`; roadmap feature↔scenario row added.
  - M0 checkboxes ticked where true (CHANGELOG/guide; ADR-001 approved); the two CI-dependent boxes stay open, annotated.
- Stubbed (honest): app window is intentionally empty (M2 fills it); `AutomationHook` app impl returns not-yet-supported for everything.
- **Toolchain incident (local only):** on this no-admin machine's `x86_64-pc-windows-gnu` toolchain, ANY binary linking `wgpu 30` crashes pre-main (STATUS_ACCESS_VIOLATION, "unknown module"). Isolated via micro-probes: `windows 0.62` OK, `winit 0.30` OK, `egui 0.38` OK, `wgpu 30` alone crashes; reproduced debug/release, GNU ld and lld, eframe 0.38 and 0.32, ±accesskit. MSVC escape routes all need user action: VS Build Tools (admin) or `cargo install xwin` (sandbox denied this session). Until then local runs/tests exclude the app: `cargo test --workspace --exclude openstation-app`. The app still builds, clippy-passes and fmt-passes locally.
- [UNVERIFIED]:
  - SC-M0-01 smoke + full CI matrix: needs a GitHub remote (user deferred) — the app has never actually been seen running anywhere yet.
  - A1–A3 lexical facts (reserved words / identifiers / comments): need the RAPID *kernel* or *overview* manual (3HAC050946 / 3HAC050947); the supplied volume doesn't cover lexical elements. A6 (`\xx` escape) likewise.
  - `\TLoad` exact RW6+ signature.
- Test evidence (ran this session): `cargo test --workspace --exclude openstation-app` → all ok (automation-api 4; skeletons 6×1; lexer unit **20**; corpus 3; properties 2; 0 failed). `cargo clippy --workspace --all-targets -- -D warnings` → Finished. `cargo fmt --all --check` → exit 0. `cargo test -p openstation-app` on win-gnu → STATUS_ACCESS_VIOLATION (the incident above, quoted from the run).
- How to run what exists (verified this session, Windows PowerShell):

      $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\openstation-tools;$env:PATH"
      $env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\openstation-target"   # keeps target/ out of OneDrive sync
      cargo test --workspace --exclude openstation-app
      cargo clippy --workspace --all-targets -- -D warnings
      cargo fmt --all --check

  (`cargo run -p openstation-app` is the app entry point but does NOT run on this machine's GNU toolchain — see incident; on MSVC/Linux/macOS it should open the blank window, unverified.)
- Next:
  1. **User decision (one of):** (a) allow `cargo install xwin --locked` + running it (then I set up MSVC locally and verify the window), (b) install VS Build Tools yourself (admin), or (c) leave local app verification to CI once a remote exists.
  2. **User (optional):** kernel/overview manual excerpt ("Lexical elements" / "Basic elements") → closes A1–A3, A6.
  3. Parser session: chumsky AST over the token stream, first declarations/statements, corpus → 60, criterion bench, fuzz targets.

### Session 2026-12-03 — M0 foundation + M1 lexer

- Done:
  - Dev machine had no Rust/git and no admin rights: installed rustup (stable 1.100.1, `x86_64-pc-windows-gnu` host — MSVC needs admin for Build Tools) and MinGit per-user. GNU-target quirk: `dlltool` needs an assembler; fixed with an `llvm-ar`-as-dlltool shim in `%LOCALAPPDATA%\openstation-tools` (copied from the rustup `llvm-tools` component). CI still covers MSVC via `windows-latest`.
  - Git repo initialized (branch `main`); 7 commits, all `M<n>:`-formatted.
  - Cargo workspace: 8 crate skeletons (`program-ir`, `rapid-core`, `station-model`, `kine`, `virtual-controller`, `controller-comms`, `backup`, `automation-api`), each with a doc-comment contract and smoke tests; workspace lints deny unsafe and warn on unwrap/expect/panic/todo.
  - `automation-api`: v0 `AutomationHook` trait + op/probe/report vocabulary (ADR-002), traceable to the north-star assertions; proven implementable + object-safe by an in-crate fake.
  - GitHub Actions matrix CI (`.github/workflows/ci.yml`): fmt, clippy `-D warnings`, build, test on ubuntu/windows/macos.
  - CHANGELOG.md, docs/USER_GUIDE.md created.
  - **ADR-001 written** (tradeoff matrix; recommends egui + wgpu/eframe; runner-up Bevy) — **awaiting user approval; no GUI code written**.
  - M1 begun per m0 step 5: hand-written RAPID lexer in `rapid-core` — total (never panics; error tokens with actionable messages), lossless (byte-for-byte round-trip, trivia preserved), spans on every token; ASCII-case-insensitive keyword table (58 reserved words). ADR-003 records lexer design + chumsky as the parser choice.
  - Corpus: 10 valid + 3 invalid files under `rapid-core/tests/corpus/`; corpus harness asserts zero error tokens (valid), ≥1 (invalid), and round-trip + span tiling for all; proptest properties: totality/losslessness over arbitrary input, clean lexing over RAPID-ish token soup.
- Stubbed (honest): the 7 domain crates are contract-doc skeletons with no domain logic; `AutomationHook` has no real implementor yet (first real one is the UI crate after ADR-001, consumed by E2E in M2); no parser/AST/checker/formatter yet.
- [UNVERIFIED]:
  - CI on the three OSes — no GitHub remote exists; the workflow file has never run. Next session with a remote: push and watch Actions.
  - "Blank application window on 3 OSes" (M0 acceptance) — blocked by the ADR-001 gate, intentionally not attempted.
  - Corpus files against a real controller; lexical facts A1–A5 (see decisions.md, "M1 lexical assumptions") against the RAPID kernel manual.
- Test evidence (ran this session, quoted): `cargo test --workspace` → suites all `ok`, including `rapid-core` unit `18 passed; 0 failed`, corpus `3 passed; 0 failed`, properties `2 passed; 0 failed`; `cargo clippy --workspace --all-targets -- -D warnings` → `Finished`; `cargo fmt --all --check` → exit 0.
- How to run what exists (verified this session, Windows PowerShell):

      $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\openstation-tools;$env:PATH"
      $env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\openstation-target"   # keeps target/ out of OneDrive sync
      cargo test --workspace
      cargo clippy --workspace --all-targets -- -D warnings
      cargo fmt --all --check

  (`openstation-tools` on PATH is only needed on this GNU-toolchain machine; a normal MSVC or Linux/macOS setup runs bare `cargo test --workspace`. There is no runnable application yet — by design, pre-ADR-001.)
- Next:
  1. **User:** approve/adjust ADR-001 (egui + wgpu recommended) — unblocks the app shell and the blank-window criterion.
  2. **User:** create a GitHub remote (or say where to push) so CI can run; then verify the 3-OS matrix.
  3. **User (when convenient):** RAPID kernel manual excerpt ("Lexical elements") or real exported `.mod` files — settles assumptions A1–A5 and seeds the corpus with ground truth.
  4. Parser session: chumsky AST with spans over the token stream, first statements/declarations, corpus → 60 files, criterion parse benchmark, fuzz targets.
