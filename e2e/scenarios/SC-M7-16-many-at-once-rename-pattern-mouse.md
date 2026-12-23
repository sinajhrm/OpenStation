# SC-M7-16 — Everything selected is acted on, patterns leave copies out, one Rename for every name, a choice of mouse modes

**Milestone:** M7-slice (station and backup alike)
**Automation:** `crates/openstation-app/tests/multi_rename_pattern.rs` (4 tests: several paths called and several targets added in one undo step each, steps and moves moved and copied, one target where one is needed; a 3 × 2 pattern with two copies left out makes three paths, a bad `skip=` refused; a station path and target renamed with their uses, a backup routine and target renamed in every module, several backup routines copied and pasted together and called from main in order; the mouse mode set by command) + unit tests in `rename.rs` (one undo step per rename, the backup's name changes everywhere in one edit), `ui/navigation.rs` (every mode turns, pans and zooms and leaves a button to select), `viewport` `camera.rs` (turning about a point keeps it on the same pixel) + screenshots with `--demo-menu selecttargets|dragcalls|repeat|rename` and `--preferences`, on the demo station and with `--sample-cell`.

## User goal
Change many things at once without surprises: a path's targets picked from its menu are really selected (their orientation, configuration and offsets edited together); several paths dragged onto another are all called, in order; a 4 × 4 pattern can leave out the copies not needed, seen from above before anything is made; any path, routine, target, work object or part can be renamed with every use following; and the 3D view turns, pans and zooms the way the user's hands already know.

## Scenario
1. Station: `path.call from=Main2 to=PA,PB,PC` → three calls in that order, one undo step; `path.call from=PA to=PA,PB` adds PB and leaves the self-call out. `path.add path=PB target=t1,t2,t3,t4` → four moves; `before=PB:1` puts a move first. `moves.move moves=PB:1-2 to=PC` moves two; `steps.move path=PC steps=* to=PB copy=yes` copies them back. `robot.to target=t1,t2` is refused (one target).
2. `path.repeat … count_a=3 … count_b=2 … skip=3:1,2:2` → three new paths (six places, the original and two left out); `skip=0:1` is refused.
3. `rename name=PA to=Cut_1` (Main2's call follows), `rename name=t1 to=pFirst` — two undo steps; a taken name and an unknown one are refused, named.
4. Backup: `rename name=Seam_1 to=SeamFront` ("renamed routine …"; main calls SeamFront, the build is clean), a target renamed; `copy paths=SeamFront,GoHome` + `paste targets=same` pastes both routines; `path.call from=main to=Extra,GoHome` adds two calls.
5. `settings.navigation mode=cad pivot=centre invert=yes` → middle button turns, turning about the view's centre, wheel inverted, zoom toward the pointer unchanged.
6. By hand (screenshots): a path's menu ▸ Select its targets → Properties shows "Selection (4 targets)" with the batch section (station) and "Selection (5 targets)" with Configuration (backup); two paths selected, one dragged onto a third with scripted pointer events → "added 2 calls", the third calls both; the Repeat window's layout with one copy crossed out ("5 instance(s): 4 copies"); the Rename window (F2); Preferences ▸ Mouse fitting the window.

## Expected
- What a command or a drag names is done to all of it, in the order shown, as one undo step (a backup's as one edit and one build).
- A copy left out of a pattern is never made; the original always stays.
- A rename changes every use (calls, moves, declarations in every module) or nothing.

## Not covered (honest)
- Turning and panning with a real mouse in each mode [UNVERIFIED] (the mapping is unit-tested; the scripted drags use the left button only).
- A RobotStudio-named mouse preset: its mapping could not be checked against ABB's documentation here, so the modes are named by their buttons; "SolidWorks style" was checked against SolidWorks' own help.
