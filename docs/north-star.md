# North-Star Demos — "PickAndPlace-01" and "PlasmaCut-01"

**Read when:** any M4–M7 session; any session touching the virtual controller, visual programming, RWS comms, backups, or exact-CAD import.
**Related:** [testing.md](testing.md) · [milestones/m4-virtual-controller.md](milestones/m4-virtual-controller.md) · [milestones/m5-visual-programming.md](milestones/m5-visual-programming.md) · [milestones/m6-controller-comms.md](milestones/m6-controller-comms.md) · [milestones/m7-backups.md](milestones/m7-backups.md)

Two concrete scenarios that M4 through M7 must all keep passing; the project's acceptance spine. Each becomes a permanent E2E scenario (see [testing.md](testing.md)).

## Scenario 1 — "PickAndPlace-01"

### Station

- ABB IRB 1200; table with a fixture; two work objects.
- A gripper tool with a correct `tooldata` (terms: [glossary.md](glossary.md)).
- A simulated photo-eye sensor signal wired to a digital input.

### Program (written in RAPID; from M5 on, also buildable visually)

- A four-target pick-and-place path with tool approach/exit points.
- A `WaitDI` handshake on the sensor before close-gripper.
- A `TRAP` that logs an interrupt when the sensor fires unexpectedly.
- An `ERROR` handler using `RETRY`.

### Assertions (must hold in every run, headless and UI)

- Final joint state.
- Complete I/O trace (gripper and sensor events in order).
- Cycle time within tolerance.
- Execution log complete and deterministic.
- Identical results headless and via UI.
- After M6: the same flow against the mock RWS server.
- After M7: the same flow after a backup/restore cycle.

## Scenario 2 — "PlasmaCut-01"

Approved by the user on 2026-12-04 (decisions.md, "User decisions — 2026-12-04"). It follows the user's kind of application: plasma cutting of holes in plates, programmed from exact CAD features on an IRC5 cell. Every name, signal and dimension here is invented for this project. None comes from the user's cell sample, which stays private.

### Station

- An ABB IRB 4600-40/2.55 on an IRC5 controller, with the target RobotWare 6.10 (ADR-009).
- A cutting table, with a work object `wobjTable` at one corner.
- A plasma torch tool `tTorch` with a correct `tooldata`.
- A plate part imported from exact CAD as a **STEP** file (ADR-010, accepted 2026-12-04): 300 × 200 × 10 mm with four Ø30 mm through-holes.
- Two simulated signals: the digital output `doTorchOn` starts the torch, and the digital input `diArcOk` confirms the arc.

### Program (written in RAPID; from M5 on, the pierce targets are created by snapping to the CAD hole centres)

For each hole:
1. Approach above the pierce point at the hole centre.
2. Pierce: set `doTorchOn`, then `WaitDI diArcOk, 1 \MaxTime:=…`. Its `ERROR` handler turns the torch off and uses `RETRY` once before raising the error.
3. Lead in to the hole's edge, then cut the full circle with two `MoveC`.
4. Torch off, then retract.

The program must check clean for its target (`rapid_check --robotware 6.10.01`).

### Assertions (must hold in every run, headless and UI)

- Each pierce target equals its CAD hole centre to floating-point precision, as created by snapping (M5 on).
- Complete I/O trace, for every hole and in order: torch on, arc confirmed, torch off.
- The TCP trace of each cut lies on its CAD hole's edge within tolerance, in both centre and radius.
- Final joint state, cycle time within tolerance, and a complete, deterministic execution log.
- Identical results headless and via UI.
- After M6: the same flow against the mock RWS server.
- After M7: the same flow after a backup/restore cycle.

The plate's import format is STEP (ADR-010, accepted 2026-12-04). The test plate is synthetic; nothing in this scenario comes from the user's cell.
