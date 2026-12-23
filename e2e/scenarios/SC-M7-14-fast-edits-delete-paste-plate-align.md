# SC-M7-14 — Many things in one edit, deleting with what goes with it, what uses what, Paste placed onto another frame, plate programs with aligned targets

**Milestone:** M7-slice (station and backup alike)
**Automation:** `crates/openstation-app/tests/delete_paste_plate.rs` (5 tests: a called station path deleted with its calls and own targets as one undo step, then only its calls removed, and used targets deleted with their moves; a path pasted from one work object onto another with new targets, and a target pasted 25 mm along X; a backup's targets copied and pasted 100 mm up, a routine pasted with new targets and moved, and a called routine deleted with its calls and own targets — one edit and one undo step each; 300 of 1200 used backup targets deleted with their moves in one edit; a plate programmed with its targets aligned, one undo step) + unit tests in `bulk.rs` (what uses what; delete with calls and targets; calls alone; targets with their moves), `imported/delete.rs` (the same for a backup; words outside strings and comments), `jobs.rs` (`par_map` keeps the order), `perf.rs` + smoke screenshots (`--demo-menu delpath|paste|platealign`; `--sample-cell --demo-menu delpath|deltargets|paste|pathmenu`) + the launcher run by hand (`openstation.cmd run -- --smoke` builds the optimized app).

## User goal
Work as fast as the machine allows: delete 50 or 300 targets, program a plate, edit a large backup without waiting; delete a path that main (or another path) calls and choose whether its calls and its own targets go too; select the targets a path uses and the paths or moves that use a target; copy and paste anything — parts, targets, paths with their targets, moves, a backup's targets or routine — and say where it goes (where it was, from one frame onto another, or by an offset); let a plate program align its targets (tool X along the path, a world direction, toward or away from the robot; turns about the tool's own axes); and do all of it through the OpenStation API.

## Scenario
1. A station with work objects `wA` and `wB`, a path `PA` (two targets in `wA`, one shared) called by main and by `PB`: `select targets=path:PA` selects its three targets; `select paths=using:s1` both paths; `select moves=using:s1` its two moves.
2. `path.delete paths=PA` is refused naming `PB`; with `calls=yes targets=yes` the path, its two calls (main's and PB's) and its two own targets go — the shared target stays — in one undo step; undo brings all of it back.
3. `path.uncall paths=PA` takes PA out of main and out of PB; the path stays.
4. `target.delete targets=a1,s1` is refused (moves use them); with `moves=yes` both targets and their three moves go.
5. `copy paths=PA`; `paste targets=same from=wA to=wB` is refused (shared targets stay); `paste targets=new from=wA to=wB` makes a copy whose new targets are in `wB` at the same coordinates as the originals in `wA` — one undo step. A copied target pasted with `d=25,0,0` lands 25 mm along world X.
6. An opened backup (`write_sample_backup`): the seam's targets copied and pasted 100 mm up (new declarations, the program builds, one undo step); the seam copied and pasted with new targets 200 mm along Y; `path.delete paths=Seam_1` refused ("called by main"); with `calls=yes targets=yes` one edit, one undo step, the program builds.
7. A backup with 1200 robtargets and moves: 300 of them deleted with their moves by one `target.delete … moves=yes` — one edit, one undo step, 900 moves left, the program builds.
8. The demo plate programmed by `plate.program part=… name=PlateA x=+x side=5`: the targets' tool X along world +X, their Z 5° off the plate's normal; one undo step; without alignment the template's orientation as before.
9. Timed on the user's large backup (996 targets, private, local only): 50 used targets deleted one at a time took 22.8 s (debug build) / 2.7 s (optimized); in one edit 0.46 s / 0.055 s. In the optimized build no frame of the window took 12 ms or more with that backup open (`--perf-log`).
10. Visually: the Delete question for a called path (its calls, the path, its own targets as three ticks), for used targets (with their moves, or only the unused ones); a path's right-click menu with Select its targets and Delete…; the Paste window (targets new/same; where it was / from a frame onto another / an offset); Program a plate with Align the targets open.

## Expected
- Every command above that changes something is one undo step; refusals change nothing.
- Deleting many backup targets, routines or reversing many routines is one patch set and one build.
- A paste never moves shared targets; new targets pasted onto a work object are in that work object.
- A plate program with alignment is one undo step; its configurations are pinned after the targets are turned.
- Starting the app through the launcher builds the optimized program (`--debug` for the quick-to-compile one).

## Not covered (honest)
- A person clicking the questions, the Paste window and Delete by hand [UNVERIFIED] (driven through the same engine calls; screenshots of each window).
- `openstation.sh` (Linux/macOS launcher) changed the same way, not run here (no POSIX shell on this machine) [UNVERIFIED].
- The paste preview in 3D: none yet (the window does not show see-through copies).
