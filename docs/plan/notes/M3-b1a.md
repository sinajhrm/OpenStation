# M3-b1a - station-model BVH: AABB and nearest queries, cached on Mesh

Package notes for the integration step (brief: `docs/plan/m3-collision.md`, section "AABB and BVH" and the package M3-b1a; build rule from `docs/plan/m2-perf.md` section 2; decision D5).
Files changed: `crates/station-model/src/bvh.rs` (new), `crates/station-model/src/mesh.rs`, `crates/station-model/src/lib.rs` (the module line `pub mod bvh;` only). Nothing under `crates/station-model/src/step/` (another lane works there).

## Changelog

- Internal: one triangle tree (BVH) per mesh in `station-model`, built on first use and cached on the mesh, with a box query and a nearest-first query. Picking and the coming collision checks will share it (decision D5). Nothing changes for users yet.

## User guide

Nothing user-facing.

## Decisions and assumptions

For `docs/decisions.md`:

1. "One BVH in station-model, shared by picking and collisions (D5); AABB and nearest queries added by M3-b1a." (the line the brief asks for)
2. **Build rule as `docs/plan/m2-perf.md` section 2 specifies it:** centroid median split on the longest axis of the centroid bounds (`select_nth_unstable_by` with `f32::total_cmp`), a leaf at 4 triangles or fewer or at depth 48, iterative with an explicit stack, node boxes the exact `f32` min/max of their triangles' vertices. The tests check every one of these properties on the built tree (`check_structure` in `bvh.rs`).
3. **`Mesh` equality and `Debug` ignore the cache.** `PartialEq` compares positions, triangles and outline; `Debug` prints exactly what the derived impl printed before (`Mesh { positions, triangles, outline }`). Clones share a built tree (`Arc`). `append_transformed` resets the cache on success and leaves it on failure (the mesh itself is unchanged on failure). `scaled` goes through `Mesh::new`, so it starts with no tree; `with_outline` keeps the tree (the triangles do not change).
4. **Input a `Mesh` never has is left out, never a panic:** `Bvh::build` is public and takes raw slices, so a triangle that names a missing vertex or has a non-finite corner is left out of the tree, and so are triangles past index 2^31 - 1 (so every node and triangle index fits a `u32`). No triangles give an empty tree (`node_count() == 0`) that answers every query with nothing.
5. **`for_each_near` follows this package's brief, not the older shape in `m2-perf.md`.** m2-perf section 2 writes `for_each_near(lower_bound: impl Fn, visit)`; m3-collision (the newer, reconciled brief for this package) writes `for_each_near(start_best: f64, lower_bound: impl FnMut, visit: impl FnMut)`. Built as m3-collision says. `best` becomes the value `visit` returns (not the minimum of it), which is what the ray-parity walk of M3-b1b needs (its visitor always returns `+inf`); test `for_each_near_with_an_infinite_visitor_walks_every_unpruned_box`. A NaN bound never prunes. **For the integrator:** `docs/plan/m2-perf.md` section 2 should be brought in line (signature with `start_best` and `FnMut`).
6. **`Node` stays private** (m2-perf shows `pub struct Node` with public `min`/`max`; m3-collision shows a private struct). Nothing outside the module needs it; M2-b2's `ray_nearest` lives in the same module.
7. **Not in this package (M2-b2 owns them, as both briefs say):** `ray_nearest` and the picking switch, the `bounds` and `edges` caches on `Mesh`, `Arc<Mesh>` in `Station` and `Station::mesh_arc`. The lead note restates D5 ("ray, AABB and nearest queries"); the ray query is M2-b2's, written to its bit-identical rule, so it is not started here.

No `// ASSUMPTION:` was added: the package uses no RAPID rule, RWS endpoint, robot datum or file format.

## Progress

**Done**
- `crates/station-model/src/bvh.rs`: `Bvh::build`, `node_count`, `query_aabb`, `for_each_near`, a `Debug` that prints node and triangle counts only; module doc (one BVH for picking and collisions, D5; build rule; f32 boxes padded by the caller).
- `crates/station-model/src/mesh.rs`: field `bvh: OnceLock<Arc<Bvh>>`, `Mesh::bvh()` (get or build), `Mesh::bvh_if_built()` (never blocks), hand-written `PartialEq` and `Debug`, reset in `append_transformed`.
- Tests (station-model unit tests): proptest `bvh_query_aabb_is_a_superset_of_brute_force` (also: no triangle returned twice, every index valid); proptest `bvh_for_each_near_finds_the_brute_force_nearest` (point-to-triangle distance as the visitor, node boxes padded by 1e-3 as kine will; the result equals the linear scan exactly); `bvh_leaves_hold_at_most_four_triangles_and_every_triangle_once` (also: exact leaf boxes, inner boxes the exact union of their children, every node reached once); `bvh_of_identical_centroids_terminates` (1000 triangles turned about a common centroid, and the same triangle 1000 times); `mesh_equality_ignores_the_bvh_cache` (also: clones share the tree); `append_transformed_resets_the_bvh` (also: a failed append keeps the tree); plus `for_each_near_prunes_far_nodes` (at most 64 of 1600 triangles visited; a start bound below every distance visits none), `for_each_near_with_an_infinite_visitor_walks_every_unpruned_box`, `empty_and_invalid_input_build_without_panicking`.
- The tests can fail: with `query_aabb` pushing only the first child and `for_each_near` pruning at half the best value (made, run, taken back), 5 of the 9 tests failed, both proptests among them (`triangle 4 overlaps the query but was not returned`; the nearest proptest's equality assertion).

**Stubbed**
- Nothing the brief lists for M3-b1a is left out.

**Verified** (Windows, debug)
- `cargo test -p station-model -p kine -p viewport -p virtual-controller --offline --target x86_64-pc-windows-msvc`:
  - station-model: `test result: ok. 122 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.06s`
  - kine: `test result: ok. 73 passed; 0 failed; ...` (unit), `test result: ok. 10 passed; ...` (ik_conf), `test result: ok. 6 passed; ...` (motion_limits)
  - viewport: `test result: ok. 35 passed; 0 failed; ...`
  - virtual-controller: `test result: ok. 46 passed; 0 failed; ...`
- `cargo clippy -p station-model -p kine -p viewport -p virtual-controller --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: clean (exit 0).
- `cargo fmt --all --check`: clean (exit 0).

**[UNVERIFIED]**
- `openstation-app` was not built or tested (small-crate lane). The change is additive for other crates: `Mesh` keeps `Clone`, `Default`, `PartialEq` and the same `Debug` text; it gains a private `OnceLock<Arc<Bvh>>` field (the type stays `Send + Sync`) and two methods. No public item was changed or removed.
- Linux and macOS (CI runs these tests on all three systems).
- The budget "BVH build for 200 000 triangles: <= 100 ms optimized" was not measured here; the brief has M3-b2 (bench) and M3-b3 measure it.

**How to run**
`cargo test -p station-model bvh` (add `--offline --target x86_64-pc-windows-msvc` on this PC); `PROPTEST_CASES=<n>` runs the two property tests longer.

## Boxes

None (the collision acceptance box is closed by M3-b2 at the core level and ticked with M3-b4a's scenario).

## Roadmap rows

None (internal, no user-facing feature or scenario).
