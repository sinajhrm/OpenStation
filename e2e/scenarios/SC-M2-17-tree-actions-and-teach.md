# SC-M2-17 — The Paths & targets tree's right-click actions and Teach

**Milestone:** M5 feature (the program tree's actions and Teach), mapped in M2 (the roadmap's "Still unmapped" scenario for the Paths & targets tree's right-click actions and Teach)
**Automation:** `sc_m2_17_tree_menu_actions_and_teach_through_the_engine` in `crates/openstation-app/tests/e2e_scenarios.rs`, in the real window driven without a window (`openstation_app::ui::testkit::Headless`).
- Unit tests: `ui::objmenu::tests::path_entries_map_to_engine_calls`, `move_entries_map_to_engine_calls`, `target_entries_map_to_engine_calls` (every entry of the three menus and what it asks for, for one item, several items, a station and a backup).
- Engine tests in `crates/openstation-app/tests/api_engine.rs`: `path_teach_takes_a_name_and_refuses_a_duplicate`, `path_teach_on_a_backup_is_one_edit_and_one_build`, `path_order_moves_every_path_named_in_one_step`.
**Tags:** M5 program-tree teach

## User goal
Right-click a path (or a backup's routine) in the Paths & targets tree and change all its moves, its direction, its place in main, its name, or delete it; jog the robot and teach a new target where its tool is, added to a path as a move. Every action is one undo step, works the same on a station and on an opened backup, and is a command of the engine, so the Command line, a script, `--exec` and an AI client can do the same.

## Scenario
```
SCENARIO SC-M2-17: The Paths & targets tree's right-click actions and Teach
  GIVEN  the demo station (Path_10 with 3 moves) and the sample backup
  WHEN   path.new name=Path_20 (the demo has only Path_10, so the
         order entries need a second path); for each path-menu entry:
         the mapper's Call is run through the
         engine (speed for all v200, zone for all fine, MoveL for all,
         reverse, earlier/later in main, rename, delete); robot.joints to a
         reachable pose then path.teach path=Path_10 kind=j; the same on a
         backup routine
  THEN   each action changes exactly what it says (rows' speed/zone/kind,
         order, name), each is one undo step; the taught target equals the
         robot's TCP pose (EntityPose within 1e-9 mm) in the teaching work
         object and is the path's last move with the default MoveJ motion;
         the backup routine gains one move whose robtarget is the TCP
  TAGS:  M5 program-tree teach
```

How each step is driven: `Headless::choose_path_entry(paths, entry)` builds the path menu for those paths as a right-click on the first does while all are selected (`OpenStationApp::path_menu_info`), asks the menu's mapper what the entry does (`objmenu::path_entry_act`, the function the drawn menu uses for every entry and for whether it is enabled), selects the paths and runs the answer through `OpenStationApp::run_menu`, the window's own path for a menu's choice (an edit through the engine; a backup's edit in the background, waited for). Rename and Delete open their window or question; `answer_rename` and `answer_delete` press its button as it is filled in.

The station half checks:
- Speed for all `v200`, zone for all `fine`, MoveL for all on Path_10 send `moves.set moves=Path_10:* speed=v200` (and `zone=fine`, `kind=l`); every row has the value; one undo step each.
- Reverse sends `path.reverse paths=Path_10`; the rows' targets are in the reverse order.
- Earlier on Path_20 sends `path.order paths=Path_20 up=true` and the order is Path_20, Path_10; Later puts it back; one undo step each. Later on the last path moves nothing, records nothing, and the status bar says "nothing moved".
- With the robot at [10, -20, 30, 0, 40, 0] deg, `path.teach path=Path_10 kind=j wobj=wobj_plate` adds the path's last move: a MoveJ with the default `v1000 z50`, to a new target whose world pose (the `EntityPose` probe of the automation hook) is the TCP within 1e-9 mm in position and 1e-9 rad in orientation, expressed in `wobj_plate` (its local pose is the work object's inverse times the TCP, within 1e-9 mm and 1e-9 rad). One undo step.
- The Teach MoveL key's id `path.teach_l` typed in the Command line builds `path.teach path=Path_20 kind=l` for the selected path (no `wobj=`: the engine teaches in the work frame), and Path_20 gets one MoveL.
- With `wobj_plate` as the work frame and renamed `World` (a frame word), the Teach key teaches into that work object, not the world (the window passes no name, so nothing resolves it again); `path.teach path=Path_10 wobj=World` does the same (a station object's own name comes before the frame words).
- Speed for all on Path_10 and Path_20 together sends one `moves.set moves=Path_10:*,Path_20:* speed=v300`: every row of both, one undo step. Simulate, Repeat path and the optimizer are disabled for two paths (the harness refuses them), and `path.teach path=Path_10,Path_20` is refused ("name one").
- Rename opens the Rename window; its answer runs `rename name=Path_20 template=Contour` and the path is called Contour.
- Delete opens the delete question; its default answer runs `path.delete paths=Contour calls=true targets=true`: the path and the target only it used are gone; one undo brings both back.

The backup half (the synthetic sample backup opened in the same window) checks:
- Speed for all, zone for all and MoveL for all on Seam_1: every move has the speed and zone; the MoveJ became a MoveL, the MoveC stays a MoveC (one MoveC would become two moves; the existing rule of `ImportedCell::set_moves_kind`); Reverse puts the last move first and the first last. One edit of the backup and one undo step each.
- Earlier / later in main are not offered for a routine (the harness refuses them; `path.order` with a backup open is refused, see the engine test).
- Speed for all on Seam_1 and GoHome together is one edit and one undo step.
- Rename through the Rename window: the routine is called Seam_Front.
- `path.teach path=Seam_Front kind=j` adds one MoveJ to a new robtarget, written like the move before it (its tool and work object), whose world pose is the TCP of that tool within 1e-4 mm (the robtarget is written with five decimals in mm). The backup's revision goes up by exactly one: one edit, one build.
- `path.teach_l` typed in the Command line teaches into the routine the menus last opened on, in the background, as the key does.
- Delete on a new empty routine (made with `path.new module=Seams`) removes it through the question.

## What this scenario proves, and what it does not
- It proves that every mapped path-menu entry sends the command its mapper names, that the window runs it through the engine on both sources, that one-path entries are refused for a list while the others act on every path in one step, and that Teach through the engine puts the target where the TCP is, on a station and in a backup, with one build on a backup.
- The entries are chosen through the mapper, not by pointer clicks on the drawn menu: the drawn menu takes each entry's action and enabled state from the same function, so a click sends the same choice. The move and target menus are covered by the unit tests only.
- The TCP is computed by the model's forward kinematics; whether a real controller would reach the taught pose in the configuration written is not checked here (the backup's reach check does that separately).
