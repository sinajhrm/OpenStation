# Project Charter

**Read when:** project orientation, scope questions, or release readiness checks.
**Related:** [roadmap.md](roadmap.md) · [architecture.md](architecture.md) · [north-star.md](north-star.md)

## Mission

Build **OpenStation** (working title): a cross-platform (Windows / macOS / Linux), Rust-based robot programming and simulation workbench that reproduces the core workflow of ABB RobotStudio:

> **Lay out a station in 3D → program the robot visually and in RAPID → execute and debug against a built-in virtual controller → transfer the program to a real ABB controller and run it → create restorable, portable backups.**

Guiding star: *RobotStudio's core loop, in Rust, open, offline-first, with a virtual controller that actually interprets RAPID.*

## Delivery philosophy

This is a multi-session engineering project, not a one-shot prototype. Delivery is milestone by milestone (see [roadmap.md](roadmap.md)). Every session must end with a repository that builds, passes its tests, and runs. A smaller, genuinely working increment always beats a larger, half-stubbed one.

## Out of scope — explicitly deferred (do not build, do not stub)

- KUKA KRL / FANUC TP / URScript frontends (the IR keeps the door open; see [architecture.md](architecture.md)).
- Multi-robot coordinated/synchronized motion; conveyor tracking; external axes beyond data-model placeholders.
- Process packages (welding, painting, dispensing); SmartComponent authoring.
- Path optimizer; reachability heatmaps; automatic layout.
- OPC UA; FMS/ERP integration; cloud sync.
- Bit-perfect RobotWare `.backup` production (see the honesty boundary in [milestones/m7-backups.md](milestones/m7-backups.md)).

If a deferred item would take under an hour and unblock a milestone, ask the user first.

## Release definition — "ready to be used"

The project reaches its first usable release only when, on all three OSes:

- [ ] A fresh user installs from the CI-built installer, opens the bundled sample station, and reaches a simulated program run in under 30 minutes without reading documentation.
- [ ] Every feature in the milestones has at least one green E2E scenario; the full suite passes on all three OSes (see [testing.md](testing.md)).
- [ ] No known crash-level bugs; all error paths produce actionable messages.
- [ ] CHANGELOG, version tag, installers, and user guide are current.

Progress toward this list is tracked in [roadmap.md](roadmap.md); the working definition of feature-complete is there, not in any single milestone.
