# M2 — 3D Station & Display Modes

**Status:** in progress (2026-12-21) — 3D window, display modes, picking and snapping, STEP and SAT exact-CAD import, gizmos, station archive, shapes; open: the 1M-triangle performance check, display modes per object and globally with their E2E, STEP B-spline faces and assembly placements, IRB model meshes — see [../roadmap.md](../roadmap.md) · **Depends on:** M0 (ADR-001 approved) · **Blocks:** M3, M5
**Read with:** [../architecture.md](../architecture.md) · [../conventions.md](../conventions.md) · [../glossary.md](../glossary.md) · [../testing.md](../testing.md)

Goal: the 3D window the user lives in.

## Scope

- **Scene graph:** robots, tools, work objects (wobj frames with visible axes), fixtures/obstacles, paths and targets, TCP trace, floor and grid. Robot support begins with built-in descriptions of the **ABB IRB 1200 and IRB 4600 families** (kinematic structure, joint limits, geometry). If official meshes are unavailable, generate clean approximations and mark them as such.
- **Import:** glTF 2.0 (primary), STL, OBJ.
- **Exact-CAD import** (scope change approved by the user on 2026-12-04; format settled by **ADR-010, accepted**): import a CAD part's exact B-rep, keeping faces, edges and their analytic parameters, so that snapping can use features a mesh loses, such as hole centres and axes. The user programs from such features (decisions.md, "Reference log — user cell sample"). **STEP (AP203/AP214/AP242) is the primary format**, read by our own reader covering the analytic subset; a narrow SAT 7.0 reader is the fallback for the user's real parts (not needed for the demo) — **built 2026-12-05** (`station_model::sat`, E2E SC-M2-06, A36). Any reader crate still needs its own dependency approval.
- **Display Modes panel — a first-class feature, not a nice-to-have:** per-object AND global toggles for shaded / shaded+edges / wireframe / vertices (points) / bounding box, plus per-object visibility, transparency, and color. (This implements an explicit user requirement: the user chooses which display features of a 3D file are shown, such as edges, points and more.)
- **Camera:** arcball orbit/pan/zoom, fit-to-selection, view cube (front/top/right/iso), sane near/far clipping.
- **Picking & snapping:** click to select objects; click on a surface to create a target, snapping to vertex / edge midpoint / face origin / free point (user-selectable snap mode); transform gizmos with numeric readout for wobj frames and targets.
- UI text externalized (i18n-ready) from this milestone onward ([../conventions.md](../conventions.md)).

## Acceptance

- [ ] A ≥1M-triangle glTF loads in under 5 s and orbits smoothly at 60 fps (budgets in [../quality.md](../quality.md)).
- [ ] Every display mode toggles live, per object and globally.
- [ ] E2E via the M0 test hook: load a sample station, toggle each display mode, create three targets on a mesh using three different snap modes, assert their exact poses.
- [x] Binding since ADR-010's acceptance (2026-12-04): import a synthetic plate with circular through-holes from an exact-CAD **STEP** file, snap a target to each hole centre, and assert each target equals the CAD centre to floating-point precision (north-star scenario 2, "PlasmaCut-01"). — **Met locally on Windows, 2026-12-04:** E2E SC-M2-03 imports `e2e/samples/plasma-plate.step` (four Ø30 through-holes) from its file, clicks beside each hole through the real camera with the Circle-centre snap, and asserts through the hook that each target equals the CAD centre **bit-for-bit** (`assert_eq!`), tool Z into the hole. CI [UNVERIFIED] (no remote). The STEP conventions read only in summary are assumption A35 (decisions.md); a commercial exporter's file has not been tried.
