# SC-M0-02 — A first run opens the bundled sample and simulates it

**Milestone:** release (prepares the charter's box "A fresh user installs from the CI-built installer, opens the bundled sample station, and reaches a simulated program run in under 30 minutes without reading documentation."; the box itself waits for a CI-built installer and a person's trial)
**Automation:** `crates/openstation-app/tests/first_run.rs`:
- `sc_m0_02_first_run_opens_the_sample_and_simulates` (the engine: `sample.open`, `program.check`, `simulate`, `sim.expect`, `io.trace`; `sample.open name=nope`);
- `sc_m0_02_welcome_card_opens_the_sample_in_the_window` (the window through `ui::testkit::Headless`: the card of `--demo-menu welcome`, its button, F5, the hint);
- with them: `sample_opens_without_a_file_path`, `sample_cell_still_opens_through_the_engine`, `sample_commands_have_their_kinds`, `sample_open_always_asks_in_mcp`, `welcome_command_sets_the_preference_only_where_there_is_one`, `welcome_card_in_the_window_follows_its_commands`; and in `src/`: `samples::tests::embedded_sample_loads_and_builds_clean`, `settings::tests::welcome_setting_round_trips`, `ui::welcome::tests::*` (package REL-a5).
**Tags:** M0 release first-run sample welcome

## User goal
Start OpenStation for the first time, open the sample station from the welcome card (or File > Open sample station), press Run and see the cutting program simulated, without reading anything first and without anything written to my folders until I save.

## Scenario
```
SCENARIO SC-M0-02: the bundled sample opens and simulates on a first run
  GIVEN  a fresh OpenStation with its settings in memory (a test; a real first
         start reads the user's settings, where the welcome card is on until
         the sample has run once)
  WHEN   sample.open runs (the card's "Open the sample station", File > Open
         sample station, or typed), then simulate (Run, F5, or typed)
  THEN   the station is PlasmaCut-01: the IRB 4600-40/2.55, the plate
         PlasmaPlate and the paths Code to Station took from its program
  AND    the station has no file path (the window's title says
         "PlasmaCut-01 (sample)"; Save asks where; Open recent is unchanged)
  AND    program.check reports that it builds
  AND    the run ends without an error, with a cycle time above 0, and meets
         e2e/northstar/plasmacut-01/expected.json (sim.expect: the arc's signal
         changes doTorchOn and diArcOk in order, the cycle time, the cuts on the
         hole edges, the pierce targets, the final pose)
  AND    sample.open name=nope fails with a sentence that names plasmacut-01,
         demo and cell
  AND    in the window: the card shows only on a start whose preference says so
         (a verification run only with --demo-menu welcome), its button runs
         sample.open name=plasmacut-01, a strip under the ribbon says to press
         Run (F5) and the Run buttons are outlined until the first run ends,
         then the strip gives the cycle time and the preference goes off
         (welcome show=false)
  TAGS:  M0 release first-run sample welcome
```

## Status of each part
- **Engine and window: built (REL-a5).** The sample is the committed `e2e/northstar/plasmacut-01/station.ostation`, read into the program when it is built (no download, no repository folder needed at run time); `northstar_station_files_match_their_builders` (SC-M4-01) keeps it equal to what `samples::plasmacut_01()` builds through engine commands.
- **The unsaved-work question before the sample replaces work: built, not automated.** The window test harness runs as a verification run, which never asks; the question is the one File > Open asks (`ui::guard`), reached from `run_call` for every `sample.open` in the window.
- **Screenshots: the lead's.** `--demo-menu welcome` (the card over the start station) and `--demo-menu sample --demo-sim 0.6` (the sample after `sample.open`, its run parked at 60 %, the strip under the ribbon).
- **The 30-minute trial by a person on a CI-built installer: not yet.** It needs the installer packages (REL-b2, REL-b3) and a tagged build.
- **In CI:** every test above runs in the `check` job on Windows, Linux and macOS (the window half through the headless harness, no GPU).

## What this scenario proves, and what it does not
- It proves the path a new user takes inside the program: the card or the menu, the engine command, the run on the virtual controller, the same run the headless north-star check makes; and that no file of the user's is written on the way (the station has no path, the settings stay in memory in the test).
- The cell is synthetic (docs/north-star.md; docs/decisions.md, package M4-d1b): it shows the workflow, not a measured cell.
- It does not prove that a person finds the card's buttons in under 30 minutes on an installed copy; that trial is the charter box's and stays open.
