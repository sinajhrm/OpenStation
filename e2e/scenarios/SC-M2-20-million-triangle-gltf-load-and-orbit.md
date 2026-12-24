# SC-M2-20 — A generated million-triangle glTF loads and orbits within budget

**Milestone:** M2 (Acceptance 1: "A ≥1M-triangle glTF loads in under 5 s and orbits smoothly at 60 fps (budgets in quality.md)"; docs/quality.md: "60 fps viewport at 1M triangles")
**Brief:** [docs/plan/m2-perf.md](../../docs/plan/m2-perf.md), packages M2-b1 .. M2-b6
**Status:** written by M2-b1 (the perf harness), structural half completed by M2-b5 (the E2E test below), CPU half by M2-b5a (the frame-cost test below, which runs on Windows, Linux and macOS). The window half is `openstation.cmd perf` / `openstation.sh perf`; its figures are taken on the development PC and quoted in docs/progress.md. The reading of the M2 performance box has two halves (docs/decisions.md, "User decisions on the plan", point 5): the window half on the optimized build with vsync off on a real GPU, and the CPU half as a test on all three systems; the box is ticked when both are green. The station-load step (docs/quality.md: "Station load under 1 s.", a quality budget, not the M2 box) was added by M2-b6.
**Tags:** M2 perf import

## User goal
A large mesh (about a million triangles) opens in a few seconds and the 3D view keeps up while it is turned, in every display mode. The check is repeatable without a large file in the repository: the model is generated when the check runs.

## The model
`perf.model` (`station_model::gltf_sample::torus_glb`) writes a torus as a binary glTF: major radius 0.4 m, tube radius 0.1 m, its axis along glTF +Y, `n` quads around each way (`n` the smallest multiple of 4 with `2n²` ≥ the triangles asked for). Indexed: `n²` vertices and `2n²` triangles; unindexed: the same triangles with three vertices each. glTF is in metres with +Y up (glTF 2.0 §3.4), so after the import the ring lies in the station XY plane: X and Y within ±500 mm, Z within ±100 mm. The file is written to the temporary folder and deleted after the check.

## Scenario
```
SCENARIO SC-M2-20: A generated million-triangle glTF loads and orbits within budget
  GIVEN  perf.model writes a torus .glb to a temp dir (cargo test: triangles=20000 → n=100,
         indexed and unindexed; perf check: triangles=1000000 → n=708, 1,002,528 triangles)
  WHEN   it is imported through the import path the window uses (read_part_timed + add_read_part),
         the background prewarm has finished, a pick is made through the camera at the torus,
         and (window half) `--perf-check` orbits it in every display mode with scripted pointer drags
  THEN   triangles = 2n² and vertices = n² for both files (the unindexed one welded),
         display edges = 1.5 × triangles, world bounds X/Y = ±500 mm and Z = ±100 mm to 1e-3,
         the BVH pick returns the same triangle, t, u, v as the brute-force loop,
         perf.orbit without a window refuses;
         window half (optimized build, `openstation.cmd perf`, development PC only, not CI):
         load_s < 5 and p95 frame interval ≤ 16.7 ms in every mode with vsync off, not capped,
         adapter and empty-scene floor recorded;
         CPU half (cargo test, CI on all three systems): with a torus of 156,800 and one of
         627,200 triangles each in a window of its own, in every display mode, selected and not,
         orbiting and still, a frame hands no mesh over again, drops none of the renderer's
         meshes, builds the part's edge list and pick tree never again and walks its vertices
         for exact bounds never (counted), and the large window's median frame is at most 1.6
         times the small one's, the two measured in turn in the same run (no absolute time is
         asserted; work no counter sees, such as an edge list built again on the CPU, shows
         only in this ratio)
  TAGS:  M2 perf import

STEP station load (M2-b6):
  GIVEN  the demo station with the generated torus (cargo test: n = 100; perf check: the size
         asked for, 1,002,528 triangles by default), saved as a .ostation
  WHEN   it is opened again through archive::load_file_timed, through the engine's `open`,
         and (window half) by `--perf-check` through the window's own Open, beside the demo
         station and the demo station linked to the synthetic sample backup
  THEN   the torus comes back bit for bit, every phase of the load is timed (read, parse,
         meshes, build; cell only with a linked backup), perf.report lists the station load;
         window half (optimized build, development PC only, not CI): one line per station,
         its load until every mesh is drawn (read, parse, meshes, build, cell, swap, upload),
         pass under 1 s, reported beside the glTF verdict
```

## What is automated, and where (as of M2-b6)

Runs in `cargo test`, in CI on Windows, Linux and macOS (no absolute time is asserted anywhere in `cargo test`; the CPU half compares two times taken in the same run):

| Step | Test |
|---|---|
| **The CPU half** (M2-b5a): two headless windows (`ui::testkit::Headless`: the real `ui()` and the draw list the renderer is handed, no GPU), each with the demo station and a generated torus opened as File ▸ Import opens it, the background prewarm finished: 156,800 triangles (n = 280) and 627,200 (n = 560). For each of the 20 combinations of the five display modes (through `display.global`), the torus selected or not (`select`, `select.clear`), and the view turning (the perf orbit's scripted drag, `DemoPointer::orbit`) or still: counted in every frame, no mesh handed over again, the renderer's meshes never dropped (`SceneFrame::reset_meshes`, which would have the renderer upload them and build their edge segments again), the torus's edge list and pick tree never built again, no walk of a part's vertices for its exact bounds (the window's own counter); checked, that the combination is what it says (the mode drawn, the torus's edges drawn in shaded-edges and wireframe only, the focus, the camera turning in every frame or in none); and the median CPU time of a frame (`ui()` plus building the draw list), measured over 15 frames of each window taken in turn, is at most 1.6 times larger with the large torus (a combination over it is measured again, twice at most, and fails only when every measurement is over). A frame that builds a mode's edge list again on the CPU is caught by this ratio only. The hovered state is not a combination of its own: a hover picks only when the pointer moves, through the pick tree. Without a renderer a frame stops before `refresh_measures` and the overlays painted over the scene (gizmo, pivot, measures, labels, bars), so the test does not time them; with the Select tool, no measures, no backup, no window open and no hover, as here, they draw nothing of the part | `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part` |
| **The scenario end to end** (n = 100, indexed and unindexed): `perf.model` writes the file; it is read with `read_part_timed` and added with `add_read_part`, as the window's background import does; the background prewarm the import starts builds the pick tree and the edge list (the test waits for them without asking for either); `2n²` triangles and `n²` vertices for both files; display edges = 1.5 × triangles, served from the prewarmed cache; world bounds ±500 / ±500 / ±100 mm to 1e-3 mm; a pick through the camera (top view, the window's `hit_at`) lands on the torus's upper side and equals the brute-force loop over every triangle, written out in the test, in triangle, t, u and v (compared exactly: both computed in the same run); the same for a grid of 187 pixels over the view and 96 pixels aimed at corners, edge middles and insides of triangles, each through `ray_mesh` and through the prewarmed tree's own query (`Bvh::ray_nearest`), so the comparison goes through the tree whatever `ray_mesh` does (that `ray_mesh` uses the tree above `BVH_PICK_MIN_TRIANGLES` is pinned by `viewport::pick::tests::large_mesh_pick_matches_linear`, which finds a tree on a fresh mesh after its picks); `perf.orbit` without a window refuses and asks for nothing; the welded file has exactly the indexed file's vertices and the same pick gives the same hit in both | `tests/e2e_scenarios.rs::sc_m2_20_generated_gltf_imports_with_caches_and_fast_picks` |
| The exact weld of unindexed glTF primitives (first-occurrence order, bit-identical coordinates) | `station_model::import::tests::gltf_unindexed_is_welded_exactly` and its neighbours |
| Cached bounds and display edges; sort-based unique edges equal the old hash-set version | `station_model::mesh::tests::bounds_are_cached_and_equal_a_full_scan`, `unique_edges_match_the_hashset_reference` |
| The tree's ray query equals the brute-force loop on random triangle soups; a 20 000-triangle torus picked through `ray_mesh` equals the linear loop for 1 000 rays | `station_model::bvh::tests::ray_nearest_equals_brute_force`, `viewport::pick::tests::large_mesh_pick_matches_linear` |
| A large mesh's tree is built in the background after an import and a station load | `state::tests::prewarm_in_background_builds_the_bvh`, `station_load_prewarms_every_large_mesh` |
| The generator: `2n²` triangles and `n²` vertices through the glTF import, bounds ±500 / ±100 mm to 1e-3 (n = 52 and 100) | `station_model::gltf_sample::tests::torus_glb_imports_with_exact_counts` |
| The unindexed file has three positions per triangle and the same `f32` values as the indexed one | `gltf_sample::tests::torus_glb_unindexed_has_three_vertices_per_triangle_before_weld` |
| Same bytes every time; `n` rounds up to a multiple of 4 (1 000 000 → 708, 20 000 → 100, 8 → 4) | `gltf_sample::tests::torus_glb_is_deterministic`, `torus_n_for_rounds_up_to_a_multiple_of_four` |
| `perf.model` writes a file the engine's `import` reads: 20 000 triangles, the torus's world bounds | `tests/api_engine.rs::perf_model_writes_a_loadable_glb` |
| `perf.orbit` without a window refuses (scripts, the local API, MCP headless) | `tests/api_engine.rs::perf_orbit_refuses_without_a_window` |
| `perf.report` before anything is measured, and its rows | `tests/api_engine.rs::perf_report_says_nothing_measured_yet` |
| The kinds: `perf.model` File, `perf.orbit` Setting, `perf.report` Read | `tests/api_engine.rs::perf_commands_have_their_kinds` |
| The scripted orbit turns the camera through the real input path; each stage counts its frames after 10 skipped; the global mode is put back; no wgpu surface means "not controllable" and no pass | `tests/ui_headless.rs::orbit_step_turns_the_camera_and_counts_frames` |
| Vsync off for the run only: the saved surface config, global mode and tool come back at the end and on a stop | `ui::perfrun::tests::perf_run_restores_the_surface_config` |
| Stage logic: floor first, then each mode; skip, count, release | `ui::perfrun::tests::a_run_counts_each_stage_after_the_skipped_frames` |
| Nearest-rank percentiles, the capped floor, the JSON summary | `perf::tests::percentiles_of_known_series`, `capped_floor_is_detected`, `stats_json_has_every_mode_and_the_context` |
| **The station-load step** (M2-b6): the demo station with the generated torus (n = 100) saved and opened again through `archive::load_file_timed` and through the engine's `open`; the torus bit for bit, every phase timed, no cell phase without a backup, `perf.report` lists the load; saving the reopened station is a fixed point | `tests/e2e_scenarios.rs::sc_m2_20_station_with_the_generated_mesh_reloads_exactly` |
| A station load is timed by its parts; the cell phase is zero without a linked backup and is the reopen with one; a broken or missing file keeps the parts it reached | `archive::tests::load_file_timed_reports_every_phase` |
| The three sample stations are written, open, the linked one reopens its backup, the big one holds the torus exactly, the folder goes with the set | `perf::tests::sample_stations_are_generated_and_load` |
| A station's budget (under 1 s), its line and the JSON's station list; a miss is reported, a station that could not be measured fails the check | `perf::tests::a_station_load_has_its_own_budget_and_line`, `the_check_json_lists_each_station_with_its_verdict`, `ui::perfrun::tests::the_station_summary_reports_misses_and_fails_on_errors` |
| A station opened in the window is timed (the archive's phases and the window's swap; no upload without a renderer); `open` without a window is timed until built | `tests/ui_headless.rs::a_station_opened_in_the_window_is_timed_for_perf_report`, `tests/api_engine.rs::open_without_a_window_times_the_station_load` |

## The window half

`openstation.cmd perf` (Windows) or `./openstation.sh perf` (Linux, macOS) builds the optimized program and runs `--perf-check` for the indexed and the unindexed model. Each run: `perf.model` into the temporary folder; the import through the background task, as File ▸ Import does; the load time from before the file is read to the first frame after the renderer holds the mesh; then `perf.orbit`: an empty-scene orbit first (no part drawn: a floor within 10 % of 16.7, 31.2 or 33.3 ms means the display caps the frames, reported as "capped", never a pass), then 3 s per display mode set through `display.global`, with vsync off (`AutoNoVsync`) for the run only. It prints the adapter, the present mode asked for, the window size, the load and its phases, and per mode the frame count, p50 / p95 / p99 / max interval, frames a second at p50 and the frames over 16.7 ms; exit code 0 only when the load is under 5 s, every mode's p95 is at most 16.7 ms and the floor is not capped.

Then (M2-b6) it writes the sample stations into the temporary folder (the demo station; the demo station linked to the synthetic sample backup, so the load reopens and builds a backup; the demo station with an indexed torus of the size asked for), opens each through the window's own Open, and prints one line per station: `station <file>: <total> s (read, parse, meshes, build, cell, swap, upload); <triangles>, <vertices> - pass|miss (budget < 1 s)`, then `stations: PASS` or how many miss. A station over its budget is reported and does not change the exit code (the station budget is docs/quality.md's, not the M2 box); a station that could not be written or opened fails the check. The north-star stations join the list when the app has them.

This half needs a real window on a real GPU and an unshared machine, so it is not a CI step. Its figures are quoted with the adapter line in docs/progress.md; macOS, Linux and other GPUs stay [UNVERIFIED] until someone runs `./openstation.sh perf` there.

## What this scenario proves, and what it does not
- It proves the model is exact and repeatable, that the perf commands keep the engine's rules (window-only orbit refused headless, kinds), and that the scripted orbit drives the real input path and restores the view's settings.
- The CPU half proves, on every system CI runs, that a frame's CPU work does not grow with the part: what a frame hands over, builds and walks is counted, and what no counter sees would show as a large part's frame costing more than the small one's.
- It does not, by itself, prove the frame-time budget: that is the window half's printed verdict on the optimized build on a real GPU.
