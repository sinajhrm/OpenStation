# SC-M2-19 — The station's target RobotWare is changed after creation

**Milestone:** M2 (the station archive's target-RobotWare field, editable in the UI; ADR-009 "It can be changed later, which re-checks everything")
**Automation:** three tests.
- Engine half: `sc_m2_19_the_target_robotware_is_changed_saved_and_reloaded` in `crates/openstation-app/tests/e2e_scenarios.rs`: the engine's `station.robotware`, `save`, `undo` and `open` on an `AppAutomation`, the reload through the facade's `load_station`.
- Window half: `sc_m2_19_the_controller_card_edits_the_station_robotware` in `crates/openstation-app/tests/ui_headless.rs`: the real window driven without a window (`openstation_app::ui::testkit::Headless`), keys typed into the Controller card's RobotWare field (focus, Ctrl+A, the text, Enter) as egui input events.
- RAPID tab: `sc_m2_19_a_rapid_check_for_another_robotware_is_not_shown` in `crates/openstation-app/tests/ui_headless.rs`: Check clicked by pointer events on the RAPID tab, then the RobotWare changed.
- Unit tests: `paths::tests::set_robotware_refuses_bad_text_and_backups`, `paths::tests::set_robotware_is_one_undo_step`, `paths::tests::set_robotware_compares_versions_not_spellings`, `tests/api_engine.rs::station_new_takes_robotware`; the glyph test `i18n::tests::every_interface_character_has_a_glyph` also reads the verification lines the card shows.
**Tags:** M2 archive robotware ADR-009

## User goal
Change the RobotWare a station's program is written and checked for after the station was made (the controller was upgraded, or the station was made for the wrong one), see at once what this build verifies for that version, and have the change saved with the station and undoable.

## Scenario
```
SCENARIO SC-M2-19: The station's target RobotWare is changed after creation
  GIVEN  the demo station (RobotWare 6.10.01)
  WHEN   station.robotware version=6.16.03; save to a scratch .ostation;
         load_station it in a fresh app; then station.robotware version=nine;
         then undo
  THEN   the outcome rows are Target::notes() for 6.16.03; build_program
         succeeds; the reloaded station reports 6.16.03; "nine" is refused
         naming the text and nothing changes; undo returns 6.10.01; with
         the sample backup open the command is refused
  TAGS:  M2 archive robotware ADR-009
```

The engine half also checks:
- The answer is `target RobotWare 6.16.03: the program is checked for it from now on`, its rows are exactly `Target::parse("6.16.03").notes()` (language rules, builtins, options), and the change is one undo step.
- `station.robotware version=6.16.3` afterwards answers `target RobotWare is already 6.16.03` and records nothing: the version is kept as the manuals write releases (`6.16.3` and `6.16.03` are the same release).
- "nine" is refused in the reloaded app with `'nine' is not a RobotWare version this build understands (for example 6.10.01).`; its RobotWare and undo list stay as they were. The undo runs in the first app (a loaded station starts with an empty undo list).
- With the synthetic sample backup open, the command is refused with `A backup is open: its RobotWare comes from the backup's index and is not changed here.`; neither the backup's RobotWare nor the station's changes and nothing is recorded.

The window half:
- On the Controller tab, the Virtual controller card shows `6.10.01` in its RobotWare field and, under the card's rows, the three verification lines of `Target::notes()` for 6.10.01.
- Typing `nine` and Enter: the refusal sentence is shown under the field (and in the status bar and the event log, three drawn texts); the RobotWare and the undo list are unchanged.
- Typing `7.1` over it and Enter: the station's program is for RobotWare 7.1 in one undo step, the status bar says `target RobotWare 7.1: …`, the refusal leaves the card and the status bar (the event log keeps it), and the card lists the 7.1 lines ("language rules: unverified — …; RobotWare 8 rules are applied", builtins not judged) instead of the 6.10.01 ones.
- `undo`: the field follows the station back to `6.10.01`.
- Typing `6.10.1` (the same release spelled another way) and Enter: nothing is recorded, the status bar says `target RobotWare is already 6.10.01`, and the field shows `6.10.01` again, not the typed spelling.
- Versions are compared as versions, not as text: a station file that spells its RobotWare `6.16.3` keeps that text, and `6.16.03` given for it records nothing (`set_robotware_compares_versions_not_spellings`).

The RAPID tab:
- After Synchronize to RAPID, Check clicked: the tab says `Builds clean for RobotWare 6.10.01.`
- `station.robotware version=6.16.03`: no "Builds clean for RobotWare …" line is shown any more, for either version; a new Check says `Builds clean for RobotWare 6.16.03.`

## One window for every source
With a controller backup open, the same card shows the backup's RobotWare as the backup's index names it (`6.10.01.00` for the synthetic sample), the line "From the backup: a backup's RobotWare is the one its index names, and it is not changed here.", and the verification lines for that version. There is no field: typing into it fails because it is not on screen, and `station.robotware` is refused with the sentence above. A station's RobotWare is a field with Apply (Enter applies too); every change goes through the engine command `station.robotware` (kind Edit, one undo step), as the Command line, scripts, the local API and AI clients do.

## What this scenario proves, and what it does not
- It proves that the target RobotWare is changed through the engine and through the card, checked against the versions this build understands, kept in the `.ostation` file, undone as one step, refused with a backup open, and that the card shows what is verified for the version in force.
- "Re-checks everything" is shown by the program building for the new version and by every build reading the version from the station's program; the RAPID tab drops a check result made for another RobotWare (asserted in the window by the RAPID tab test). Programs whose RAPID differs between releases are not part of this scenario: what differs is decided by the RAPID crate's tables, which have their own tests.
- The Apply button is not clicked by pointer: the test presses Enter in the field, which runs the same call.
