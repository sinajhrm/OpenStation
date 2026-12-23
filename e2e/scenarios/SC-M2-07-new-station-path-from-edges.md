# SC-M2-07

```
SCENARIO SC-M2-07: A new station is programmed from part edges
  GIVEN  File ▸ New station with the dialog's defaults (IRB 4600-40/2.55,
         RobotWare 6.10.01, the table ticked), named EdgeCell
         (AppState::new_station)
  WHEN   a 400 × 300 × 20 plate is created on the table, and a Ø80 × 30
         boss created elsewhere is aligned to it with X centre, Y centre,
         Z on top (Geometry tab: Create shape, Align)
  THEN   read through the hook, the boss's axis stands on the plate's
         centre and its base on the plate's top, exactly (the true round,
         not its facets)
  WHEN   the Path from edges tool takes the plate's top loop from one click
         on its front edge and the boss's top rim from a click at 45°;
         clockwise, outside arc lead-in 15 mm, line lead-out 10 mm, 5 mm
         overlap; Create path, named Outline
  THEN   the plan has two clockwise contours and every move is reached; one
         new path Outline whose targets all appear in the entity list,
         starting with a joint move, cutting arcs with MoveC, ending on a
         fine point; each contour starts at its click; the program builds
         and main runs every move on the virtual controller; saved as
         .ostation and reopened, the station keeps its name, both paths in
         order, and the boss's exact rim (re-planned as arcs); main runs
         again; one undo takes the path and all its targets away
  TAGS:  M2 M4 new-station shapes align edge-path leads archive undo
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m2_07_a_new_station_is_programmed_from_part_edges`
(plus `modeling::tests` for new station, shapes, move/rotate, align and
face mating; `paths::tests` for paths, teach and per-path motion;
`edgepath::tests` for loop picking, direction, arcs on a rim and work
objects; `station_model::toolpath`, `station_model::curves` and
`station_model::shapes` unit tests; `archive::tests::several_paths_keep_their_order_names_and_main_flag`).

Leads, overlap, approach/depart and which moves stop are OpenStation's
toolpath conventions, not RAPID rules (`docs/decisions.md`, "Paths from part
edges").

UI: File ▸ New station (Ctrl+N); Station ▸ Geometry tab; Path from edges
tool (P) or Program ▸ From edges; Browser ▸ Paths & targets. Screenshot-verified
with `--demo-work new|geometry|edges|path --smoke-shot <png>` (2026-12-07).

Status (2026-12-07): verified locally on Windows (`cargo test -p
openstation-app --test e2e_scenarios`, 14 passed). **[UNVERIFIED] in CI**:
there is no GitHub remote yet (the user deferred it).
