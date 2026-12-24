# REL-a5 — Bundled sample, welcome card, `sample.open`, SC-M0-02

Package of docs/plan/release.md (section "REL-a5 - Bundled sample and first run" and its Approach D). Base commit `62cc729`.

## Changelog

### Added
- The sample station PlasmaCut-01 ships inside the program: File > Open sample > PlasmaCut-01 (Ctrl+Shift+F1), the welcome card's "Open the sample station", or the engine command `sample.open`. It opens as a station that is saved nowhere (the title says "PlasmaCut-01 (sample)"; Save asks where), so nothing is written to your folders until you save. File > Open sample also offers the demo station and the sample cell (`sample.open name=demo|cell`).
- A welcome card on the first start: what OpenStation does, Open the sample station, New station, Open…, up to five recent files, and "Show this at start". Help, Welcome (in the File menu) shows it again. `welcome show=true|false` sets the preference.
- After the sample opens, a strip under the ribbon says "Press Run (F5) to simulate the cutting program." and the Run buttons are outlined until the first run ends; then it gives the cycle time and what to try next, and the card no longer opens at start.

### Changed
- File > Open sample cell and `--sample-cell` run `sample.open name=cell` (they had no engine command before). The File menu's "Sample cell" row is now in the File > Open sample submenu.

## User guide

New first section, **"Trying OpenStation for the first time"** (at the top of docs/USER_GUIDE.md):

> **Trying OpenStation for the first time.** The first time OpenStation starts, a welcome card opens over the 3D view. Click **Open the sample station** (or press Enter): the sample PlasmaCut-01 opens, an IRB 4600 that cuts four holes in a plate with its torch signals. It is not saved anywhere yet; the title bar says "PlasmaCut-01 (sample)" and Save asks where to put it. Press **Run** on the Home tab (or F5): the virtual controller runs the cutting program and the robot plays it back. The strip under the ribbon then shows the cycle time; change a speed in Program > Paths and run again, or open the Code tab to read the RAPID.
>
> The card no longer opens after the sample's first run, or when you untick **Show this at start**. **Help, Welcome** (in the File menu) shows it again; `welcome show=true` brings it back at start too. File > Open sample (Ctrl+Shift+F1 for PlasmaCut-01) opens the sample at any time; it asks first when there is unsaved work, as File > Open does.
>
> *Checklist for a person trying an installed copy (run once a CI-built installer exists; the release box stays open until then):* install from the CI-built installer; start OpenStation; without reading anything, open the sample and reach a simulated run; note the time from the start of the install to the first finished run (the goal is under 30 minutes) and anything that made you hesitate.

Section on the engine commands, two new entries (beside `open`):

> **`sample.open [name=plasmacut-01|demo|cell]`** opens a sample OpenStation carries in place of what is open, as a station saved nowhere: `plasmacut-01` (the default) is the cutting demo with its robot, table, plate, signals and program run as written; `demo` is the station the window starts with; `cell` is a synthetic controller backup (written to the system's temporary folder first). An AI client is always asked first (it replaces the station). A name that is no sample is refused with the three names.
>
> **`welcome show=true|false`** says whether the window opens its welcome card at start; in the window it also opens or closes the card now. Without a window (`--script`, `--exec`, `--serve`) it is refused: a script never changes your preferences.

README quick start, one line after the line that starts the program:

> On the first start a welcome card offers the sample station PlasmaCut-01: open it and press Run (F5) to see the cutting program simulated.

## Decisions and assumptions

Entry for docs/decisions.md:

**The bundled sample and the first run (package REL-a5), 2026-12-24.** Release brief, Approach D and the REL-a5 section.

1. *The sample inside the program.* `samples::PLASMACUT_01` is `include_str!` of the committed `e2e/northstar/plasmacut-01/station.ostation` (55 kB, meshes inline), so an installed copy needs no repository folder and no download; `northstar_station_files_match_their_builders` keeps the file equal to `samples::plasmacut_01()`. `samples::{SampleId, SAMPLE_NAMES, open_sample, sample_cell_dir}` are added to the module M4-d1b created; no second module or file. `open_sample` returns a station with no file path, marked saved (not dirty).
2. *The title.* The station keeps the name in the file ("PlasmaCut-01"), so a saved copy and Save as's suggested file name carry no "(sample)". The window's title says "PlasmaCut-01 (sample)" while the sample is open and has no file (`ui::welcome::sample_title`, used by `ui::guard::document_name`); after Save the file's name shows, as for every station. A sample without a name of its own (the demo station, `sample.open name=demo`) keeps the window's usual "Demo station", with no "(sample)". Deviation from the brief's wording ("titled ...") only in where the suffix lives: the window, not the station.
3. *When the card shows and goes.* The preference `welcome` (settings.txt `welcome = on|off`, on by default; a missing line or any word but `off` reads as on) opens the card at a start that opened nothing (no `--open`, no `--sample-cell`). It goes off after the first run without error of PlasmaCut-01 opened in the window (the window runs `welcome show=false`, shown in the Command line; this does not hang on the hint strip: it holds also when the strip was closed before that run) or when "Show this at start" is unticked; Esc, the close button and the other buttons close the card for this session only. This is the brief's rule; the lead's "on a first start only" is met by it, since the card's job ends with the sample's first run. Verification runs (`--smoke`, `--smoke-shot`, the window tests) keep their settings in memory and show the card only for `--demo-menu welcome`; `--script`, `--exec` and `--serve` have no settings to change, so `welcome` is refused there with a sentence. The card waits while the crash card, the recovery offer or the unsaved-work question is up.
4. *Help, Welcome* opens the card without changing the preference (a window command with the shortcut id `help.welcome`, so the Command line can run it too). The program has no Help menu: its help entries (Keyboard shortcuts, About, Save diagnostics) are at the foot of the File menu, and Welcome joins them there.
5. *File > Open sample is one row with a submenu* (PlasmaCut-01, Demo station, Sample cell) instead of two new rows beside "Sample cell". With two more rows the File menu reached the 800-pixel window's height and the scripted hover of File > Open recent (`sc_m2_16_open_recent_in_the_file_menu_and_through_the_window`) no longer opened its submenu; one row more (Welcome) keeps it working. The File menu is close to that height: the next entry should go into a submenu as well.
6. *Keys.* `Command::OpenSampleStation` (id `file.open_sample_station`) has the default Ctrl+Shift+F1, free in the keymap (checked by `every_command_has_a_unique_id`); `Command::Welcome` (id `help.welcome`) has none.
7. *The window path.* `sample.open` in the window (the card, the menu, typed, an AI client's approved call) runs through `api::run` like any command, so the engine writes its log lines; the window adds only what follows a replaced station (`after_sample_open`: a sample cell gets its panels and reach check as File > Open gives them; PlasmaCut-01 gets the hint). Before it, `run_call` asks about unsaved work (the question File > Open asks), after `api::check_call` accepted the call, so a refused call is refused at once with the engine's words. The question is asked once: File > Open sample cell is no longer in `run_command`'s own list of commands that ask (it is `sample.open name=cell`, which asks in `run_call`), and the answer goes with the call (`WelcomeUi::answered`), so a `sample.open` that has to wait in the command queue behind a background task does not ask again when it runs; the answer is used up when the call runs and forgotten when the queue is dropped after a failure. No window path runs a part of the command itself, so the window test of `tests/diagnostics.rs` (lead note L38 point 3) gets no new lines.
8. *Painting.* The card is an egui window (a layer of its own above the central panel, where the scene's paint callback lies), the hint strip a top panel under the ribbon, the Run button's outline a stroke inside the ribbon; nothing is painted into the 3D view's painter. `ui::welcome::tests::the_card_is_a_window_over_the_scene_and_the_hint_a_panel_above_it` holds that order in ui.rs.
9. *The sample cell* is written to `<temp>/OpenStation/sample-cell` as before, now into a folder of its own beside it and renamed into place, so two programs (or tests) opening it at once never read half of it. The status text `CellText::StatusSampleFailed` lost its last user and is removed; the engine's sentence names the folder and the reason.
10. *The hint* is shown for PlasmaCut-01 only (its words name the cutting program); a run that ends with an error leaves it at "Press Run". Its Close button only hides the strip; the card's preference still goes off at the first run.
11. *`--demo-menu sample`* (new) opens PlasmaCut-01 as File > Open sample does, before `--demo-sim` runs it, for the second screenshot. `--demo-menu welcome` shows the card.

No `// ASSUMPTION:` was added: the package uses no RAPID rule, controller endpoint or robot data of its own (the sample's are M4-d1b's, A-NS1 to A-NS3).

## Progress

Done: everything in the package's list. New files: `src/api/samplecmds.rs` (`sample.open`, `welcome`), `src/ui/welcome.rs` (card, hint, title), `tests/first_run.rs`, `e2e/scenarios/SC-M0-02-first-run-sample-to-simulation.md`. Changed, each in a block of its own: `samples.rs` (the bundled samples), `api/commands.rs` (two specs after `recent.clear`), `api.rs` (module line; `sample.open` in the test of File commands that edit), `agent.rs` (`sample.open` in `destructive` and in the test list `FILE_COMMANDS`), `settings.rs` (`welcome`, its line, its test), `i18n.rs` (the texts at the end of the work texts; `StatusSampleFailed` removed), `ui.rs` (start, hint panel, card, reset), `ui/shell.rs` (two commands, the Open sample submenu, Welcome, Esc closes the card), `ui/keys.rs`, `ui/ribbon.rs` (outlined Run), `ui/cell.rs` (`open_sample_cell` through the engine), `ui/console.rs` (unsaved question, an answered call not asked again, `ConsoleUi::queued`, after-call hooks), `ui/guard.rs` (title; the answer goes with a `sample.open` that waits in the queue), `ui/shell.rs` also takes File > Open sample cell out of `run_command`'s own question, `ui/context.rs` (`welcome`, `sample` demo scenes), `ui/testkit.rs` (`press_key`, `welcome_card_open`, `welcome_at_start`, `document_name`).

Tests added: `samples::tests::{embedded_sample_loads_and_builds_clean, sample_names_and_ids_agree}`, `settings::tests::welcome_setting_round_trips`, `ui::welcome::tests::{the_card_is_a_window_over_the_scene_and_the_hint_a_panel_above_it, show_words_are_the_engines, an_answered_sample_open_that_waits_in_the_queue_does_not_ask_again}`, and in `tests/first_run.rs`: `first_run_turns_the_card_off_after_the_strip_was_closed`, `sc_m0_02_first_run_opens_the_sample_and_simulates`, `sc_m0_02_welcome_card_opens_the_sample_in_the_window`, `sample_opens_without_a_file_path`, `sample_cell_still_opens_through_the_engine`, `sample_commands_have_their_kinds`, `sample_open_always_asks_in_mcp`, `welcome_command_sets_the_preference_only_where_there_is_one`, `welcome_card_in_the_window_follows_its_commands`, `file_menu_opens_the_samples_through_the_engine`.

Shown to fail (each put back): with the window's `welcome show=false` after the sample's first run switched off, `sc_m0_02_welcome_card_opens_the_sample_in_the_window` failed; with `sample.open` taken out of `agent::destructive`, `sample_open_always_asks_in_mcp` failed ("test result: FAILED. 6 passed; 2 failed" for `tests/first_run.rs`); with `welcome = maybe` read as off, `welcome_setting_round_trips` failed. `every_command_has_a_deliberate_kind` failed on the first full run until `sample.open` joined its list of File commands that edit; `sc_m2_16_open_recent_in_the_file_menu_and_through_the_window` failed with two new rows in the File menu (decision 5).

Review fixes (each test shown to fail with its fix taken out, then put back): the demo station opened as a sample was titled " (sample)" (`file_menu_opens_the_samples_through_the_engine` now checks the title after the demo: `left: " (sample)"`, `right: "Demo station"` without the fix); closing the hint strip before the first run kept the card on at every start (`first_run_turns_the_card_off_after_the_strip_was_closed`: "the first run turns the card off" without the fix); an answered `sample.open` that waited in the queue behind a background task asked a second time, and File > Open sample cell was asked about twice (`an_answered_sample_open_that_waits_in_the_queue_does_not_ask_again`, which switches the harness's window to the user's mode so the question is asked: "the question came a second time" without the fix).

Not automated (honest): the hint strip's and the outline's look (the screenshots below).

Screenshots for the lead (not taken in this lane):
- `--smoke-shot <file> --demo-menu welcome`: the welcome card centred over the start station: title "Welcome to OpenStation", the one line, three large buttons (the first, "Open the sample station", filled with the accent and focused), no "Recent files" list in a verification run (its Open recent is empty), "Show this at start" ticked; the card above the 3D view, not under it.
- `--smoke-shot <file> --demo-menu sample --demo-sim 0.6`: PlasmaCut-01 (robot, cutting table, plate with four holes) with the run parked at 60 %, the title "PlasmaCut-01 (sample)", the strip under the ribbon reading "Done: 15.77 s. Next: change a speed in Paths and run again, or open the Code tab." (the strip moves to Done on the first frame after the run), and the Run button no longer outlined. To see the outline, the same without `--demo-sim`: the strip reads "Press Run (F5) to simulate the cutting program." and the Home tab's Run button has an accent outline.

How to run (verified in this lane, debug program, from the repository root):

```
openstation-app --exec "sample.open; simulate; sim.expect path=e2e/northstar/plasmacut-01/expected.json; sample.open name=nope"
```

printed `opened the sample station PlasmaCut-01 (not saved anywhere: Save asks where); simulate runs its cutting program`, `ran main: 15.8 s of robot time; no collision in 738 positions (0.03 s)`, `the run of main meets e2e/northstar/plasmacut-01/expected.json: robotware, error, final, io, rule_delays, cycle, log, rims, pierce (9 check(s))` and `line 1: sample.open: name=nope is not one of plasmacut-01, demo, cell` (exit code 1, the last command refused as intended). `--exec "welcome show=false"` printed `welcome sets whether the window shows its welcome card at start, and there is no window here (a script leaves the preferences as they are)`; `--exec "sample.open name=cell; simulate"` printed `ran main: 12.4 s of robot time`. In the window: start OpenStation with no file (the card opens on a first start), or File > Open sample.

Result lines (this lane, Windows, debug, `OPENSTATION_GOLDEN_EXACT=1`, `cargo test -p openstation-app`; the lib and `first_run.rs` lines are from the run after the review fixes, where every other file passed with the same counts):

```
unittests src\lib.rs          test result: ok. 694 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.73s
unittests src\main.rs         test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tests\api_engine.rs           test result: ok. 49 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.76s
tests\assistant_chat.rs       test result: ok. 47 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.79s
tests\assistant_extras.rs     test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.94s
tests\batch_rename.rs         test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.59s
tests\collision.rs            test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.86s
tests\controller_services.rs  test result: ok. 30 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 11.92s
tests\crash_hook.rs           test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.37s
tests\delete_paste_plate.rs   test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.12s
tests\diagnostics.rs          test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.92s
tests\e2e_scenarios.rs        test result: ok. 49 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.62s
tests\first_run.rs            test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.71s
tests\headless_view.rs        test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.41s
tests\licence_rule.rs         test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.29s
tests\lines_measure.rs        test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
tests\local_api_stop.rs       test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.70s
tests\m4_signals.rs           test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.06s
tests\malformed_files.rs      test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.21s
tests\mcp_station.rs          test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.96s
tests\multi_rename_pattern.rs test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
tests\network_off.rs          test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.22s
tests\network_sites.rs        test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.68s
tests\northstar.rs            test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.19s
tests\script_output.rs        test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.43s
tests\source_mode.rs          test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 12.59s
tests\system_https.rs         test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.04s
tests\ui_headless.rs          test result: ok. 54 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 33.87s
tests\windows_imports.rs      test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s
Doc-tests openstation_app     test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.75s
```

`cargo clippy -p openstation-app --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: no warning; `cargo fmt --all --check`: clean. No other crate is changed.

[UNVERIFIED]: Linux and macOS (the tests run in CI's `check` job; the sample file holds the plate's mesh, which `northstar_station_files_match_their_builders` already compares within its tolerance there); the screenshots above; the 30-minute trial by a person on an installed copy.

## Boxes

None. The release box "A fresh user installs from the CI-built installer, opens the bundled sample station, and reaches a simulated program run in under 30 minutes without reading documentation." needs the CI-built installers (REL-b2, REL-b3), a tagged build and a person's trial with the checklist above; SC-M0-02 is its automated part.

## Roadmap rows

Feature-to-scenario table: "Bundled sample station PlasmaCut-01, File > Open sample, welcome card, `sample.open`, `welcome` | SC-M0-02 (`tests/first_run.rs`; REL-a5)".
