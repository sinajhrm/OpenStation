# SC-M2-20 — A generated million-triangle glTF loads and orbits within budget

**Milestone:** M2 (Acceptance 1: "A ≥1M-triangle glTF loads in under 5 s and orbits smoothly at 60 fps (budgets in quality.md)"; docs/quality.md: "60 fps viewport at 1M triangles")
**Brief:** [docs/plan/m2-perf.md](../../docs/plan/m2-perf.md), packages M2-b1 .. M2-b6
**Status:** written by M2-b1 (the perf harness). The structural half grows with M2-b2 .. M2-b5 (caches, BVH pick, welding); the window half is `openstation.cmd perf` / `openstation.sh perf` and is judged in M2-b5.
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
  WHEN   it is imported through the import path the window uses (read_part + add_read_part),
         the background prewarm has finished, a pick is made through the camera at the torus,
         and (window half) `--perf-check` orbits it in every display mode with scripted pointer drags
  THEN   triangles = 2n² and vertices = n² for both files (the unindexed one welded),
         display edges = 1.5 × triangles, world bounds X/Y = ±500 mm and Z = ±100 mm to 1e-3,
         the BVH pick returns the same triangle, t, u, v as the brute-force loop,
         perf.orbit without a window refuses;
         window half (optimized build, `openstation.cmd perf`, development PC only, not CI):
         load_s < 5 and p95 frame interval ≤ 16.7 ms in every mode with vsync off, not capped,
         adapter and empty-scene floor recorded
  TAGS:  M2 perf import
```

## What is automated, and where (as of M2-b1)

Runs in `cargo test`, in CI on Windows, Linux and macOS (no timing is asserted anywhere in `cargo test`):

| Step | Test |
|---|---|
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

Still to come (named in the brief): the weld of unindexed files (M2-b3), display edges = 1.5 × triangles from the cached edges and the BVH pick equal to the brute-force loop (M2-b2), and the E2E test `tests/e2e_scenarios.rs::sc_m2_20_generated_gltf_imports_with_caches_and_fast_picks` (M2-b5); the station-load step (M2-b6).

## The window half

`openstation.cmd perf` (Windows) or `./openstation.sh perf` (Linux, macOS) builds the optimized program and runs `--perf-check` for the indexed and the unindexed model. Each run: `perf.model` into the temporary folder; the import through the background task, as File ▸ Import does; the load time from before the file is read to the first frame after the renderer holds the mesh; then `perf.orbit`: an empty-scene orbit first (no part drawn: a floor within 10 % of 16.7, 31.2 or 33.3 ms means the display caps the frames, reported as "capped", never a pass), then 3 s per display mode set through `display.global`, with vsync off (`AutoNoVsync`) for the run only. It prints the adapter, the present mode asked for, the window size, the load and its phases, and per mode the frame count, p50 / p95 / p99 / max interval, frames a second at p50 and the frames over 16.7 ms; exit code 0 only when the load is under 5 s, every mode's p95 is at most 16.7 ms and the floor is not capped.

This half needs a real window on a real GPU and an unshared machine, so it is not a CI step. Its figures are quoted with the adapter line in docs/progress.md; macOS, Linux and other GPUs stay [UNVERIFIED] until someone runs `./openstation.sh perf` there.

## What this scenario proves, and what it does not
- It proves the model is exact and repeatable, that the perf commands keep the engine's rules (window-only orbit refused headless, kinds), and that the scripted orbit drives the real input path and restores the view's settings.
- It does not, by itself, prove the budget: that is the window half's printed verdict on the optimized build.
