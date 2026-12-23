# SC-M7-06

```
SCENARIO SC-M7-06: A path from part edges goes into a backup
  GIVEN  the synthetic sample backup loaded through the hook (load_station),
         and a 300 × 200 × 10 plate created on its work object wTable,
         50 mm in from the frame's origin
  WHEN   the plate's top loop is picked with one click and made into a new
         procedure Outline in Seams.mod, with the backup's tool tTorch and
         work object wTable and a 10 mm outside line lead-in
         (AppState::create_edge_path_in_backup)
  THEN   every move is reached with the torch; the backup builds; the new
         procedure runs on its own on the virtual controller, and main
         still runs; read through the hook, every new target lies in the
         plate's top face or up to the approach height above it, the four
         corners among them
  AND    the written backup differs only in Seams.mod and only by added
         lines: the robtarget declarations before the first routine, the
         procedure before ENDMODULE, every line ending CRLF as the
         controller's; MoveL/MoveC use "tTorch \WObj:=wTable"; the export
         opens again, builds, and its targets are where they were made
         (within 1e-3 mm); one undo restores the module's text exactly
  TAGS:  M7 backup edge-path add-routine export undo
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_06_a_path_from_part_edges_goes_into_a_backup`.

Where the new lines go — data declarations before the module's first
routine, the routine before ENDMODULE — follows the module layout of the
RAPID kernel manual (type definitions, then data, then routines; verified
as A8 in `docs/decisions.md`). The
configuration written into each robtarget comes from the modeled robot
(A31/A32 apply, as for every target configuration OpenStation writes).

UI: with a backup open, Path from edges tool (P), or the cell's "From
edges" tab: module, tool and work object are chosen there; Create adds the
procedure and opens it in the Edit tab. Screenshot-verified with
`--sample-cell --tool edges --tab edges --smoke-shot <png>` (2026-12-07).

Status (2026-12-07): verified locally on Windows (`cargo test -p
openstation-app --test e2e_scenarios`, 14 passed). Whether a controller
accepts the edited backup is A29, as for SC-M7-02. **[UNVERIFIED] in CI**.
