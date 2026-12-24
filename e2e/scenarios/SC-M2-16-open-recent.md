# SC-M2-16 — Open recent

**Milestone:** M2 (the shell's File ▸ Open recent; the roadmap's "Still unmapped" scenario for Open recent)
**Automation:** two tests.
- Engine half: `sc_m2_16_open_recent_lists_opens_and_forgets` in `crates/openstation-app/tests/e2e_scenarios.rs`: the engine's `open`, `recent.list`, `recent.open`, `recent.clear`, `save` on an `AppAutomation` whose list is kept in a scratch file.
- Window half: `sc_m2_16_open_recent_in_the_file_menu_and_through_the_window` in `crates/openstation-app/tests/ui_headless.rs`: the real window driven without a window (`openstation_app::ui::testkit::Headless`), the `--demo-menu recent` pointer script opening File ▸ Open recent with real egui pointer events.
- Unit tests: `recent::tests::*`, `hook::tests::trial_copy_has_an_in_memory_recent_list`, `agent::tests::recent_commands_always_ask`.
**Tags:** M2 shell recent-files

## User goal
Reopen a station, backup or part opened or saved lately without looking for it again; have a file that has gone away say so and leave the list; empty the list.

## Scenario
```
SCENARIO SC-M2-16: Open recent
  GIVEN  an AppAutomation whose recent list is stored in a scratch file,
         two saved stations A and B in a scratch folder
  WHEN   open A; open B; recent.list; recent.open n=2; delete B's file;
         recent.open n=2 (now B); recent.clear
  THEN   the list is B, A after the opens; recent.open n=2 loads A
         (load_station state equals A's targets); a missing file is
         refused, named, and removed from the list and the store; clear
         empties the stored file; (window) the File menu's Open recent
         entry shows the same paths (--demo-menu recent, harness)
  TAGS:  M2 shell recent-files
```

The engine half also checks:
- A and B are the demo station with a target of their own (`pA`, `pB`, made with `target.create`); after `recent.open n=2` the station has `pA` and not `pB`, its path is A, and the answer is `opened <A>`, the same as `open`'s.
- `recent.list` rows are `1  <B>` and `2  <A>`; the store file holds the same paths in the same order after every change.
- After B is gone, `recent.open n=2` answers `<B> is no longer there; it was taken off Open recent.` and A stays open; `n=2` and `n=0` on the one-file list are refused with "give a number from 1 to 1"; after `recent.clear` (`Open recent cleared (1 file taken off)`) the store file is empty and `recent.open n=1` says the list is empty.
- `save path=<C>` puts C on top of the list, as an opened file goes.
- `import path=<e2e/samples/cube_stl.stl>` puts the part file on top (as File ▸ Import does in the window); `recent.open n=1` then imports it again (`imported cube_stl (12 triangles, 0 exact circles)`, one more part) and does not replace the station, as File ▸ Open recent does with a part file.

The window half:
- `open path=A` then `open path=B` run through the window's own opening (`OpenStationApp::run_call` sends `open` to `open_any`); `run_demo("recent", …)` clicks File and rests on Open recent; the frame's texts include the entries `1  station_b.ostation` and `2  station_a.ostation` (the menu shows file names, numbered as `recent.list` numbers them; the full path is the entry's tooltip).
- `recent.open n=2` from the window opens A the window's way (its status sentence `Station loaded from <A>.`, not the engine's `opened <A>`), and after B's file is deleted `recent.open n=2` is refused, the status bar shows the sentence naming B, the list keeps only A, and A stays open.

## Where the list lives
- The list is `AppAutomation::recent`, shared by the File menu, the `recent.*` commands and `open` / `save` / `import`. Only the window, run normally, loads the user's file (`recent.txt` in the settings folder); scripts, the local API, MCP without a window, tests and every verification run (`--smoke`, `--smoke-shot`, the headless harness) keep it in memory, and a trial copy for an AI client's change gets an empty list in memory.
- `recent.list`, `recent.open` and `recent.clear` are File commands: an AI client's call always asks the user first, because the paths can name customers or projects; `recent.open` is marked destructive to the client, like `open`.

## What this scenario proves, and what it does not
- It proves the list's order, the opening through the engine and through the window, the missing-file rule with the store file updated, clearing, and that the File menu shows the list.
- The menu entries are read from the frame's drawn texts; a pointer click on an entry is not scripted here (the entry runs `recent.open n=<its number>` through `run_call`, the call the test makes).
- Opening a controller backup from the list goes through the same `open_any` / `load_station` paths as `open`; it is not repeated here.
