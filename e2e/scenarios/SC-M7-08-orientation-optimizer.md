# SC-M7-08

```
SCENARIO SC-M7-08: Tool orientation is optimized and a work object is measured
  GIVEN  the synthetic sample backup loaded through the hook (load_station)
  WHEN   Seam_1's turn map is made (every target × 72 turns of the tool
         about its own axis, IK chained per turn), a profile is chosen
         with one point pinned 60° off, and the turns are applied
         (AppState::{spin_plan_backup, apply_spins}); and a work object
         wJig is made from three measured points
         (AppState::work_object_from_points)
  THEN   no point is unreachable and no flip remains; the backup builds
         and main runs; every target keeps its position and tool axis and
         is turned as planned; its robconf is the planned solution's; wJig
         sits on the measured origin; the export (two modules changed)
         reopens, builds and runs; both edits undo, one step each
  TAGS:  M7 optimizer spin-map work-object 3-points export undo
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_08_tool_orientation_is_optimized_and_a_work_object_is_measured`.

UI: Program ▸ Optimize (Path ▸ Optimize tool orientation…, Ctrl+Shift+M):
Analyze path, the turn map (click to pin), Apply turns, the joints chart;
Path ▸ Work object from 3 points… (Ctrl+Shift+W, Use TCP per point). The
same works on station paths. Screenshot-verified with `--demo-work
optimize|frame3` and `--sample-cell --select pEdge --tab optimize`.

The margins (10° from a limit, |A5| ≥ 10°, 45° flip) and the cost weights are
OpenStation's choices, not ABB values. **[UNVERIFIED] in CI**.