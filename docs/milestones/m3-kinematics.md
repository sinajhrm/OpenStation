# M3 — Kinematics & Motion Simulation

**Status:** vertical slice done (user-approved 2026-12-04) — IRB 4600-40/2.55 model, FK, closed-form IK with confdata, trapezoidal profiles, multi-segment planner with MoveC arcs and corner blending, tool collisions; open: the four acceptance tests below, other robot models, AccSet and reorientation zones — see [../roadmap.md](../roadmap.md) · **Depends on:** M2 · **Blocks:** M4, M5
**Read with:** [../architecture.md](../architecture.md) · [../glossary.md](../glossary.md) · [../testing.md](../testing.md) · [../references.md](../references.md)

Goal: mathematically correct motion — the difference between a viewer and a simulator.

## Scope

- Robot descriptions as data (joint frames, limits, max speeds, home position) consumed from `station-model`.
- **Forward kinematics:** exact; cross-checked against independent numerical references in tests.
- **Inverse kinematics:** 6R solver for the supported models — full solution set (up to 8 configurations), joint-limit filtering, configuration flags consistent with `ConfJ`/`ConfL`; wrist / shoulder / elbow singularity detection and reporting.
- **Motion generation:** joint-space (`MoveJ`) and Cartesian (`MoveL`, `MoveC`) interpolation; `zonedata` blending (corner zones `z5…z200`, `fine`); `\V` and `\T` speed semantics; acceleration-limited profiles; per-move and per-path cycle-time estimates.
- **Collision checking:** AABB broad phase + convex hull / GJK narrow phase; user-configurable collision matrix; on-contact highlight and event log.

## Acceptance

- [ ] Proptest: for random reachable targets, `IK → FK` reproduces the target within 0.01 mm / 0.01° honoring the requested configuration.
- [ ] Golden trajectory fixtures for MoveJ / MoveL / MoveC / blended-corner cases (sampled joint streams within 0.01 mm).
- [ ] Property test: blended paths never exceed programmed speed/acceleration limits (velocity continuity).
- [ ] Scripted interference scene reports the expected collision pair and contact time.
