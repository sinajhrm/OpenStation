# M3 — Kinematics & Motion Simulation

**Status:** vertical slice done (user-approved 2026-12-04) — IRB 4600-40/2.55 model, FK, closed-form IK with confdata, trapezoidal profiles, multi-segment planner with MoveC arcs and corner blending, tool collisions; 2026-12-23: the IK proptest box ticked (M3-a1), local speed caps in the planner (M3-c1), reorientation zones (M3-c2; the quiet-side rule kept as built, the user's decision; E2E SC-M3-11 by M3-c7, round 3), robot descriptions as data in `station-model` for six robots (M2-d1; the window uses them with M2-d3); AccSet, `\V`, `\T`, `\Z` and singularity notes (M3-c3, M3-c4, round 2); their scenarios SC-M3-10 to SC-M3-13 through the app, singularity reporting in both Run tabs, the blended-path property test (it found a planner defect M3-c10 fixes), one BVH per mesh and `kine::collide` (M3-c7, M3-c8, M3-a3, M3-b1a, M3-b1b, round 3); open: the three other acceptance tests below, collisions in the station — see [../roadmap.md](../roadmap.md) · **Depends on:** M2 · **Blocks:** M4, M5
**Read with:** [../architecture.md](../architecture.md) · [../glossary.md](../glossary.md) · [../testing.md](../testing.md) · [../references.md](../references.md)

Goal: mathematically correct motion — the difference between a viewer and a simulator.

## Scope

- Robot descriptions as data (joint frames, limits, max speeds, home position) consumed from `station-model`.
- **Forward kinematics:** exact; cross-checked against independent numerical references in tests.
- **Inverse kinematics:** 6R solver for the supported models — full solution set (up to 8 configurations), joint-limit filtering, configuration flags consistent with `ConfJ`/`ConfL`; wrist / shoulder / elbow singularity detection and reporting.
- **Motion generation:** joint-space (`MoveJ`) and Cartesian (`MoveL`, `MoveC`) interpolation; `zonedata` blending (corner zones `z5…z200`, `fine`); `\V` and `\T` speed semantics; acceleration-limited profiles; per-move and per-path cycle-time estimates.
- **Collision checking:** AABB broad phase + convex hull / GJK narrow phase; user-configurable collision matrix; on-contact highlight and event log.

## Acceptance

- [x] Proptest: for random reachable targets, `IK → FK` reproduces the target within 0.01 mm / 0.01° honoring the requested configuration. — *2026-12-23 (M3-a1): `ik_honours_the_requested_configuration` in `crates/kine/tests/ik_conf.rs` (4096 random reachable targets per run on every catalogue robot, with a tool and a far seed; TCP within 0.01 mm / 0.01°, the requested configuration met exactly, joints within 1e-6 rad), with `every_in_limit_configuration_can_be_requested` for every configuration a pose has; passes in the integration run of 2026-12-23 (1113 tests, 0 failed), Windows; CI pending. Inside the tiny singular bands, where one configuration bit is not defined, the test asserts the pose always and the configuration only when the solver reports a match (decisions.md, wave 1, M3-a1).*
- [ ] Golden trajectory fixtures for MoveJ / MoveL / MoveC / blended-corner cases (sampled joint streams within 0.01 mm).
- [ ] Property test: blended paths never exceed programmed speed/acceleration limits (velocity continuity). — *2026-12-23 (M3-a3): the test exists, `crates/kine/tests/motion_limits.rs` (`blended_paths_respect_programmed_limits`, `fixed_seed_paths_respect_programmed_limits`, `joint_moves_respect_axis_limits`), and passes, with one region exempt, in the package's lane run and in the lead's integration run of round 3 (1 640 passed, 0 failed in the workspace). It found a planner defect: at a fly-by point where the path turns nearly straight back (169.3° to 178.9° seen), the tool's angular acceleration reaches up to 1.94 times the planning value, on about 1 random path in 2 900; the test leaves that region out of assertion 6 while the flag `KNOWN_OPEN_SHORT_REORIENTATION_ZONE` is set, and two tests fail as soon as the flag no longer matches the planner. Open: the box is ticked by M3-c10, which fixes the planner and clears the flag (lead note L24; decisions.md, round 3).*
- [ ] Scripted interference scene reports the expected collision pair and contact time.
