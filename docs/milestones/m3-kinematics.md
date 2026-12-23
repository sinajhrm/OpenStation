# M3 — Kinematics & Motion Simulation

**Status:** vertical slice done (user-approved 2026-12-04) — IRB 4600-40/2.55 model, FK, closed-form IK with confdata, trapezoidal profiles, multi-segment planner with MoveC arcs and corner blending, tool collisions; 2026-12-23: the IK proptest box ticked (M3-a1), local speed caps in the planner (M3-c1), reorientation zones (M3-c2; one rule waits for the user's OK; E2E with M3-c7), robot descriptions as data in `station-model` for six robots (M2-d1; the window uses them with M2-d3); open: the three other acceptance tests below, AccSet, collisions — see [../roadmap.md](../roadmap.md) · **Depends on:** M2 · **Blocks:** M4, M5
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
- [ ] Property test: blended paths never exceed programmed speed/acceleration limits (velocity continuity).
- [ ] Scripted interference scene reports the expected collision pair and contact time.
