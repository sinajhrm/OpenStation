# M2 display modes, snap modes through the hook, scenarios for unmapped features - brief

**Packages:** M2-a (split below into M2-a1 .. M2-a8) - **Closes:** "Every display mode toggles live, per object and globally." and "E2E via the M0 test hook: load a sample station, toggle each display mode, create three targets on a mesh using three different snap modes, assert their exact poses." (docs/milestones/m2-3d-station.md, Acceptance 2 and 3); plus the roadmap's "Still unmapped" scenarios and "target-RobotWare field in the archive is stored but not yet editable in the UI" - **Researched:** 2026-12-23

**Reconciled with the plan 2026-12-23:** the automation-api additions are approved (D10), the engine command names this brief owns are fixed (D28: `display.*`, `snap.mode`, `target.snap`, `station.robotware`, `path.teach`, `playback.seek|play|pause|rewind`, so M2-a8 now also delivers play/pause/rewind), scenario ids SC-M2-13 .. SC-M2-19 are final (D30, C14), every new command carries its D15 kind, M2-a3 adds `AppAutomation::trial_copy()` (F4), M2-a5's headless harness is shared code for later briefs (S12), and the checks run in CI on Windows, Linux and macOS (N1, N3).

**Checked by a second pass 2026-12-23:** 10 facts confirmed, 0 corrected, 0 moved to unverified; 3 facts added (11-13). Code claims re-read; corrections are marked "(2nd pass)" below. The main changes: the M2-a1 Vertex test could not fail before the fix (replaced), `recent.open` would have bypassed the AI file-access question (fixed), the window intercepts `open` (so must `recent.open`), the mesh-import samples had colliding part names, `display.list` "@all" does not include robot links, the colour example contradicted A1.

Scenario ids owned by this brief (final, decisions of record D30 and critic item C14): **SC-M2-13 .. SC-M2-19** (the highest id in `e2e/scenarios/` today is SC-M2-12; there is no SC-M2-01). SC-M2-14 is this brief's mesh-import scenario; m2-perf holds SC-M2-20, m2-robots SC-M2-21, m2-step SC-M2-22 and SC-M2-23. Scenario file names, test names and roadmap traceability rows use these ids as written below.

## What exists

Data model (`station-model`)
- `crates/station-model/src/scene.rs:77-99` `DisplayMode { Shaded, ShadedEdges, Wireframe, Points, BoundingBox }` with `ALL`.
- `scene.rs:111-149` `DisplayProps { mode, visible, opacity (private, clamped by set_opacity), color: Rgba }`; `Rgba` is documented "Linear RGBA" (`scene.rs:101-103`).
- `scene.rs:270` `Station::global_mode: Option<DisplayMode>`; `scene.rs:550-553` `effective_mode()` = global override else own. Unit test `scene.rs:842-847`.
- Archive saves per-object `mode/visible/opacity/color` (`crates/openstation-app/src/archive.rs:136-148`) and `global_mode` (`archive.rs:407-418`, read `653-655`); round-trip test `archive.rs:1491-1501`. (2nd pass) The archive's mode words are `shaded`, `shaded_edges`, `wireframe`, `points`, `bounding_box` (`archive.rs:1269-1288`, private `mode_name`/`mode_from_name`); `--demo-mode` uses a different set (`shaded, shaded-edges, wireframe, points, bbox`, `main.rs:206-216`).
- (2nd pass) Global mode across loads: an opened `.ostation` takes the file's `global_mode` (`archive.rs:653`); File ▸ New station (`ui/work.rs:323`), opening a backup (`ui/cell.rs:1018-1020`) and the unsaved-work guard's replacement (`ui/guard.rs:209`) carry the current one over. `ui/work.rs:80` is only the `--demo-work` dev scene.

Rendering
- The per-frame draw list is built inline in the UI: `crates/openstation-app/src/ui.rs:1942-2049` (skips invisible objects, BoundingBox becomes `geometry::push_aabb` lines, otherwise one `DrawItem { mode, color(with opacity), edges: Option<EdgeStyle> }`; edges drawn for ShadedEdges/Wireframe, or selected/hovered outlines).
- `crates/openstation-app/src/render/mod.rs:572-639` decides passes from `item.mode`: opaque fill and transparent fill only for Shaded/ShadedEdges, points only for Points, edges when `item.edges` is Some. The draw list is rebuilt every frame from `AppState`, so a state change shows on the next frame.
- With no GPU (`renderer_ok == false`) `viewport()` returns before `build_frame` (`ui.rs:1717-1726`) but after picking, hover, menus and the demo marks (`MARK_SUBJECT` `ui.rs:1647`, `MARK_OTHER` `ui.rs:1672`). (2nd pass) `build_frame(&mut self, viewport_px) -> SceneFrame` (`ui.rs:1886`) is CPU-only (it returns draw data; uploads happen in the paint callback), so a test that owns an `OpenStationApp` can call it without a GPU.
- (2nd pass) Transparency threshold: `DrawItem::is_transparent` is `color[3] < 0.999` (`render/mod.rs:101-103`). BoundingBox lines take the object's colour as `(c * 255) as u8` (`ui.rs:1964-1969`), i.e. the stored linear value is used as if it were sRGB there; leave that as it is (not in scope), but the plan function must not change it silently.

UI entry points (all write fields directly; none goes through the engine; none is undoable)
- Global: ribbon View tab offers only "As set" / "Shaded + edges" / "Wireframe" (`ui/ribbon.rs:1466-1477`, applied at `ribbon.rs:1623`). **Global Shaded, Vertices and Bounding box are not reachable from the UI**; only the dev flag `--demo-mode` (`main.rs:204-213`) sets them. `Text::PanelDisplayModes` ("Display modes", `i18n.rs:135`) is no longer used by any panel (2nd pass: it is still listed in the i18n test at `i18n.rs:3089`, so a grep finds that use).
- Per object: Properties ▸ Display (combo, Visible, Opacity slider, Color button) for the one focused object (`ui/browser.rs:525-556`); bulk mode buttons for a multi-selection (`ui/selectview.rs:604-623`); right-click ▸ Display radio list that changes **only the focused object**, not the selection (`ui/context.rs:191-197`, `396-402`), Hide / Show only / Show everything (`context.rs:198-205`, `368-380`, `403-421`). (2nd pass) Right-click Hide and Show only also act on the focused object only (`context.rs:403-417`, `if let Focus::Object(id) = self.focus`), so they break the every-selected-item rule too.
- `AppState::hide_object / show_only (single id) / show_all` (`state.rs:564-610`), not journaled.

Engine commands that exist: `object.hide objects=` (`api/commands.rs:689-695`, `edits: false` today, handler `2978-2985`), `object.show` (shows everything, `697-702`, `2987-2990`). **There is no engine command for display mode, global mode, opacity, colour, show-only, snap mode, or placing a target by snap.** `view.lines` exists for line pens only.
- `Spec { name, summary, params, edits, run }` (`api.rs:421-431`); the parameter kinds are already an enum named `Kind` (`Kind::Objects`, `Kind::Text`, ...), so the command classification D15 adds to `Spec` is a different type from the parameter `Kind`.
- (2nd pass) Object lists: `refs::objects` (`api/refs.rs:375-412`) resolves `@sel` (selection + focused), `@all` = **movable kinds only** (`align::movable_kind`: parts, fixtures, obstacles, work objects; **not** the robot, its links or tool), and names/wildcards matched against **every** object (robot links included).
- (2nd pass) The window runs engine calls through `OpenStationApp::run_call` (`ui/console.rs:94-122`), which **intercepts `open`** and sends it to the window's own `open_any` (background open, recent list, view reset) instead of `api::run`; `simulate` for main is intercepted the same way.
- Window-only engine commands refuse when `ctx.settings` is `None` (pattern: `api/aicmds.rs:64-73`; `api/assistcmds.rs:638-642` `window_only`).
- (2nd pass) AI tool layer: every non-hidden engine command becomes an MCP tool named with `.`/`-` replaced by `_` (`agent.rs:60-62`). Which commands always ask the user is a **hard-coded list** `agent::always_asks` (`agent.rs:73-85`: open, save, import, station.new, export.*, measure.export), and `destructive` (`agent.rs:87-91`) is name-based. A new command that opens or writes files is not asked about unless it is added there.
- Trial copies: the AI preview builds its copy with `AppAutomation::new(app.state.scratch())` (`agent.rs:620`, test `agent/changes.rs:322`); `AppAutomation` derives `Default` and is built field by field in `AppAutomation::new` (`hook.rs:29-57`: `state`, `last_sim`, `clip`, `templates`, `previews`). `ui/cell.rs:2426-2428` destructures it with `..`, so added fields do not break it.
- (2nd pass) Keyboard command ids `path.teach_l` / `path.teach_j` exist for the Teach shortcuts (`ui/keys.rs:174-175`); likewise `sim.play` / `sim.rewind` for Play/Pause and Rewind (`ui/keys.rs:185-186`, handled in `ui/shell.rs:357-374`). The Command line runs such window commands when no engine command has the name (`ui/console.rs:204-211`). They are not engine commands (not in `api::specs()`, not MCP tools, not headless).
- The gizmo "snap steps" toggle (`Command::ToggleSnap`, id `tool.snap`, `OpenStationApp::snap_on`, `ui.rs:241`, `ui/handles.rs:162`) is step snapping for Move/Rotate drags, not the point snap mode below.

Snapping
- `crates/viewport/src/snap.rs` implements Vertex / EdgeMidpoint / FaceOrigin / Free / CircleCentre with a deterministic approach orientation (Z into the surface, X = world X projected; `snap.rs:246-258`, documented as an OpenStation UI convention). Vertex and EdgeMidpoint use the **planar face outline only when a `FaceIndex` is passed**; without it they degrade to the hit triangle, internal diagonal included (`snap.rs:24-28`, `141-147`; tests `511-529`).
- **Bug found:** `AppState::snap_hit` builds and passes the `FaceIndex` only for FaceOrigin (`state.rs:673-687`). So in the app, Vertex and EdgeMidpoint snap to the hit triangle and EdgeMidpoint can take a triangulation diagonal's midpoint, while the snap preview draws the face outline (`ui/snapview.rs:127-133`, `state.rs:691-703`). (2nd pass) Other callers of `snap_hit` get the fix too: Align point picks (`ui/align.rs:795`), Measure (`ui/measurewin.rs:336`), place point to point (`ui/shapes.rs:591`), the backup Place tool (`cellpaths.rs:280`). (2nd pass) On a **two-triangle rectangle** the Vertex result is the same with or without the fix (every point of either triangle is nearest to a corner of that triangle; the only equidistant point is the diagonal's midpoint), so only EdgeMidpoint exposes the bug on the demo plate; a failing Vertex test needs a face with an interior vertex (see M2-a1). progress.md (session 2026-12-04) records the design intent "on the planar face outline, so CAD triangulation diagonals never attract snaps".
- `AppState::click_place_target(pixel, size)` (`state.rs:651-669`): pixel → camera ray → `pick` → `snap_hit` → world-frame target named by `new_target_name`, one undo step. Backup equivalent `AppState::backup_place_click` (`cellpaths.rs:269-294`).
- Snap mode is `AppState::snap_mode` (`state.rs:89`), set by the ribbon (`ribbon.rs:752-772`, `1622`), the Geometry panel (`ui/shapes.rs:497-501`) and the snap bar (`ui/snapview.rs:285-317`).

Test hook
- `crates/automation-api/src/lib.rs:79-123`: `StationOp { SetEntityPose, SetJointValues, SetSignal, Select }`, `Probe { EntityPose, JointState, Signal, ExecutionLog, EntityList }`, all `#[non_exhaustive]`. The crate rule (lib.rs:13-15): "Nothing in this crate may depend on a window, a GPU, or any rendering type. Assertions are over *domain* state".
- Implementation `crates/openstation-app/src/hook.rs:227-533`. No display, snap or placement ops. (2nd pass) `perform` already ends in `_ => Err(unsupported(..))` (`hook.rs:351`) and the crate's `FakeApp` test uses `if let` / `_ =>` (`automation-api/src/lib.rs:296-327`), so new `#[non_exhaustive]` variants compile everywhere without touching FakeApp; an op not wired in `hook.rs` silently answers Unsupported, so each new variant needs its own hook test.
- E2E suite `crates/openstation-app/tests/e2e_scenarios.rs`; SC-M2-03 (`:74-132`) calls `app.state.click_place_target` directly and uses the hook only for the pose probe. Engine-driven tests use `api::run(&mut Ctx { app, settings: None }, &Call::parse(line))` (`tests/api_engine.rs:21-28`).

Target RobotWare
- Stored as `Program::robotware: String` (`program.rs:398-399`, default "6.10.01" `:416-418`), saved/loaded `archive.rs:415-416`, `870-871`.
- Editable only in File ▸ New station (`ui/work.rs:266-269`, validated by `rapid_core::target::Target::parse` in `modeling.rs:193-201`). The Controller tab's Virtual controller card shows it read-only (`ui/controller.rs:234-261`). `station.new` has no `robotware=` parameter (`api/commands.rs:107-116`).
- `rapid_core::target::Target::notes()` (`crates/rapid-core/src/target.rs:369-412`) returns the per-target verification lines ADR-009 asks to show.

Other unmapped features
- Open recent: `crates/openstation-app/src/recent.rs` (unit-tested; `RecentFiles` derives `Default`, has `in_memory()`, `load(PathBuf)`, `paths()`, `add`, `remove`, `clear`, each writer returning `Result<(), String>`), owned by the window (`OpenStationApp::recent`, `ui.rs:274`, loaded only when `SmokeMode::Off`, `ui.rs:515-518`; used in `ui/shell.rs:859-862`, `1155-1179`). Not an engine command; the engine's `open`/`save` handlers do not add to it (the window's `open_any` does).
- Hover highlight: `OpenStationApp::update_hover` (`ui/context.rs:71-115`), tint in `ui.rs:1981-1990`. (2nd pass) The `--demo-menu hover` script hovers `MARK_OTHER`, the projected bounds centre of the **first** visible Part/Fixture that is not focused (`ui.rs:1651-1675`); in the demo that is the Table, but the object actually under that pixel may be the Plate lying on it; nothing verified which.
- Paths & targets tree menus: `ui/objmenu.rs` (`MenuAct`, `path_menu` etc.); most entries already produce engine `Call`s (`objmenu.rs:166-200`), others open windows.
- Teach: `AppState::teach_target` (`paths.rs:508-550`, station) and `AppState::backup_teach` (called `ui/cell/path.rs:723-725`), reached by `Command::TeachL/TeachJ` (`ui/work.rs:1832-1842`, `ui/cell/path.rs:897-908`). **No `path.teach` engine command.**
- (2nd pass) The demo program has **one** path, `Path_10`, with three moves (`state.rs:316-337`); "earlier/later in main" needs a second path first.
- Viewport playback: `play_t` (`ui.rs:210`), `playing` (`ui.rs:212`) and `play_rate` (`ui.rs:223`) live in `OpenStationApp`; they are reset when a run finishes (`ui.rs:919-921`), set by the Run panel's Play button and slider (`ui.rs:1170-1209`), by Play/Pause and Rewind (`ui/shell.rs:357-374`) and by the `--demo` playback fraction (`ui.rs:686-688`); `tick_playback` advances `play_t` by `stable_dt * play_rate` each frame (`ui.rs:1503-1520`); `apply_playback` (`ui.rs:1488-1501`) sets the robot to `program::joints_at(&sim.report.trajectory, t)` (`program.rs:1244-1269`); the tool trace reads `play_t` (`ui.rs:2104-2106`). No engine command.
- Scripted pointer `--demo-menu` (`ui/context.rs:463-812`) drives real egui events for screenshots only.

## What is missing

Acceptance 2 ("Every display mode toggles live, per object and globally")
- Global Shaded, Vertices and Bounding box cannot be chosen in the UI.
- Right-click ▸ Display, Hide and Show only act on the focused object only (house rule: every selected item).
- No engine command for any display property; UI writes fields directly (house rule: UI runs through the engine).
- Display changes are not undoable and do not mark the station unsaved, although they are saved in the `.ostation`.
- No test asserts "live": that a mode change reaches the draw list.

Acceptance 3 (hook E2E with three snaps)
- No hook op to set a display mode, global mode, snap mode, or place a target; no probe for display state.
- `snap_hit` does not use the face outline for Vertex/EdgeMidpoint (bug above); an exact-pose test of EdgeMidpoint on the demo plate would expose it.
- No engine command `snap.mode` or `target.snap`.

Unmapped scenarios (roadmap "Still unmapped")
- Mesh import (glTF, STL, OBJ): no E2E; no committed mesh samples (`e2e/samples` holds only plasma-plate.step/.sat).
- Hide / Show only / Show everything, right-click menu, hover highlight: unit tests and screenshots only. `show_only` takes one object.
- Open recent: unit tests only; not an engine feature.
- Paths & targets tree right-click actions and Teach: unit tests only; no `path.teach`.
- Viewport playback: asserted only indirectly by SC-M5-01's final joints; no engine command for seek, play, pause or rewind.

This brief covers only M2's "Still unmapped" list. The audit of every built feature against the roadmap's scenario table is REL-a8 (release brief, decision U9); REL-a8 reads the SC-M2-13 .. SC-M2-19 rows written here.

Target RobotWare
- No way to change it after New station; no engine command; the verification notes are not shown.

## Facts

1. egui's `color_edit_button_rgb` edits linear RGB, so the Properties colour button stores linear values in `DisplayProps::color`. - egui 0.38.0 source in the local cargo registry, `egui-0.38.0/src/ui.rs:2312-2316` (the version pinned by `crates/openstation-app/Cargo.toml:30`, eframe 0.38) - "Shows a button with the given color. If the user clicks the button, a full color picker is shown. The given color is in linear RGB space."
2. eframe 0.38 can build an app without a window for tests. - `eframe-0.38.0/src/epi.rs:128-150` - "/// Create a new empty [CreationContext] for testing [App]s in kittest. #[doc(hidden)] pub fn _new_kittest(egui_ctx: egui::Context) -> Self" (sets `wgpu_render_state: None`, `window: None`); `epi.rs:814-816` - "/// Create a new empty [Frame] for testing [App]s in kittest. #[doc(hidden)] pub fn _new_kittest() -> Self". Both are `#[doc(hidden)]`, i.e. not a stable API.
3. egui runs one frame headless with a root `Ui`. - `egui-0.38.0/src/context.rs:978` - "pub fn run_ui(&self, new_input: RawInput, mut run_ui: impl FnMut(&mut Ui)) -> FullOutput". The repository already calls it in a test (`crates/openstation-app/src/i18n.rs:3007-3009`).
4. glTF axes and units (for the mesh-import scenario's expected numbers). - https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html, section 3.4 "Coordinate System and Units" - "glTF uses a right-handed coordinate system. glTF defines +Y as up, +Z as forward, and -X as right; the front of a glTF asset faces +Z." and "The units for all linear distances are meters." The importer applies this (`crates/station-model/src/import.rs:8-11`, test `:487-522`: glTF +Y 1 m becomes station +Z 1000 mm; glTF -Z becomes station +Y).
5. Embedded buffers may be data URIs. - same spec, section 2.4 - "MAY also be embedded directly in JSON using Data URI." (the importer test uses `data:application/octet-stream;base64,` at `import.rs:501`).
6. The hook vocabulary is meant to grow with M2 and its changes are logged. - `docs/decisions.md:60` (ADR-002) - "v0 surface is deliberately small and `#[non_exhaustive]`; it is locked when its first real consumer lands (M2), and surface changes until then go through this log." and `crates/automation-api/src/lib.rs:22-25` - "each milestone extends it with the operations its E2E scenarios need (M2: station/3D ops; ...)".
7. ADR-009 requires the target RobotWare to be changeable later and shown with its verification status. - `docs/decisions.md` ADR-009, "User experience" - "It is shown with its verification status, for example "RobotWare 6.16 — instructions unverified: manual 3HAC050917-001 not on file"." and "It can be changed later, which re-checks everything."; rollout step 2: "With M2's station archive and UI: the target field and selector."
8. `Target::parse` accepts RobotWare 5..8 major lines and `Target::notes()` gives the display lines. - `crates/rapid-core/src/target.rs:212-219` (`RobotWareLine::of`: majors 5, 6, 7, 8) and `:369-412` ("What can be verified for this target, one line per area, for display next to the target (ADR-009, user experience).").
9. `Mesh::cuboid` splits the +z face as triangles [4,5,7] and [4,7,6] with corner i = (x: i&1, y: i&2, z: i&4). - `crates/station-model/src/mesh.rs:131-141` and `:505-518`. For the demo plate (`state.rs:262-265`: cuboid (0,0,0)-(300,200,10) at world (1450,-100,720)) the top face's internal diagonal runs from local (0,0) to (300,200).
10. `pick` ignores invisible objects. - `crates/viewport/src/pick.rs:125` - "for obj in station.objects().iter().filter(|o| o.display.visible)".
11. (2nd pass) In a bare `egui::Context` (no eframe integration) `show_viewport_immediate`/`show_viewport_deferred` draw the child viewport as an `egui::Window` inside the parent, so the undocked sections do not need a native window under the headless harness. - `egui-0.38.0/src/context.rs:825` (`embed_viewports: true,` in the default context) and `:4566-4569` - "If `true`, [`Self::show_viewport_deferred`] and [`Self::show_viewport_immediate`] will embed the new viewports inside the existing one, instead of spawning a new native window. `eframe` sets this to `false` on supported platforms, but the default value is `true`."
12. (2nd pass) eframe 0.38's `App` trait has `fn ui(&mut self, ui: &mut egui::Ui, frame: &mut Frame);` and `fn raw_input_hook(&mut self, _ctx: &egui::Context, _raw_input: &mut egui::RawInput) {}` - `eframe-0.38.0/src/epi.rs:197` and `:294`; OpenStation implements both (`ui.rs:2548`, `ui.rs:2557`). The harness calls `raw_input_hook` itself before `ctx.run_ui`, as eframe would.
13. (2nd pass) Which AI tool calls always ask is decided by a fixed list of command names. - `crates/openstation-app/src/agent.rs:70-85` - "Commands that read or write files or replace the station: the user is asked in every mode, and they are not tried on a copy." followed by `matches!(command, "open" | "save" | "import" | "station.new" | "export.backup" | "export.program" | "export.geometry" | "measure.export")`.

(2nd pass) Facts 1-5 re-opened this session: Fact 1 `egui-0.38.0/src/ui.rs:2312-2316`, Facts 2 `eframe-0.38.0/src/epi.rs:128-150, 813-838` (also not feature-gated except the `wgpu_render_state` field), Fact 3 `context.rs:978`, Facts 4-5 in the downloaded spec page (section 3.4 holds both sentences of Fact 4, the units sentence a few lines below the figure; section 2.4's full sentence is "Binary and image resources MAY also be embedded directly in JSON using Data URI or stored side-by-side with JSON in GLB container."). All support their claims.

No RAPID, RWS or robot-model fact is needed by this package.

## Assumptions / unverified

- A1 (OpenStation choice, log in decisions.md): `color=rrggbb` in commands is sRGB and is turned into the stored linear value with the same 2.2-power approximation the UI already uses for pen colours (`ui.rs:2487-2490`, `linear()`); read-back uses the inverse and rounds. Not a standard sRGB transfer curve; good enough for display. Verify: unit test round-trips every 0..255 channel value.
- A2: the headless window harness (Fact 2) works with this app: `OpenStationApp::new` with `CreationContext::_new_kittest` and frames driven by `ctx.run_ui`. Not run (this task allows no builds). Risks: `_new_kittest` is `#[doc(hidden)]`; panels that call `show_viewport_immediate` (undocked sections only); anything that assumes a window. Verify in M2-a5 step 1 (spike) before writing scenarios on it; fall back as described there.
- A3: the FaceOrigin centroid of the plate's top face is (150, 100) in local coordinates analytically, but the code divides by 3 in f64 (`snap.rs:273-292`), so bit-exactness is not guaranteed; the test asserts it within 1e-9 mm. Vertex and EdgeMidpoint results are exact in binary (corners and half of 300) and are asserted with `assert_eq!` (2nd pass: this holds because the plate's world rotation is the identity quaternion, which glam applies exactly, and the archive writes/reads the quaternion components as JSON numbers, `archive.rs:986-1000`; if the load path normalises, identity stays exact). A **Free** snap's point is a ray/triangle intersection and is not guaranteed bit-exact either: assert Free results within 1e-9 mm, never with `assert_eq!`. Because the suite runs in CI on three systems (x86-64 Linux and Windows, arm64 macOS), the bit-exact claims are checked there too; they rely only on exact binary arithmetic (identity rotation, halves of integers), not on a platform's rounding.
- A6 (2nd pass): which object the `--demo-menu hover` pixel lands on in the demo station (Table or the Plate on top of it) was not determined. The harness test asserts that the hovered name equals the name of `state.hit_at(<MARK_OTHER pixel>, size)`'s object and that it is a Part or Fixture, not a hard-coded "Table".
- A4: robot links do not block a vertical ray onto the demo plate once axis 1 is at -90 deg (SC-M2-03 relies on the same jog, `e2e_scenarios.rs:95`). The test asserts the hit object is the plate (via the placed target's z = 730) so a block would fail loudly, not silently. When m2-robots moves the link shells into `station_model::robots` (D4, M2-d2/M2-d3) the shells may change shape; this assertion catches a block then too.
- A5: whether display changes should be undoable is a product choice (Question 1). The brief assumes yes for per-object display, no for the global mode.

## Approach

### 1. Snap fix (M2-a1)
`AppState::snap_hit` passes the cached `FaceIndex` for `Vertex | EdgeMidpoint | FaceOrigin` (one `matches!`), so click, preview outline and E2E agree with `viewport::snap`'s documented design. CircleCentre and Free stay without it. m2-perf's M2-b3 later rebuilds `FaceIndex` as a compact adjacency table and moves picking onto the one BVH cached on `Mesh` (D5, M2-b2); both must keep this package's snap tests and SC-M2-13 unchanged (same first-strict-minimum hit, same outline).

### 2. One render plan for UI, renderer and tests (M2-a2)
New module `crates/openstation-app/src/render/plan.rs` (no wgpu types; `render` is already `pub`):

```rust
/// Which passes draw an item of this effective mode (render/mod.rs uses it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Passes { pub fill: bool, pub points: bool }
pub fn passes(mode: DisplayMode) -> Passes; // fill: Shaded|ShadedEdges; points: Points

/// How one station object is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ObjectDraw {
    Hidden,
    NoGeometry,
    BoundingBox { selected: bool },
    Mesh { mode: DisplayMode, fill: bool, points: bool, edges: bool, opacity: f32 },
}
pub fn object_draw(station: &Station, id: ObjectId, selected: bool, hovered: bool, outlined: bool) -> ObjectDraw;
/// sRGB hex <-> stored linear colour (A1), shared by commands and UI.
pub fn linear_from_srgb(c: [u8; 3]) -> [f32; 3];
pub fn srgb_from_linear(c: [f32; 3]) -> [u8; 3];
```
`ui.rs:1942-2049` calls `object_draw` and builds `DrawItem`/aabb lines from it; `render/mod.rs:579-639` uses `passes(item.mode)` instead of its three `matches!`. `edges` = the existing rule (selected or hovered outline unless Points; else ShadedEdges/Wireframe). Transparency uses the renderer's own threshold (`opacity < 0.999`, `render/mod.rs:102`): expose it as `pub const TRANSPARENT_BELOW: f32 = 0.999` in `plan.rs` and use it in `DrawItem::is_transparent`. This makes "toggles live" testable without a GPU: the draw decision is one function, called every frame from current state. (2nd pass) That alone does not prove the window uses it; when the M2-a5 harness works, add `Headless::frame_modes(&mut self) -> Vec<(u32 /*mesh*/, DisplayMode)>` plus the aabb line count, implemented by calling the CPU-only `build_frame` (`ui.rs:1886`) through a `#[doc(hidden)] pub fn testkit_build_frame(&mut self, px: DVec2) -> render::SceneFrame` accessor, and the test `display_mode_change_reaches_the_frame` (M2-a5) asserts a `display.set` shows up in the very next frame's items.

### 3. Display through the engine, undoable (M2-a2)
- `journal::Step::ObjectDisplay { id: ObjectId, display: DisplayProps }` (apply swaps and returns the inverse). Global mode is a view setting: not journaled (it is carried across New station and backup opens today, `ui/work.rs:323`, `ui/cell.rs:1018`; an opened `.ostation` takes its own; a global change therefore does not mark the station unsaved, accepted), still saved in the archive.
- `AppState::set_display(ids: &[ObjectId], change: DisplayEdit, merge: Option<u64>) -> Result<usize, String>` where `pub enum DisplayEdit { Mode(DisplayMode), Visible(bool), Opacity(f32), Color(Rgba) }` (in a new `crates/openstation-app/src/display.rs`; 2nd pass: named `DisplayEdit`, not `DisplayChange`, because `hook.rs` imports `automation_api::DisplayChange` and the two would clash); records one `Step::Batch` of `ObjectDisplay` steps, label from i18n, `merge` used by the opacity slider while dragging (seal on release as number fields do). Unchanged objects are skipped; zero changed = no journal entry. `hide_object`, `show_only`, `show_all` become wrappers over it (`show_only` takes `&[ObjectId]`; robot, links, tool and work objects stay visible as today).
- No `.ostation` format change: the per-object display fields and `global_mode` are already saved, so this brief takes no format version (decision D19 does not apply to any package here).
- Engine commands (in `api/commands.rs`, group "Parts"; handlers in a new `api/displaycmds.rs`). Names fixed by decision D28 (this brief owns `display.set|global|list|show-only`); M8-ev2 rewires its rows to them and adds no second name (critic C17: its `view.display` and `object.show only=` rows are replaced by these). The "kind" column is the classification decision D15 adds to `Spec` (Read, Edit, Setting, File, Controller); if that field does not exist yet when the package lands, set `edits` as listed and leave the kind to the package that introduces D15, which classifies these commands as listed.

| command | params | edits | kind (D15) | effect |
|---|---|---|---|---|
| `display.set` | `objects` (Objects, default `@sel`; nothing selected = refused naming `objects=`), `mode` Choice[shaded, shaded_edges, wireframe, points, bounding_box], `visible` Bool, `opacity` Number 0..1, `color` Text rrggbb | true | Edit | every listed object, one undo step; refuses when none of mode/visible/opacity/color is given; opacity outside 0..1 refused (not clamped silently) |
| `display.global` | `mode` (req) Choice[own, shaded, shaded_edges, wireframe, points, bounding_box] | false | Setting | sets/clears `Station::global_mode` |
| `display.list` | `objects` (optional; absent = **every** station object, robot and links included, enumerated by the handler itself because `refs::objects`' `@all` leaves the robot out) | false | Read | a first row with the global mode, then rows like `Plate: points (own shaded), shown, opacity 1.00, #dcc294` (the hex is `srgb_from_linear` of the stored colour per A1; the demo Plate's stored linear [0.72, 0.55, 0.30] comes out near #dcc294 by hand arithmetic, **not** #b88c4d, which would be the linear values written as bytes; tests compute the expected hex with `srgb_from_linear`, never hard-code it) |
| `display.show-only` | `objects` (req) | true | Edit | show these + robot/tool/work objects, hide other parts |
| `object.show` | add optional `objects` | true | Edit | no objects: everything (as today); with objects: only those |
| `object.hide` | unchanged signature | true (was false; now journaled) | Edit | |

  "own" is the engine word for the UI's "As set". (2nd pass) Mode words are the archive's (`archive.rs:1269-1288`): make `mode_name`/`mode_from_name` `pub(crate)` and use them for the Choice, `display.list` output and parsing, so the file format and the engine speak one vocabulary (the dev flag `--demo-mode` keeps its own words). All UI paths call `self.run_call(Call::new("display.set")...)` the way objmenu does (`MenuAct::Call`): Properties ▸ Display (applies to the focused object, or to every selected object when the focus is in the selection), right-click ▸ Display, **Hide and Show only** (every selected object; `objects=@sel` after the right-click has selected what is under the pointer), the bulk section, the ribbon.
- Ribbon View tab: replace the three-button column (`ribbon.rs:1466-1477`) with a "Display" control listing all six (As set, Shaded, Shaded + edges, Wireframe, Vertices, Bounding box), labels from existing `Text::Mode*` and `W::BtnDisplayAsSet`; it calls `display.global`. Use an egui ComboBox or a menu button (no new glyphs). (2nd pass) Also add the same six as a radio list under the menu bar's View menu (title `Text::PanelDisplayModes`, "Display modes"), so the milestone's "Display Modes panel" wording (m2-3d-station.md scope) has a named home and the text is used again; keep `PanelDisplayModes` (its only other use is the i18n test list, `i18n.rs:3089`). See Question 3.

### 4. Hook vocabulary for M2 (M2-a3) - additive, approved (D10), logged in decisions.md as an ADR-002 addendum
Decision D10 approves these additive `automation-api` variants (display, snap, place-on-ray ops and probes). In `crates/automation-api/src/lib.rs` (no dependency added; plain data):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)] #[non_exhaustive]
pub enum DisplayStyle { Shaded, ShadedEdges, Wireframe, Points, BoundingBox }
#[derive(Debug, Clone, Copy, PartialEq)] #[non_exhaustive]
pub enum DisplayChange { Mode(DisplayStyle), Visible(bool), Opacity(f64), ColorRgbLinear([f64; 3]) }
#[derive(Debug, Clone, Copy, PartialEq, Eq)] #[non_exhaustive]
pub enum SnapStyle { Vertex, EdgeMidpoint, FaceOrigin, CircleCentre, Free }
/// What the renderer will draw for an object (domain data, not pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawnAs { pub hidden: bool, pub fill: bool, pub edges: bool, pub points: bool, pub bounding_box: bool, pub transparent: bool }
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayReport { pub own_mode: DisplayStyle, pub effective_mode: DisplayStyle, pub visible: bool, pub opacity: f64, pub color_rgb_linear: [f64; 3], pub drawn: DrawnAs }

// StationOp additions
SetDisplay { id: EntityId, change: DisplayChange },
SetGlobalDisplay { mode: Option<DisplayStyle> },
SetSnapMode { mode: SnapStyle },
/// Cast a world ray (mm, direction need not be unit) and place a target where the
/// current snap mode puts it, as a click with the Place tool does.
PlaceTargetOnRay { name: Option<String>, origin_mm: [f64; 3], direction: [f64; 3] },
// Probe additions
Display(EntityId),   // -> ProbeValue::Display(DisplayReport)
GlobalDisplay,       // -> ProbeValue::GlobalDisplay(Option<DisplayStyle>)
```
Hook implementation (`hook.rs`): `SetDisplay` and `SetGlobalDisplay` call the same `AppState::set_display` / global setter as `display.set` / `display.global`; `SetSnapMode` sets `state.snap_mode`; `PlaceTargetOnRay` calls new `AppState::place_target_on_ray(ray: Ray, name: Option<&str>) -> Result<PlacedTarget, String>` (zero-length or non-finite direction refused; nothing hit refused with `W::NoSurfaceHere`; a name checked with `crate::rename::name_problem(name, "", Rules { rapid: true, path: false }, |n| self.name_in_use(n))` (`rename.rs:89-97`, `331`; `name_in_use` as used at `paths.rs:57`) and refused with its sentence; the hook maps every `Err` to an actionable `InvalidState`). `click_place_target` becomes `camera.ray_through(pixel, size)` + `place_target_on_ray(ray, None).ok()` (its `Option<PlacedTarget>` signature stays, SC-M2-03 calls it), so the click and the op share everything after the ray. With a backup open, `PlaceTargetOnRay` answers `InvalidState("... use target.snap path=...")` (backup placement needs a routine; covered by the engine command). `Probe::Display` resolves objects only (targets have no display) and fills `drawn` from `render::plan::object_draw(station, id, selected, false, outlined)`.

`AppAutomation::trial_copy(&self) -> AppAutomation` (critic F4: `hook.rs` is edited by many later packages; M2-a3 is the first of them in the waves, so it adds the constructor now): a fresh `AppAutomation` over `self.state.scratch()` with `templates` and `clip` cloned and every other field at its default (no previews; the recent list added by M2-a5 in memory; playback added by M2-a8 stopped). `agent.rs:620` and `agent/changes.rs:322` call it instead of `AppAutomation::new(app.state.scratch())`, so a field added later (recent list, playback, collision state, extension host) gets one decision in one place, and later copies (M8-4b1 runs on a copy, M8-5b1 helpers) reuse it.

Engine commands for the same feature (M2-a3; names owned per D28, M8-ev2's `settings.snap` row is replaced by `snap.mode`):
- `snap.mode mode=` Choice[vertex, edge, face, circle, free] (req), edits false, kind Setting. It sets the point snap mode only; the gizmo's snap-steps toggle (`tool.snap`) is a different feature and not part of it (a row for M8-ev2 if it wants a command, as an action nobody owns).
- `target.snap at=x,y,z` (req; a world point on or near the surface) `dir=x,y,z` (default 0,0,-1, the look direction) `mode=` (optional, this call only) `name=` `wobj=` (station: express in that work object) `path=` and `before=/after=` (backup: append the placed target as a move to that routine, as the Place tool does). Ray origin = `at - unit(dir) * (scene radius * 2 + 1000 mm)`; the first visible surface along the ray is snapped (the message names the object hit). Station: one undo step via `place_target_on_ray`; backup: new `AppState::backup_place_on_ray(ray, at, style)` split out of `backup_place_click` (`cellpaths.rs:269-294`), style chosen as `path.add` chooses it. edits true, kind Edit.

### 5. Target RobotWare editable (M2-a4)
- `AppState::set_robotware(text: &str) -> Result<(), String>`: trim, `Target::parse` (error text `W::BadRobotWare`), refuse with a backup open ("the backup's index names its RobotWare"), no-op when equal, else `record_program(before, label)` (`paths.rs:46`, `Step::Program` already snapshots `Program` which holds `robotware`). After the change the existing rapid-status logic re-checks on its next build (ADR-009 "re-checks everything"); clear any cached `rapid_check` result in the UI.
- Engine `station.robotware version=` (req) edits true, kind Edit (name owned per D28); output names the version and the `Target::notes()` lines as rows. Also add optional `robotware=` to `station.new` (passes to `NewStationSpec::robotware`; `station.new` keeps its place in `agent::always_asks`).
- UI: Controller tab ▸ Virtual controller card, RobotWare row becomes a single-line text field with Apply (Enter applies) when no backup is open; below it the `Target::notes()` lines, small and weak; errors in the error colour. The value runs through `station.robotware`. With a backup: read-only as today.

### 6. Headless window harness (M2-a5) for UI-only paths - shared code (critic S12)
`SmokeMode::Headless` (new variant): settings, recent files and process templates in memory (the existing `SmokeMode::Off` checks already do this for every non-Off mode), no window close, no screenshot, no OS clipboard, no recovery. New `crates/openstation-app/src/ui/testkit.rs` (`pub`, `#[doc(hidden)]`):

```rust
pub struct Headless { ctx: egui::Context, frame: eframe::Frame, pub app: OpenStationApp, t: f64 }
impl Headless {
    pub fn new(startup: Startup) -> Self;          // CreationContext::_new_kittest, 1280x800 screen_rect
    pub fn frames(&mut self, n: usize);            // raw_input_hook + ctx.run_ui(raw, |ui| app.ui(ui, &mut frame)), t += 1/60
    pub fn run_demo(&mut self, menu: &str, max_frames: usize) -> bool; // until DemoPointer::done
    pub fn status(&self) -> &str;                  // accessor added on OpenStationApp
    pub fn hovered_name(&self) -> Option<&str>;    // accessor over app.hover
}
```
It reuses the existing `--demo-menu` scripts (`context`, `hide`, `hover`, `recent`, `pathmenu`) and marks, so the scenarios drive real egui pointer events through the real menus. Spike first; if the harness cannot run (A2), the scenarios keep their engine-level halves and the UI halves stay screenshot-verified, written down as such in each scenario file and in progress.md.

`ui::testkit::Headless` is shared code: the waves land M2-a5 early (wave 6) so later briefs (M4-e1 window-run checks, REL-a7 focus and keyboard tests, M3-b4 collision tint, M8-2a and M8-5 cards) drive the window through it before falling back to screenshots. Keep its public surface to the methods above plus small accessors added by those packages; a package that needs more adds a method here rather than a second harness.

### 7. Open recent through the engine (M2-a5)
Move `recent: RecentFiles` from `OpenStationApp` into `AppAutomation` (`pub recent`, `Default` = in memory, so tests never touch the user's file; the window loads `recent::default_store()` only when `SmokeMode::Off`, as now). `open` and `save path=` commands call `ctx.app.recent.add(path)` (a save failure of the list is appended to the message, never an error). New commands: `recent.list` (rows, newest first), `recent.open n=` (Integer, 1-based; a missing file is removed and reported), `recent.clear`. All three are kind File (D15): edits false, always asked of an AI client (below). The File ▸ Open recent menu calls them.
(2nd pass corrections)
- The window must intercept `recent.open` in `OpenStationApp::run_call` exactly as it intercepts `open` (`ui/console.rs:96-102`): resolve the n-th path from `self.automation.recent`, then call `self.open_any(path)` (background open, view reset); only the missing-file case (remove + sentence) is shared code. Headless (`--script`, `--serve`, MCP headless, tests) `recent.open` runs the engine's `open` handler.
- AI file access does **not** "always ask" by itself: add `"recent.open"` and `"recent.clear"` to `agent::always_asks` (`agent.rs:73-85`; `recent.clear` writes the user's list file) and `"recent.open"` to `destructive` (`agent.rs:87-91`, it replaces the station like `open`). `recent.list` reveals file paths to an AI client: add it to `always_asks` too (recommended; Question 4). Once D15's kind exists, File kind derives the same answer; until then these list entries are the mechanism. Test `agent::tests::recent_commands_always_ask` (an `Auto` mode call of each answers `Next::Approve(Approval { files: true, .. })`, as the existing `save` case at `agent.rs:1205-1208`).
- `open_recent`, `remember` and `note_recent` (`ui/shell.rs:1164-1186`) then use `self.automation.recent`; the window's `remember` after a successful open/save stays, and the engine's `open`/`save` handlers add the path themselves only when **not** called from the window (the window intercepts `open`; for `save` let the handler add it and drop the window's own `remember` call for saves done through the engine, so a path is added once); `AppAutomation::new` sets `recent: RecentFiles::in_memory()`, and only `OpenStationApp::new` with `SmokeMode::Off` replaces it with `RecentFiles::load(store)` (keep the `ui.rs:515-518` rule). `trial_copy` (M2-a3) keeps the in-memory default, so an AI preview never writes the user's list.

### 8. Teach and playback commands (M2-a7, M2-a8)
- `path.teach path=` (Paths, req, one path) `kind=` Choice[j, l] (default l) `name=` (optional target name; default `new_target_name`, checked like `PlaceTargetOnRay`'s name) `wobj=` (station; default `state.work_object()`, `measure.rs:1048`) `after=` (backup: insert position; default end). Station: `teach_target`; backup: `backup_teach` with the routine's move style. edits true, kind Edit. Name owned per D28; the optional `name=` covers the parameter M8-ev2's Teach row asked for, so M8-ev2 rewires Teach to this command unchanged. `Command::TeachL/TeachJ` run it. (2nd pass) Keep the keyboard ids `path.teach_l`/`path.teach_j` (`ui/keys.rs:174-175`, users may have rebound them); they now build a `path.teach` call.
- Playback of the last run (names owned per D28 and critic C18: `playback.seek|play|pause|rewind` for the viewport playback; `sim.stop run=` and `sim.expect` belong to the Simulations manager and checks, not to this brief). Move the window's three fields into `AppAutomation` as `pub playback: Playback` with `pub struct Playback { pub t: f64, pub playing: bool, pub rate: f64 }` (default 0, false, 1.0), in `hook.rs`. Every window use listed in What exists (`ui.rs:686-688`, `919-921`, `1170-1209`, `1484-1520`, `2104-2106`; `ui/shell.rs:357-374`) reads and writes `self.automation.playback` instead, otherwise the next `tick_playback` frame snaps the robot back to the old time. `AppAutomation::seek(t) -> Result<[f64; 6], String>` = clamp `t` to 0..cycle, store it in `playback.t`, `joints_at(last_sim.trajectory, t)` and `robot.set_joints`; `apply_playback` calls it. All four refuse without a run ("simulate first"), all are edits false, kind Setting (a view of the last run: they move the shown robot as the window's slider does and are not journaled).
  - `playback.seek t=` (Number, s) or `at=` (Number 0..1 of the cycle); exactly one. Pauses playback (`playing = false`).
  - `playback.play rate=` (optional Number > 0, sets `playback.rate`): starts from 0 when at the end (as `ui/shell.rs:364-366` does), sets `playing = true`. Only the window's frame clock advances playback, so headless (`ctx.settings` is `None`) the command refuses with "playback runs in the OpenStation window; use playback.seek here" (pattern `api/aicmds.rs:64-73`).
  - `playback.pause`: `playing = false`; answers the current time.
  - `playback.rewind`: `playing = false`, `seek(0)`.
  - Keep the keyboard ids `sim.play` and `sim.rewind` (`ui/keys.rs:185-186`, users may have rebound them); Play/Pause builds `playback.play` or `playback.pause` from the current state, Rewind builds `playback.rewind`; the Run panel's Play button and slider build `playback.play|pause` and `playback.seek t=`.
- Tree menus: make each menu's entry-to-action mapping a pure function so a test can check it without egui: `pub(crate) enum PathEntry { SpeedAll(String), ZoneAll(String), KindAll(&'static str), Reverse, Simulate, Rename, Delete, Up, Down, ... }` and `pub(crate) fn path_entry_act(p: &PathMenuInfo, e: PathEntry) -> MenuAct` (`PathMenuInfo` = `PathMenu` without the borrowed lists); likewise for target and move menus. `path_menu(ui, ..)` draws and calls the mapper.

### 9. Network and processes
No package here opens a socket, calls HTTP or starts a process, so none needs a netguard purpose (D6); the headless harness runs with the local API and MCP server off (settings in memory).

Alternatives rejected
- Assert display modes on rendered pixels: needs a GPU and violates the hook rule (Fact 6 context, lib.rs:13-15).
- Drive the E2E only through `AppState` like SC-M2-03: the acceptance text says "via the M0 test hook"; additive hook ops are the extension point ADR-002 planned (and D10 approved).
- A pixel-based `PlaceTargetAtPixel` op: needs camera state in the hook vocabulary; the ray op is deterministic, and the test separately checks that a pixel click through the top view gives the identical pose.
- `egui_kittest` crate: a new dev-dependency, and it pulls a renderer for snapshots; `_new_kittest` constructors in eframe itself are enough for event-driven checks.
- Journaling the global mode: it is carried across loads as a view preference today; journaling it would make "New station" carry an undo-able view change.

## Work packages

All eight packages build the app crate (`openstation-app`); M2-a3 also changes the small crate `automation-api`. Wave placement (critic section 5, spine lane A1): wave 1 M2-a1 → M2-a2; wave 3 M2-a3 → M2-a4; wave 6 M2-a5; wave 7 M2-a6 → M2-a7 → M2-a8. Shared files (critic F3-F13, F20): `state.rs` (M2-a1..a4), `journal.rs` (M2-a2), `archive.rs` (M2-a2, visibility only), `hook.rs` (M2-a3, M2-a5, M2-a8), `ui.rs` (M2-a2, M2-a5, M2-a8), `ui/ribbon.rs` (M2-a2), `ui/keys.rs` and `ui/objmenu.rs` (M2-a7, M2-a8), `ui/controller.rs` (M2-a4), `ui/work.rs` (M2-a7), `program.rs` (M2-a8 reads `joints_at` only) are structural and stay serial with the other briefs' packages on them; `api/commands.rs`, `i18n.rs`, `tests/e2e_scenarios.rs`, `tests/api_engine.rs`, `agent.rs` ask/destructive lists and DEMO_MENUS are append-only registry files (F7) and may share a wave; the integrator merges one package at a time and re-runs the glyph test and the full suite after each.

### M2-a1 Snap face outline in the app (S, app)
- Files: `crates/openstation-app/src/state.rs` (`snap_hit`).
- Steps: pass the cached `FaceIndex` for Vertex and EdgeMidpoint too.
- Unit tests (state.rs): `edge_midpoint_on_the_demo_plate_ignores_the_triangulation_diagonal` (ray down at world (1550,-40), origin z 5000; expect `assert_eq!` (1600,-100,730), and assert it is not (1600,0,730), the diagonal's midpoint the old code returns: the hit lies in triangle [4,5,7] = local (0,0),(300,0),(300,200), 5.5 mm from the diagonal and 60 mm from the y = 0 edge). This test fails before the fix and passes after.
- (2nd pass) `vertex_snap_ignores_interior_vertices`: the demo plate cannot expose the Vertex bug (see What exists). Build a station with one part whose mesh is `Mesh::new` (`mesh.rs:224`) of a 100 x 100 square at z = 0 split into **four** triangles around a centre vertex (positions (0,0,0), (100,0,0), (100,100,0), (0,100,0), (50,50,0); triangles [0,1,4], [1,2,4], [2,3,4], [3,0,4], counter-clockwise seen from +Z), placed at the identity, `snap_mode = Vertex`, ray down at (60,30) (inside triangle [0,1,4], off every edge): before the fix the nearest hit-triangle vertex is the centre (50,50,0) (22.4 mm, against 50 mm to (100,0,0)); after it the face is the whole square (all four triangles coplanar and edge-connected, spokes used twice so they are not outline) and its nearest corner is (100,0,0). Assert `assert_eq!(point, (100,0,0))`. Fails before, passes after. Keep `vertex_on_the_demo_plate_is_the_face_corner` (ray at (1470,-85): (1450,-100,730)) only as a regression check and say in its comment that it passes either way.
- Docs: progress.md, CHANGELOG ("fix: Vertex and Edge-midpoint snaps use the face outline in the app").

### M2-a2 Display modes: render plan, engine commands, undo, UI (M, app)
- Needs the user's answer to Question 1 before coding (critic wave 1 note).
- Files: add `render/plan.rs`, `display.rs`, `api/displaycmds.rs`; change `render/mod.rs`, `ui.rs` (draw loop, remove `linear` or delegate), `journal.rs` (`Step::ObjectDisplay`, apply), `state.rs` (`set_display`, `show_only(&[ObjectId])`, wrappers), `archive.rs` (`mode_name`/`mode_from_name` to `pub(crate)`, no format change), `api/commands.rs` (specs; `object.hide` to edits true), `ui/ribbon.rs`, `ui/context.rs`, `ui/browser.rs`, `ui/selectview.rs`, `ui/shell.rs` (View menu list), `i18n.rs` (journal labels, ribbon tooltip; no banned glyphs).
- Unit tests: `render::plan::tests::passes_per_mode` (5 rows), `object_draw_follows_own_then_global_mode`, `hidden_and_meshless_objects`, `transparent_below_the_renderer_threshold` (opacity 0.9985 transparent, 0.9995 not), `srgb_linear_round_trip_every_channel` (A1); `journal`/`state` tests `display_change_is_one_undo_step_and_marks_unsaved`, `opacity_drag_merges_until_sealed`, `show_only_keeps_robot_and_work_objects`, `unchanged_display_records_nothing`; `api` tests in `tests/api_engine.rs`: `display_commands_act_on_every_listed_part`, `display_set_without_a_property_is_refused`, `display_set_with_nothing_selected_is_refused`, `display_global_own_clears_the_override`, `display_list_includes_robot_links_and_uses_archive_words`, (2nd pass) `display_commands_work_with_a_backup_open` (`write_sample_backup` + `open`, then `display.set objects=<a robot link name> visible=false` and `display.global mode=wireframe` succeed: one window for every source).
- E2E: covered by SC-M2-13 (M2-a3).
- Docs: decisions.md entry "Display through the engine; per-object display undoable, global mode a view setting; render plan" (cite A1 there as an ASSUMPTION), roadmap M2 row, progress.md, CHANGELOG, USER_GUIDE (Display modes).

### M2-a3 Hook ops, snap commands, trial copy, SC-M2-13 (M, app + automation-api)
- Depends on M2-a1, M2-a2. The automation-api additions are approved (D10).
- Files: `crates/automation-api/src/lib.rs` (FakeApp needs no change: it already uses `if let`/`_ =>`, lib.rs:296-327; new `ProbeValue::Display(DisplayReport)` and `ProbeValue::GlobalDisplay(Option<DisplayStyle>)` variants too, as `ProbeValue` is `#[non_exhaustive]`), `hook.rs` (ops, probes, `trial_copy`), `agent.rs` and `agent/changes.rs` (call `trial_copy`), `state.rs` (`place_target_on_ray`, `click_place_target` via it), `cellpaths.rs` (`backup_place_on_ray`), `api/commands.rs` (`snap.mode`, `target.snap`), `e2e/scenarios/SC-M2-13-display-modes-and-three-snaps.md`, `tests/e2e_scenarios.rs`.
- Unit tests: `hook::tests::display_ops_round_trip_through_probes`, `hook::tests::every_new_op_and_probe_is_wired` (each new `StationOp`/`Probe` variant answers something other than `Unsupported`, since `perform`'s `_ =>` arm would otherwise hide a missing arm), `hook::tests::trial_copy_carries_templates_and_clip_only`, `place_target_on_ray_refuses_a_zero_direction`, `place_target_on_ray_names_and_refuses_duplicates`, `place_target_on_ray_refuses_a_backup`; `tests/api_engine.rs::target_snap_places_station_and_backup_targets` (backup via `write_sample_backup`, `path=` required), `snap_mode_command_sets_the_mode`.
- E2E SC-M2-13 (`sc_m2_13_display_modes_toggle_and_three_snaps_give_exact_poses`), all through the hook trait except the noted cross-check. (2nd pass) Hold an owned `AppAutomation` and drive it through `let hook: &mut dyn AutomationHook = &mut app;` (as SC-M2-03 does, `e2e_scenarios.rs:82`, `115`); a `Box<dyn AutomationHook>` cannot reach `app.state` for the pixel cross-check and the engine undo step.

```
SCENARIO SC-M2-13: Display modes per object and globally; three targets with three snap modes
  GIVEN  the demo station saved with archive::save_file and loaded through
         load_station; the robot jogged to [-90,0,0,0,0,0] (SetJointValues)
  WHEN   SetDisplay Plate Mode(m) for each of the 5 modes; then
         SetGlobalDisplay(Some(m)) for each mode, then None; then Plate
         Visible(false), Opacity(0.5), ColorRgbLinear([0.25,0.5,0.75])
         and back; then SetSnapMode Vertex + PlaceTargetOnRay "pVertex"
         from (1470,-85,5000) dir (0,0,-1); EdgeMidpoint + "pEdge" from
         (1550,-40,5000); FaceOrigin + "pFace" from (1700,50,5000)
  THEN   Probe::Display(Plate) reports own == effective == m and DrawnAs
         as the table below, Table stays Shaded; under a global mode both
         report effective == m and keep their own mode; None restores them;
         hidden Plate reports drawn.hidden and a Free target cast at
         (1600,0) lands on the Table (z = 720 within 1e-9); opacity 0.5 reports
         transparent; colour reads back exactly; pVertex = (1450,-100,730)
         and pEdge = (1600,-100,730) bit-exact, pFace = (1600,0,730)
         within 1e-9 mm; every target's tool Z = (0,0,-1) and X = (1,0,0)
         within 1e-12; a Place-tool click on the projected pixel of each
         ray point through the fitted Top view gives the identical pose
  TAGS:  M2 display snapping hook acceptance
```
  DrawnAs table (not selected, not hovered): Shaded = fill; ShadedEdges = fill+edges; Wireframe = edges; Points = points; BoundingBox = bounding_box. Expected poses: plate top z = 720 + 10 = 730; Vertex at local (20,15) takes corner (0,0); EdgeMidpoint at local (100,60) is 60 mm from the y=0 outline edge and 5.5 mm from the (0,0)-(300,200) diagonal (Fact 9), so the outline rule gives (150,0) while the old triangle rule would give (150,100); FaceOrigin is the 300x200 face centre (A3). Orientation from `approach_rotation(+Z)`: Z = -Z, X = +X (snap.rs:246-258). Compare rotations as axes, not raw quaternion components (sign). (2nd pass) Which snap really tests the fix: only pEdge; pVertex passes with or without M2-a1 (a rectangle split in two), pFace already used the face index. The scenario file says so, so "three snap modes with exact poses" is not read as three independent bug checks. The pixel cross-check: `app.state.tool = ClickTool::PlaceTarget`, camera `ViewPreset::Top`, `camera.fit(world_bounds(Plate), 1280/800)`, pixel = `camera.project(<ray point at z 730>, size)`, `click_place_target(pixel, size)`; for Vertex/EdgeMidpoint/FaceOrigin the snapped point depends only on the face and the nearest outline feature, so the pose equals the ray op's pose (`assert_eq!` on translation).
- Also: one `display.set` + `undo` through the engine on the same `AppAutomation` to show the undo step (the hook has no undo op).
- Docs: decisions.md ADR-002 addendum "automation-api M2 vocabulary" (list the new variants; cite D10) and one line for `trial_copy`; roadmap: tick Acceptance 2 and 3 only after the test passes this session with quoted output; traceability rows; progress.md; CHANGELOG.

### M2-a4 Target RobotWare editable (S, app)
- Files: `state.rs` or `paths.rs` (`set_robotware`), `api/commands.rs` (`station.robotware`, `station.new robotware=`), `ui/controller.rs`, `i18n.rs`, `e2e/scenarios/SC-M2-19-target-robotware-editable.md`, `tests/e2e_scenarios.rs`.
- Unit tests: `set_robotware_refuses_bad_text_and_backups`, `set_robotware_is_one_undo_step`, `station_new_takes_robotware`. (2nd pass) `Target::notes()` strings contain an em dash (`rapid-core/src/target.rs:381-406`); em dash is not on the banned-glyph list, but run the existing glyph test over the Controller card once the notes are shown.
- E2E SC-M2-19 (`sc_m2_19_the_target_robotware_is_changed_saved_and_reloaded`):
```
SCENARIO SC-M2-19: The station's target RobotWare is changed after creation
  GIVEN  the demo station (RobotWare 6.10.01)
  WHEN   station.robotware version=6.16.03; save to a scratch .ostation;
         load_station it in a fresh app; then station.robotware version=nine;
         then undo
  THEN   the outcome rows are Target::notes() for 6.16.03; build_program
         succeeds; the reloaded station reports 6.16.03; "nine" is refused
         naming the text and nothing changes; undo returns 6.10.01; with
         the sample backup open the command is refused
  TAGS:  M2 archive robotware ADR-009
```
- Docs: roadmap M2 row (remove "target-RobotWare field ... not yet editable"), progress, CHANGELOG, USER_GUIDE.

### M2-a5 Headless harness, hide/show/menus/hover, Open recent (M, app)
- Depends on M2-a2 (and M2-a3 for `trial_copy`).
- Step 1 (spike, time-box half a day): `SmokeMode::Headless`, `ui/testkit.rs`, one test `tests/ui_headless.rs::the_window_runs_frames_headless` (new app, 10 frames, status is "Ready" text). If it fails, record why in decisions.md and do only the engine halves below. (2nd pass) Under the harness `renderer_ok` is false (`ui.rs:524-533`, no `wgpu_render_state`), so the viewport paints "renderer missing" and skips `build_frame`; menus, picking, hover and marks still run (they come first). Things the spike must check do not touch the user: `serve_api`/`serve_mcp` stay off (settings in memory), recovery is skipped for every non-Off mode (`ui.rs:639`), the OS clipboard bridge only runs in `Off` (`ui.rs:2550`). Also add `tests/ui_headless.rs::display_mode_change_reaches_the_frame` (Approach 2): `display.set objects=Plate mode=bounding_box` through `app.run_call`, then `testkit_build_frame`: no `DrawItem` for the Plate's mesh and 12 more line segments than before (`push_aabb` pushes the 12 `Aabb::EDGES`, `render/geometry.rs:154-166`; count vertices per segment as `push_segment` writes them); `display.global mode=points` makes every item's mode Points.
- Files: `ui.rs` (variant, accessors `status()`, `hovered_name()`, `testkit_build_frame`), `ui/testkit.rs`, `hook.rs` (`recent` field; `trial_copy` keeps it in memory), `ui/shell.rs` (recent through engine), `ui/console.rs` (`run_call` intercepts `recent.open` like `open`), `agent.rs` (`always_asks` + `destructive` entries, test `recent_commands_always_ask`), `api/commands.rs` (`recent.*`, `open`/`save` add), scenarios SC-M2-15, SC-M2-16, tests in `tests/ui_headless.rs` and `tests/e2e_scenarios.rs`.
- Unit test added to M2-a3's: `hook::tests::trial_copy_has_an_in_memory_recent_list`.
- E2E SC-M2-15 (`sc_m2_15_hide_show_only_and_show_everything`, engine half; `sc_m2_15_right_click_hide_and_hover_in_the_window`, harness half):
```
SCENARIO SC-M2-15: Hide, Show only, Show everything; right-click menu and hover
  GIVEN  the demo station, robot.joints deg=-90,0,0,0,0,0 (out of the ray, A4)
  WHEN   object.hide objects=Plate; display.show-only objects=Table;
         object.show; (window) --demo-menu hide script on the selected
         Plate; --demo-menu hover script
  THEN   Plate reports visible=false and a Free target.snap at (1600,0,730)
         lands on the Table at z=720; show-only leaves Table, the robot and
         wobj_plate visible and Plate hidden; object.show makes all visible
         and reports how many; each is one undo step; (window) after the
         right-click Hide, Plate is hidden and the status names it; the
         hover script's hovered name equals the object hit_at finds at
         the MARK_OTHER pixel, a Part or Fixture (A6)
  TAGS:  M2 shell visibility context-menu hover
```
- E2E SC-M2-16 (`sc_m2_16_open_recent_lists_opens_and_forgets`):
```
SCENARIO SC-M2-16: Open recent
  GIVEN  an AppAutomation whose recent list is stored in a scratch file,
         two saved stations A and B in a scratch folder
  WHEN   open A; open B; recent.list; recent.open n=2; delete B's file;
         recent.open n=2 (now B); recent.clear
  THEN   the list is B, A after the opens; recent.open n=2 loads A
         (load_station state equals A's targets); a missing file is
         refused, named, and removed from the list and the store; clear
         empties the stored file; (window) the File menu's Open recent
         entry shows the same paths (--demo-menu recent, harness)
  TAGS:  M2 shell recent-files
```
- Docs: roadmap "Still unmapped" paragraph shrinks; decisions.md entry for the harness (cite Fact 2, the doc(hidden) risk, no new dependency, and that later briefs reuse `ui::testkit::Headless`); progress, CHANGELOG, docs/testing.md one line naming the harness as the window-test level before screenshots.

### M2-a6 Mesh import scenario (S, app)
- Files: add `e2e/samples/cube_stl.stl` (ASCII, 12 facets, 0..100 mm), `e2e/samples/cube_obj.obj` (8 v, 6 quad faces), `e2e/samples/tri_gltf.gltf` (the importer test's one-triangle glTF with a data URI, Fact 5). (2nd pass) Distinct file stems are required: `add_read_part` names the part after the file stem (`state.rs:393-396`) and duplicate object names are allowed but ambiguous (`object_by_name` answers `Err(2)`, `state.rs:1021`), so two `cube-100.*` files would make `display.set objects=cube-100` hit both and `EntityList` ambiguous. Underscores keep the names plain for the command parser. The parts are placed at the identity, so mesh positions are world positions; `e2e/scenarios/SC-M2-14-mesh-import-stl-obj-gltf.md`; test in `tests/e2e_scenarios.rs`. The samples are written by hand for this test (no third-party or private file), so they may be committed to the public repository.
- E2E SC-M2-14 (`sc_m2_14_mesh_parts_import_in_millimetres_z_up`):
```
SCENARIO SC-M2-14: Mesh parts import (STL, OBJ, glTF) and take display modes
  GIVEN  the demo station
  WHEN   import path=<each sample>; display.set objects=cube_stl,cube_obj,tri_gltf mode=wireframe
  THEN   EntityList has the three part names; STL and OBJ bounds are
         0..100 mm on each axis (no unit conversion, import.rs defaults);
         the glTF triangle's vertices are (0,0,1000), (1000,0,1000),
         (0,1000,1000) mm within 1e-3 (Fact 4); each part reports
         Shaded by default and Wireframe after the command; a bad file is
         an actionable error naming it
  TAGS:  M2 import display
```
- Docs: roadmap traceability row, progress, CHANGELOG.

### M2-a7 Paths & targets tree actions and Teach (M, app) - an M5 feature, mapped here
- Depends on M2-a5 only for the optional window half.
- Files: `api/commands.rs` (`path.teach`), `ui/objmenu.rs` (pure mappers), `ui/keys.rs` (`path.teach_l`/`path.teach_j` build the call), `ui/work.rs`, `ui/cell/path.rs` (Teach through the engine), `e2e/scenarios/SC-M2-17-tree-actions-and-teach.md`, tests.
- Unit tests: `objmenu::tests::path_entries_map_to_engine_calls` (each entry's `MenuAct`/`Call` text), same for target and move menus; `tests/api_engine.rs::path_teach_takes_a_name_and_refuses_a_duplicate`.
- E2E SC-M2-17 (`sc_m2_17_tree_menu_actions_and_teach_through_the_engine`):
```
SCENARIO SC-M2-17: The Paths & targets tree's right-click actions and Teach
  GIVEN  the demo station (Path_10 with 3 moves) and the sample backup
  WHEN   path.new name=Path_20 (the demo has only Path_10, so the
         order entries need a second path); for each path-menu entry:
         the mapper's Call is run through the
         engine (speed for all v200, zone for all fine, MoveL for all,
         reverse, earlier/later in main, rename, delete); robot.joints to a
         reachable pose then path.teach path=Path_10 kind=j; the same on a
         backup routine
  THEN   each action changes exactly what it says (rows' speed/zone/kind,
         order, name), each is one undo step; the taught target equals the
         robot's TCP pose (EntityPose within 1e-9 mm) in the teaching work
         object and is the path's last move with the default MoveJ motion;
         the backup routine gains one move whose robtarget is the TCP
  TAGS:  M5 program-tree teach
```
- Docs: roadmap traceability row, progress, CHANGELOG.

### M2-a8 Viewport playback commands (S, app) - an M5 feature, mapped here
- Files: `hook.rs` (`Playback`, `pub playback`, `seek`), `ui.rs` (the three fields replaced by `self.automation.playback`; `apply_playback` via `seek`), `ui/shell.rs` (Play/Pause and Rewind build `playback.*` calls), `ui/console.rs` (`playback.play` must reach its handler with `ctx.settings` set when run from the window; confirm `run_call` passes the window's settings, pass them if not), `api/commands.rs` (`playback.seek|play|pause|rewind`), `e2e/scenarios/SC-M2-18-playback-seek.md`, test.
- Unit tests (`tests/api_engine.rs`): `playback_commands_refuse_without_a_run`, `playback_play_refuses_headless_and_names_seek`, `playback_rewind_puts_the_robot_at_the_first_sample`, `playback_seek_pauses`.
- E2E SC-M2-18 (`sc_m2_18_playback_puts_the_robot_where_the_run_was`):
```
SCENARIO SC-M2-18: Playback places the robot along the last run
  GIVEN  the demo station simulated once through the hook
  WHEN   playback.seek at=0; at=1; t=<half the cycle>; t=-5;
         playback.seek t=<half>; playback.rewind; playback.play (headless)
  THEN   JointState equals the trajectory's first sample, the report's
         final joints, program::joints_at(trajectory, t), and the first
         sample again (clamped); rewind returns the first sample and leaves
         playback paused; headless play is refused and names playback.seek;
         without a run every playback command is refused ("simulate first")
  TAGS:  M5 playback
```
  The window half (Play advancing `playback.t` frame by frame) is checked with the M2-a5 harness when it works (`tests/ui_headless.rs::playback_play_advances_in_the_window`: `playback.play` through `app.run_call`, 30 frames, `playback.t` grew and the robot's joints equal `joints_at` of it); otherwise screenshot-verified and written down as such.
- Docs: roadmap traceability row, progress, CHANGELOG, USER_GUIDE.

## Checks and where they run

- Every unit, API and E2E test above runs in `cargo test --workspace --locked`, which the CI workflow (`.github/workflows/ci.yml`, job `check`) runs on ubuntu-latest, windows-latest and macos-latest, together with `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`. A box is ticked on output quoted from a run this session (locally on the development PC, Windows) and, for the other two systems, on the CI run's result; until a CI run on a pushed commit is green, the Linux and macOS results stay [UNVERIFIED] in progress.md.
- `tests/ui_headless.rs` needs no GPU and no window (Facts 2, 3, 11), so it runs in the same `check` job on all three systems; the app-smoke job (real window) is unchanged.
- The glyph test (`i18n.rs`) runs in the same job and covers the new labels and the RobotWare notes.

## Risks and what stays [UNVERIFIED]

- The headless harness (A2) is unproven; `_new_kittest` is hidden API and may change with an eframe upgrade. If it fails, the right-click menu, hover, File menu and window-playback halves of SC-M2-15/16/18 stay screenshot-verified and must be marked so.
- FaceOrigin exactness is within 1e-9 mm, not bit-exact (A3); say so in the scenario file so "exact poses" is not over-claimed.
- Journaling display changes means hide/show now mark the station unsaved; users may notice the `*` title after a Hide. Question 1.
- The sRGB approximation (A1) is an OpenStation choice; colours typed as hex may differ slightly from other tools' sRGB conversion.
- Linux and macOS results of these tests are [UNVERIFIED] until the CI workflow has run them green on a pushed commit (see Checks).
- (2nd pass) The hover half of SC-M2-15 depends on A6; the "live" claim for Acceptance 2 is fully shown only if the harness works (`display_mode_change_reaches_the_frame`); without it, the plan-function tests show the decision and the frame wiring stays screenshot-verified, written down as such when ticking the box.
- (2nd pass) `recent.list`/`recent.open`/`recent.clear` expose and touch the user's file list; if they are not added to `agent::always_asks`, an AI client in Auto mode could open recent files without a question. The agent test in M2-a5 guards this.
- `rapid-core` RobotWare 7/8 profiles are partly unverified (Target::notes says so); `station.robotware 7.x` is accepted with those notes, not refused.
- `hook.rs` and `ui.rs` are structural files many briefs edit (F4, F5); M2-a3's `trial_copy` reduces breakage from added fields, but the playback move (M2-a8) touches many `ui.rs` lines and must not share a wave with another structural `ui.rs` package.

## Questions for the user

These are part of the plan's merged M2 question (Q22 in the critic's list); M2-a2 waits for Question 1. The automation-api question is settled (D10, approved).

1. Should per-object display changes (mode, hidden, opacity, colour) be undoable and make the station "unsaved"? They are saved in the .ostation today but bypass undo. **Recommendation:** yes for per-object changes (one undo step each, slider drags merged); no for the global display mode, which stays a view setting.
   **Fallback if the answer is no:** drop `Step::ObjectDisplay`; `set_display` writes the fields without a journal entry and sets the station's unsaved flag only (as today's saved fields imply); `display.set`, `display.show-only`, `object.show` and `object.hide` become edits false (kind Setting); the undo tests become `display_change_is_not_an_undo_step`; everything else in M2-a2 and SC-M2-13 stays.
2. Headless window tests use eframe's hidden `_new_kittest` constructors (no new dependency). Acceptable, with the fallback to screenshots if a future eframe removes them? **Recommendation:** yes, as a spike first (M2-a5 step 1).
3. (2nd pass) The milestone scope says "Display Modes panel". The brief delivers the toggles as a View-ribbon control plus a View menu "Display modes" list (global) and Properties ▸ Display, right-click ▸ Display and the multi-selection section (per object), not a separate dockable panel. Is that acceptable? **Recommendation:** yes; a dockable panel would duplicate Properties ▸ Display, and the acceptance text asks for live toggles per object and globally, which these give.
4. (2nd pass) Should `recent.list` ask the user before an AI client sees the recent file paths (like open/save)? **Recommendation:** yes; paths can reveal customer or project names.

## Reconciliation notes

- D10: the automation-api variants are approved; Approach 4 and M2-a3 say so; the former question on it is removed.
- D28 / C17: command names `display.set|global|list|show-only`, `snap.mode`, `target.snap`, `station.robotware`, `path.teach`, `playback.seek|play|pause|rewind` stated as owned here; M8-ev2's `view.display`, `object.show only=`, `settings.snap`, `sim.play|pause|rewind` rows are replaced by them; `path.teach` gains optional `name=` so M8-ev2's Teach row needs no variant.
- C18: M2-a8 now delivers `playback.play`, `playback.pause`, `playback.rewind` beside `playback.seek`, with a `Playback` struct in `AppAutomation`; `sim.stop run=` and `sim.expect` left to their owners; SC-M2-18 and its tests extended.
- D30 / C14: scenario ids SC-M2-13 .. SC-M2-19 are final; the "provisional, take the next free id" rule and the collision notes are removed.
- D15 / C23 / S17: every new command has a kind column (Read, Edit, Setting, File); fallback wording for when the `Spec` kind does not exist yet; note that `Kind` is already the parameter-kind enum.
- F4: M2-a3 adds `AppAutomation::trial_copy()` and switches the two trial-copy sites to it; tests named.
- S12: M2-a5's `ui::testkit::Headless` declared shared code for later briefs; testing.md line added to its docs.
- F3, F5, F7, F8, F9, F11, F13, F20: shared files and wave placement listed under Work packages; `archive.rs` change is visibility only.
- D19: no `.ostation` format change in any package here.
- D5 / F13: M2-a1 notes that m2-perf's BVH and FaceIndex rework must keep the snap tests unchanged.
- D4: A4 notes the robot-shell move does not weaken the plate-hit assertion.
- D6: section 9 states no network or process sites, so no netguard purpose.
- U9: the audit of every feature's scenario is REL-a8's; this brief covers M2's unmapped list only.
- N1: checked for private details; the mesh samples are noted as hand-written and public; no paths, owner details or chat quotes present.
- N3: new "Checks and where they run" section names the CI jobs and systems; "no remote" wording removed.
- Each package now states whether it builds the app crate; M2-a8 file list and tests updated; M2-a2 marked as waiting for Question 1 with a fallback paragraph.
