# M2-b5a - The per-frame CPU work budget as a test on every system

This package writes the second half of the user's reading of the M2 performance box (decisions.md, "User decisions on the plan", point 5; lead notes L16 and L39): a budget for the per-frame CPU work that runs as a test on Windows, Linux and macOS. The first half (frame times on the optimized build with vsync off on a real GPU) was run by the lead on 2026-12-24 and passed for both 1M-triangle models (L39). Nothing in the program changes.

## Changelog

internal: SC-M2-20's CPU half, `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part`. Two headless windows hold a generated torus each, one with four times the triangles of the other. In every display mode, with the part selected or not and the view turning or still, the test counts what a frame hands over, builds and walks. It also checks that the larger part's median frame costs at most 1.6 times the smaller one's, the two measured in turn in the same run. It runs in CI on all three systems. Four small test helpers were added to `ui::testkit::Headless`.

## User guide

nothing user-facing.

## Decisions and assumptions

No `// ASSUMPTION:` was added. Entry for docs/decisions.md. For the docs round: the doc comments of `FRAME_COST_FACTOR` and of the test point to "docs/decisions.md, package M2-b5a" for the factor and its measurements, so the entry must go in with "M2-b5a" in its heading, as below; until then that reference points at this file.

- **2026-12-24 - M2-b5a: the per-frame CPU work budget, a test on every system.**
  - *What it measures.* A frame of the real window through `ui::testkit::Headless`. That is the real `ui()`, then the draw list the renderer is handed (`build_frame`, through `Headless::scene_frame`), with no GPU. Without a renderer, `ui()` stops before `build_frame`, so the test calls it for every frame, as the real window does after `ui()`'s 3D-view part. What the real window does after `build_frame` is not run and not timed: without a renderer `ui()` returns before `refresh_measures` and before every overlay painted after the scene's paint callback (`cell_overlay`, `edges_overlay`, `measure_overlay`, `align_overlay`, `plate_overlay`, `draw_gizmo`, `snap_overlay`, `mcp_overlay`, `marquee_overlay`, `pivot_overlay`, `collision_labels`, and the triad, tool hint, hover label, snap bar and selection bar). Per-frame work there is not covered. In the state measured here it draws nothing of the part: the Select tool shows no gizmo (`Tool::gizmo_mode` is `None`), `refresh_measures` returns at once with no kept measurement, no backup is open (no cell overlay), no Edges tool, Align or plate window, no assistant card, no box drag, no hover; the orbit pivot is one projected point and the triad and bars read only the camera and the selection summary. A later change that made one of those overlays walk the part would pass this test. Two windows each hold the demo station plus a generated torus, opened with the engine's `open` as File > Import opens it, with the background prewarm (pick tree and edge list) waited for without asking for either cache. The small torus has 156,800 triangles and 78,400 vertices (n = 280). The large one has 627,200 triangles and 313,600 vertices (n = 560), exactly four times as many of each (both asserted).
  - *Combinations.* All 20 combinations are measured: five display modes (`display.global`), the torus selected or not (`select objects=torus` / `select.clear`, with the focus checked), and the view orbiting or still. The orbit is the perf orbit's scripted drag (`DemoPointer::orbit`, with the turn of the navigation mode in use, 8 points a frame), through the real input path. For each combination the test checks that it is in the state it claims: the torus is drawn in that mode (no draw item in bounding-box mode, which draws lines), its edges are drawn (`DrawItem::edges`) in shaded-edges and wireframe and in no other mode, selected or not (which also checks that the torus is never outlined, below), the focus is on the torus or on nothing, and the camera turns in every measured frame or in none.
  - *Combinations not measured, and why they cannot differ.* The part hovered: a hover picks only when the pointer moves (`update_hover` returns early while the pointer stands still), and the pick goes through the pick tree (`viewport::pick::tests::large_mesh_pick_matches_linear`). During an orbit drag there is no hover. The drag picks once, at its start, for its pivot, through the same tree. Selected and hovered outlines: a mesh of more than 400 triangles without a CAD outline is never outlined (`render::plan::outlined`), so for the torus, selection and hover only change a tint. The Geometry panel and the Move and Align windows: they ask for exact bounds every frame, which the exact-bounds cache answers until the part moves (`modeling::tests::exact_bounds_cache_hits_and_misses_on_pose_change`). A walk there would also show in the test's exact-bounds counter, whichever window asked for it. A backup open: it does not change what a frame does with a station part.
  - *Counts (every frame).* No mesh is handed to the renderer again after the first frame (`SceneFrame::new_meshes` empty). No frame drops the renderer's meshes (`SceneFrame::reset_meshes` false in every frame: a reset would have the renderer upload every mesh again and build its edge segments again). The torus's edge list and pick tree stay the same `Arc` as after the prewarm (`Mesh::display_edges_if_built`, `bvh_if_built`). The window walks no part's vertices for exact bounds: `ExactBoundsCache::misses`, read through the new `Headless::exact_bounds_walks`, does not move during a combination's frames. Which mesh holds its edge segments is the renderer's own record (`SceneRenderer::upload_frame`), which a window test without a GPU cannot read; a frame that builds a mode's edge list or segments again on the CPU is therefore caught by the ratio only (break 2 below).
  - *The ratio.* For what no counter sees: the CPU time of a frame (`ui()` plus `build_frame`, one `Instant` around both). It is taken for 3 warm-up and then 15 measured frames of each window, the two windows in turn, and which one goes first changes every frame, so load on the machine hits both. The large window's median is divided by the small one's. The budget, `FRAME_COST_FACTOR = 1.6`, applies to each combination. A combination over the budget is measured again, at most twice more (15 frames each, no warm-up), and fails only when every measurement is over. A burst of load on a shared runner passes; work that grows with the part is over the budget every time (shown below). No time is compared with a number. Working rule 11 allows comparing two results computed in the same run.
  - *Why 1.6, from the measurements* (this PC, Windows; every figure is the per-combination ratio of a run's first measurement; the series quote real runs):
    - Debug test build, the test on its own, 25 runs in a row while this lane's optimized build of the app's tests was compiling (an earlier version of the test, without the re-measurement, same sizes): 25 of 25 passed; 500 ratios, min 0.54, median 1.00, p95 1.15, p99 1.27, max 1.42; 3 above 1.3.
    - Debug, the final test, 25 runs in a row while `cargo clippy -p openstation-app --all-targets` and then `cargo test --workspace --release --no-run` ran in this lane: 25 of 25 passed; 500 ratios, min 0.73, p05 0.91, median 1.00, p95 1.10, p99 1.22, max 1.30; none above 1.3; no re-measurement was needed.
    - Debug, the whole `e2e_scenarios` binary (all 48 tests, side by side as `cargo test` and CI run them), 20 runs in a row while `cargo test --workspace --release --no-run` ran in this lane: 20 of 20 runs passed with all 48 tests; 400 ratios, min 0.80, p05 0.92, median 1.00, p95 1.11, p99 1.14, max 1.23; no re-measurement.
    - Debug, with no other build of this lane running (other lanes were building on the PC): 25 of 25 passed; min 0.88, median 1.00, p99 1.05, max 1.12.
    - Optimized test build (`cargo test --release`; a frame is about 0.35 ms there), 8 runs on a quieter PC and 25 runs right after the workspace build was started: 8 of 8 and 25 of 25 passed; max 1.45 and 1.44, p99 1.22 and 1.15.
    - What the factor would have been before M2-b4 (the measurement of the two breaks below, debug): a frame that walks the selected part's vertices again gives 2.48 to 2.53 in every selected combination; a frame that rebuilds a mode's edge list gives 2.77 to 3.05 in every shaded-edges and wireframe combination. A frame whose part-dependent work equals the window's own work would read about 2.5 (four times the work, against the shared part).
    - 1.6 sits about in the middle on a log scale between the healthy runs (median 1.00, worst 1.45 of 2,560 first measurements, debug and optimized together) and the breaks (at least 2.48). The re-measurement makes a lone burst harmless: of those 2,560 first measurements, none was over 1.6.
  - *Sensitivity, stated.* A part-dependent cost of `c` per frame for the small part passes the budget while (b + 4c) / (b + c) <= 1.6, where `b` is the window's own work per frame, that is while c <= 0.25 b. With the debug frame at about 4 to 6 ms, a per-frame walk below about 1 to 1.5 ms over 78,400 vertices (about 15 ns a vertex) would pass. A walk of every vertex with a transform, as the exact bounds did, costs about 80 ns a vertex in a debug build. The sizes were raised from the brief's example (n = 100 against 200) to n = 280 against 560 for this reason: at n = 200 against 400 the vertex-walk break read only 1.82 to 2.05.
  - *Why the test lives in `tests/e2e_scenarios.rs` and not in `tests/ui_headless.rs`* (both allowed by the brief). In `ui_headless.rs`, run as a whole binary, `io_tab_shows_the_same_sections_in_station_and_backup_mode` failed 2 runs of 5. With this test skipped, it passed 6 of 6. That test runs a station simulation and then clicks the Controller's I/O button after a fixed number of frames. The collision check that every station run starts in the background (M3-b4b) reports the demo station's three contacts (L38 point 1) and opens the Collisions card. When the machine is busy, the check ends after the click and the card replaces the I/O tab. The failure output showed `left: ["LAST RUN", "Run", "I/O"]` against the full I/O layout, with "3 collision(s) in 94 positions checked" on screen. This is a race in that test (it waits for frames, not for the background check), and any extra load can trigger it, CI's included. This package does not change it (another package's test). For the lead: settle the background tasks before the click (`h.settle()` after `wait_for_run`), or let M3-b4c (no tool stub on a station robot without a tool, so no false contacts in the demo station) take the card out of that test's way. `e2e_scenarios.rs` holds one other test that drives the window (SC-M2-17), and it settles its background work.
  - *Test helpers, test-only.* `ui::testkit::Headless` gains `start_orbit` and `end_orbit` (the perf orbit's scripted drag, then the pointer leaves the window), `exact_bounds_walks` (reads `ExactBoundsCache::misses`, which already existed) and `focused_part`. To reuse the perf orbit's settings, `ORBIT_PX` and `ORBIT_FRAMES_CAP` in `ui/perfrun.rs` became `pub(super)`. Nothing runs per frame in the program, and no counter was added: the program counts exactly what it counted before.
  - No network, no child process (D6). Nothing is painted into the 3D view and no window path runs a command's parts itself, so there is no paint-order test, no log-line test and no screenshot for the lead to look at.

## Progress

Done:
- `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part`, with `FrameScene` and `frame_cost_ratio` and the constants `FRAME_COST_TRIANGLES` (156,800), `FRAME_COST_WARM_UP` (3), `FRAME_COST_FRAMES` (15), `FRAME_COST_FACTOR` (1.6) and `FRAME_COST_ATTEMPTS` (3), appended at the end of the file.
- `ui::testkit::Headless::{start_orbit, end_orbit, exact_bounds_walks, focused_part}`; `ui/perfrun.rs` `ORBIT_PX` and `ORBIT_FRAMES_CAP` made `pub(super)`.
- `e2e/scenarios/SC-M2-20-million-triangle-gltf-load-and-orbit.md`: status (the two halves of the box's reading), the CPU half in the scenario block, a table row for the test, and "What this scenario proves".
- docs/testing.md: the bullet "3D view speed and load time" names the CPU test (one sentence). docs/quality.md: one paragraph line under the 1M-triangle budget. Both edits are allowed by the brief.
- Shown to fail, twice, each break made and put back with the Edit tool, in the test's final place (`e2e_scenarios.rs`):
  1. *A frame walks the selected part's vertices again* (M2-b4's first fix taken out: the `reads_marks` gate removed in `ui.rs`, so the 3D view's marks run every frame, and the exact-bounds cache never answering, `self.entries.get(&id).filter(|_| false)` in `modeling.rs`). Result: `test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 47 filtered out; finished in 24.03s`. In each of the 10 selected combinations both the counter and the ratio fired. For example: `small [shaded, selected, still]: frames walked a part's vertices 48 times for its exact bounds`, `large [shaded, selected, still]: frames walked a part's vertices 48 times for its exact bounds`, `[shaded, selected, still]: the large part's median frame costs 2.53 times the small one's at best, in 3 measurements (budget 1.6)`. The ratios were 2.48 to 2.53 and the medians about 10.5 ms against 26 ms. The 10 combinations without a selection stayed at about 1.00 (the marks walk only a focused part).
  2. *A mode's edge list is rebuilt every frame* (in `build_frame`, `std::hint::black_box(geometry::edge_segments(m))` for every item drawn with edges). Result: `test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 47 filtered out; finished in 29.43s`, with exactly the eight shaded-edges and wireframe combinations failing, for example `[shaded_edges, not selected, still]: the large part's median frame costs 2.96 times the small one's at best, in 3 measurements (budget 1.6)` and `[wireframe, selected, orbiting]: the large part's median frame costs 2.83 times the small one's at best, in 3 measurements (budget 1.6)` (2.77 to 2.96). No counter fired: only the ratio sees this one, as the brief expected.
  After the review (see "Review fixes" below), the two checks that replaced the dead edge-segment count were shown to fail the same way, each break made and put back with the Edit tool:
  3. *Every frame drops the renderer's meshes* (`build_frame`: `std::mem::take(&mut self.reset_meshes) || true`). Result: `test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 47 filtered out; finished in 10.05s`, with 720 lines `... a frame dropped the renderer's meshes` (20 combinations, 18 frames, two windows), for example `small [shaded, not selected, still]: a frame dropped the renderer's meshes`.
  4. *Points mode draws the part's edges* (`render::plan::edge_look` answering `Own` for `DisplayMode::Points` too). Result: `test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 47 filtered out; finished in 8.92s`, with 8 lines, the four points combinations in both windows, for example `small [points, not selected, still]: the torus's edges drawn: [true]`.
  Breaks 1 and 2 also failed the test while it was still in `ui_headless.rs` (1.97 to 2.05 for the first and 4.26 to 4.50 for an edge list rebuilt with `Mesh::unique_edges`, at n = 200 against 400). `git diff` before the commit shows only this package's files (`ui.rs` and `modeling.rs` unchanged).

Test runs (this session, Windows, debug test build unless said):
- `cargo test -p openstation-app --test e2e_scenarios sc_m2_20`: `test sc_m2_20_generated_gltf_imports_with_caches_and_fast_picks ... ok`, `test sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part ... ok`, `test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 46 filtered out; finished in 7.96s`.
- `cargo test -p openstation-app`: lib `test result: ok. 527 passed; 0 failed`; api_engine 48, assistant_chat 25, batch_rename 5, collision 15, crash_hook 3, delete_paste_plate 5, diagnostics 4, e2e_scenarios `test result: ok. 48 passed; 0 failed; ... finished in 8.45s`, licence_rule 16, lines_measure 7, local_api_stop 3, m4_signals 7, malformed_files 39, mcp_station 8, multi_rename_pattern 4, network_off 1, network_sites 3, script_output 5, ui_headless `test result: ok. 39 passed; 0 failed`, windows_imports 6, doc 1: 819 passed, 0 failed.
- `cargo clippy -p openstation-app --all-targets -- -D warnings`: clean (`Finished`, exit 0). `cargo fmt --all --check`: clean.
- The flicker series are in "Decisions and assumptions": 25 of 25, 25 of 25, 20 of 20 (whole binary) and 25 of 25 in debug, under another cargo build of this lane where stated; 8 of 8 and 25 of 25 in the optimized test build.

Review fixes (2026-12-24, after the independent review):
- The edge-segment count could never fail: the test fed `render::edges_to_build` its own set of built meshes and inserted each answer into it, so no mesh could be asked for twice. It is removed. In its place, two checks that read the program's state: `SceneFrame::reset_meshes` is false in every frame, and the torus's draw item carries edges in shaded-edges and wireframe and in no other mode (breaks 3 and 4 above). The notes, the scenario file, docs/quality.md and the texts for progress, the box and the roadmap now say that a per-frame edge-list rebuild on the CPU is caught by the ratio only.
- The doc comments' reference "docs/decisions.md, package M2-b5a" is kept; the docs round must add the decisions entry under that name (see "Decisions and assumptions").
- The notes, the scenario row and the test's doc comment now say that a headless frame stops before `refresh_measures` and the overlays painted after the scene, which the test does not cover, and why they draw nothing of the part in the measured state.
- The ratio's code, sizes and factor are unchanged, so the flicker series above still stand; the test was run again after the fix (Test runs).

Stubbed: nothing.

[UNVERIFIED]:
- Linux and macOS: the test is portable (std threads and `Instant` only, no platform call, no absolute time, only same-run ratios), but it ran only on Windows in this session. CI runs it on all three systems at integration, and the box waits for that run.
- CI's shared runners: the healthy spread was measured on this PC only. If a runner reads over 1.6 three times in a row in one combination, the test reports all three measurements and the table of medians in its failure message.
- The breaks were measured in the debug build only (an optimized build of the app's tests takes about 14 minutes here). In the optimized build only the healthy spread was measured.

How to run what exists:
- `cargo test -p openstation-app --test e2e_scenarios sc_m2_20_a_frame -- --nocapture` (about 8 to 15 s in a debug build; prints the median frames of both windows and their ratio for all 20 combinations).
- The window half: `openstation.cmd perf` / `./openstation.sh perf` (the lead's, on a real GPU).

Progress text for docs/progress.md (the round's entry):

```
- M2-b5a: SC-M2-20's CPU half: `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part`
  runs two headless windows (torus of 156,800 and of 627,200 triangles),
  all 20 combinations of display mode x selected x orbiting; counts per
  frame (no mesh handed over again, the renderer's meshes never dropped,
  edge list and pick tree never rebuilt, no exact-bounds walk; edges drawn
  in shaded-edges and wireframe only) and a same-run ratio of median
  frames <= 1.6 (re-measured at most twice when over; the only check that
  sees an edge list built again on the CPU). Overlays painted after the
  scene are not run headless and not covered. Shown to
  fail on a per-frame vertex walk (2.48-2.53, and the counter) and on a
  per-frame edge list (2.77-2.96, ratio only). Healthy spread on Windows,
  debug, under a concurrent build: max 1.30 (500 ratios), whole binary max
  1.23 (400); optimized max 1.45. Linux/macOS: CI at integration.
```

## Boxes

Claimed, for the lead to tick after the CI run on all three systems: the M2 box "A ≥1M-triangle glTF loads in under 5 s and orbits smoothly at 60 fps (budgets in [../quality.md](../quality.md))." This test is the second half of the reading the box needs (L16, L39 point 2): a budget for the per-frame CPU work that runs as a test on Windows, Linux and macOS. It passes here (Windows). The first half is the lead's `openstation.cmd perf` of 2026-12-24 (both models passed, L39 point 1). Proving test: `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part`.

Text for the box's note in docs/milestones/m2-3d-station.md:

```
*2026-12-24 (M2-b5a): the reading's second half, the per-frame CPU work as
a test on Windows, Linux and macOS
(`tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part`):
in every display mode, selected and not, orbiting and still, a window frame
hands the part over only once, never rebuilds its edge list or pick tree and
never walks it for exact bounds (counted), and a part four times larger
costs at most 1.6 times as much per frame (same-run ratio, no absolute
time; it also catches an edge list built again on the CPU). The overlays
painted after the scene are not run without a renderer and not covered. Ticked with <<LEAD: CI run id>> green on all three systems,
with the window half of 2026-12-24 (optimized build, vsync off: both
1M-triangle models passed). On-screen 60 fps at a 60 Hz display, other
graphics cards, and the frame timing on macOS and Linux [UNVERIFIED].*
```

## Roadmap rows

Add this row:

| 1M-triangle CPU half: in every display mode, selected or not, orbiting or still, a frame hands the part over only once and never rebuilds its edge list or pick tree or walks it for exact bounds (counted), and a part four times larger costs at most 1.6 times as much per frame (same-run ratio) | M2 | SC-M2-20 | `tests/e2e_scenarios.rs::sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part` (CI on all three systems) |
