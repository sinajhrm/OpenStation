# ENG-3 — the window's own command paths and the log: repairs from the third reading

Package of docs/plan/eng-2.md, section ENG-3 (lead note L40). Seventeen items, all built. Base commit `f9bb54c`.

## Changelog

### Fixed
- A key typed into the Command line by mistake no longer reaches the log when the reach card's **Recheck** (or anything else) adds a sentence to the refusal in the status bar; Recheck now shows the check's own sentence.
- A name or typed value that holds `‹` or `›` can no longer end its name span early in a diagnostics bundle made without names; the name of a file saved with `diagnostics.save` is left out of such a bundle too.
- Simulate path logs the start of its run, as every other run of the window does.
- The window's own handling of `open`, `recent.open`, `simulate` and the assistant's commands gives the engine's refusals first (a misspelt argument is no longer ignored: `simulate colisions=false` used to run with the collision check) and writes the engine's log lines; a menu command refused while a backup edit runs, and a background edit whose result went stale, are logged too.
- A command typed in other letters (`Collision.Matrix`, `IO.Answer`) with a backup open is no longer run on a copy of the backup that is then thrown away.
- An AI client's changes to the simulated I/O (`io.signal.add`, `io.at`, `io.answer` …), to the RobotWare the program is checked for, to which paths `main` calls or what a path calls, and the configurations `reach.check apply=true` pins to a station's targets are now shown on the change card in Ask mode and refused in Plan mode, instead of running at once.
- The automatic answer set while a background backup edit runs is kept when the edit ends.
- A read by an AI client or the local API (`io.trace`, `io.value` …) no longer drops the station's last run, its playback and its collision report.
- A failing station backup command sent by the local API or an AI client no longer drops the lines typed in the Command line meanwhile.
- The collision check after a station run: an AI client's run made while a check runs waits and is then checked; a run asked for with `collisions=false` drops a check still waiting for an earlier run; a run that stops on a program error is checked everywhere (engine, window, AI clients), and the error says what the check found; `simulate speed=…` typed in the window is checked in the background, never inside the call.
- A uv download over its size limit says "larger than … MB" instead of "stopped".

## User guide

Section "Collisions", bullet **After every run.** — replace the bullet's first sentence by these two and keep the rest:

> When a station's program has run, its collision check follows by itself in the background (the status bar shows "Collision check" with **Cancel**). A run that stops on a program error is checked too, up to where it stopped (the robot moved until then), and the error message ends with what the check found; a run started while another check is running is checked when that one ends, and a run asked for with `collisions=false` is not checked, nor is an earlier run whose check was still waiting.

Section "A line typed by mistake" (diagnostics): no change of meaning; the sentence "So a key pasted into the Command line by mistake … stays out of the log file and out of every bundle" now holds without the two exceptions lead note L40 named (the reach card's Recheck, a name holding `›`).

## Decisions and assumptions

Entry for docs/decisions.md:

**The third reading's repairs (package ENG-3), 2026-12-24.** Lead note L40: two readers went over the code merged by hand since L36 and over the lead's repairs of that day; sixteen findings were confirmed by a second reader, two more came up at the integration of M4-c5 and M2-b5a. Each repair, with its finding (file and function):

1. *The status line with a typed word.* `ui/controller.rs` `log_status`: the mark of a refusal that quotes a typed word (`VcState::typed_status`) is kept while the status line still contains that text, and the log gets the line with that text replaced by "a typed line" and `api::REFUSED_WORD` (new helper `logged_status`); the mark is cleared once the line no longer holds it. `ui/reachview.rs` Recheck clears the status line before it checks, as Check reach does. Finding: Recheck appended " · <summary>" to the refusal, which was then not equal to the mark and was logged whole.
2. *Name marks inside a name.* `diag::named` writes `‹` and `›` inside the text as `<` and `>`. Finding: a close mark inside ended the span early, and the rest of a task label reached a bundle made without names.
3. *`diagnostics.save`* logs the file's name with `diag::named` (`api/diagcmds.rs`). Finding: the name was logged under the target `openstation`, which a bundle shows without names.
4. *Simulate path* (`ui/work.rs` `run_path_simulation`) calls `diag::log_run_start` before the run.
5. *`run_call`'s own branches* (`ui/console.rs`): for `open`, `recent.open`, a run of main at 100 % (`simulate` without `speed=` and with entry main) and the assistant's window commands, `api::log_call` and `api::check_call` come first (a refusal is logged with `api::log_failure` and nothing runs), and a failure of the branch is logged after it. New `api::run_unlogged` (the engine's `run` without its log lines) is used where such a path hands the call to the engine itself, so each call is logged once: the two places in `ui/assistant.rs` (`ai.chat.export` with no open chat, `ai.fallback` without `reset=true`) and `engine_station_run`.
6. *`run_call_maybe_background`* (`ui/tasks.rs`): its "wait for … to finish" refusal writes the call and its failure; `finish_backup_call` writes the failure of a result that went stale (the worker's `run` logged the call already).
7. *`in_background`* (`ui/tasks.rs`) lower-cases the name once and compares every prefix on it.
8. *The AI clients' change check* (`agent/changes.rs` `Snapshot`): the snapshot, its fingerprint and its diff rows now hold the simulated I/O as the station file writes it (`io::to_json`: signals, scripted inputs, start values, a backup's automatic answer), the RobotWare of the station's program, the paths `main` calls in order, each station path's calls and inline instructions, and the configurations pinned to station targets (`program.confs`, by target name; diff row "target X: configuration [..] (was [..])"). The last four were found by the guard the brief asked for (`agent::tests::every_edit_command_changes_something_the_snapshot_sees`) and its review: `station.robotware`, `path.uncall`, `path.main`, `path.order`, `path.call` and, on a station, `reach.check apply=true` changed nothing the snapshot saw, so an AI client's call of them ran without a question in every mode, the same defect as `io.*`. The guard runs every `CmdKind::Edit` command with sample arguments on the demo station (or the sample backup) and fails for a command whose change the snapshot does not see, unless it is listed in `UNSEEN_EDITS` with its reason. `reach.check apply=true` has its sample: a pin on Target_10 that the reach walk corrects (the first selector `cfx` 0–7 for which `reach::check_station` gives a suggestion), set in the test's state directly. Only `autoconf` stays listed: without `apply=true` it only lists, and the sample backup's routines have no configuration to change; with it, it changes a backup's module text, which the snapshot holds.
9. *The automatic answer across a background edit* (`ui/tasks.rs` `finish_backup_call`): the copy that takes the backup's place gets the window's `response_s` (set by `io.answer` on the window's thread, which does not move the revision; no command run on the copy changes it).
10. *Reads keep the run* (`ui/aiwin.rs` `mcp_run`, `ui/console.rs` `continue_api`): `after_change` only after a command that may change something (`api::find(..).is_none_or(|s| s.edits)`, the rule `after_call` uses). The backup branch of `continue_api` still catches up after every station backup command (a restore may open another station).
11. *The Command line's queue* (`ui/tasks.rs`): `start_backup_call` no longer clears it; the Command line's and menus' path (`run_call_maybe_background`) clears it in its own `then` when the command fails.
12. *An AI client's run while a check runs* (`ui/aiwin.rs` `mcp_station_run`, `ui/simview.rs`): the check waits (`CollisionUi::waiting`, `check_station_run_when_free`, started by `collision_tick` through `start_waiting_check` once no check runs) if its run is still the one shown, else it is answered as stale with the engine's log lines; a later AI run answers an earlier waiting one as stale at once.
13. *`collisions=false`* (`ui/simview.rs` `check_after_station_run`): the flag is set from the run's own choice, so a run without the check drops one still waiting. `engine_station_run` drops it as well when it keeps a run (the caller sets it again when that run is to be checked).
14. *A run stopped by a program error* (lead's decision, L40): the engine's `simulate` (`api/commands.rs`) runs the check when a run was kept (the run's id changed) and adds its sentence to the error's message; `engine_station_run` starts the check on the same condition, not on `result.is_ok()`; `mcp_station_run` answers the error with the check's sentence added. The window's own run already did.
15. *`simulate speed=…` typed in the window* (`ui/console.rs` `run_call`): any station `simulate` other than the window's own run of main at 100 % goes through `engine_station_run` (the engine's run with `collisions=false`, logged once as asked), and its check follows in the background through `check_after_station_run`.
16. *The I/O tab test's race* (`tests/ui_headless.rs` `io_tab_shows_the_same_sections_in_station_and_backup_mode`): the test waits for the run's background work (`settle`) before it clicks. The other window tests that run a station and then click were read: `sc_m3_13_closest_approaches_in_both_run_tabs` shows the Run tab right after a station run, and the Collisions card brings forward that same tab; the rest run with `collisions=false` or settle first.
17. *The uv download* (`ext/runtime.rs` `download`): too big is decided before the transport's error is mapped. The tests' scripted transport `Serve` answers `Cancelled` when its sink refuses, as WinHTTP and curl do; new transports `Endless` (an answer that never ends) and `Redirecting` (302 to another host, then 200).

No `// ASSUMPTION:` was added. No crate was added. The RAPID text in the new test station (`TPWrite "stop"\Num:=1/0`) is a test fixture, not a domain fact the code relies on: the test asserts that the virtual controller stops the run on it (it reports `unhandled error ERR_DIVZERO (division by zero)`).

Deviations from the brief, each the smallest change that removes the defect:
- Item 5: the brief names only `run_call`; to log each call once, `api::run_unlogged` was added (one function, beside `run_checked`) and used by the two delegating places of `ui/assistant.rs` (two lines) and by `engine_station_run`.
- Item 8: the guard and its review found four more fields missing (RobotWare, main's calls, a path's calls and instructions, a station's pinned configurations); they were added rather than listed, since leaving them would leave the defect of item 8 in six more commands.
- Item 12: the waiting check is a new field of `CollisionUi` (`ui/collmatrix.rs`) and one call in `collision_tick`, as `auto_pending` is.
- Item 16: the race could not be made to fail here without the change (see Progress); the change makes the test independent of the timing by construction.

## Progress

**Done:** all seventeen items, with tests (below). Engine commands: none new (`api::run_unlogged` is a function for the window's paths).

**Each test fails without its change** (the change taken out with the editor, the test run, the change put back; the first failing assertion quoted):
1. `ui::controller::tests::a_typed_refusal_stays_out_of_the_log_when_more_is_added_to_it` — `controller.rs:545` `assertion left == right failed, left: ""` (the old rule: marked only while equal); `tests/diagnostics.rs` `the_reach_cards_recheck_keeps_a_typed_key_out_of_the_log` — `diagnostics.rs:657`, the status bar still "there is no command 'sk-recheck-…' … · 4 moves checked: …" (Recheck appended to the refusal).
2. `diag::bundle::tests::a_close_mark_inside_a_name_does_not_end_its_span` — `bundle.rs:704`, left `"… task: started: ‹…› Planted_Q7 folder›"`.
3. `the_saved_files_name_is_in_a_bundle_only_with_names` — `diagnostics.rs:692`, the planted file name in the bundle without names.
4. `simulate_path_logs_its_start_before_its_end` — `diagnostics.rs:721`, "the start before the end", only the end line logged.
5. `the_windows_own_branches_refuse_and_log_as_the_engine_does` — `diagnostics.rs:547`, status "Simulation finished: 1.85 s virtual cycle time." (`simulate colisions=false` ran).
6. the same test, backup part (with item 5 in place) — `diagnostics.rs:611`, `DEBUG api: path.reverse (paths)` once instead of twice (the refused menu call not logged). The stale half: `api::log_failure` taken out of `finish_backup_call`'s stale branch — `diagnostics.rs:647` `assertion left == right failed: "WARN  api: path.reverse (paths) failed"` (count 0; the log shows the call, the task's end and the status "path.reverse was not applied: the backup changed while it was computed", no failure line). The test runs a background `path.reverse` and moves the backup's revision on the window's thread (`ImportedCell::revert_all`) before any frame can end it.
7. `ui::tasks::tests::a_name_in_other_letters_is_routed_as_in_lower_case` — `tasks.rs:455` `assertion failed: !in_background("Collision.Matrix")`.
8. `agent::tests::simulated_io_changes_are_asked_in_ask_mode_and_refused_in_plan` — `agent.rs:1845` `io.signal.add (backup false) in Plan: Run { call: Call("io.signal.add names=doLamp type=do"), changes: [] }`. The pinned configurations: `Snapshot::take` made to skip `program.confs` — `agent::tests::every_edit_command_changes_something_the_snapshot_sees`, `agent.rs:2043` `reach.check apply=true: []`.
9. `the_automatic_answer_set_during_a_background_edit_stays` — `ui_headless.rs:2302` `left: Some(0.5)`.
10. `reads_by_ai_clients_and_the_local_api_keep_the_last_run` — `ui_headless.rs:2265` `io_value: … "io.value: no simulation has run yet: run simulate first"`.
11. `a_failing_local_api_backup_command_keeps_the_typed_lines` — `ui_headless.rs:2336`, `Typed_After` never made (the queue dropped).
12. `an_ai_clients_run_waits_for_the_running_check_and_is_then_checked` — `ui_headless.rs:2169` `assertion failed: matches!(rx.try_recv(), Err(TryRecvError::Empty))` (answered at once, refused as busy).
13. `a_run_without_the_check_drops_the_check_waiting_for_an_earlier_run` — `ui_headless.rs:2205`, a report kept for the run shown (`run: Some(3)`, tTool - Wall).
14. `tests/collision.rs` `a_run_stopped_by_a_program_error_is_checked_everywhere` — the engine's part taken out: `collision.rs:1155`, the error "… the program failed: unhandled error ERR_DIVZERO (division by zero)" without the check's sentence; `engine_station_run`'s condition put back to `result.is_ok()`: `collision.rs:1207`, the AI client's reply without the check's sentence.
15. `a_typed_run_at_a_speed_of_its_own_is_checked_in_the_background` — `ui_headless.rs:2229` "checked inside the call".
16. `io_tab_shows_the_same_sections_in_station_and_backup_mode` without its `settle`: **not reproduced** — 15 of 15 passed one after another and 18 of 18 passed six at a time, while a release build of the app ran in the lane. [UNVERIFIED] that the race fails here without the change; M2-b5a's lane saw it fail 2 of 5 on a busier PC.
17. `ext::runtime::tests::a_download_over_the_limit_is_too_big_not_stopped` — `runtime.rs:1355` `stopped (Cancelled)`. (`a_redirected_download_is_followed_to_the_pinned_bytes` is a new case of the scripted transport, green before and after.)

(Line numbers are those of the files at the time of each check, before the final format run.)

**Item 16, twenty runs of the whole `ui_headless` binary in a row while another build ran in the lane** (`cargo test -p openstation-app --release --no-run` compiling in the same build folder; the test binary run directly): **20 of 20 passed**, each `test result: ok. 46 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in` 6.26 s to 8.23 s.

**Test runs** (this session, the development PC, the final code):
- `cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc` (after the review's fixes): 24 result lines, all `ok`, 902 passed, 0 failed; among them the library `test result: ok. 567 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.50s`, `ui_headless` `test result: ok. 46 passed; 0 failed; …`, `diagnostics` `test result: ok. 8 passed; 0 failed; …`, `collision` `test result: ok. 16 passed; 0 failed; …`.
- `cargo clippy -p openstation-app --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: clean (`Finished`, no warning).
- `cargo fmt --all --check`: clean.
Only the crate `openstation-app` changed.

**How to run:** `cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc` (the new tests: `--test diagnostics`, `--test ui_headless`, `--test collision`, and in the library `agent::tests::`, `diag::bundle::tests::a_close_mark`, `ui::controller::tests::`, `ui::tasks::tests::`, `ext::runtime::tests::a_`).

**For the lead's screenshots:** nothing is painted into the 3D view by this package; no screenshot is needed.

**Stubbed:** none.

**[UNVERIFIED]:** item 16's race without the change (above); macOS and Linux (CI).

## Boxes

none

## Roadmap rows

none (repairs; the scenario files SC-M0-03 and SC-M3-02 list the new tests)
