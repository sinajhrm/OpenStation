# M4-a3b notes: the I/O tab for station and backup, through the `io.*` commands

## Changelog

- Simulation ▸ I/O is now one tab for a station and an opened backup (it was a backup-only list of EIO.cfg signals). It shows the signal list (type, start value, the value at the playback time, where each comes from, what uses it, problems), the scripted inputs, the automatic answer to waits and the last run's I/O trace with its trap routines. Signals are added, given a start value or a type, and deleted from the tab, several at once; timed inputs and reactions are added with a one-line editor each and deleted together. Every button runs an `io.*` command: one undo step each, shown in the Command line.
- The Controller tab's I/O button now opens the tab for a station too.
- The automatic answer is changed in the I/O tab only. The Run tab (a station's and a backup's alike) shows it on one line with **Change in I/O**; a backup's Run tab no longer has its own check box and seconds field, which used to put back the value the backup was opened with over a change made in the I/O tab, and over its undo.
- Ticked signals that are all the station's own analog signals get **Set limits** (min, max); all group signals, **Set width** (bits).
- New verification scene `--demo-menu io` (with `--sample-cell` for a backup).

## User guide

Section: Simulation, subsection "Simulated I/O" (from M4-a3a's notes; their remark that there is no I/O tab for the station yet no longer holds). Add after the subsection's opening paragraph:

> #### The I/O tab
>
> **Simulation ▸ I/O** (or the Controller tab's **I/O** button) shows the simulated I/O of what is open, a station or a backup, in the same layout. Each button runs the `io.*` command named below, so it is one undo step and appears in the Command line.
>
> - **Signals.** One row per signal: its type, the value it starts with (*set here* when you changed a backup signal's start value), its value at the playback time (*answered* when the automatic answer supplied it), where it comes from (*EIO.cfg* with its device, or *station*), which instructions use it, and *problem* (hover for the sentence). Problems are also listed in full above the table; in a backup, **Show** opens the line that uses the signal in the RAPID tab. In a narrow panel the table scrolls sideways.
> - Tick signals to act on all of them together: **Set start value** (`io.signal.edit initial=`), **Change type** (`io.signal.edit type=`; not for EIO.cfg signals), for the station's own analog signals **Set limits** (`io.signal.edit min= max=`), for its group signals **Set width** (`io.signal.edit bits=`), and **Delete signals** (`io.signal.delete`; not for EIO.cfg signals). When scripted inputs use a signal you delete, the tab says so and offers **Delete with their scripted inputs** (`rules=true`).
> - **Add**: type one or more names (comma-separated), choose the type, optionally the start value (and limits for analog signals, the width for group signals), then **Add signals** or Enter (`io.signal.add`).
> - **Scripted inputs.** The list with their numbers; tick and **Delete selected inputs** (`io.rule.delete`). "At [t] s set [signal] to [v]", then **Add timed input** or Enter (`io.at`). "When [signal] becomes [v], [s] s later set [signal] to [v]", every time, only the n-th time or from the n-th time on, then **Add reaction** (`io.react`). The **…** list beside a signal field fills in a known name.
> - **Automatic answer.** The check box turns it on or off (`io.answer s=` / `io.answer off=true`); type seconds and press Enter or **Apply**. This is the only place it is changed; the Run tab shows it, with **Change in I/O** to come here.
> - **Last run.** Every signal change of the last run in time order, with where it came from, and the trap routines that ran (`io.trace`).

## Decisions and assumptions

Entries for docs/decisions.md (package M4-a3b). Brief: docs/plan/m4-signals-interrupts.md, section I and package M4-a3b. No domain fact (RAPID rule, RWS endpoint, robot data, file format) was added: no `// ASSUMPTION:` in this package.

1. **One Run | I/O choice for both sources.** The station's Simulation panel gets the backup's sub-tabs, kept in the same field (`CellUi::tab`, `CellTab::Run | CellTab::Io`) through one function, `OpenStationApp::simulation_tabs` (`ui/io.rs`), that both the station's panel (`ui/simview.rs`) and the backup's section (`ui/cell.rs`) call. A second field for the station would have needed every place that shows the Simulation tab to set two fields. Consequences outside the files the brief names, each a line or two: the ribbon's Simulation tab chooses Run for a station too and its I/O button is enabled for a station (new tooltip `IoTabButtonTip`; `BtnIoTip` still names the backup and is no longer used) (`ui/ribbon.rs`); the collision card and the reach check bring the Run tab forward for a station as they did for a backup (`ui/simview.rs`, `ui/reachview.rs`); `mod io`, the `io_ui` field and the demo scene's line (`ui.rs`); the scene's name (`ui/context.rs`); `Headless::show_run_tab` chooses Run in both modes, new `show_io_tab`, `io_field`, `set_right_dock_width` (`ui/testkit.rs`).
2. **The tab's commands run through `OpenStationApp::run_call`**, the window's command path (status bar, Command line, undo label = the command), on the window's thread: the `io.*` commands stay there with a backup open too (M4-a3a decision 13). The tab never changes `AppState::io` or the backup's answer itself.
3. **Columns.** Signal, Type, Starts at, Now, From, Used by, Problem. The old backup tab's Device column is folded into From ("EIO.cfg · device"); Now comes fourth so that it shows without scrolling in the right dock's first width (392 points), where the table scrolls sideways in its own area and the Problem column needs that scroll (problems are listed in full above the table too, as the old backup tab did, with Show in a backup).
4. **The program's uses are kept between frames.** A station's signal instructions come from building its RAPID code, too slow for every frame. `io::lines_with(state, uses)` (new, `io.rs`; `io::lines` calls it) takes uses found once; the tab finds them again when the station's identity, the journal's generation, the backup's revision, a hash of the station's RAPID text (so an edit that keeps the length or makes no undo step, as typing in the code editor can, is seen), the robot's presence or the number of paths changes. The trace's lines are kept by the run's id.
5. **Texts.** New `WorkText` keys appended (`IoTab*`, `IoTabButtonTip`); `i18n.rs` is append-only for this package, so the texts the moved code no longer uses stay: `CellText::{IoSummary, IoNotConfigured, IoWrongKind, IoDevice, IoNotInCfg, IoUsed, SimInputs, SimInputsHint}` and `WorkText::BtnIoTip`. `ImportedCell::io_issues` and `IoIssue` are now used only by their tests (`io::lines` gives the problems of both sources). A later package that edits these files can remove them.
6. **Tests beyond the brief's two:** `io_tab_reaction_answer_and_rule_delete_run_their_commands` and `io_demo_scene_sets_up_the_tab_through_the_commands` (the `--demo-menu io` scene, run headless for a station and a backup opened at start; no screenshot taken); after the review, `io_tab_answer_holds_when_the_run_tab_is_shown`, `io_tab_ticked_signals_get_type_limits_and_width`, `io_tab_starts_afresh_when_another_source_opens` and `io_tab_finds_uses_again_after_a_same_length_code_edit`.
7. **The demo scene with a backup** works with `--sample-cell` (read at once). With `--open <backup>` the window reads the backup in the background, so the scene's commands run on the demo station before the backup arrives; headless runs (the test) read it at once.
8. **One editor for the automatic answer** (review finding). A backup's Run tab had its own check box and seconds field, cached in `CellUi` when the backup was opened and written to `ImportedCell::response_s` on every frame, without a journal step: it overwrote the I/O tab's `io.answer` and its undo. Those controls are removed (`CellUi::{answer_inputs, response_s}` with them); both Run tabs draw `ui::io::answer_line`, the setting as text with **Change in I/O**. Sending the Run tab's changes as `io.answer` too was the other choice; one editor keeps station and backup the same and leaves nothing to fall out of step.
9. **The tab starts afresh with another source** (review finding). `IoUi` remembers the `AppState::uid` it belongs to; when the station or backup changes (opening one makes a new `AppState`), the ticks, typed values and the last refusal are dropped, so scripted input 1 of the new source is not ticked because the old one's was.
10. **Limits and width on the ticked-signals line** (review finding) only when every ticked signal is the station's own (not EIO.cfg's) analog, or group, signal: `io.signal.edit` refuses limits and widths on EIO.cfg signals, so offering them there would only lead to a refusal.

## Progress

Done:
- `ui/io.rs` (new): the I/O tab for station and backup: signal table with ticked rows, set start value / change type / delete (with the rules=true follow-up), Add line (names, type, start value, limits or width), scripted inputs list with delete, timed-input and reaction editors (every / only n-th / from n-th, the known names in a list beside each signal field), automatic answer check box and seconds, last run's trace and trap lines, refusals shown in the tab. Every button runs an `io.*` command.
- `ui/cell.rs`: the old backup I/O body removed; `cell_simulation_section` calls the shared tab; `CellUi::show_module` for Show.
- `ui/simview.rs`: the station's Simulation panel has Run | I/O.
- `ui/controller.rs`: the I/O button opens the tab in both modes (`show_io_tab`); the ribbon's button is enabled for a station.
- `--demo-menu io` scene.
- Window tests in `tests/ui_headless.rs` (lead note L22): the brief's two and six more.
- After the review: one editor for the automatic answer (both Run tabs show it with Change in I/O), Set limits / Set width on the ticked-signals line, the tab starts afresh with another source, the uses cache keyed on the RAPID text's hash.

Stubbed (honest):
- Interrupt count in the tab: package M4-b2 (the trap lines are shown already, from `io::trace_lines`).
- No screenshot was taken (lanes do not run the launcher or the window).

[UNVERIFIED]:
- The launcher's `openstation.cmd smoke` and `doctor`: not run in the lane (the lead runs them).
- How the tab looks on a real screen. What a person should look at: start OpenStation with `--demo-menu io` (the demo station) and with `--sample-cell --demo-menu io` (a backup). In both, Simulation ▸ I/O should show the same four cards (Signals, Scripted inputs, Automatic answer, Last run); the station lists doGripper and diPartPresent as *station* rows and a trace line `0.500 s  diPartPresent = 1  (rule 1)`; the backup lists doTorch, diArcOk, doBeacon as *EIO.cfg* rows plus diDoorClosed as a *station* row starting at 1, and a trace with `diArcOk = 1  (rule 1)`. Check that the right dock at its first width shows Signal, Type, Starts at and Now without scrolling, that the table scrolls sideways for From, Used by and Problem, that the one-line editors wrap cleanly, and that the Controller tab's I/O button opens the tab for both. In the Run tab of both, the automatic answer's line (0.3 s for the demo station, 0.5 s for the sample backup) should sit in the run controls with a small **Change in I/O** button that opens the I/O tab; tick an analog signal you added and check that min/max fields and **Set limits** appear on the ticked-signals line without crowding it.

How to run (results of this lane, Windows, debug build):
- `cargo test -p openstation-app --test ui_headless io_` gives `test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 20 filtered out; finished in 1.61s`.
- `cargo test -p openstation-app` (whole app): every binary `ok`; the library `test result: ok. 438 passed; 0 failed; ...` (the glyph test `i18n::tests::every_interface_character_has_a_glyph` among them), `ui_headless` `test result: ok. 28 passed; 0 failed; ...`, `m4_signals` `test result: ok. 7 passed; 0 failed; ...`, `e2e_scenarios` `test result: ok. 46 passed; 0 failed; ...`; 690 tests in all (682 before this package).
- `cargo clippy -p openstation-app --all-targets -- -D warnings`: clean. `cargo fmt --all --check`: clean.
- Shown failing on purpose: with the station panel's I/O branch switched off, all three station halves fail (`left: ["LAST RUN", "Run", "I/O"]` against the full layout); with the Add button sending the next type, `left: Some("io.signal.add names=diPart,diClamp type=do")`, `right: Some("io.signal.add names=diPart,diClamp type=di")`; with the uses cache never refreshed, the station's `SetDO` row check fails. After the review: with the backup's Run tab writing the answer back to 0.5 s, `io_tab_answer_holds_when_the_run_tab_is_shown` fails (`left: Some(0.5)`, `right: Some(0.75)`, backup); with the tab never starting afresh, `io_tab_starts_afresh_when_another_source_opens` fails (`assertion failed: !h.texts().contains(&refusal)`); with the RAPID text's length in the cache key in place of its hash, `io_tab_finds_uses_again_after_a_same_length_code_edit` fails. All put back.

## Boxes

none (the brief: these packages close no acceptance box on their own; M4 box 1 is closed by M4-d).

## Roadmap rows

| Feature | Scenario |
|---|---|
| I/O tab (Simulation ▸ I/O) for station and backup alike: signals, scripted inputs, automatic answer, last run's I/O trace; every button an `io.*` command | window tests `ui_headless::io_tab_shows_the_same_sections_in_station_and_backup_mode`, `io_tab_add_signal_button_runs_io_signal_add`, `io_tab_reaction_answer_and_rule_delete_run_their_commands` (no SC id; the I/O commands themselves: SC-M4-02) |
