# SC-M2-10 — Hierarchical Paths & Targets tree and bulk OLP target/move tools

**Milestone:** M2 / M5 / M7-slice
**Implemented in:** `crates/openstation-app/tests/e2e_scenarios.rs` (`sc_m2_10_hierarchical_call_tree_and_bulk_olp_target_move_tools`)

## Scenario

1. **Hierarchical call tree**:
   - In an opened controller backup, `main` sits at the root of the call tree and called procedures (`Seam_1`, `GoHome`) nest inside their calling parent procedure instead of flattening at top level.
   - Empty nodes omit the disclosure triangle.
2. **Bulk OLP target & move tools**:
   - Shifting backup targets along each target's local tool Z (standoff) and bulk-updating selected backup moves' speed/zone each patch cleanly in one undo step with a clean build.
   - In station mode, creating a path from selected targets with nearest-neighbor sorting orders scattered targets cleanly, orienting along path aligns local +X with travel direction while keeping tool +Z normal, and bulk-editing selected moves updates speed/zone/kind in one undo step.
