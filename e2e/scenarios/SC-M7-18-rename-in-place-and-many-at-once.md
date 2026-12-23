# SC-M7-18 — Rename in place in the trees, and many names at once with their targets

**Milestone:** M7-slice (station and backup alike)
**Automation:** `crates/openstation-app/tests/batch_rename.rs` (5 tests: two paths and their targets from a template with a counter and `{path}`, the preview (`dry=true`) row by row with nothing changed, one undo step putting every name back, the generated RAPID calling the new names; a swap A↔B; moves renamed by their targets with `{path}` the move's path and "also used by" on a shared target; find and replace with capitals ignored, text before and after, `{num}`; `@sel`; refusals that change nothing — a name given twice, a word RAPID reserves (`ENDPROC`), a RAPID instruction's name (`MoveL`), not a RAPID name, `main`, a name in use, an unknown token, an unclosed brace, too few new names, nothing named, nothing asked; a backup's routine and its targets in one edit and one build with main calling the new name, two routines swapping names, main refused, undo one step each; 1 200 targets of a backup routine renamed in one build) + unit tests in `rename.rs` (tokens, padding, `{num}`, find/replace, many with their targets in one undo step, swaps, problems, a move naming its target and path, single renames of station things and a backup's) and `ui/inline_rename.rs` (Tab goes to rows of the same kind; a bad name is not renamed, an unchanged one goes on) + screenshots with `--demo-menu inlinerename|inlinebad|batchrename|multitargets|pathmenu`, `--sample-cell`, `--theme light` (the in-place demos send real pointer and key events: a click, a slow second click, typing, Tab).

## User goal
Rename things the way a file list does it — a slow second click on a name, type, Enter, or Tab to go straight on to the next one — and rename many things at once from a template with prefixes, suffixes, a counter and find-and-replace; rename a path's sub-items (the targets its move instructions go to) together with the paths, numbered again in each path; get the same from a script.

## Scenario
1. Station tree: click `Cut_A` (selected), wait, click its name again → after the double-click time the name is a field with everything selected. Type `Cut_Front`, press Tab → `Cut_A` is renamed (calls follow), and `Cut_B`, the next path, is open for typing; type `Cut_Back`.
2. Slow click on a path, type `2nd cut` → the field turns red and says "2nd cut is not a RAPID name …"; Enter waits; Esc leaves the name as it was (the selection stays).
3. Backup (`--sample-cell`), Call tree: slow click on the `GoHome` call row under main, type `Cut_Front`, Tab → the routine is renamed in every module (both call rows show it, in the background, one edit), and `Seam_1` is open for typing. A slow click on `main` is refused: "main is where the program starts; it keeps its name."
4. A path's menu ▸ **Rename targets…** (or **Rename 2…** with two selected): the Rename window with Name `Cut_{n:2}`, their targets `{path}_{n}` from 10 by 10, Count again in each path → the preview lists `Seam_1 → Cut_01`, `pStart → Cut_01_10`, …; Rename 8 → one undo step (a backup's: one edit, one build).
5. Three targets selected → Properties ▸ **Rename 3…**; F2 with several selected → the same window, numbered in the tree's order.
6. A move's menu ▸ **Rename its target…**; several moves ▸ **Rename the targets of 4 moves…**; a work object's menu ▸ **Rename its targets…**.
7. Command line / API: `rename name=Cut,Weld template=Seam_{n:2} targets={path}_{n} dry=true` → rows `Cut -> Seam_01`, `pA -> Seam_01_10  (target)`, …, nothing changed; without `dry` → `renamed 5`, one undo step. `rename name=Cut,Weld to=Weld,Cut` swaps. `rename name=Cut:1-2 template={path}_{n} start=5 step=5`; `rename name=xT_* template=p{num}`; `rename name=@sel suffix=_v2`; `rename name=path:Seam_1 template=t{n:4} start=10 step=10` on 1 200 targets → one build.
8. Refused, nothing changed: `template=Same` for two (given twice), `to=MoveL`, `to=ENDPROC`, `to=2x,y`, `to=main,y`, a name in use, `template={what}`, `template={n`, `to=A` for two, `name=Nothing*`, `rename name=Cut` alone.

## Expected
- A slow second click (or F2) opens the name in place on the row that was clicked; a double-click never does; Enter / Tab / a click elsewhere rename through the engine's `rename`; Esc only ends the typing.
- Every rename — one, many, with targets — is one undo step; a backup's is one edit and one build in the background, queued behind a running one.
- The preview and the command refuse exactly the same names (one check: a RAPID name, not a word RAPID reserves (the verified list), not a RobotWare 6 instruction/function/data-type name (OpenStation's own choice), `main` kept for paths, not in use, not given twice), so nothing half-renamed is ever left.

## Not covered (honest)
- The slow click with a real mouse and the system's own double-click time on another machine [UNVERIFIED] (egui's 0.3 s is used; the scripted run sends real pointer events through the same input path).
- Renaming in place inside a docked-out OS window [UNVERIFIED] (the same code path, not run here).
- macOS/Linux [UNVERIFIED].
