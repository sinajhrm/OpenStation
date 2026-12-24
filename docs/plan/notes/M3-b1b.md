# M3-b1b - kine::collide: shapes, signed-volumes GJK, TriMesh over the shared BVH

Package notes for the integration step (brief: `docs/plan/m3-collision.md`, sections "Shapes", "AABB and BVH", "GJK distance with signed volumes" and the package M3-b1b; decision D5).
Files changed: new `crates/kine/src/collide/{mod,aabb,shape,gjk,trimesh,testkit}.rs`; `crates/kine/src/lib.rs` (the module line `pub mod collide;` and the status paragraph). Nothing in `path.rs`, `motion.rs` or `ik.rs`. No crate added.

## Changelog

- Internal: `kine::collide`, the geometry the collision check will be built on. Convex polytopes for robot links and tools, a GJK distance query (signed-volumes sub-algorithm) that returns an upper bound, a lower bound and the nearest points, and triangle-mesh parts tested triangle by triangle through the mesh's shared BVH, with a box query, a closedness flag and an inside test. Nothing changes for users yet: the scene, the matrix, contact times and the window come with M3-b2 to M3-b4b.

## User guide

Nothing user-facing.

## Decisions and assumptions

For `docs/decisions.md`. The A-number is assigned at integration (the brief asks for one collision assumption entry; the tolerances below belong to it).

1. **Collision tolerances are OpenStation's choices** (`// ASSUMPTION:` at the constants in `crates/kine/src/collide/gjk.rs` and `crates/kine/src/collide/trimesh.rs`).
   - GJK: `EPS_TOL` = 1e-14, `EPS_REL` = 1e-6, at most 64 support evaluations (`MAX_ITERATIONS`). Source for the tests they belong to: Montanari, Petrinic, Barbieri, "Improving the GJK algorithm for faster and more reliable distance queries between convex objects", ACM TOG 36(3) 2017, p. 4, eq. 9 and 10, which gives only the usual range of eq. 9's tolerance ("within 10^-8 and machine precision"); the numbers are the brief's.
   - What `EPS_TOL` means in millimetres: eq. 9 reports contact when `|v| <= 1e-7 x` the largest `|w|` of the simplex, so two shapes spread over 1 m count as touching below about 1e-4 mm. That is 100 times under the brief's contact tolerance of 0.01 mm.
   - Inside test: hits nearer than 1e-9 mm are the point on the surface (not counted); a ray within 1e-9 mm of a triangle edge is not trusted. Both from the brief. Added here: the same margin as a share of the triangle (1e-9 of a barycentric weight, so a large triangle far from the origin keeps a margin above rounding), a ray within a sine of 1e-12 of a triangle's plane counts as parallel (in the plane: not trusted; beside it: a miss), and four fixed cast directions.
   - `F32_PAD_MM` = 1e-3 mm at every f32/f64 crossing, from the brief.
2. **The sub-algorithm is the brief's generalisation of the paper, not the paper's pseudo-code** (brief Fact 16): every facet or edge whose sign test is not a strict match is searched, the one without the newest vertex included, and the nearest candidate wins. The formulas are derived from barycentric coordinates and checked by the oracle tests below; the module comment of `gjk.rs` says so and warns against narrowing the loops. The S3D unit test fails when the facet without the newest vertex is left out (tried, see Progress).
3. **GJK starts from a one-vertex simplex**, the difference of the two shapes' `any_point`, with weight 1. The brief's step 1 names only the start direction; a simplex is needed so that an exit on the first support evaluation has witness points.
4. **`GjkResult::lower_bound` is not always within 1e-12 of `distance`.** It is on an eq. 10 exit. Very near contact (shapes 0.15 mm apart, 300 mm across) rounding limits how well `v` can be known, and the walk ends on the duplicate-vertex exit a little earlier: the worst case in the test battery is 1.4e-9 relative. After the monotonicity guard or the iteration cap it can be lower still. It is always a valid lower bound; the field's doc says this. For M3-b2: step conservative advancement by `lower_bound`, as planned, and do not assume the two bounds are equal.
5. **`TriMesh::distance_to` finds a triangle only when it is nearer than `upper`** (strictly; the brief writes "<= upper"). At exactly `upper` the walk has already pruned, and returns `upper` with `MeshDistance::NO_TRIANGLE`. The witness points are NaN in that case, so a caller that forgets to check `found()` cannot use them silently. A NaN `upper` means no limit; a negative one is taken as 0.
6. **Closed means: every undirected edge, by vertex index, is used by exactly two triangles** (as the brief specifies). A triangle that names a vertex twice makes the mesh open. Consequence to know in M3-b3: a part whose faces do not share their vertices (each triangle with its own three vertices) counts as open, so a piece wholly inside it is not reported. The repository's generated shapes (`Mesh::cuboid`, `Mesh::capped_cylinder`) share vertices; whether an imported part does depends on its importer and was not checked here.
7. **The inside test gives up as "outside" when all four casts pass at an edge.** That needs a point from which four fixed, unrelated directions each run into an edge or corner; it is built on purpose in one test (`contains_gives_up_as_outside_when_every_cast_is_unsure`) and pinned there. The directions are short binary fractions (exact in f32) near the corners of a tetrahedron, in place of the brief's example "(0.5773, 0.5774, 0.5775)", so that the test can put mesh corners exactly on the rays. A point on the surface may come out either way; the in-contact rule pairs the test with a distance.
8. **Padding at the f32/f64 boundary.** The brief's 1e-3 mm is applied to query boxes and to node boxes. The conversions are already safe without it, and the code says why: f32 widens to f64 exactly, and narrowing rounds to the nearest f32, which never moves a value across an f32 it was on the right side of. So the broad-phase property test cannot be made to fail by removing the padding; it fails when the query box is shrunk by 1e-4 mm (tried).
9. **`Aabb::inflate` takes a negative or NaN radius as 0**, so a box is never inside-out.
10. **`ConvexPolytope::from_mesh` takes every vertex of the mesh**, widened from f32. For the generated primitives this hull differs from the drawn mesh by rounding only: the f32 corners of a frustum's cap are not exactly in one plane, which moved one distance by 6e-7 mm in a test. Far below the contact tolerance; noted so nobody hunts for it.
11. **One test-only file beyond the brief's list:** `collide/testkit.rs` (`#[cfg(test)]`) holds the brute-force oracle shared by the GJK and the mesh tests.

Public items added (all new, nothing changed or removed): `kine::collide::{Aabb, F32_PAD_MM, ConvexPolytope, Support, Placed, Tri, GjkResult, distance, TriMesh, MeshDistance}`; in the submodules also `aabb::Aabb::{from_points, from_f32, union, inflate, overlaps, distance, corners, transformed, to_f32_padded}`, `shape::ConvexPolytope::{new, from_mesh, support, aabb, vertices}`, `shape::Placed::aabb`, `shape::Tri::aabb`, `gjk::{EPS_TOL, EPS_REL, MAX_ITERATIONS, iteration_cap_hits}`, `trimesh::TriMesh::{new, mesh, aabb, triangle_count, triangle, is_closed, query_aabb, contains, distance_to}`, `trimesh::MeshDistance::{NO_TRIANGLE, found}`. Beyond the brief's signatures: `corners`, `from_f32`, `to_f32_padded`, `vertices`, `Placed::aabb` (the brief's "six support calls"), `Tri::aabb`, the three GJK constants, `iteration_cap_hits` (the brief's debug counter), `TriMesh::{mesh, aabb, triangle_count, triangle, query_aabb}` and `MeshDistance::{NO_TRIANGLE, found}`.

No RAPID rule, RWS endpoint, robot datum or file format is used.

## Progress

**Done**
- `aabb.rs`: `Aabb` in f64 with `from_points`, `union`, `inflate`, `overlaps` (closed intervals), `distance` (Euclidean gap), `transformed` (box of the 8 moved corners), and the two f32 crossings.
- `shape.rs`: `Support`, `ConvexPolytope` (vertices only, no hull algorithm; ties and a zero or NaN direction give the lowest index), `Placed` (support through the pose, exact box by six support calls), `Tri`.
- `gjk.rs`: `distance()` with S1D, S2D and S3D as the brief derives them, eq. 9 and eq. 10 exits, the duplicate-vertex exit, the monotonicity guard, the 64-evaluation cap with its counter, witness points, upper and lower bound.
- `trimesh.rs`: `TriMesh::new(Arc<Mesh>)` over `mesh.bvh()` (the mesh's own cached tree, D5; no tree and no mesh copy in kine), `is_closed`, `contains` (ray parity through `for_each_near`), `distance_to` (branch and bound with GJK per triangle, a lower bound by contract), `query_aabb` (the broad phase).
- `lib.rs`: module line and status paragraph.

**Tests** (all in `crates/kine/src/collide/`, 41 new):
- Every test the brief names: `s1d_both_vertex_regions_and_edge`, `s2d_every_region_of_a_triangle`, `s3d_inside_and_each_facet`, `separated_boxes_distance_is_exact`, `touching_faces_give_zero`, `overlapping_boxes_intersect`, `identical_shapes_intersect`, `needle_and_zero_area_triangles`, `duplicate_vertices`, `far_from_origin_1e5`, `parallel_edges_witnesses_on_both`, `segment_through_triangle_interior`, `gjk_never_hits_the_iteration_cap_in_tests`, proptest `gjk_matches_brute_force_on_tetrahedra_triangles_segments_points`, proptest `gjk_lower_bound_never_exceeds_true_distance`, proptest `trimesh_broad_phase_never_drops_a_touching_triangle`, proptest `mesh_distance_matches_brute_force`, `mesh_distance_with_upper_bound_returns_a_lower_bound`, `cuboid_is_closed_plate_with_hole_open_when_cut`, `contains_by_parity_inside_outside_and_on_edge`, `empty_mesh_is_refused`.
- Added: proptest `gjk_matches_brute_force_under_poses` (through `Placed` and `Tri`), proptest `gjk_matches_brute_force_on_boxes` (8-corner boxes, often resting on the other shape's faces; the oracle cuts the box into six tetrahedra), `frustum_against_triangles_matches_brute_force` (a 58-vertex link-sized frustum at robot size against 400 triangles; the oracle cuts it into 84 tetrahedra), `flat_final_simplex_near_the_origin`, `s2d_of_a_triangle_without_area_searches_its_edges`, `compare_signs_is_strict`, `oracle_helpers_agree_with_hand_values` (the oracle itself on cases worked by hand), proptest `contains_matches_the_solid_for_random_points` (a box, a 28-sided cylinder and a plate with a hole, whose insides are known in closed form), `contains_gives_up_as_outside_when_every_cast_is_unsure`, `ray_against_one_triangle`, `mesh_distance_to_placed_prisms_touching_and_through_a_hole` (a torch through a plate's hole touches nothing), `the_shared_bvh_is_the_mesh_s_own`, and the `aabb` and `shape` unit tests.
- **The oracle** (`testkit.rs`, sharing no code with GJK): distance = the smallest of vertex against face (Ericson's closest point on a triangle) and edge against edge (closest points of two segments); overlap = the separating-axis test over face normals and edge cross products. The axis test only claims an overlap it can prove: when two shapes lie in one plane the plane's normal is among the axes with a gap of zero.
- **The band, and where it differs from the brief's "1e-6 mm".** GJK reports contact below 1e-7 of the shapes' spread (`EPS_TOL`). The brief's band of 1e-6 mm is therefore used with coordinates within +/-2.5 mm (spread under 8.7 mm), in the test the brief names. The same test also runs every case scaled by 400 (robot size) with the band scaled by 400, and the tests with poses (spread up to 19 mm) use 4e-6 mm. Outside the band the answers must agree: apart means not intersecting and the distance within 1e-9 mm (times the scale); overlap means intersecting. Inside it only the distance has to agree, within twice the band.
- **The iteration cap, test by test.** `gjk::iteration_cap_hits()` counts for the whole process, and tests run side by side, so one test reading it once does not cover the others. In test builds `distance()` also counts per thread (`gjk::cap_hits_on_this_thread`, `#[cfg(test)]`, not in the public interface). A test reads it before and after its queries, and the difference is exactly its own walks. The three mesh tests that call `TriMesh::distance_to` (`mesh_distance_matches_brute_force` per case, `mesh_distance_with_upper_bound_returns_a_lower_bound`, `mesh_distance_to_placed_prisms_touching_and_through_a_hole`) require no cap hit this way, since `MeshDistance` does not carry the iteration counts of the triangles it tried. `gjk_never_hits_the_iteration_cap_in_tests` requires it for its battery and keeps the process-wide check. The GJK tests check `iterations < MAX_ITERATIONS` on every result, as before.
- **The lower bound is tested on walks cut short.** On a finished walk the two bounds coincide, so a wrong lower bound would not show. `gjk_lower_bound_never_exceeds_true_distance` also stops the walk after 1 to 5 support evaluations (private `walk(a, b, cap)`) and requires the bounds to bracket the oracle there.

**The tests can fail** (each change made, run, and taken back):
- S3D without the facet that lacks the newest vertex: `s3d_inside_and_each_facet` failed ("facet without vertex 0").
- Lower bound replaced by `|v|`: `gjk_lower_bound_never_exceeds_true_distance` failed ("cut at 1: lower bound 0.559... above the oracle 0.198...") and so did `separated_boxes_distance_is_exact`. Before the cut-short walks were added this change passed every test; that is why they were added.
- Unsure ray hits counted as crossings: `contains_by_parity_inside_outside_and_on_edge` and `contains_gives_up_as_outside_when_every_cast_is_unsure` failed.
- Broad-phase box shrunk by 1e-4 mm and BVH bound in `distance_to` multiplied by 1.5: `trimesh_broad_phase_never_drops_a_touching_triangle` ("triangle 0 reaches into ... but was dropped"), `mesh_distance_matches_brute_force` and `mesh_distance_with_upper_bound_returns_a_lower_bound` failed.
- Every query of 3 or more support evaluations counted as a cap hit (answers unchanged): exactly the four tests that check the count failed, each on that check: the three mesh tests ("a GJK walk hit the cap", "a GJK walk inside distance_to hit the iteration cap") and `gjk_never_hits_the_iteration_cap_in_tests`.

**Measured** (Windows, debug build; printed by temporary lines in the tests, since removed):
- Battery of `gjk_never_hits_the_iteration_cap_in_tests`: 12 000 queries (28-sided frustums, boxes, triangles), 1695 touching, the longest used 18 support evaluations (cap 64), worst lower bound 1.4e-9 relative under the distance. The test asserts fewer than 32 evaluations and every lower bound within 1e-6 relative.
- `frustum_against_triangles_matches_brute_force`: 307 of 400 cases clearly apart; largest difference to the oracle 2.8e-13 mm; lower bound at most 5.5e-12 mm under it; at most 11 support evaluations.

**Verified**
- `cargo test -p kine -p virtual-controller --offline --target x86_64-pc-windows-msvc`:
  - kine unit tests: `test result: ok. 114 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.14s` (73 before this package, 41 new)
  - kine `ik_conf`: `test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.66s`
  - kine `motion_limits`: `test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.70s`
  - virtual-controller: `test result: ok. 46 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s`
- The property tests at 300 000 cases each (`PROPTEST_CASES=300000 cargo test -p kine --lib --offline --target x86_64-pc-windows-msvc collide`): `test result: ok. 41 passed; 0 failed; 0 ignored; 0 measured; 73 filtered out; finished in 282.08s`. The default is 256 cases each. This run includes the per-case cap check of the mesh property test: no walk inside `distance_to` reached the cap in 300 000 random meshes.
- `cargo clippy -p kine -p virtual-controller --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings`: clean (exit 0).
- `cargo fmt --all --check`: clean (exit 0).
- `cargo doc -p kine --no-deps` with `RUSTDOCFLAGS=-D warnings`: clean (exit 0).

**Stubbed**
- Nothing the brief lists for M3-b1b is left out.

**[UNVERIFIED]**
- `openstation-app` was not built or tested (small-crate lane). The change is additive: one new public module in `kine`, no existing item touched.
- Linux and macOS: the tests are pure Rust and run in CI on all three systems; not run here. Two tests use a fixed-seed generator whose poses go through `sin` and `cos`; their thresholds leave wide margins (18 against 32 evaluations, 1.4e-9 against 1e-6, 2.8e-13 against 1e-9 mm), so a last-bit difference between systems does not matter.
- Speed. Nothing is measured in an optimized build; the brief has M3-b2's bench do that.
- The robustness of the sub-algorithm rests on the oracle tests (brief, "Risks"): they pass at 300 000 random cases per property, with shapes of up to 58 vertices. That is evidence, not a proof.

**How to run**
`cargo test -p kine collide` (add `--offline --target x86_64-pc-windows-msvc` on this PC). `PROPTEST_CASES=<n>` runs the seven property tests longer.

## Boxes

None. The M3 collision box ("Scripted interference scene reports the expected collision pair and contact time.") is closed at the core level by M3-b2 and ticked with M3-b4a's scenario.

## Roadmap rows

None (internal, no user-facing feature or scenario).
