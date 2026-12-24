# M3-b4a - collision commands, body names, station-file section, E2E SC-M3-02: notes for integration

Package M3-b4a of [../m3-collision.md](../m3-collision.md). Written 2026-12-24. The integrator moves this content into the shared docs and deletes this file.

## Changelog

- **Collisions in the engine.** Two new commands, the same on a station and on an opened backup, from the Command line, scripts and `--exec`, the local API and AI clients (MCP):
  - `collision.check` checks the last run (the robot's base, links and tool against each other and every visible part) and lists each pair with its contact time ("0.760 s  tTool - Wall  contact at [...] (until ... s)") and "N collisions in M positions"; `what=pose` checks the robot where it stands; `clearance=`, `tip=` and `bodies=` (only pairs with these bodies: names, `*` patterns, `id:<n>`, the groups `robot`, `links`, `tool`, `parts`, `@sel`, `@all`).
  - `collision.matrix` lists the pairs that are not checked and why (next to each other on the arm, touching at the all-zero pose, turned off by you); `a= [b=] on=true|false` turns every pair between the bodies named on or off, `reset=true` puts every pair back, `clearance=` sets the station's near-miss distance. Each change is one undo step and is saved with the station.
- In the window every `collision.check` (the Collisions button, a typed check of the run or of the pose, a local API client's line, an AI client's tool call) runs in the background with progress and Cancel; the Command line shows it and, when it is done, what it found; the client gets its answer then.
- Station files: a station whose collision pairs or clearance differ from the defaults is saved as format version 6 (a `collision` section). Every other station keeps its version and its exact bytes; files of every earlier version still open. An older OpenStation refuses a version-6 file with "station format version 6 is not supported by this build" instead of dropping the settings.

## User guide

Section: Simulation, after the paragraph on the Collisions button (M3-b3's text).

> **Collision commands.** In the Command line (or a script, or `--exec`):
>
> - `collision.check` checks the last run, as the button does. `collision.check what=pose` checks the robot where it stands now (no run needed). `clearance=5` also lists pairs closer than 5 mm as near misses; `tip=10` leaves the tool's last 10 mm before the TCP out (5 by default); `bodies=tool,IRB4600_link6` looks only at pairs with one of those bodies.
> - `collision.matrix` lists the pairs that are not checked, with the reason. `collision.matrix a=tTool b=Fence on=false` stops checking the tool against the Fence; `a=links b=parts on=false` does it for every link and every part at once (one undo step). Without `b=`, every pair among the bodies of `a=` is set. `collision.matrix reset=true` puts every pair back to its default; `collision.matrix clearance=5` makes 5 mm the station's near-miss distance for every check. The pairs and the clearance are saved with the station.
>
> Bodies are named as the station names them: the robot's base (`IRB4600`), its links (`IRB4600_link1` to `IRB4600_link6`), the tool by its name (`tool0` when no tool is mounted) and every visible part, fixture and obstacle (a STEP assembly's parts each by their own name). The groups `robot` (base and links), `links`, `tool` and `parts`, a pattern such as `IRB4600_link*`, `@sel` (what is selected) and `@all` name several at once; a part whose name is exactly one of the group words is that part. A hidden part is not checked: naming it is refused with the way to show it. So is a part that hangs under one of the robot's links or its tool (it moves with the arm) and a part without a shape (no mesh); the groups and patterns leave such parts out. A body with itself, two parts, and the robot's base with a part are never checked, whatever the matrix says.

## Decisions and assumptions

Entries for `docs/decisions.md` (package M3-b4a). No new `// ASSUMPTION:` in the code; no new dependency; no network or process site; no RAPID, RWS or robot-model fact used.

1. **Commands, kinds and where they live** (brief, "Engine commands"; D15, D28). `collision.check` (`CmdKind::Read`, `edits: false`) and `collision.matrix` (`CmdKind::Edit`, `edits: true`) are appended at the end of `SPECS` (`api/commands.rs`); their handlers are in the new module `api/collisioncmds.rs`, the body resolver `refs::bodies` in `api/refs.rs`. `collision.check` stores the report of a run in `AppAutomation::collisions` (with its run, as M3-b3 keeps it), which is the run's derived view, not a change of the station: Read, as the brief's table says. `collision.matrix` lists when given nothing; every other form is an undo step, so it takes the stricter kind (the comment says so, as `reach.check` does). `collision.live` is M3-b4b's.
2. **Deviation: `collision.matrix clearance=`.** The brief's table gives `collision.check clearance=` a default of "the station's" but no command sets the station's value (M3-b3's notes: "0 unless M3-b4a's commands set it"). `collision.matrix` takes `clearance=` (mm, 0 or more), alone or with a pair change or `reset=`, in the same one undo step. `reset=true` resets the pairs only; the clearance stays unless `clearance=` is given with it.
3. **The matrix kept minimal.** `collision.matrix` drops any earlier entry of a pair it sets and keeps a new one only when it differs from the default matrix (`collision::default_matrix`: the robot's neighbours and touching-at-home pairs, built from the robot alone with the default tip clearance). A station whose pairs are all at their defaults therefore has no settings and keeps its file's bytes. Pairs that are never checked (a body with itself, two parts, the base with a part; brief, "Bodies, scene, matrix") are left out and counted in the message; `a=` naming one body without `b=` is refused ("name the other side with b=…"), and so is a call whose every pair is never checked. A call that changes nothing records no undo step ("nothing changed: …").
4. **Body names** (`refs::bodies`, brief, "Engine commands"): names (case ignored) and `*` patterns over the robot's base, links, tool (the stub's `tool0` without a tool) and the parts, fixtures and obstacles; `id:<n>`; the groups `robot`, `links`, `tool`, `parts`; `@sel`, `@all` and `all`. An exact name wins over a group word. Deviation: the brief says "visible parts"; a hidden part that is named (or the only match of a pattern) is refused with "X is hidden, and hidden objects are not checked for collisions (object.show objects=X first)" rather than resolving to nothing, so a hidden part never reads as "clear"; the groups and `@all` leave hidden parts out. The same holds for every part the scene does not hold (review finding): `collision::BodyEntry::unchecked` gives the reason with the very rule `Prepared::gather` uses (`collision::unchecked`: hidden, `MovesWithArm` for a part under a link or the tool, `NoShape` for no mesh, a mesh without triangles or no world pose), and `refs::bodies` refuses a named one with that reason ("Carried hangs under the robot's arm or tool, so it moves with it …", "Ghost has no shape to check …"). As a second guard, `Prepared::gather` refuses a body list naming any body the scene does not hold (also the tool when `tip=` leaves none of it), so no caller of `collision` gets "clear" for a body never looked at. A misspelt name is `ApiError::unknown_name` (an AI client asks which body was meant). The list of bodies comes from `collision::bodies` (new), the same names reports use.
5. **The window runs every check in the background** (brief, "The window"; M3-b3's notes, "What M3-b4a must expose"; lead note: never work on a frame). Every `collision.check`, of a run or of the pose, wherever it comes from, goes to `OpenStationApp::collision_check_then` (`ui/simview.rs`): the call's arguments are read and the station gathered on the window's thread (`api::collision_plan`, the same parsing and refusals as the command, giving `CheckJob::Run` or `CheckJob::Pose`; `collision::PoseJob` is new, the pose check's counterpart of `CollisionJob`), the check (building the scene included) runs in a background task with progress and Cancel, and `api::collision_finish` keeps a run's report and gives the command's own outcome to the Command line. Then a callback gets that outcome on the window's thread, exactly once (at once when the check cannot start). The routes: the button and typed lines (`ui/tasks.rs::run_call_maybe_background`); AI tool calls, an MCP client's and the Assistant's (`ui/aiwin.rs::mcp_next`: the reply is sent from the callback); the local API (`ui/console.rs::serve_api_text`: the commands of a line run in order, those after a check wait for it, and the client's answer is sent when the last has run). One check at a time. Headless runs (`--exec`, scripts, `--serve` without a window, the MCP layer without a window) have no frame and run the check in the call. An API line that held only collision checks no longer calls the window's `after_change` (which puts a station's run aside, and with it the report just made); a line with any other command calls it once at the end, as before.
6. **`collision.*` never goes to a backup copy.** With a backup open, an editing command runs on a copy of the backup and only the copy's backup comes back (`ui/tasks.rs`); a matrix change made there would be lost. `in_background` leaves out every `collision.*` command (a condition beside `object.` and `select`, not a new entry in the `ON_THE_WINDOW` list, whose length other packages also change). The window test shows the change made with a backup open.
7. **`agent::Snapshot` holds the collision settings** (M3-b3's notes): the pairs and the clearance's bits, in the fingerprint and in the change rows ("the collision matrix changes (0 pairs set by you, now 1)", "the collision clearance changes (…)"), so a change tried on a copy for an AI client shows what it does, and a preview is applied only to the station it was made on.
8. **Station file, version 6** (brief, "Station file"; D19). `archive::V_COLLISION = 6.0` (the highest before was 5, `V_ROBOT_MODEL`), `VERSION` = 6, `READABLE_VERSIONS` gains 6. The section `"collision": {"clearance": mm, "pairs": [{"a": key, "b": key, "on": bool}]}` with keys `"base"`, `"link1"` … `"link6"`, `"tool"` or `{"object": id}` is written only when the settings differ from the defaults, and then the file is version 6 (above the other conditions, highest first). Object keys are mapped through the loader's `object_map`; a pair naming an id the file does not hold is dropped without a note (what it named is gone); a pair naming an object deleted before saving is not written. A malformed section is refused with its place named (`collision.pairs[1].a is not a collision body …`, `collision.clearance is not a distance of 0 mm or more`). Older files: no section, default settings, loaded as before; a file without collision settings is written exactly as before this change (test `collision_section_absent_keeps_old_version_bytes`). The `.ostation` version changes only for stations that have collision settings.
9. **SC-M3-02 as built** (brief, "M3-b4a"), each the smallest deviation that keeps the intent:
   - The start pose is axes (0, 0, 0, 0, 10, 0) degrees, not the all-zero pose: at the zero pose the wrist is singular and the virtual controller's IK reached the turned target with axes 4 and 6 at -90 and +90 degrees (measured: the first run showed it), so axis 1 would not turn alone. The brief's fallback (build the station in Rust) would have taken the scenario out of the engine; a bent wrist keeps every step a command.
   - The two moves are taught with `zone=fine`: a fly-by zone (the backup's moves are z20) blends the turned target into the next move and the run then moves other axes before axis 1 reaches 35 degrees.
   - "The other joints stay within 1e-9 of 0" became 1e-5 rad: the taught targets reach the virtual controller as robtargets with rounded numbers and its IK lands within about 1.5e-6 rad of the taught axes (measured on axis 5); 1e-5 rad moves the tool's tip by at most 0.02 mm, inside the scenario's 0.05 mm and 1 ms.
   - With a backup open, `rename` renames the backup's routines and data, not the station's parts ("Nothing renamable is called Box_1"), so in the backup run the wall keeps the name `shape` gave it. A gap of `rename` for a later package; not changed here.
   - The oracle angles with today's shells (printed by the test): tool 0.5623 rad, link 6 0.6460, link 5 0.6626, link 4 0.6852, links 1 to 3 never; 35 degrees = 0.6109 rad, so the margins are 0.049 rad below and 0.035 rad above (more than the brief's 0.01).
   - The tests are in a new test file `tests/collision.rs` as the brief names (one binary with every collision engine test, lead note L22); the window test stays in `tests/ui_headless.rs`.
10. **The 40 mm block of M3-b3's test** (M3-b3's notes, item 9): decided by the lead, not a question for the user: it stays the main fixture with its two stretches (a check with the tool's volume reports the tool's body grazing the block on the linear move), and "on the surface" means within half the contact tolerance (0.005 mm), because bodies count as touching 0.01 mm apart. The test is unchanged by this package.
11. `api::check_args` is split out of `api::run` (the unknown-argument and required-argument checks, word for word) so the window's background check refuses exactly what the command refuses. `ui::testkit::Headless::type_line_without_waiting` is new (a typed line whose background work is still running when it returns).

## Progress

Done:

- `api/collisioncmds.rs` (new): `collision.check` (what=run|pose, clearance=, tip=, bodies=), `collision.matrix` (listing, a= b= on=, reset=, clearance=), `CheckJob` / `CheckDone` / `plan_check` / `finish_check` / `runs_in_background` for the window; rows and notes in the card's words (contact or near miss with its distance, until, already at the start, approximate time; cancelled, truncated, sampled stretches, invalid intervals, the stub, the backup's tool and base caveat, the drawn shapes). Unit tests `pairs_are_ordered_once_and_never_checked_ones_left_out`, `a_pair_set_back_to_its_default_leaves_no_entry`, `every_collision_check_goes_to_the_background`.
- `api/commands.rs`: the two Specs, appended. `api.rs`: the module, `check_args`, five re-exports. `api/refs.rs`: `bodies` and `bodies_resolves_groups_globs_and_exact_names_first` (hidden, no-shape and carried parts refused by name, left out of groups, patterns and `@all`).
- `collision.rs`: `Unchecked`, `BodyEntry`, `bodies`, `default_matrix`, `PoseCheck`, `PoseJob`, `check_current_pose`; `Prepared::gather` refuses a body list naming a body the scene does not hold. Unit test `a_check_limited_to_bodies_the_scene_does_not_hold_is_refused`.
- Window routes (review finding): `ui/simview.rs::collision_check_then`, `ui/aiwin.rs::mcp_next` (AI tool calls), `ui/console.rs::serve_api_text` (local API), `ui/testkit.rs::{api_request, tool_call}`; window test `ui_headless::collision_checks_from_the_api_and_ai_clients_run_in_the_background` (a typed pose check, a local API line, an AI tool call: each a task on the frame it starts, the client's answer only after the frames collect it; an API command after a check runs when it ends; a check that cannot start answers at once).
- `archive.rs`: version 6 and the section; tests `collision_section_absent_keeps_old_version_bytes`, `collision_section_writes_the_allocated_version`, `collision_pair_with_missing_object_is_dropped_on_load`; `loader_accepts_every_listed_version` lists 6.
- `agent/changes.rs`: the settings in `Snapshot`.
- Window: `ui/simview.rs` (`check_collisions` runs `collision.check`; `collision_check_call`, `finish_collisions` gives the outcome to the Command line), `ui/tasks.rs` (the background route; `collision.*` never on a backup copy), `ui/testkit.rs` (`type_line_without_waiting`).
- `e2e/scenarios/SC-M3-02-collision-pair-and-contact-time.md`.
- `tests/collision.rs` (new, 12 tests): `sc_m3_02_collision_check_reports_the_pair_and_contact_time`, `sc_m3_02_on_an_opened_backup`, `the_demo_run_is_checked_through_the_engine`, `collision_matrix_acts_on_all_listed_pairs_in_one_step`, `collision_matrix_rejects_unknown_names`, `collision_check_pose_without_run`, `collision_matrix_without_on_is_refused`, `collision_matrix_is_one_undo_step`, `collision_bodies_of_a_step_assembly_are_its_placed_parts` (the committed `e2e/samples/spline-assembly.step`: five placed parts, five bodies, names with spaces, saved and opened again), `collision_commands_run_from_a_script_as_from_the_command_line`, `collision_commands_run_through_exec_in_the_program` (the built program with `--exec`), `collision_commands_are_tools_of_the_mcp_layer` (tools `collision_check` and `collision_matrix`; in Ask mode the change is shown and not made, in Auto it is made).
- `tests/ui_headless.rs::collision_check_runs_in_the_background_for_every_source` extended: the button's check is `collision.check` in the Command line; a typed `collision.matrix a=tool0 b=Clamp on=false` changes the window's settings with one undo step, also with a backup open; a typed `collision.check` is a background task on the frame it starts and its report no longer has the pair.
- Checked to fail, then put back: with the loader ignoring the `collision` section, both SC-M3-02 tests and the assembly test failed (`collision.rs:330`, the pair not off after opening; `collision.rs:722`); with `collision.*` sent to the backup copy, the window test failed for the backup (`ui_headless.rs:1486`, "Clamp names no collision body": the change never reached the window); with the reported contact time 2 ms late, both SC-M3-02 tests failed (`station: contact at 0.7624571887309157 s, the oracle says 0.7604652444765754 s`). After the review: with `collision::bodies` marking only hidden parts, `bodies_resolves_groups_globs_and_exact_names_first` failed (`refs.rs:880`, ``called `Result::unwrap_err()` on an `Ok` value: [Object(16)]``) and `a_check_limited_to_bodies_the_scene_does_not_hold_is_refused` failed (`left: None, right: Some(NoShape)`); with AI tool calls run on the frame again, the new window test failed (`ui_headless.rs:1601`, no task: "4 collisions in 94 positions (0.02 s)").

SC-M3-02 output (debug, this lane, Windows):

```
station: theta* of Tool = Some(0.5623366156348176) rad (35 deg = 0.6109)
station: 1 collision in 50 positions (0.00 s)
station: contact at 0.760457 s, oracle 0.760465 s, point DVec3(1578.3548424004816, 999.996585959312, 1690.3312908088878)
backup: 1 collision in 609 positions (0.01 s)
backup: contact at 0.759906 s, oracle 0.759915 s, point DVec3(1578.3548402569495, 999.9965860467377, 1690.3312812433135)
```

Time of the demo run's check through `collision.check` (80 positions, IRB 4600 with the default tool against the demo's table and plate; 12 cores; other lanes building on the same PC; measured in the package's first session, the run check's code is unchanged by the review fixes): debug `0.0129 s`; optimized `0.0022 s`. Printed by `the_demo_run_is_checked_through_the_engine`:

```
debug:     demo run via collision.check: no collision in 80 positions (0.01 s) (80 positions in 0.0129 s, 12 cores)
optimized: demo run via collision.check: no collision in 80 positions (0.00 s) (80 positions in 0.0022 s, 12 cores)
```

How to run what exists (verified this session):

```
cargo test -p openstation-app --offline --target x86_64-pc-windows-msvc --no-fail-fast   (after the review fixes)
  lib: test result: ok. 398 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.08s
  api_engine 43, assistant_chat 25, batch_rename 5, collision 12, delete_paste_plate 5, e2e_scenarios 43,
  licence_rule 16, lines_measure 7, local_api_stop 3, mcp_station 7, multi_rename_pattern 4, ui_headless 19,
  windows_imports 6, doc-tests 1: every one "test result: ok. ... 0 failed"
  collision: test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.11s
  ui_headless: test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.55s
cargo test -p openstation-app --release --test collision --offline --target x86_64-pc-windows-msvc -- --nocapture the_demo sc_m3
  test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.05s
cargo clippy -p openstation-app --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings   (clean)
cargo fmt --all --check   (clean)
```

`kine/src/lib.rs`'s status paragraph already describes the collision core (scene, matrix, contact times); this package changes nothing in `kine`.

In the window: run the program, then Simulation > Collisions (or type `collision.check` in the Command line, Ctrl+`); the status bar shows "Collision check" with its progress and Cancel, then the card lists the pairs and the Command line shows the command and what it found. `collision.matrix` in the Command line lists and sets the pairs.

[UNVERIFIED]: the launcher's `smoke` and `doctor` (lanes do not run the launcher; the integrator does); Linux and macOS (CI); a screenshot of the card after a typed check (no window in a lane).

Stubbed (honest): nothing of this package's list. Left to M3-b4b as the brief splits it: the highlight, `collision.live`, the event log lines, the matrix editor window and the check after each station run.

## Boxes

M3 acceptance (docs/milestones/m3-kinematics.md): "Scripted interference scene reports the expected collision pair and contact time."

Claimed by this package, end to end through the engine, for a station and for an opened backup (the synthetic sample):

- "Scripted interference scene": a wall in the robot's way and a path that turns axis 1 by 35 degrees, built with engine commands (`station.new`, `shape`, `rename`, `path.new`, `robot.joints`, `path.teach`; on the backup `open`, `path.teach` into `Seam_1`), run with `simulate`: `sc_m3_02_collision_check_reports_the_pair_and_contact_time` (station) and `sc_m3_02_on_an_opened_backup` (backup).
- "reports the expected collision pair": exactly one event, `tTool - Wall` (the backup's wall by its own name), with every other body proven clear by the oracle (each link's theta* above 35 degrees + 0.01 rad): `assert_the_one_event` in both tests; output `station: 1 collision in 50 positions`, `backup: 1 collision in 609 positions`.
- "and contact time": within 1 ms of the oracle's time from plane geometry of the rotation, never copied: `station: contact at 0.760457 s, oracle 0.760465 s`, `backup: contact at 0.759906 s, oracle 0.759915 s`; the point on the wall's face to 0.05 mm (y = 999.9966).
- The matrix, undo, the station file and the pose check of the scenario: `matrix_undo_save_reset_pose` in both tests.

The box is ticked at integration with the CI run (the brief: "tick the acceptance box only at integration, with quoted local output and a green CI run").

## Roadmap rows

| Feature | Milestone | Scenario | Status |
|---|---|---|---|
| Collision check of the last run or the robot's pose (`collision.check`, the Collisions button through it, in the background) and the collision matrix (`collision.matrix`: list, pairs on or off, reset, clearance; one undo step; saved as station format 6), for stations and opened backups, from the Command line, scripts, `--exec` and MCP | M3 | SC-M3-02 | passes on Windows (lane, 2026-12-24): `tests/collision.rs` 12 passed, `ui_headless::collision_check_runs_in_the_background_for_every_source`, `ui_headless::collision_checks_from_the_api_and_ai_clients_run_in_the_background`; CI [UNVERIFIED] until the integration run |
