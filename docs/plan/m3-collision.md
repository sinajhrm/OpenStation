# M3 collision core - brief

**Packages:** M3-b (split below into M3-b1a, M3-b1b, M3-b2, M3-b3, M3-b4a, M3-b4b) - **Closes:** M3 acceptance "Scripted interference scene reports the expected collision pair and contact time." and the M3 scope line "Collision checking: AABB broad phase + convex hull / GJK narrow phase; user-configurable collision matrix; on-contact highlight and event log." - **Researched:** 2026-12-23

**Reconciled with the plan 2026-12-23:** collisions now use the one BVH in `station-model` (cached on `Mesh`, with AABB and nearest queries added here) and the robot's convex pieces from `station_model::robots::shell_pieces`, the private mesh cache and the `robot.rs` migration are gone, the live highlight and the automatic check after station runs are in scope, the `.ostation` version is taken at integration, commands carry a `kind`, CI coverage is stated, and the packages are split so each ends compiling and tested.

**Checked by a second pass 2026-12-23:** 15 facts confirmed (14 external, each quote found on the cited page of the PDF or web page opened again, plus the repository group), 0 corrected, 0 moved to unverified. The second pass did find and fix errors in the brief's code claims, tests and design. These are the ones that would have misled a coder:

1. **The scripted scene expected the wrong events.** With θ1 going to 1.0 rad, the tool, Link6, Link5 and Link4 all reach the wall, so a sweep finds 4 events, not one. The tool also **leaves** the 200 mm wall at t = 1.7502 s, so `t_exit` is not `None`. The test expectations are rewritten below; the values were recomputed with a check script.
2. **The sweep would have reported false exits.** Link6's box lies **entirely inside** the closed wall for θ1 in [0.741, 0.821] rad, where it touches no triangle. A triangle-only "in contact" test would report an exit there and then a second entry. The in-contact test is now "distance ≤ clearance + tol OR (closed mesh AND contains a point of the piece)", and the scene tests catch the old behaviour.
3. **The self-collision unit test was impossible.** The scene's Link4 and Link2 boxes never overlap anywhere in the θ3 range (sampled check). The test now uses Link6 against Link4 at θ5 = ±115°, where they do overlap.
4. **E2E SC-M3-02 expected a single event that would not be the only one.** A 60° turn also drives links 6, 5 and 4 into the wall, so "exactly one event" was false. The turn is now 35°, chosen so that only the tool reaches the wall; the expected set comes from the oracle.
5. **CA could step past a contact by a tiny amount.** GJK's `|v|` is an *upper* bound on the distance, so stepping by it is not strictly safe. CA now steps by GJK's lower bound `v·w/|v|`, and `TriMesh::distance_to` must return a lower bound when it stops early.
6. **A mesh cache keyed by `MeshId` could serve another station's mesh.** `MeshId` is a Vec index that restarts at 0 in every new `Station` (`scene.rs:282-285`). The reconciled design has no such cache: the BVH is cached on the `Mesh` itself (D5), and a test still proves that a second station's mesh is used.
7. **Missing pieces a coder would trip on:**
   - Undo needs a new `journal::Step` variant: the journal has no generic state snapshot (`journal.rs:18-92`).
   - The base (`Link(0)`) is never paired with static bodies.
   - `TouchAtHome` applies to robot-internal pairs only.
   - Zero-length sample intervals need a rule.
   - `shape kind=box ... at=` is the **minimum corner**, and the shape gets an automatic name, so the scenario must call `rename`.
   - The M2-perf brief plans a BVH in `station-model`; the plan now has exactly one BVH, there (D5, see "One BVH").
8. **ε_rel = 1e-9 meant a tolerance below rounding.** Eq. (10) then tests a gap of 1e-18 relative, which floating point cannot resolve. ε_rel is now 1e-6, which bounds the distance's relative error by 1e-12.
9. **The brief's sub-algorithm deviates from the paper's Algorithms 3-5.** That is intentional, and it is now stated as such, with the correctness argument (new Fact 16).

## What exists

- `crates/openstation-app/src/collision.rs:43-120` `tool_collisions(station, robot, trajectory, tip_clearance_mm) -> CollisionReport`. It models the tool as a **line segment** from the flange origin to `|TCP| - tip_clearance_mm` along the flange-to-TCP direction (`:52-57`; with no tool, a 50 mm stub along flange Z). It takes at most about 2000 samples of the run (`stride = len/2000`, `:78`), plus the last sample. At each one it computes the flange pose with FK (`:87`) and ray-casts the segment against every visible `Part`, `Fixture` and `Obstacle` mesh with `viewport::pick::ray_mesh` (`:62-77`, `:92-107`). `ray_mesh` is brute force over all triangles (`crates/viewport/src/pick.rs:98`). A hit counts when `h.t <= length`. The report keeps the first hit of each stretch of consecutive hit samples, at most 50 (`:108-117`). `ToolHit { t, object, point }` gives the sample time (not a contact time), the object's name and where the ray enters.
  - What it misses: the robot's links, the tool's volume, contacts between samples (2000 samples over a 300 s run is one sample every 150 ms), self-collision and any matrix. Its cost is samples x parts x triangles (no BVH).
  - Its test, `collision.rs:131-186` `a_tool_through_a_part_is_found_and_a_clear_run_is_clear`, checks the demo run is clear, then puts a 40 mm block 150 mm out along flange Z at the last sample and expects exactly one hit, named "Clamp", with the point on the block.
- UI: `ui/simview.rs:57-108` is the "Check" card in the station Simulation tab (hint, button, list of hits with Show, which sets `play_t`). `ui/simview.rs:130-150` `check_collisions()` calls it with `tip = 5.0`, **directly, not through the engine** (the ribbon sends `Act::Collisions`, `ribbon.rs:870`). There is no engine command for it today, which breaks the house rule; M3-b4a fixes it. The ribbon button is at `ui/ribbon.rs:860-871` and is **disabled for backups** (`has_run && !cell`). `ui.rs:313-314` holds `collisions: Option<CollisionReport>`. `ui.rs:763` is `--demo-menu collisions`. The i18n strings are `i18n.rs:1650-1651` and `1739-1743`; the hint says "The robot's arm is not checked."
- Decisions log: the "Tool collisions (`collision.rs`)" entry (grep `Tool collisions` in `docs/decisions.md`, about line 2214) records the segment, the 2000 samples, ray tests, 50 hits, and "The 5 mm and 50 mm are OpenStation's choices."
- `crates/kine` has no collision code. `kine/src/lib.rs:40` says "Collision checks are still open". The crate description already says "Kinematics, motion generation, collision" (`kine/Cargo.toml:3`). Its dependencies are `glam 0.34.3` and `station-model`; `proptest` is a dev-dependency. There is no `tests/` folder.
- Geometry available:
  - Robot shells today: `openstation-app/src/robot.rs:198-253` `link_shells() -> [Mesh; 7]` builds base plus links 1-6, each a `merge` of **convex primitives**: `Mesh::cuboid` and `Mesh::capped_cylinder` (frustums, 28 segments). They are modelled at the zero pose in robot-base coordinates, "so `fk::link_transforms` poses them directly" (`robot.rs:192-196`). They are marked visual approximations (`robot.rs:4-10`).
  - Robot shells after M2-d2/M2-d3 (`docs/plan/m2-robots.md`, D4): `link_shells` is removed; `station_model::robots::shell_pieces(desc) -> [Vec<Mesh>; 7]` returns the convex primitives per link (same cuboids and 28-segment frustums, zero pose, robot-base frame), and `shells(desc) -> [Mesh; 7]` merges them for display. `RobotInstance` gains `description: &'static RobotDescription`. This brief uses `shell_pieces` and never edits the shell code.
  - Tool: `ToolDef::mesh()` (`robot.rs:112-129`) is a disc r=55 (0 to 15 mm, 28 segments), then, **only when |TCP| > 30 mm** (`robot.rs:122`), a body frustum r 24 to 20 out to 80 % of the way from z=15 to the TCP and a tip frustum r 20 to 3 out to the TCP, both with **24 segments** (`robot.rs:125-126`). All are convex and lie on the flange-origin-to-TCP line. (The doc comment mentions a block marking the TCP's X direction; the code does not add one.) The tool object is a child of link 6, placed at `fk::flange_pose(model, [0;6])` (`robot.rs:351-359`).
  - Backups: `AppState::from_backup` spawns the IRB 4600 at `cell.base` with **no tool** (`state.rs:237-242`, `robot.rs:296`). A backup check therefore uses the 50 mm stub unless the user mounts a station tool. The RAPID `tooldata` each move uses is not read.
  - Parts: `station_model::mesh::Mesh` is indexed `f32` triangles, validated finite (`mesh.rs:206-247`), with `Aabb` in f32 (`mesh.rs:77-158`). STEP and SAT parts are non-convex (plates with holes).
  - Meshes: `Station::add_mesh` pushes onto a `Vec` and returns `MeshId(index)` (`scene.rs:282-285`). There is no `mesh_mut` and no removal, so a mesh never changes within one `Station`. A **new** `Station` (new station, open, `from_backup`), however, starts again at index 0. A cache keyed by `MeshId` alone is therefore unsafe across stations.
  - `shape kind=box size=X,Y,Z at=P` builds `Mesh::cuboid(0, size)` (`station-model/src/shapes.rs:165-166`) placed at `Pose::from_translation(at)`, so `at` is the box's **minimum corner**. The object is an `ObjectKind::Part` with an automatic name (`api/commands.rs:2948-2954`), renamed with `rename name=<it> to=Wall`.
  - Scene: `Station::world_pose`, `objects()` and `ObjectKind::{Robot, RobotLink, Tool, Part, Fixture, Obstacle, WorkObject}` (`scene.rs:154-171`).
- Kinematics: `kine::fk::link_transforms(model, q) -> [Pose; 7]`, where entry i maps zero-pose geometry of link i into the posed robot in base coordinates (`fk.rs:25-40`). `JointAxis { direction, anchor }` is in base coordinates at the zero pose (`model.rs:17-22`). The IRB 4600 anchors are (0,0,0), (175,0,495), (175,0,1590), (175,0,1765), (1445,0,1765) and (1445,0,1765) (`model.rs:153-178`, `224-266`).
- Runs: `virtual_controller::exec::TrajSample { t, joints }` (`exec.rs:110-115`), sampled every `sample_dt = 0.02` s by default (`exec.rs:97`). Joint moves are `JointMove::sample` at each step (`exec.rs:1377-1404`). Playback interpolates **linearly in joint space** between samples (`program.rs:1247-1270` `joints_at`); a span ≤ `f64::EPSILON` returns the later sample (`program.rs:1259-1261`). Sample spacing is not uniform: a move's last sample is clamped to its duration (`exec.rs:1392`, `.min(duration)`), so intervals shorter than 20 ms occur, and a zero-length interval must be handled (see Approach). The last run is `AppAutomation::last_sim` (`hook.rs:37`) for station and backup alike.
- Parallelism: `jobs::par_map(items, f)` uses std scoped threads with results in order (`jobs.rs:77`). Background tasks with progress and Cancel are in `ui/tasks.rs`.
- Highlight hooks: object colour tinting for selected and hover is in `ui.rs:1979-1996`.
- Colour roles:
  - `enum Role` is at `look.rs:293-330`; `ROLES = 18` at `look.rs:333`; `Role::ALL` at `:337`.
  - They are **line** colours ("The colours lines take").
  - Each role's slot is its enum discriminant (`look.rs:391-393`), and `scheme_color` matches on every role (`look.rs:399`).
  - Settings save colours by role **id** (`lines.color.<id>`, `look.rs:665-668`), so appending a variant at the end of the enum keeps old settings files valid.
- Undo: `journal::Step` (`journal.rs:18-92`) is a closed list of reversible operations: object and target poses, names, meshes, inserts and removals, `Program`, `RobotTool`, `Batch`, plus backup undo and redo. There is no generic state snapshot, so a collision-matrix edit needs a new variant.
- Event log: `ui/controller.rs:29-36` `VcEvent { at_s, text, warn }` in `VcState.events` (500 kept), filled by `log_status`, cleared by `VcAct::ClearLog`.
- Engine: no command contains "collision". Related ones are `simulate`, `reach.check`, `program.check` (`api/commands.rs:711-742`). `refs::objects` resolves names and globs over **all** station objects, links included. Its `all` covers only movable kinds (parts and work objects), and `@sel` covers the selection (`api/refs.rs:376-412`). `shape kind=box size= at=` creates a **Part** (not an obstacle; `commands.rs:661-677`, `2953`). No engine command mounts a tool; tests call `RobotInstance::set_tool`.
- Station file: `archive.rs:27-46` is at version 4. A newer version is written **only when a newer feature is used** (`archive.rs:349-362`). Objects are saved with their old id and remapped on load (`archive.rs:129-133`, `551`, `584`).
- `measure.rs:989-1031` `closest_on_triangle` is Ericson's point-triangle routine in the app; it is useful as a test oracle pattern.
- Scenario ids: only `e2e/scenarios/SC-M3-01-jog-robot-via-hook.md` exists for M3. The M3-a brief (`docs/plan/m3-tests-motion.md:553`) starts its ids at SC-M3-10 and leaves SC-M3-02 to this package.
- Another brief: `docs/plan/m2-perf.md` section 2 (M2-b2) plans `crates/station-model/src/bvh.rs`. It is a triangle BVH (median split, leaves of ≤ 4, iterative, f32 node boxes) cached per mesh in a `OnceLock` (`Mesh::bvh()`), with a ray query, plus `Station` meshes held as `Arc<Mesh>` with `Station::mesh_arc(id)`. The plan keeps exactly one BVH, that one (D5); this brief adds its AABB and nearest queries (see Approach, "One BVH").
- CI: `.github/workflows/ci.yml` runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --locked`, `cargo test --workspace --locked` and the `--smoke` window run on `ubuntu-latest`, `windows-latest` and `macos-latest`.

**Why M3 asks for a core in kine:** the scope wants a broad phase, a convex narrow phase and a matrix covering the whole robot. The rule "domain logic in UI-agnostic crates" (CLAUDE.md, architecture) puts that in `kine`, whose contract already names "collision queries against station geometry" (`kine/src/lib.rs:5-7`). ADR-001 (decisions.md line 33/44) also expected "the BVH we need anyway for `kine` collision (M3)".

## What is missing

- Convex shapes for robot links and tools, and triangle-mesh parts over the station mesh's BVH, with all collision arithmetic in f64 in `kine`.
- A GJK distance query that is robust to degenerate simplices (flat and needle triangles are routine: every part triangle is one).
- An AABB broad phase (per-piece world AABBs, swept AABBs per sample interval) and an AABB and a nearest-first query on the shared BVH.
- A collision matrix: bodies, pairs on or off, default exclusions, reasons, saved with the station, editable.
- Self-collision between non-adjacent links and between the tool and links.
- **Contact time**: the first virtual time of contact along the run, between samples, never late. The old check reports sample times only.
- Clearance (near-miss) threshold events.
- Highlight on contact during playback and live while jogging (both in scope, D24: this is the scope's on-contact highlight); the automatic check after a station simulation (in scope, D24); collision lines in the event log; a matrix editor; engine commands; backup mode (the button is disabled there today); the station file entry; an E2E scenario; a performance figure on all cores.

## Facts

1. GJK reduces a distance query between convex sets to the minimum-norm point of their Minkowski difference (the CSO). - Montanari, Petrinic, Barbieri, "Improving the GJK algorithm for faster and more reliable distance queries between convex objects", ACM TOG 36(3) 2017, accepted manuscript https://ora.ox.ac.uk/objects/uuid:69c743d9-73de-4aff-8e6f-b4dd7c010907/files/m339282653e245f83d45c274249fbcaa5 p. 3 - "a distance query translates into finding the point of minimum norm ν (CSO)"; p. 3: "if the objects intersect, the origin O is found inside the CSO."
2. The CSO support function is computed per object: h_CSO(v) = h_P(v) - h_Q(-v); for polytopes it is a max over vertices and costs O(m_P + m_Q). - same, pp. 3-4 - "hP (v) = max{v · pi : i = 1,...,mP} and hQ(−v) = max{−v · qi ...}. Therefore, the cost of the evaluation of hCSO scales linearly with the number of vertices".
3. Termination tests: contact if the simplex contains O or ‖v‖² ≤ ε_tol·max‖y‖² over the supporting set (eq. 9); converged if w is already in the simplex or ‖v‖² - v·w ≤ ε_rel²‖v‖² (eq. 10); typical ε_tol is between 1e-8 and 1e-16. - same, p. 4 - "the objects are in contact if the simplex contains the origin O, or if: ‖vk‖2 ≤εtol max{‖y−O‖2 : y∈W}"; "if wk∈τk or if: ‖vk‖2 − vk· wk≤ε2 rel‖vk‖2"; "For usual applications this is within 10−8 and machine precision".
4. Witness points are the barycentric combinations of the stored support points of each object. - same, p. 4, eq. (11) - "ν (τk) = ... = Σ λi(pi−qi) + O".
5. Johnson's sub-algorithm fails on degenerate or nearly degenerate simplices, because of the orthogonality system it solves, not the degeneracy itself. - same, p. 6 - "numerical instabilities affecting Johnson algorithm are not due to degenerate simplices themselves, but rather to the orthogonal condition embedded into Eq. (14)"; p. 6: "The red markers indicate that the GJK algorithm, without Backup procedure, fails three times."
6. The Signed Volumes sub-algorithm (project to the coordinate plane or axis with the largest projected area or length, discard vertices by comparing signs of the simplex's signed volume and of the "fictitious" simplices with O substituted for a vertex, then solve with Cramer's rule) handles degenerate simplices without a Backup procedure. - same, p. 7 - "(1) Project the vertices of τ into a lower dimensional space. (2) Discard vertices, if any, not supporting ν (τ). (3) Solve Mλ = p for the barycentric coordinates λ."; p. 10 - "the robustness of this algorithm cannot possibly be compromised by degenerate simplices ... the NaN value will be passed to CompareSigns that triggers independent searches on selected subsets".
7. CompareSigns returns 1 only when both values are strictly positive or both strictly negative, and 0 otherwise (zero and NaN included). - same, p. 8, eq. (22) - "CompareSigns( a,b ) = 1, if a> 0,b> 0; 1, if a< 0,b< 0; 0, otherwise."
8. Barycentric coordinates are invariant under affine maps, so they can be computed in the projected space. - same, p. 7 - "the barycentric coordinates are invariant to affine transformations, allowing to compute λ in a lower dimensional space".
9. When more than one facet is a candidate, the one whose sub-result has the smallest norm wins. - same, p. 8 (Algorithm 3, lines 9-16) and p. 9 - "its outcomes must be compared to find which subset W returns the minimum norm ‖ν (W ) ‖."
10. Concave objects can be handled as unions of convex pieces. - same, p. 2 - "Concave objects may be decomposed and treated as separate convex sets [Gilbert et al. 1988]." (A triangle is a convex set; a mesh is a union of triangles.)
11. Conservative advancement (CA): advancing by Δt ≤ d/μ, where d is the current closest distance and μ bounds the motion of any point over the interval, cannot step past a contact; the time of contact (TOC) is the sum of steps until d falls under a threshold. - Zhang, Redon, Lee, Kim, "Continuous Collision Detection for Articulated Models using Taylor Models and Temporal Culling", SIGGRAPH 2007, https://graphics.ewha.ac.kr/CATCH/main.pdf §3.4 p. 3 - "Here, ∆t is calculated from the closest distance d(A (t),B) between A (t) and B, and the upper bound µ on the motion ... ∆t ≤ d(A (t),B) µ . (4) A can then safely advance from time t to time t + ∆t without collision"; "The TOC, τ, is obtained by accumulating such time-steps ∑∆t until d(A (t),B) becomes less than some user-specified distance threshold."
12. For a link in a serial chain, the point velocity is the sum over the joints up to it of ω_k × (lever arm). The motion bound sums |ω|·max lever length over the chain, and the lever length to joint j is bounded by the lengths of the link vectors. - same, §6 pp. 5-6, eqs. (7)-(10) - "0vi = 0vi−1 + ( 0 i−1 R i−1vi + 0ωi × 0 i−1 R i−1Li )"; eq. (9) "|j−1Lj(t)|µ = max(|j−1Lj(0)|, |j−1Lj(1)|) j < i; max over p∈Ai (|j−1 j rp|) j = i". (For revolute joints the translational terms j−1vj are 0.)
13. The same paper does not test adjacent links against each other. - same, §3.3 footnote 2, p. 3 - "We do not consider a case of self-collision between adjacent links, since that is often prohibitive in practice due to the kinematic constraints between joints."
14. Established practice for default self-collision exclusions is to disable pairs that are adjacent on the chain, in collision at the default pose, always in collision, or never in collision (found by sampling), and to let the user adjust them. - MoveIt Setup Assistant tutorial, https://moveit.picknik.ai/main/doc/examples/setup_assistant/setup_assistant_tutorial.html (Step 2, Self-Collisions) - "determining which pairs of links are always in collision, never in collision, in collision in the robot's default position, or adjacent to each other on the kinematic chain"; "You can manually adjust the checkmarks as needed".
15. Repository facts (code is the source): link shells are unions of cuboids and capped frustums at the zero pose (`robot.rs:198-253`). `fk::link_transforms` entry i poses zero-pose link-i geometry (`fk.rs:25-31`). Trajectories are sampled at 20 ms by default (`exec.rs:97`; backups too, `imported.rs:3038`) and played back with linear joint interpolation (`program.rs:1247`). `Mesh::capped_cylinder` puts vertices on the circle, so the polytope is the inscribed prism (`mesh.rs:462-472`). For an axis along Y (the link-2 hub) the vertex at k = 21 of 28 lies exactly at the bottom (u = −X, v = +Z, `mesh.rs:458-466`). At q = 0 the hub's lowest vertex (z = 495 − 105 = 390) therefore touches the pedestal top (z = 390) to f32 rounding. As θ2 turns, the gap varies between 0 and 0.66 mm, so a link-2/base pair left on would report contacts at many θ2 values.
16. The paper's own pseudo-code is narrower than the text, and this brief deliberately generalises it.
    - In S3D the paper only tests facets that keep the newest vertex, with a strict opposite sign: Algorithm 3 (p. 9), lines 9-10, "for j = 2 : 4 do / if CompareSigns(det(M),−C4,j) then". The text says the j-th vertex is discarded when the sign test returns 0: p. 8, "the function CompareSigns has to be called for each C4,j, with j = {2, 3, 4}, and the j-th vertex can be discarded if the output is 0".
    - S2D has the same pattern (Algorithm 4, p. 10, lines 19-20, "for j = 2 : 3 do / if CompareSigns(µmax,−Cj) then").
    - S1D's fallback always keeps the newest vertex: Algorithm 5 (p. 10), line 18, "λ1 = 1 , W = s1"; p. 10, "Otherwise, if pO lays outside the projected line segment, ν (τ) is supported by the vertex s1 and λ = 1."
    - This brief instead treats every facet or edge whose test is not a strict sign match (zero and NaN included) as a candidate, s1 included, and its S1D picks the correct endpoint. That is safe. If the origin is outside the simplex, its min-norm point lies on the boundary, which is the union of the facets. The minimum over any set of facets that includes the true one is therefore exact, and extra candidates cost time, never correctness. The generalisation is needed because a candidate edge may not contain s1 once j = 1 is allowed.
17. Eq. (10)'s gap bound, as used for the lower bound in CA: the paper stops when "‖vk‖2 − vk· wk≤ε2 rel‖vk‖2" (p. 4, eq. 10), with `wk = sP−Q(−vk)` (Algorithm 1, line 7, p. 4), the CSO point furthest along −v. Every CSO point x satisfies |x| ≥ v̂·x ≥ v̂·w, so `max(0, v·w/|v|)` is a lower bound on the distance, and `|v|` is an upper bound (v lies in the CSO). The bound follows from the quoted definitions. The paper does not state it; it is derived here and tested by the oracle proptests.
## Assumptions / unverified

- **Collision geometry = the visual shells and the cosmetic tool shape.** These are OpenStation's approximations, not ABB CAD (`robot.rs:4-10`). A collision therefore means "the drawn shapes touch", and the panel must say so. Log it in decisions.md as an `// ASSUMPTION:` with the next free A-number at integration; other briefs may take A41 first. It can only be verified with ABB CAD of the IRB 4600, which is not on file.
- **The motion checked is the linear-in-joint-space interpolation between the run's samples**, which is exactly what playback shows (`joints_at`). Inside a 20 ms sample the virtual controller's own profile is a parabola during ramps, and the real controller's path differs again (A24-A27). Contact time is exact and never late *for that interpolated motion*. It is OpenStation's choice, logged with the same A-number.
- **The default exclusions are OpenStation's choice**, after the practice in Facts 13-14: adjacent pairs, plus pairs touching at the all-zero pose. Example from the code: the link-2 hub (axis along Y at z=495, r=105, lowest point z=390) and the base pedestal top (z=390, r=195) touch at x=175 (`robot.rs:212`, `224`, today's hand-placed shells). The generated shells of M2-d2 may touch at other places; that is why `TouchAtHome` is computed from `shell_pieces` at q = 0 for each robot, never listed by hand. "Always in collision" and "never in collision" sampling is **not** used, because "never" removes pairs that can still collide on unusual paths (correctness first).
- **The prism under-sizes a true cylinder by r·(1 - cos(π/28)) ≈ 0.63 %** (0.66 mm at r=105). It matches the drawing exactly, so it stays.
- **The tolerances are OpenStation's.**
  - Contact tolerance: 0.01 mm.
  - GJK ε_tol = 1e-14. Fact 3's range "10−8 ≤εtol≤ 10−16" is for ε_tol only.
  - GJK ε_rel = 1e-6. Eq. (10) compares against ε_rel², so the relative gap between the upper bound |v| and the lower bound v·w/|v| is at most 1e-12; that is 1e-7 mm at 1e5 mm. The first draft's 1e-9 would have meant 1e-18, below f64 rounding: the test could then never fire, and every query would end on the duplicate-w or monotonicity exits.
  - Exit-time bisection: 1e-4 s.
  - CA iteration cap: 256 per pair and interval.
- **The default exclusions (TouchAtHome) apply to robot-internal pairs only** (base, links, tool). A part that touches the robot at the all-zero pose stays checked: the home pose has no meaning for where parts are placed. This is OpenStation's choice.
- **Backups use the station's mounted tool (none: the 50 mm stub)**, not the `tooldata` each RAPID move names. It is OpenStation's choice for this package, said in the panel. Reading each move's tool is later work.
- **The performance targets below are estimates.** Nobody has measured GJK on 58-vertex prisms on the development PC; M3-b2 and M3-b3 must measure them in debug and optimized builds and quote the output.
- **The published pseudo-code was not copied.** The extracted text of Algorithm 5 (S1D) has ambiguous signs (p. 10, line 3, "po = (s2 · t)/(t · t) t + s2"). The sub-algorithm formulas in Approach are derived here from barycentric coordinates and must be validated by the brute-force oracle proptests. That validation is the verification.
- Static pairs (base against parts, part against part) are not checked: they cannot change during a run. In the code this means `Link(0)` never pairs with a `StaticBody`, otherwise a robot standing on a floor part would report "starts in contact" on every run. Hidden objects stay unchecked, as today.

## Approach

### Module layout

`crates/station-model/src/bvh.rs` (the one BVH, D5; created by M3-b1a to M2-b2's interface if M2-b2 has not landed, see "One BVH") and `crates/kine/src/collide/` with `pub mod collide;` in `kine/src/lib.rs`:

- `mod.rs`: re-exports and module docs.
- `aabb.rs`: `Aabb { min: DVec3, max: DVec3 }`.
- `shape.rs`: `ConvexPolytope`, `Support` trait, `Placed`.
- `gjk.rs`: `distance()`, signed volumes.
- `trimesh.rs`: `TriMesh` over `Arc<Mesh>` and its cached `Bvh`, closedness, inside test.
- `scene.rs`: `CollisionScene`, `BodyKey`, `Matrix`, `check_pose`.
- `sweep.rs`: motion bounds, conservative advancement, `sweep_range`, `merge_chunks`.

There is no `kine::collide::bvh`. Collision arithmetic is f64, in mm, in robot-base or world coordinates as stated; only the BVH's node boxes are f32 (padded at query time). kine stays single-threaded and deterministic; the app parallelises.

### Shapes (correctness first)

- **Robot links and tools: unions of convex polytopes**, one per primitive (cuboid, frustum). No convex hull algorithm is needed: each primitive's vertex set already spans a convex solid, and GJK needs only a support function over the vertices (Fact 2). A hull of a whole link was rejected: it would fill concave gaps, such as the gap between the link-4 fork arms where link 5 turns, and report contacts that are not there.

  ```rust
  pub struct ConvexPolytope { verts: Vec<DVec3>, aabb: Aabb }
  impl ConvexPolytope {
      /// None for no points or a non-finite point.
      pub fn new(points: Vec<DVec3>) -> Option<Self>;
      pub fn from_mesh(mesh: &station_model::mesh::Mesh) -> Option<Self>; // f32 -> f64
      /// argmax over verts of d·v; ties: lowest index.
      pub fn support(&self, d: DVec3) -> DVec3;
      pub fn aabb(&self) -> Aabb;
  }
  pub trait Support { fn support(&self, d: DVec3) -> DVec3; fn any_point(&self) -> DVec3; }
  /// A polytope under a rigid pose.
  /// support(d) = pose.transform_point(shape.support(pose.rotation.inverse() * d)).
  pub struct Placed<'a> { pub shape: &'a ConvexPolytope, pub pose: Pose }
  /// A triangle as a 3-point polytope.
  pub struct Tri(pub [DVec3; 3]);
  ```

- **Parts: triangle meshes, exact.** Each triangle is a convex set (Fact 10), tested with the same GJK against link pieces, through the mesh's own cached BVH (`Mesh::bvh()`). A convex hull of a part was rejected: it fills holes and pockets, so a torch through a hole would collide. A convex decomposition (V-HACD style) was rejected: it is approximate (it adds or removes material), large to write, and its correctness is hard to test.
- **Triangles see only the surface.** A piece fully inside a closed part touches no triangle.
  - The **first** contact along a run is never inside: to get there, the piece crosses the surface, and CA finds that crossing. Entry detection by CA therefore stays triangle-only.
  - But a piece can be **entirely inside** a closed part **after** it entered. The scripted scene shows it: Link6's box is wholly inside the 200 mm wall for θ1 in [0.741, 0.821] rad.
  - So the **in-contact predicate** used everywhere except CA entry is:

    ```
    in_contact(piece, mesh) = distance <= clearance + tol || (mesh.closed && mesh.contains(piece.any_point()))
    ```

    It is used for exit bisection, "still in contact at the next sample", pose checks, run start and chunk joins. A convex piece that touches no triangle is wholly inside or wholly outside a closed mesh, so testing one point is enough.
  - A body pair is in contact when any of its piece pairs is.
  - `TriMesh` records `closed` at build: every undirected edge is used by exactly two triangles (one sort of `(lo << 32 | hi)` edge keys, O(n log n); it is computed when a `CollisionScene` is built, not cached across checks). `contains` casts a ray in a fixed direction such as (0.5773, 0.5774, 0.5775) normalised, so no axis-aligned edge is hit exactly; ignore hits with |t| < 1e-9, and re-cast with a second direction if a hit lands within 1e-9 of a triangle edge. The ray walk uses the BVH's nearest-first traversal with a lower bound of 0 for a node box the padded ray enters and +∞ otherwise, and a visitor that counts hits and always returns +∞, so every box on the ray is visited and every other box is skipped.
  - Vertices stay f32 in the shared `Mesh`; `TriMesh` converts the three vertices of a triangle to f64 when GJK tests it. No f64 copy of the mesh is kept.

  ```rust
  pub struct TriMesh { mesh: Arc<Mesh>, bvh: Arc<station_model::bvh::Bvh>, closed: bool }
  impl TriMesh {
      /// None when there are no triangles. Takes the mesh's cached BVH (`mesh.bvh()`, built on first use).
      pub fn new(mesh: Arc<Mesh>) -> Option<Self>;
      pub fn is_closed(&self) -> bool;
      /// Ray parity; false for open meshes.
      pub fn contains(&self, p: DVec3) -> bool;
      /// Contract (CA safety depends on it): `distance` is never above the true distance.
      /// If the true distance is <= `upper`, it is GJK's lower bound for the nearest triangle
      /// (within the ε_rel² gap) with its witnesses. Otherwise it may stop early and return
      /// `upper`, a valid lower bound, with `triangle = u32::MAX`. It is 0.0 with the triangle
      /// index when touching.
      pub fn distance_to(&self, s: &impl Support, s_aabb: &Aabb, upper: f64) -> MeshDistance;
  }
  pub struct MeshDistance { pub distance: f64, pub on_mesh: DVec3, pub on_shape: DVec3, pub triangle: u32 }
  ```

### AABB and BVH

- `Aabb`: `from_points`, `union`, `inflate(r)`, `overlaps(&Aabb) -> bool` (closed intervals), `distance(&Aabb) -> f64` (Euclidean gap; 0 when overlapping), `transformed(&Pose) -> Aabb` (AABB of the 8 transformed corners).
- Exact world AABB of a placed convex polytope: six support calls, along ±X, ±Y and ±Z.
- **One BVH (D5).** Picking and collisions share `station_model::bvh::Bvh`, cached on the mesh (`Mesh::bvh()`). There is no second BVH in `kine` and no separate mesh cache. Station meshes never change within one `Station` (no `mesh_mut`; `append_transformed` replaces the cache, `docs/plan/m2-perf.md` section 1), so a cached BVH is always the mesh's own, whatever station it belongs to.
- The interface is M2-b2's (`docs/plan/m2-perf.md` section 2), written by whichever package lands first. In the plan's waves M3-b1a (wave 2) lands before M2-b2 (wave 9), so M3-b1a creates it:

  ```rust
  // crates/station-model/src/bvh.rs
  pub struct Bvh { nodes: Vec<Node>, tris: Vec<u32> }
  #[repr(C)] struct Node { min: [f32; 3], max: [f32; 3], first: u32, count: u32 } // count 0: inner, children first, first+1
  impl Bvh {
      pub fn build(positions: &[Vec3], triangles: &[[u32; 3]]) -> Self;
      pub fn node_count(&self) -> usize;
      /// Added by M3-b1a. Every triangle stored in a leaf whose node box overlaps the closed box
      /// [min, max] (a superset of the triangles whose own box overlaps it). Appends to `out`.
      pub fn query_aabb(&self, min: [f32; 3], max: [f32; 3], out: &mut Vec<u32>);
      /// Added by M3-b1a. Branch and bound with an explicit stack: children are visited
      /// nearer-first by `lower_bound(node_min, node_max)`; a node is skipped when its lower bound
      /// is >= `best`; `best` starts at `start_best` and becomes the value the last `visit(tri)`
      /// returned. The walk only reads; it never allocates per node beyond the stack.
      pub fn for_each_near(&self, start_best: f64,
          lower_bound: impl FnMut(&[f32; 3], &[f32; 3]) -> f64,
          visit: impl FnMut(u32) -> f64);
  }
  // crates/station-model/src/mesh.rs (M2-b2's design, the BVH part only)
  // Mesh gains `bvh: OnceLock<Arc<Bvh>>`; `PartialEq` and `Debug` become hand-written and ignore it;
  // `append_transformed` resets it to `OnceLock::new()`.
  impl Mesh {
      pub fn bvh(&self) -> Arc<Bvh>;                   // get_or_init
      pub fn bvh_if_built(&self) -> Option<&Arc<Bvh>>; // never blocks
  }
  ```

  - Build exactly as M2-b2 specifies: centroid median split on the longest axis of the centroid bounds (`select_nth_unstable_by` with `total_cmp`), leaves of ≤ 4 triangles, iterative with an explicit stack, node boxes the exact f32 min/max of their triangles' vertices. O(n log n).
  - M2-b2 later adds `ray_nearest`, the `bounds` and `edges` caches, `Arc<Mesh>` in `Station` and the picking switch; it does not change the two queries above. If M2-b2 lands first instead, M3-b1a only adds `query_aabb` and `for_each_near`.
  - f32 rounding never drops a triangle: kine pads every f64 query box by `1e-3` mm before converting it to f32, and pads node boxes by the same amount inside its `lower_bound` closures, so a lower bound is never above the true distance.
- kine's use:
  - Broad phase against a part: `bvh.query_aabb(swept box in the part's frame, padded)`; no triangles means skip.
  - `TriMesh::distance_to`: `for_each_near` with `start_best = upper`, `lower_bound` = the padded node box's `Aabb::distance` to the shape's AABB, and `visit` = GJK on that triangle returning the best distance so far.
  - `TriMesh::contains`: the ray walk described under Shapes.

### GJK distance with signed volumes

```rust
/// `distance` = |v| (an upper bound); `lower_bound` = max over iterations of max(0, v_k·w_k/|v_k|)
/// (Fact 17), 0 when intersecting. Conservative advancement uses `lower_bound`, never `distance`.
pub struct GjkResult { pub distance: f64, pub lower_bound: f64, pub on_a: DVec3, pub on_b: DVec3, pub intersecting: bool, pub iterations: u32 }
pub fn distance(a: &impl Support, b: &impl Support) -> GjkResult;
```

Each simplex vertex stores `(w, pa, pb)` with `w = pa - pb`.

1. `v = a.any_point() - b.any_point()`. If `v == 0`, the shapes share a point: return intersecting, distance 0.
2. Loop with `k < 64`:
   1. `pa = a.support(-v)`, `pb = b.support(v)`, `w = pa - pb`; `lower_bound = max(lower_bound, v·w / |v|)` (start at 0).
   2. If `w` equals a stored vertex's w (bitwise, or within 1e-12·max(1, |w|)), or `|v|² - v·w ≤ ε_rel²·|v|²`, stop: separated, distance `|v|`, witnesses from λ.
   3. Push `w` as the newest vertex at index 0.
   4. `(W, λ) = signed_volumes(simplex)`; `v_new = Σ λ_i w_i`.
   5. If `|W| == 4` or `|v_new|² ≤ ε_tol·max_i |w_i|²`, stop: intersecting, distance 0.
   6. **Monotonicity guard:** if `|v_new| ≥ |v| - 1e-15·max(1, |v|)`, stop with the previous `v` and λ (this guards against degeneracy).
   7. Keep only W; set `v = v_new`.
3. At 64 iterations, return the best `v` and count the call in a debug counter; tests assert the counter stays 0.

`signed_volumes(τ)` takes 1 to 4 vertices, `s1` newest, and returns the supporting subset and its λ. Below, `cs(a,b)` is CompareSigns (Fact 7), and every "candidate" set picks the smallest `|Σλs|` (Fact 9). This deliberately generalises the paper's Algorithms 3-5 (Fact 16): facets and edges without s1 are candidates too, and a zero or NaN sign test makes a candidate. Do not "fix" it back to the paper's `j = 2..` loops; the S1D below is written for edges that may not contain s1.

- **1 vertex:** W = {s1}, λ = 1.
- **S1D(s1, s2):**
  - `t = s2 - s1`; if `t·t == 0`, return {s1}.
  - `p = s1 - (s1·t)/(t·t)·t` (the origin projected onto the line).
  - `I = argmax_k |t_k|`; `µ = s1_I - s2_I`; `C1 = p_I - s2_I`; `C2 = s1_I - p_I` (C1 + C2 = µ).
  - If `cs(µ,C1) && cs(µ,C2)`: W = {s1, s2}, λ = (C1/µ, C2/µ).
  - Otherwise, the endpoint on the side where its coefficient is not positive drops out: `!cs(µ,C1)` gives {s2}, else {s1}.
  - Derivation: in 1-D, λ1 = (p - x2)/(x1 - x2).
- **S2D(s1, s2, s3):**
  - `n = (s2-s1)×(s3-s1)`; `p = (s1·n)/(n·n)·n` (NaN when n = 0; left to the sign tests).
  - `J = argmax_k |n_k|`; `(a, b) = ((J+1)%3, (J+2)%3)`; `cross2(u,v) = u_a v_b - u_b v_a`; `µ = n_J`.
  - `C1 = cross2(s2-p, s3-p)`, `C2 = cross2(s3-p, s1-p)`, `C3 = cross2(s1-p, s2-p)` (C1+C2+C3 = µ, because the cyclic coordinate pair makes the projected doubled area equal to n_J).
  - If all three `cs(µ, Cj)`: W = all, λj = Cj/µ.
  - Otherwise, for each j with `!cs(µ, Cj)`, the candidate is S1D(the edge without s_j), keeping the newer vertex first. If no j qualified (all-NaN case), take all three edges as candidates.
- **S3D(s1..s4):**
  - `M` = 4x4 with rows (x1..x4), (y1..y4), (z1..z4), (1,1,1,1). `C4j = (-1)^(4+j)·det(minor without row 4 and column j)`, which is ± the triple product of the other three vertices; `detM = Σ C4j`. λj = C4j/detM is the origin's barycentric coordinate (paper eq. 24 and Algorithm 3).
  - If all `cs(detM, C4j)`: origin inside, W = all four (intersecting).
  - Otherwise, the candidates are S2D(the facet without s_j) for each j with `!cs(detM, C4j)`. With no qualifying j, take all four facets.
- Compute the 3x3 determinants as `a·(b×c)` in f64. Shewchuk exact predicates are not needed; the paper reports "only a modest improvement" (p. 11).
- Degenerate cases this must survive, each with a unit test:
  - duplicate support points;
  - point shapes, and segments (two-point polytopes);
  - needle and zero-area triangles (mesh slivers);
  - coplanar touching faces, such as a box resting on a plate;
  - parallel edges (non-unique witnesses);
  - identical shapes;
  - shapes 1e5 mm from the origin (the CSO uses differences, so it stays well scaled);
  - the origin exactly on a CSO face (touching gives distance ≤ 1e-9);
  - a flat final simplex near the origin (paper p. 12).

**Separating axis test (rejected as the main path):** for a triangle against a convex polytope, SAT needs face normals and edges of both shapes; a 28-segment prism has 30 faces and 84 edges, so 30 + 1 + 84x3 axes. SAT also gives no distance, which conservative advancement needs. GJK uses vertices only. SAT stays as an **independent test oracle** for small shapes (tetrahedra and triangles: face normals plus edge cross products).

### Bodies, scene, matrix

```rust
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum BodyKey { Link(u8) /* 0 = base, 1..=6 */, Tool, Object(u64) /* station ObjectId.0 */ }
pub struct MovingBody { pub key: BodyKey, pub link: u8, pub pieces: Vec<ConvexPolytope> } // zero-pose base coords
pub struct StaticBody { pub key: BodyKey, pub mesh: std::sync::Arc<TriMesh>, pub world: Pose }
pub struct CollisionScene { model: RobotModel, base_world: Pose, moving: Vec<MovingBody>, statics: Vec<StaticBody>, pub matrix: Matrix, lever: [[f64; 7]; 8] }
pub enum OffReason { Adjacent, TouchAtHome, User }
pub struct Matrix { off: BTreeMap<(BodyKey, BodyKey), OffReason> } // key normalised (min, max)
impl Matrix {
  pub fn enabled(&self, a: BodyKey, b: BodyKey) -> bool;
  /// Re-enabling a default pair removes its entry; a later reset brings it back.
  pub fn set(&mut self, a: BodyKey, b: BodyKey, on: bool);
  pub fn off_pairs(&self) -> impl Iterator<Item = (BodyKey, BodyKey, OffReason)>;
}
impl CollisionScene {
  pub fn new(model: &RobotModel, base_world: Pose, moving: Vec<MovingBody>, statics: Vec<StaticBody>) -> Self; // computes `lever`
  /// Adjacent (Link k / Link k+1, Link 6 / Tool) plus every robot-internal pair touching at q = 0.
  pub fn default_matrix(&self) -> Matrix;
  pub fn check_pose(&self, q: &[f64; 6], clearance: f64) -> Vec<PairHit>;
  pub fn sweep_range(&self, traj: &[Sample], range: std::ops::Range<usize>, opts: &SweepOptions, stop: Option<&std::sync::atomic::AtomicBool>) -> Chunk;
}
pub struct Sample { pub t: f64, pub joints: [f64; 6] }
pub struct PairHit { pub a: BodyKey, pub b: BodyKey, pub distance: f64, pub point: DVec3 /* world, midpoint of witnesses */ }
```

- Pairs considered: moving against moving, and moving against static, where `matrix.enabled`. Skipped:
  - static against static;
  - same-body pairs;
  - **`Link(0)` (the base) against any static body**. The base is in `moving` (with `link = 0`) only so that links 2..6 and the tool can hit it.
- `default_matrix()`:
  - `Adjacent`: (Link(k), Link(k+1)) for k = 0..5, and (Link(6), Tool).
  - `TouchAtHome`: robot-internal pairs only (bodies `Link(_)` and `Tool`) whose in-contact predicate is true at q = 0. Moving-against-static pairs are never excluded by default.
- Link pieces come from `station_model::robots::shell_pieces(robot.description)` (D4): one `ConvexPolytope::from_mesh` per piece, base = entry 0, links 1-6 = entries 1-6. The merged `shells()` are never used for collisions (merging would make GJK see one convex hull per link).
- Tool pieces are given in the flange frame and are pre-multiplied by `model.flange_zero` into zero-pose base coordinates, so `link = 6` poses them with the same rule as link 6 (`robot.rs:351-359` does the same for display).
- Per-piece world pose at q: `base_world ∘ link_transforms(q)[link]`. For a static body, work in its frame: `rel = world.inverse() ∘ base_world ∘ T_link`.

### Motion bound and contact time (conservative advancement)

**Lever table** (computed in `new`, constant for the robot): for moving body on link i and joint j ≤ i,

```
R[i][j] = Σ_{k=j}^{i-1} |a_{k+1} - a_k| + max_{p ∈ pieces of body} |p - a_i|
```

Here `a_k` is `model.joints[k-1].anchor` at the zero pose. `a_k` and `a_{k+1}` are both fixed in link k (axis k and axis k+1 both move with link k), so each term is configuration independent. By the triangle inequality, `R[i][j] ≥ |p - a_j| ≥ dist(p, axis j)` at every configuration (Fact 12 with the translational terms 0). The tool uses i = 6.

Over a sample interval [t_k, t_{k+1}], joints are linear in t, so the total variation of θ_j is `|Δθ_j|` and every point of the body moves at most

- `μ_i = Σ_{j=1}^{i} R[i][j]·|Δθ_j|` (mm per interval), against static bodies;
- `μ_rel = Σ_{j=i+1}^{m} R[m][j]·|Δθ_j|` for body m against body i (i < m), because joints 1..i move both rigidly and do not change their distance. It is 0 for the same link.

**Swept AABB** of a piece over the interval: `union(aabb(t_k), aabb(t_{k+1})).inflate(μ_i)`. This is sound: any point lies within μ_i of its position at t_k. World AABBs per piece and sample are computed once per chunk.

**Per interval, per enabled pair:**

1. Broad phase. Against static bodies: swept AABB against the body's world AABB, then `bvh.query_aabb` of `swept.transformed(world.inverse())`, padded by 1e-3 mm and converted to f32; no triangles means skip. Against moving bodies: swept AABBs overlap.
2. Conservative advancement over u ∈ [0,1], with `t(u) = t_k + u·(t_{k+1}-t_k)` and `q(u) = lerp(q_k, q_{k+1}, u)`. A **zero-length interval** (`t_{k+1} - t_k ≤ f64::EPSILON`) with different joints is a jump: run the same CA in u, but report every time in it as `t_k`. That matches `joints_at`, which shows the later sample there. Equal joints mean no motion: test only `q_k`.
   ```
   u = u_start  (0, or the exit time of a previous stretch)
   for it in 0..256:
       d = lower_bound(pair at q(u))       // GjkResult::lower_bound per piece pair, or TriMesh::distance_to
                                           // (both never above the true distance); min over piece pairs
       if d <= clearance + tol: report enter at t(u), witness point; break
       if μ == 0: break                     // the pair does not move relative to itself
       u += (d - clearance) / μ
       if u >= 1: break                     // clear for this interval
   on cap: sample 64 equal sub-steps with the boolean test, bisect the first hit to 1e-6 in u,
           mark the event `approximate = true`
   ```
   Guarantee (for events with `approximate == false`): the reported time is never later than the true first time the distance falls to `clearance` (Fact 11, with `d` a lower bound by Fact 17), and at the reported time the distance is ≤ clearance + tol. The cap fallback samples only from the CA's last proven-clear `u`, but sub-step sampling can miss a shallow graze or report it late. That is why such events are marked `approximate`, the panel shows them as "approximate time", and tests assert the flag stays false in their scenes. The time error is at most tol / (closing speed): about 1e-5 s at 1 m/s with tol = 0.01 mm.
3. Pieces of the same body pair share one event: the earliest piece time wins.

**Stretches and exit:** after an enter, test the pair with the **in-contact predicate** (distance or containment, see Shapes) at the following samples. At the first clear sample, bisect that predicate between the last contact time and it, to `exit_tol_s = 1e-4` (about 8 halvings for 20 ms), giving `t_exit`. Do not use plain `d ≤ clearance + tol` here: a piece wholly inside a closed part would give a false exit. CA restarts at `t_exit` for the next enter. A stretch that ends and starts again inside one 20 ms interval is reported as one stretch (documented); first contacts are never missed.

**Run start:** if the pair is already in contact at the first sample (by the in-contact predicate), the event is `t_enter = t_0, starts_in_contact = true`.

**Chunk joins:** `merge_chunks` joins an event of chunk k+1 that has `starts_in_contact` at its first sample to the open stretch of chunk k for the same pair. It keeps the earlier `t_enter` and `point`, takes the later `t_exit`, takes the min of the two `min_distance` values, and clears `starts_in_contact`, unless chunk k's event itself started at the run's first sample. Each chunk keeps up to `max_events` events, and the merge truncates to `max_events` after joining, so the result equals a single-chunk sweep.

```rust
pub struct SweepOptions { pub clearance_mm: f64 /*0*/, pub tol_mm: f64 /*0.01*/, pub exit_tol_s: f64 /*1e-4*/, pub max_events: usize /*200*/ }
pub struct Event { pub a: BodyKey, pub b: BodyKey, pub t_enter: f64, pub t_exit: Option<f64>, pub point: DVec3, pub min_distance: f64, pub contact: bool /* false = near miss */, pub starts_in_contact: bool, pub approximate: bool }
pub struct Chunk { pub range: std::ops::Range<usize>, pub events: Vec<Event>, pub open_at_end: Vec<(BodyKey, BodyKey)>, pub stopped: bool, pub pairs_tested: u64 }
/// Chunks in order: a stretch open at the end of chunk k that is in contact at the first sample of
/// chunk k+1 is joined; the result is identical to a single-chunk sweep.
pub fn merge_chunks(chunks: Vec<Chunk>, max_events: usize) -> SweepReport;
pub struct SweepReport { pub events: Vec<Event>, pub intervals: usize, pub pairs_tested: u64, pub truncated: bool, pub stopped: bool }
```

- Near misses: with `clearance_mm > 0`, a stretch whose minimum sampled distance stays > tol is `contact = false`. `min_distance` is the minimum of the GJK distances at the samples inside the stretch (labelled "sampled").
- Chunks overlap by one sample, so every interval belongs to exactly one chunk. The `stop` flag is checked once per interval.

### Scripted interference scene (the acceptance test)

`crates/kine/tests/collide_scene.rs` uses only the public API. Joint moves are linear in t, so the piecewise-linear interpolation is exact, and the expected time is closed-form trigonometry independent of GJK and CA.

- Robot: `RobotModel::irb4600_40_255()`, `base_world = Pose::IDENTITY`.
- Moving bodies: boxes in zero-pose base coordinates, each `ConvexPolytope` of 8 corners, as (x0..x1, y0..y1, z0..z1) in mm:

  | Body | x | y | z |
  |---|---|---|---|
  | Link1 | -200..300 | -200..200 | 380..600 |
  | Link2 | 70..280 | -150..150 | 400..1700 |
  | Link3 | 70..460 | -120..120 | 1480..1860 |
  | Link4 | 430..1460 | -100..100 | 1680..1850 |
  | Link5 | 1380..1555 | -60..60 | 1700..1830 |
  | Link6 | 1552..1580 | -63..63 | 1702..1828 |
  | Tool | 1580..1880 | -20..20 | 1745..1785 |

  The Tool box is given in flange coordinates as x -20..20, y -20..20, z 0..300 and transformed by `flange_zero`; its world zero-pose extent must come out as listed. Assert that.
- Static body "Wall" = `TriMesh::new(Arc::new(Mesh::cuboid((0,1000,0), (3000,1200,2500))))`, `BodyKey::Object(1)`.
- Matrix: `scene.default_matrix()`. Adjacent boxes overlap at q=0 (for example Link3 and Link4 share x 430..460), so this scene also checks that the adjacency exclusions keep self-contacts out of the report. No non-adjacent pair touches at q=0 (the second pass checked the table): TouchAtHome has its own unit test in M3-b2. No self-pair overlaps during this trajectory either, because only axis 1 moves and it moves every body rigidly together.
- Trajectory: θ1(t) = 0.5·t rad, others 0, t from 0 to 2 s every 0.02 s (101 samples).
- Oracle, per body (a function in the test, over the body's vertices):
  - Rotation about Z keeps each vertex's radius r and turns its angle φ to φ+θ.
  - **Enter:** a convex body first touches the slab face y = 1000 at a vertex, so `θ_enter = min over vertices with r ≥ 1000 of (asin(1000/r) - φ)` (all ≥ 0 at t = 0). No vertex with r ≥ 1000 means the body never enters.
  - **Exit:** the body leaves the slab once every vertex is past y = 1200, so `θ_exit = max over vertices of (asin(1200/r) - φ)`, defined only when every vertex has r > 1200. Otherwise it never exits.
  - Times are `t = θ/0.5`. Both formulas are valid here because every φ+θ stays inside (-π/2, π/2) and every contact point lies inside the wall's x (0..3000) and z (0..2500) ranges. The test asserts both conditions, so the oracle cannot silently go wrong.
- Values recomputed by the second pass with a check script (the test must compute them, never copy them):

  | Body | θ_enter rad | t_enter s | θ_exit rad | t_exit s |
  |---|---|---|---|---|
  | Tool | 0.5501868605 | 1.1003737 | 0.8750984407 | 1.7501969 |
  | Link6 | 0.6448066473 | 1.2896133 | 0.9234331238 | 1.8468662 |
  | Link5 | 0.6593320061 | 1.3186640 | 1.0961124931 | (2.19, after the run: open) |
  | Link4 | 0.6839282899 | 1.3678566 | never (vertices with r < 1200) | open |
  | Links 1-3 | never | | | |

  The tool's contact point is at x = √(r² - 1000²) = 1592.1055 for the vertex (1880, 20, ·). Link6 lies **wholly inside** the wall for θ1 in [0.741, 0.821] rad (t 1.482 to 1.642 s), which tests the containment rule.

Tests:

- `scripted_interference_scene_reports_every_pair_at_analytic_times`
  - Exactly **4** contact events, in time order: (Tool, Object(1)), (Link(6), Object(1)), (Link(5), Object(1)), (Link(4), Object(1)). The expected list is built from the oracle (bodies whose `θ_enter` ≤ 1.0), not typed in.
  - For each event: `t* - 1e-4 ≤ t_enter ≤ t* + 1e-9` (never late).
  - For the tool: `|point.y - 1000| ≤ 0.02`, `|point.x - 1592.1055| ≤ 0.5`.
  - Exits: Tool `|t_exit - 1.7501969| ≤ 2e-4` (from the oracle); Link6 `|t_exit - 1.8468662| ≤ 2e-4` with **exactly one** Link6 event (a false exit during t 1.482 to 1.642 would make two); Link5 and Link4 `t_exit == None`.
  - `approximate == false` and `starts_in_contact == false` everywhere.
- `one_interval_trajectory_still_finds_the_contact`: only the samples t=0 and t=2. The same events and enter bounds. Exits within 2e-4 s: the bisection runs between the enter and t=2, and containment keeps Link6's bisection from landing in its inside stretch. This proves the contact time does not depend on samples.
- `pair_turned_off_reports_the_next_pairs`: `matrix.set(Tool, Object(1), false)`, then exactly the 3 events Link6, Link5, Link4, with the same bounds.
- `piece_inside_closed_mesh_is_in_contact`: q = [0.78, 0, 0, 0, 0, 0]. There Link6's box spans y ≈ 1046.5 to 1156, more than 40 mm from both wall faces. `check_pose` reports (Link(6), Object(1)) with `distance` 0 among its hits; Tool, Link5 and Link4 also cross faces there and are reported too. The same pose against an **open** copy of the wall (the two triangles of one x-end face removed, so `closed == false`) reports no Link6 pair.
- `wall_out_of_reach_reports_nothing`: wall at y 2000..2200, no events.
- `chunked_sweep_equals_single_sweep`: 1 chunk against 7 chunks, identical `SweepReport`.

The expected values are computed by the test's own oracle function (print both values in the assertion messages), never hard-coded alone.

### The app: migration of `collision.rs` without breaking what users rely on

- Robot links: no change to `robot.rs`'s shell code. M2-d3 removes `link_shells` and spawns every robot from its description; the adapter reads `station_model::robots::shell_pieces(robot.description)` (D4, C7). That `shells()` equals the merge of `shell_pieces()` is M2-d2's test, not this brief's.
- Add `ToolDef::pieces(tip_clearance_mm) -> Vec<Mesh>` in `robot.rs` (the only `robot.rs` edit; F12 order M2-d3, then M3-b3, then M5-a5): the same disc, body and tip as `mesh()` (same segment counts: 28 for the disc, 24 for body and tip), cut so that nothing reaches beyond `len - tip` along the TCP line.
  - The tip frustum ends `tip` mm short of the TCP, with its end radius interpolated linearly.
  - If `tip` is longer than the tip frustum, the tip is dropped and the body is cut the same way.
  - If `tip` is longer than everything, only the disc's part below `len - tip` stays. With `len - tip ≤ 0`, return no pieces: the tool is then not checked, as today when `length <= 1e-6`, `collision.rs:59`.
  - With |TCP| ≤ 30 mm there is only the disc, as in `mesh()`.
  - With no tool, the stub is `capped_cylinder` r = 1 mm from the flange to 50 - tip mm along flange Z: the old 50 mm stub, thin.
- `collision.rs` becomes the adapter:
  ```rust
  pub struct CollisionOptions { pub clearance_mm: f64, pub tip_clearance_mm: f64 /*5*/, pub bodies: Option<Vec<BodyKey>> /* restrict to pairs touching these */ }
  /// Statics take `station.mesh_arc(id)` (M2-b2) and so share the mesh's cached BVH; nothing
  /// else is cached between calls.
  pub fn scene_for(state: &AppState, opts: &CollisionOptions) -> Option<kine::collide::CollisionScene>;
  pub fn check_run(state: &AppState, traj: &[TrajSample], opts: &CollisionOptions, stop: Option<&AtomicBool>, progress: Option<&AtomicUsize>) -> CollisionReport; // par_map over chunks
  pub fn check_pose(scene: &kine::collide::CollisionScene, state: &AppState, q: &[f64; 6], clearance_mm: f64) -> Vec<PairHitNamed>;
  pub struct CollisionReport { pub samples: usize, pub events: Vec<CollisionEvent>, pub truncated: bool, pub stopped: bool }
  pub struct CollisionEvent { pub t: f64, pub t_exit: Option<f64>, pub a: String, pub b: String, pub a_id: ObjectId, pub b_id: ObjectId, pub point: DVec3, pub contact: bool, pub min_distance: f64, pub starts_in_contact: bool, pub approximate: bool }
  ```
  - There is no `MeshCache`: `MeshId` restarts at 0 in every new `Station` (`scene.rs:282-285`), and the BVH cached on the `Mesh` itself (D5) cannot be confused with another station's. Test `a_new_station_uses_its_own_mesh`: two stations whose first mesh is a box of 12 triangles with different sizes; the second check must use the second box (a pose that touches only the second box reports a hit).
  - Requires M2-b2's `Arc<Mesh>` meshes and `Station::mesh_arc`. In the waves M2-b2 (wave 9) lands before M3-b3 (wave 11). If it has not, M3-b3 stops and asks; it does not add a cache of its own.
  - Statics are visible `Part`, `Fixture` and `Obstacle` objects with meshes: the same filter as `collision.rs:62-77`.
  - The matrix is `state.collision.overrides` (new field: user overrides over the defaults) merged over `scene.default_matrix()`.
  - `chunks = available_parallelism × 4` ranges, each `sweep_range` in `jobs::par_map`, then `merge_chunks`.
- Behaviour kept:
  - the button, its place, Show (jumps playback to `t`), "N collisions in M positions" (positions = samples), the 5 mm tip rule, the 50 mm stub, hidden parts left out, the station panel and ribbon;
  - the old unit test, kept with the same assertions: the demo run is clear; the clamp is found once, named "Clamp", with the point within the block. **Nobody has run the demo against the new bodies yet.** Arm links and tool volume now count, so the demo run might touch the table or the plate. If it does, report it to the user with the pair and time. Do not weaken the assertion, and do not move the demo geometry without asking.
  - Each hit is now a pair "tTool - Clamp" rather than an object name. `CollisionLine` keeps time, other body and point; add a pair column.
- Behaviour that changes, and must be said in the CHANGELOG and the hint:
  - arm links are checked;
  - the tool has volume;
  - times are contact times between samples, not sample times;
  - every sample interval is checked (the 2000-sample stride is gone);
  - backups are enabled: the robot and the station's mounted tool against the station's parts, base frame as the station places it (A32 caveat). A backup opens with no tool mounted (`state.rs:237-242`), so the 50 mm stub stands in unless the user mounts one. The panel says so, because the RAPID moves' own `tooldata` is not used;
  - `i18n` `CollisionHint` / `BtnCollisions` become "Collisions"; remove "The robot's arm is not checked."
- `ToolHit` goes away. Grep for users: only `ui/simview.rs`, `ui.rs`, `ui/context.rs` demo.

### The window

- **Background:** the check runs as a background task (`ui/tasks.rs`) with progress (chunks done / chunks, the `AtomicUsize`) and Cancel (the `AtomicBool`). It runs the same code path as the `collision.check` engine command: one function `collision::check_run` that both call. The UI calls it through the engine on a worker thread, the way `ui/tasks.rs` already runs backup edit commands, so the house rule "UI through the engine" holds. Results go to `AppAutomation::collisions: Option<CollisionReport>` (a domain field, so headless tests and the engine see it), replacing `OpenStationApp::collisions` (`ui.rs:313-314`, `601`). Clear it wherever `last_sim` is cleared (`hook.rs:237`, `247`, `api/commands.rs:1701`, `ui.rs:915`, `ui/simman.rs:307`, `376`), so a stale report never tints a new run.
- **Highlight on contact:**
  - Add `Role::Collision` (red) as the **last** enum variant: the slot is the discriminant (`look.rs:391-393`). `ROLES` becomes 19.
    - `Role::ALL` (`:337`), `id()` ("collision"), every `scheme_color` arm (`:399`) and Preferences get an entry.
    - The colour-blind set needs a distinct hue: use the set's warning colour.
    - The test at `look.rs:802` checks the role count.
    - Settings save colours by id (`:665-668`), so old settings files stay valid.
  - In `ui.rs` near `:1979-1996`: objects whose ids are in `active_at(play_t)` (events with `t ≤ play_t ≤ t_exit`, or `≤ last sample` when open) are tinted toward the role colour, mixing 0.5, before selected and hover.
  - A small cross at `point` while active.
  - Robot links map to `RobotInstance.links[k-1]`, the base to `.base`, the tool to `.tool_object`, parts to their own ids.
- **Live:** `collision.live on=true` runs `check_pose` when the joints change (jog, drag, playback frame). It keeps the built `CollisionScene` in the app and rebuilds it only when the scene may have changed: `journal.generation()` changed (`journal.rs:187`), the station was replaced, visibility or the tool changed, or the matrix changed. Building the scene (closedness per mesh, O(n log n)) must not run every frame, or it eats the 1 ms budget. It tints the same way and shows nothing in the log. Span `collision` in `perf.rs`. Live highlight during jog and playback is in scope (D24).
- **Automatic check after a station simulation (D24):** when a station run finishes, the check of that run starts at once, in the background with progress and Cancel, exactly as the button does, and fills the card, the tint and the event log. It is one call in the one place a station run completes: today the engine `simulate` command (headless and MCP) and the Simulations manager's completion (`ui/simman.rs:347`, `366`); after M4-d1 lands, `program::run_station` (D20), which both paths call, so the call moves there with it. The engine `simulate` gains an optional `collisions` Bool (default true for station runs) and adds "N collisions" to its message; window runs do not block on it. Backup runs are not checked automatically in this package (see Questions, item 3).
- **Not by colour alone:** while a contact is active, a text label "Collision: tTool - Wall" (i18n) sits beside the cross, and the card's rows name both bodies, so the highlight passes the release accessibility audit (`docs/plan/release.md`, no colour-only status).
- **Event log:** after a check, one `VcEvent { warn: true }` per event: "Collision at 12.34 s: IRB4600_link3 - Fence" (near miss: "Near miss (8.2 mm) at ..."), plus a summary line. Add `fn log_line(&mut self, ctx, text, warn)` beside `log_status` in `ui/controller.rs`.
- **Matrix editor:** a "Collision matrix" window from the Simulation ribbon group Check and from the card.
  - A lower-triangular grid: rows and columns Base, Link 1..6, Tool, then each visible part.
  - Each cell is a checkbox with a tooltip giving the reason when off ("next to each other", "touch at home (approximate shapes)", "you turned it off").
  - Row and column header clicks toggle the whole row; "Reset to defaults".
  - Every click runs `collision.matrix ...` through the engine (one undo step).
  - Right-click on several selected bodies in the trees offers "Collisions: ignore between these" and "check between these" (all pairs among the selection, one step).
- **Same window for station and backup:** the card and the editor appear in both, in the same places.

### Engine commands (none exist with these names; checked against `api/commands.rs` SPECS)

This package owns every `collision.*` name (D28). M8-ev2 (`docs/plan/m8-s6-everywhere.md`) only rewires UI actions to them and never adds a second name.

| Command | Params | edits | kind (D15) | Does |
|---|---|---|---|---|
| `collision.check` | `what` Choice(run, pose) default run; `clearance` Number mm (default the station's, 0); `tip` Number mm (default 5); `bodies` Text (optional list: only pairs touching these) | false | Read | Checks the last run (error "Run the program first" when none) or the current pose; rows: `12.340 s  IRB4600_link3 - Fence  contact at [x, y, z]`; message: "2 collisions in 14 980 positions" |
| `collision.matrix` | `a` Text bodies; `b` Text bodies (default: pairs within `a`); `on` Bool; `reset` Bool | true | Edit | With no a and no reset, lists the pairs that are off, with reasons. `reset=true` (no a) restores the defaults. `a` given without `on` is an error ("say on=true or on=false"), and so is `b` without `a`. Otherwise it sets every pair a x b (same-body pairs and static-static pairs skipped and counted in the message) in one undo step. Saved with the station. |
| `collision.live` | `on` Bool | false | Setting | Live highlight while jogging and playing (a per-user setting) |

- `kind`: `api::Spec` gains an explicit `kind` (Read, Edit, Setting, File, Controller) in another package (D15). If it exists when M3-b4a lands, set it as in the table. If it does not, set `edits` as in the table; `collision.live` then carries `readOnlyHint` like every `edits: false` command (`agent.rs:187`). If M8-5's `agent::is_reading` exists by then, add `collision.live` to its exclusions (C23), so a hook or subagent limited to reads cannot flip a user setting. The package that adds `kind` classifies the three commands as in the table.

The body list resolver (`api/refs.rs`, new `bodies()`) accepts:

- names and globs over the robot base (`IRB4600`), links (`IRB4600_link1`..`6`, `robot.rs:280`), tool (its tooldata name, for example `tTool`) and visible parts;
- the groups `robot` (base + links), `links`, `tool`, `parts`. An object whose exact name equals a group word wins over the group;
- `@sel` and `all`.

A misspelt name becomes `ApiError::unknown_name`, as `objects()` does.

**Undo:** add `journal::Step::CollisionMatrix(Box<CollisionSettings>)`, where `CollisionSettings { overrides: Vec<(BodyKey, BodyKey, bool)>, clearance_mm: f64 }` is the whole user part of the matrix. Applying it swaps the state's settings with the boxed ones and returns the old ones, as `Step::Program` does (`journal.rs:87`). `collision.matrix` records exactly one such step per call. All three commands also become MCP tools automatically through the agent tool layer, which mirrors engine commands.

### Station file

- Add a `"collision"` object: `{"clearance": mm, "pairs": [{"a": key, "b": key, "on": bool}]}`, written only when it differs from the defaults.
- Keys: `"base"`, `"link1"`..`"link6"`, `"tool"`, or `{"object": old_id}`. Object keys are remapped through the same `object_map` the parents use (`archive.rs:580-588`). A pair whose object id is not in the map is dropped, not an error: the object it named is gone. Unit test `collision_pair_with_missing_object_is_dropped_on_load`.
- When present, write the next format version, allocated at integration (D19, C9): re-read `VERSION` in `archive.rs` when the package lands and take the highest plus one. In the planned order M2-d3 takes 5 (and fixes `archive.rs` writing `VERSION` for version-4 content), so this section is expected to be **6**; M4-d1 and M5-a2 follow. Teach the loader the new number (its accepted list grows by one) and follow the "lowest version that holds the content" rule: a file without a collision section keeps the version its other content needs, byte for byte. Tests `collision_section_absent_keeps_old_version_bytes` and `collision_section_writes_the_allocated_version` (asserts the written number equals the `VERSION` constant at the time, not a literal 5 or 6).

### Performance target (to measure, not assumed)

- Full check of a 300 s run sampled at 20 ms (15 000 samples), IRB 4600 shells + default tool against 10 parts totalling 200 000 triangles: **≤ 1.5 s optimized on the development PC, using all its cores**, and report the debug time and the core count `available_parallelism` returned.
- `check_pose`: **≤ 1 ms optimized** (live mode at 60 fps), with the scene already built.
- BVH build for 200 000 triangles (`Mesh::bvh()`, shared with picking): ≤ 100 ms optimized; scene build including closedness: report it.
- Measure with an example `crates/kine/examples/collide_bench.rs` (synthetic scene: the scripted boxes and procedurally generated plates with holes; it reads no file) and with `--perf-log` in the app; quote both outputs in progress.md. Timings are taken on the development PC only; CI machines are shared and their times are not budgets.
- Add the budgets to `docs/quality.md` only after the user agrees, since that file defines budgets.

## Work packages

Order and placement (critic waves): M3-b1a, M3-b1b and M3-b2 form one small-crate chain in wave 2, beside the M3-c chain (they share only the module line in `kine/src/lib.rs`, F2). M3-b3 and M3-b4a/b4b run in the spine lane in wave 11, after M2-d3 (wave 2) and M2-b2 (wave 9). None of these packages edits `crates/virtual-controller/src/exec.rs` (D2).

How each package is verified locally: in the agent's own target folder, never the default target folder (a running app may lock it): `$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\openstation-target-verify"`, then the package's `cargo test ... --target x86_64-pc-windows-msvc --offline`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check`; quote the output. CI (`.github/workflows/ci.yml`) then runs fmt, clippy -D, build and every test of the workspace on Windows, Linux and macOS for each push; the box is ticked only with the local output quoted and the CI run green.

### M3-b1a - station-model BVH: AABB and nearest queries, cached on Mesh (station-model only, S)

- Builds the app: no (station-model; its dependents kine, viewport and the app only recompile).
- Depends on: none. If M2-b2 has landed, it only adds the two queries.
- Files: new `crates/station-model/src/bvh.rs`, `crates/station-model/src/mesh.rs` (the `bvh` `OnceLock`, `bvh()`, `bvh_if_built()`, hand-written `PartialEq` and `Debug`, reset in `append_transformed`), `crates/station-model/src/lib.rs` (`pub mod bvh;`).
- Steps: `Bvh::build` and `node_count` exactly to M2-b2's interface; `query_aabb`; `for_each_near`; the `Mesh` cache.
- Unit tests (station-model): proptest `bvh_query_aabb_is_a_superset_of_brute_force` (every triangle whose own f32 box overlaps the query is returned); proptest `bvh_for_each_near_finds_the_brute_force_nearest` (point-to-triangle distance as the visitor, against a linear scan); `bvh_leaves_hold_at_most_four_triangles_and_every_triangle_once`; `bvh_of_identical_centroids_terminates`; `mesh_equality_ignores_the_bvh_cache` (a mesh with a built BVH equals its clone without one); `append_transformed_resets_the_bvh`.
- CI: `cargo test --workspace` runs these on Windows, Linux and macOS.
- Docs: `station-model` module doc for `bvh` (one BVH for picking and collisions, D5); decisions.md one line: "One BVH in station-model, shared by picking and collisions (D5); AABB and nearest queries added by M3-b1a".

### M3-b1b - kine::collide shapes, GJK, TriMesh (kine only, M)

- Builds the app: no.
- Depends on: M3-b1a.
- Files: `crates/kine/src/collide/{mod,aabb,shape,gjk,trimesh}.rs`, `crates/kine/src/lib.rs` (module line and status docs).
- Steps:
  1. `Aabb`.
  2. `ConvexPolytope` / `Support` / `Placed` / `Tri`.
  3. GJK with S1D, S2D, S3D exactly as in Approach.
  4. `TriMesh::new(Arc<Mesh>)` over `mesh.bvh()` (closed flag, `contains`, `distance_to`), with the 1e-3 mm padding at every f32/f64 boundary.
- Unit tests:
  - `s1d_both_vertex_regions_and_edge`, `s2d_every_region_of_a_triangle`, `s3d_inside_and_each_facet`;
  - `separated_boxes_distance_is_exact`, `touching_faces_give_zero`, `overlapping_boxes_intersect`, `identical_shapes_intersect`;
  - `needle_and_zero_area_triangles`, `duplicate_vertices`, `far_from_origin_1e5`, `parallel_edges_witnesses_on_both`, `segment_through_triangle_interior`, `gjk_never_hits_the_iteration_cap_in_tests`;
  - proptest `gjk_matches_brute_force_on_tetrahedra_triangles_segments_points`. Oracle: distance = min over vertex-triangle (Ericson closest point on triangle, written in the test) and segment-segment closest points; intersection by SAT with face normals and edge cross products; agreement required outside a 1e-6 mm band.
  - proptest `gjk_lower_bound_never_exceeds_true_distance` (same oracle: `lower_bound ≤ oracle + 1e-9` and `distance ≥ oracle - 1e-9`);
  - proptest `trimesh_broad_phase_never_drops_a_touching_triangle` (the padded `query_aabb` against a brute-force overlap test in f64), proptest `mesh_distance_matches_brute_force`, `mesh_distance_with_upper_bound_returns_a_lower_bound` (a far shape: the returned value ≤ the brute-force distance);
  - `cuboid_is_closed_plate_with_hole_open_when_cut`, `contains_by_parity_inside_outside_and_on_edge`, `empty_mesh_is_refused`.
- CI: all of the above on Windows, Linux and macOS (pure Rust, no window).
- No E2E (no user-facing change). Docs: `kine/src/lib.rs` status paragraph.

### M3-b2 - scene, matrix, contact time, the scripted scene (kine only, M)

- Builds the app: no.
- Depends on: M3-b1b.
- Files: `crates/kine/src/collide/{scene,sweep}.rs`, `crates/kine/tests/collide_scene.rs`, `crates/kine/examples/collide_bench.rs`.
- Steps:
  1. `BodyKey`, `Matrix` with reasons, `CollisionScene::new` with the lever table.
  2. `default_matrix`, `check_pose`.
  3. Swept AABBs, CA, exit bisection, `sweep_range`, `merge_chunks`, stop flag.
- Unit tests:
  - `lever_bound_holds_for_random_joint_steps` (proptest: the measured max vertex displacement over an interval ≤ μ, and relative displacement ≤ μ_rel);
  - `default_matrix_excludes_adjacent_and_touching_at_home`, `matrix_pair_order_does_not_matter`, `user_off_then_reset`;
  - `check_pose_reports_self_collision_when_wrist_bends`: the scripted scene's boxes at q = [0, 0, 0, 0, ±115°, 0]. There the Link6 box enters the Link4 box (the fork end at x ≤ 1460). The second pass checked this by sampling: Link6 grid points fall inside Link4 at θ5 = −125°, −110°, 110° and 120°, and not at ±90°. The test first asserts the overlap with an independent OBB-OBB separating-axis test written in the test, then expects `check_pose` to report (Link(4), Link(6)), a non-adjacent pair. (The first draft's "link 4 against link 2 when folded" cannot be built: those boxes never overlap anywhere in θ3's −180°..75° range.) Also assert that q = 0 reports no self pair;
  - `base_is_never_paired_with_static_bodies`: a floor part touching the base box at q = 0 produces no event and no `starts_in_contact`;
  - `touch_at_home_is_only_for_robot_pairs`: a part touching the Tool at q = 0 stays enabled in `default_matrix()`, and the run reports it with `starts_in_contact`;
  - `zero_length_interval_with_a_jump_is_checked`: two samples with the same t and different joints that pass through a wall. The event is reported at that t;
  - proptest `ca_is_never_late`: random linear joint intervals for one box against one wall; reference by dense sampling at 1e-5 s, with CA t ≤ first dense hit + 1e-9 and the distance at CA t ≤ clearance + tol;
  - `exit_time_is_bisected_to_tolerance`, `starts_in_contact_is_reported_at_t0`, `near_miss_with_clearance_reports_min_distance`, `stop_flag_returns_a_stopped_partial_report`;
  - integration tests in `tests/collide_scene.rs`, as listed under "Scripted interference scene".
- Run in the agent's own target folder (see above):
  - `cargo test -p kine --target x86_64-pc-windows-msvc --offline`; quote the output.
  - Then `cargo run -p kine --example collide_bench --release --target x86_64-pc-windows-msvc --offline`; quote that too (the bench prints the approximate-event count and the core count).
- CI: the unit, proptest and scene tests run on Windows, Linux and macOS; clippy `--all-targets` there also compiles the bench. The bench itself runs only on the development PC (its timings are the budget evidence).
- This closes the acceptance box at the core level. The box is ticked only at integration with the app scenario of M3-b4a.

### M3-b3 - app adapter and migration (App, M)

- Builds the app: yes.
- Depends on: M3-b2; M2-d2 (`shell_pieces`), M2-d3 (`RobotInstance.description`, `link_shells` removed), M2-b2 (`Arc<Mesh>`, `Station::mesh_arc`).
- Files: `crates/openstation-app/src/robot.rs` (`ToolDef::pieces` only), `collision.rs` (rewrite as above), `hook.rs` (`AppAutomation::collisions`, cleared with `last_sim`), `state.rs` (`collision: CollisionSettings { overrides: Vec<(BodyKey, BodyKey, bool)>, clearance_mm: f64 }`), `journal.rs` (`Step::CollisionMatrix`), `ui/simview.rs`, `ui/ribbon.rs` (enable for backups), `ui.rs` (`collisions` field moves to automation; demo menu), `ui/tasks.rs` (the check as a background task; until M3-b4a adds `collision.check`, the task calls `collision::check_run`, the function the command will call), `i18n.rs` (texts, no forbidden glyphs). Structural files of the spine lane (F4 `hook.rs`, F5 `ui.rs`, F8 `state.rs`/`journal.rs`, F12 `robot.rs`, F20 `ui/tasks.rs`): no other package on them in the same wave.
- Tests (in `collision.rs` unless noted):
  - keep `a_tool_through_a_part_is_found_and_a_clear_run_is_clear`, with its assertions unchanged apart from the type;
  - add `an_arm_link_through_a_part_is_found`, `hidden_parts_are_not_checked`, `tool0_stub_still_detected`, `tool_pieces_stop_short_of_the_tcp_by_the_tip` (the cut rules above, including `len - tip ≤ 0` giving no pieces), `contact_time_is_between_samples` (block placed so the contact falls mid-interval, `t` strictly between two sample times), `backup_mode_check_runs` (the synthetic backup: `imported::write_sample_backup(dir)` into a fresh temp folder, as `ui/cell.rs:1005-1013` does, then `AppState::import_backup`, simulate, check; it reads no file outside the temp folder), `a_new_station_uses_its_own_mesh`, `report_cleared_with_the_run` (a new simulate clears `AppAutomation::collisions`), `every_catalog_robot_builds_a_scene` (for each `robots::catalog()` entry: `scene_for` succeeds and q = 0 reports no enabled self pair);
  - `journal.rs`: `collision_matrix_step_undoes_and_redoes` (the swap restores the previous `CollisionSettings` exactly);
  - perf: time the demo run check in debug and release and quote it.
- CI: these tests run on Windows, Linux and macOS with the rest of the app suite. Locally also `openstation.cmd smoke` and `doctor`.

### M3-b4a - engine commands, body names, station file, E2E SC-M3-02 (App, M)

- Builds the app: yes.
- Depends on: M3-b3. Takes the `.ostation` version after M2-d3's (expected 6; allocated at integration, D19).
- Files: `api/commands.rs` (Specs and handlers of `collision.check` and `collision.matrix`; append-only registry, F7), `api/refs.rs` (`bodies`), `ui/tasks.rs` and `ui/simview.rs` (the button's background task now runs `collision.check` through the engine), `archive.rs` (collision section, version; F3: no other `archive.rs` package in the same wave), `e2e/scenarios/SC-M3-02-collision-pair-and-contact-time.md` (SC-M3-02 is reserved for this package by `docs/plan/m3-tests-motion.md`, whose ids start at SC-M3-10), `crates/openstation-app/tests/collision.rs`, `docs/roadmap.md` (map SC-M3-02).
- E2E SC-M3-02 (test `sc_m3_02_collision_check_reports_the_pair_and_contact_time` in `tests/collision.rs`):
  ```
  SCENARIO SC-M3-02: The collision check reports the expected pair and its contact time
    GIVEN  station.new with the IRB 4600 at its zero pose, ToolDef::default mounted (TCP 300 mm),
           shape kind=box size=3000,200,2500 at=0,1000,0 (at = the minimum corner) renamed to "Wall"
           (rename name=<created> to=Wall), so Wall spans x 0..3000, y 1000..1200, z 0..2500,
           and a path with MoveJ from the home target to the same target turned 35 degrees about base Z
    WHEN   simulate; collision.check
    THEN   exactly one event, pair tTool - Wall. Its time is within 1 ms of the oracle time: the time at which
           axis 1, interpolated linearly through the run's own samples, reaches theta*_tool = min over the
           vertices (r >= 1000) of tTool's collision pieces of asin(1000/r) - phi. The event's point has y within
           0.05 mm of 1000. AppAutomation::collisions holds it, and the row text names both bodies. The test also
           computes theta* for every other body (base, links, from shell_pieces) and asserts each is above
           35 degrees, so "exactly one" follows from the oracle, not from luck
    WHEN   collision.matrix a=tTool b=Wall on=false; collision.check
    THEN   no event; the message says no collision in N positions
    WHEN   undo; collision.check
    THEN   the tTool - Wall event is back
    WHEN   collision.matrix a=tTool b=Wall on=false; save; open the file again
    THEN   the pair is still off; collision.matrix reset=true turns it on; robot.joints at the event time's
           joints (joints_at(trajectory, t_enter) + 0.01 rad on axis 1); collision.check what=pose reports
           tTool - Wall
    TAGS:  M3 collision
  ```
  - Why 35°:
    - The first draft's 60° drives links 6, 5 and 4 into the wall too, so its "exactly one event" was false.
    - The second pass estimated the real-shell oracle angles from today's `link_shells`/`ToolDef::mesh` vertices: tool tip about 0.56 rad (with the 5 mm tip cut), link 6 about 0.645, link 5 about 0.662 (stub) and 0.678 (drum), link 4 fork about 0.690.
    - 35° = 0.611 rad lies between the tool and link 6 with 0.034 rad of margin. These are estimates: the test computes them, never copies them.
    - By the time this package lands, the shells are M2-d2's generated ones (flange face still at x = 1580, wrist r 80, flange r 62.5, per `docs/plan/m2-robots.md`), so the link angles can move a little. The test computes every body's θ* from `shell_pieces` and asserts the 35° margin; if the generated shells leave less than 0.01 rad on either side, stop and report the computed angles instead of changing the scenario silently.
  - Check first that the MoveJ turns only axis 1: assert that the other joints stay within 1e-9 of 0 across the trajectory. If IK picks another solution, place the second target by joints instead: build the station in Rust in the test (as other app tests do) and run only the collision steps through the engine.
  - The tool is mounted with `RobotInstance::set_tool` in the test setup (no engine command mounts a tool).
- More tests (`tests/collision.rs` unless noted):
  - `collision_matrix_acts_on_all_listed_pairs_in_one_step` (a=links b=parts);
  - `collision_matrix_rejects_unknown_names`;
  - `collision_check_pose_without_run`;
  - `collision_matrix_without_on_is_refused` and `collision_matrix_is_one_undo_step` (undo restores every pair the call changed);
  - `bodies_resolves_groups_globs_and_exact_names_first` (`api/refs.rs` unit test);
  - `archive.rs`: `collision_section_absent_keeps_old_version_bytes`, `collision_section_writes_the_allocated_version`, `collision_pair_with_missing_object_is_dropped_on_load`.
- CI: all of these, SC-M3-02 included, run on Windows, Linux and macOS (headless `AppAutomation`, no window). Locally also `openstation.cmd smoke` and `doctor`.
- Docs:
  - roadmap (tick the acceptance box only at integration, with quoted local output and a green CI run; map SC-M3-02);
  - progress.md;
  - CHANGELOG (the behaviour change above);
  - decisions.md: the new assumption for shapes, interpolation and exclusions (next free A-number at integration), and an entry superseding the "Tool collisions" one;
  - the user guide section on collisions (commands);
  - `kine/src/lib.rs` status.

### M3-b4b - window: highlight, live, event log, matrix editor, check after each station run (App, M)

- Builds the app: yes.
- Depends on: M3-b4a; M2-a5 (`ui::testkit::Headless`, S12).
- Files: `look.rs` (`Role::Collision`), `ui.rs` (tint, cross, label, live; F5: the only structural `ui.rs` package in its wave), `ui/controller.rs` (`log_line`), new `ui/collmatrix.rs` (the editor), `ui/objmenu.rs` (right-click "Collisions" entries), `ui/ribbon.rs` (Collision matrix button), `ui/simman.rs` (start the check when a station run completes), `api/commands.rs` (`collision.live` Spec and handler, `simulate collisions=`), `settings.rs` (live flag; F10 serial), `i18n.rs`, `crates/openstation-app/tests/collision.rs`.
- Tests:
  - `collision_live_setting_round_trips` (on an in-memory settings value, as the smoke run does: never a real settings file);
  - `active_at_lists_bodies_in_contact_at_play_t` (pure function: open stretches, closed stretches, `t_exit` boundaries);
  - `station_simulate_runs_the_collision_check` (engine `simulate` on a station with a part in the tool's way fills `AppAutomation::collisions`; with `collisions=false` it stays empty; a backup run leaves it empty);
  - `live_scene_is_rebuilt_only_when_the_station_changes` (jogging twice reuses the scene; an edit that bumps `journal.generation()` rebuilds it);
  - `look.rs`: the role-count test updated to 19, and `old_settings_without_collision_colour_still_load`;
  - window, through `ui::testkit::Headless`: `collision_tint_and_label_show_during_playback` (after SC-M3-02's setup, `play_t` inside the event: the tool object is tinted and the label names both bodies) and `matrix_editor_click_runs_collision_matrix` (one click records one undo step).
- CI: all of the above on Windows, Linux and macOS (the headless harness as M2-a5 sets it up there). Local only: a screenshot via `--demo-menu collisions` with the tint visible (look at the image), `openstation.cmd smoke` and `doctor`.
- Docs: progress.md, CHANGELOG (highlight, live, matrix editor, automatic check), the user guide (window), decisions.md (the automatic check after station runs, D24). With this package the scope line (matrix, on-contact highlight, event log) is complete.

### M3-b4c - a station robot without a tool is checked without the 50 mm stub (App, S)

Added by the lead on 2026-12-24 (lead note L38), after M3-b4b made every station run check itself.

- Builds the app: yes.
- Depends on: M3-b4b.
- **Why.** Without a mounted tool the check adds a stub that stands for one: a thin prism from the flange out to 50 mm less the tip (`collision::tool0_stub_pieces`; the old check's choice, kept by M3-b3). But a station robot without a tool moves its flange to the targets: with `tool0` the TCP is the flange. A target on a part's surface therefore puts the stub up to 45 mm inside the part, and the check reports a collision of a body that does not exist. M3-b4b measured it on the demo station that opens at start: 3 collisions of `tool0` with the plate in 94 positions. Every station run is now checked by itself, and a check that finds something takes the status bar and brings the Collisions card forward. So every run of the demo, and of any new station whose targets lie on a part before a tool is mounted, reports collisions that are not there. (At integration the `--demo-menu io` scene's run was given `collisions=false`; without it the Collisions card replaced the I/O tab the scene shows.)
- **The rule.** The stub is used only where the check does not know the tool the moves are made with:
  - a **station** robot without a mounted tool has no tool body. Its base and links are checked, nothing beyond the flange (the tip rule has nothing to leave out). `CollisionReport::tool_stub` is false and the card shows no stub note. `tool0` is then no body name on a station, and `bodies=tool` names nothing: refuse it by name with the reason, as hidden parts are refused, never report "clear" for a body that is not there (say in the notes which sentence);
  - an opened **backup** keeps the stub exactly as today, unless a station tool is mounted: its moves name `tooldata` the check does not read (the card's note and question 5 below stand).
  One place decides it (where the scene's parts are gathered from the state: a backup is `state.cell.is_some()`), so the check of a run, the check of a pose, the live highlight and the check after a run all agree.
- **Tests that used the stub on a station** mount a tool instead (`ToolDef::default()` through the robot's `set_tool`, as `demo_collisions` does) and place their block where the tool's body passes; a test that is about a backup keeps the stub. Find them all with a search for `tool0` and `tool_stub` in `crates/openstation-app`. Known today: `collision::tests::tool0_stub_still_detected` (becomes two statements: a station without a tool has no stub, a backup has it), the window tests of `tests/ui_headless.rs` that place `Clamp` on the stub (`collision_check_runs_in_the_background_for_every_source`, `collision_checks_from_the_api_and_ai_clients_run_in_the_background`), `tests/collision.rs` where a row starts with `tool0 - `, and M3-b4b's tests that count on the demo run's three collisions (`collision_tint_and_label_show_during_playback`, `station_simulate_runs_the_collision_check`, `engine_station_runs_in_the_window_are_checked_in_the_background`, and any other that reads "collision(s) in" after a plain run of the demo). No test is weakened: each keeps what it proves, with a body that exists. SC-M3-02 does not change (its station has a tool, its backup form keeps the stub): show that both of its tests pass unchanged.
- **New tests:**
  - `a_station_without_a_tool_has_no_stub` (unit, `collision`): the demo station's run is clear; a block on the flange's axis 25 mm out is not reported; a block that link 6 passes through is;
  - `the_demo_run_reports_no_collision` (`tests/collision.rs`): `simulate` on the demo station says its check found nothing, and the report has no event;
  - a window test in `tests/ui_headless.rs`: after the demo's run the status bar keeps the run's sentence and the section shown stays the one that was shown (the automatic check found nothing), for the Simulation section's Run tab and for its I/O tab;
  - `ui/io.rs::demo_io` runs a plain `simulate` again (take `collisions=false` and its comment out) and `io_demo_scene_sets_up_the_tab_through_the_commands` passes.
- **Texts:** `CollisionStubNote` and `CollisionBackupNote` say what is true afterwards (the stub only in a backup). The user guide's lines about the collision check and the CHANGELOG line go into the notes (shared docs).
- **Not here:** reading each move's `tooldata` in a backup (question 5: later work); mounting a tool on the demo station (the demo's geometry does not change).
- Local only, the lead's: the screenshot `--demo-menu collisions` (a mounted tool: unchanged) and a run of the demo in the window; `openstation.cmd smoke` and `doctor`.
- Docs (text in the notes): decisions.md (the rule and why; the "Tool collisions" entry's 50 mm stub now holds for backups only), progress, CHANGELOG, the user guide.

## Risks and what stays [UNVERIFIED]

- The geometry is approximate (shells and cosmetic tool). A clear check means the drawn shapes do not touch, not the real robot. It stays [UNVERIFIED] against real IRB 4600 geometry until ABB CAD or measured data exists (M2-d).
- Contact times are exact for linear joint interpolation between the virtual controller's samples, not for the real controller's path (A24-A27).
- Performance numbers are targets until measured. If the CA iteration counts near grazing contacts dominate, lower `max_events` or raise `tol_mm` to 0.05 mm only with the user's agreement.
- `TouchAtHome` exclusions can hide a real collision of the same pair elsewhere on the path (for example link 2 against the base when the arm folds back). The matrix editor shows them, and the default should be questioned (below).
- Shared files and order (critic F-items):
  - `robot.rs`: M2-d3, then M3-b3 (`ToolDef::pieces` only), then M5-a5 (F12). The link shells are M2-d2's; this brief does not touch them.
  - `station-model` `mesh.rs`/`bvh.rs`: M3-b1a writes the BVH to M2-b2's interface; M2-b2 extends it (F13).
  - `ui.rs`, `hook.rs`, `state.rs`, `journal.rs`, `settings.rs`, `ui/tasks.rs`, `ui/controller.rs`: spine lane, one structural package per wave (F4, F5, F8, F10, F20).
  - `archive.rs`: version allocated at integration (D19, F3).
  - `api/commands.rs`, `i18n.rs`, `ui/objmenu.rs`, `ui/ribbon.rs`: append-only entries (F7, F9).
- If M4-d1 lands before M3-b4b, the automatic check hooks into `program::run_station` directly instead of the two call sites named above (D20).
- The CA cap fallback (`approximate = true`) can be late or miss a shallow graze. How often it fires on real runs is unknown until measured. The bench must print the count of approximate events.
- The S1D/S2D/S3D formulas are derived in this brief, not copied (Fact 16). Their correctness rests on the brute-force oracle proptests passing; until those pass, the narrow phase is unverified.
- Backup mode uses the station's base placement (A32: the MOC base frame is not read). Collisions in a backup carry that caveat in the panel.

## Questions for the user

These are the open parts of the plan's merged question Q24 (critic review section 8). Settled already: one BVH in station-model (D5); the live highlight and the automatic check after a station simulation are in scope (D24).

1. **Should the Collisions check include the robot's own links and self-collision by default, not only the tool?** This changes what users see today: more findings, and contact times instead of sample times. Recommendation: yes, with `bodies=tool` (engine) and a "Tool only" tick in the card to get the old scope.
2. **Default exclusions: turn off pairs that touch at the all-zero pose** (the approximate shells may make base and link 2 touch), as well as adjacent pairs? Recommendation: yes, shown in the matrix with the reason "touch at home (approximate shapes)", so they can be turned back on.
3. **Check backup runs automatically too?** Station runs are checked automatically (D24). Recommendation: backups only when the run is under 10 minutes of robot time, until the performance is measured; until answered, backups are checked only on the button.
4. **May the collision budgets (full path ≤ 1.5 s optimized on the development PC, pose check ≤ 1 ms) go into `docs/quality.md`?** Recommendation: yes, after M3-b2 measures them.
5. **In a backup, which tool should the check use?** Today a backup opens with no tool mounted, so the 50 mm stub stands in. Recommendation: for now, the station's mounted tool (stub if none), with a line in the panel. Reading each move's `tooldata` from RAPID is later work.

## Reconciliation notes

- D4 / C7: link pieces come from `station_model::robots::shell_pieces(desc)`; the `robot.rs` `link_pieces` split and its test are removed; M3-b3 depends on M2-d2/M2-d3 and keeps only `ToolDef::pieces` in `robot.rs`.
- D5 / C8: one BVH in `station-model` cached on `Mesh`; `kine::collide::bvh` removed; M3-b1a writes `station_model::bvh` to M2-b2's interface plus `query_aabb` and `for_each_near`; `TriMesh` holds `Arc<Mesh>` and its cached BVH, f32 boxes padded by 1e-3 mm.
- D5: the private `MeshCache` with FNV fingerprints removed; `scene_for`/`check_pose` lose the cache parameter; test renamed `a_new_station_uses_its_own_mesh`; M3-b3 needs M2-b2's `mesh_arc`.
- D24: live highlight and the automatic check after station simulations are in scope; added the post-run check (engine `simulate collisions=`, Simulations manager) to M3-b4b; my old question 3 narrowed to backups.
- D19 / C9 / F3: the station-file section takes the version at integration (expected 6 after M2-d3's 5), with a test that reads the constant.
- D20 / C25: the automatic check moves into `program::run_station` once M4-d1 lands.
- D28 / C17: this package owns `collision.*`; M8-ev2 only rewires to it.
- D15 / C23 / S17: command table gains a `kind` column (Read, Edit, Setting) and a fallback while `kind` does not exist.
- D2 / F1 / F2: stated that no package here edits `exec.rs`; M3-b runs beside the M3-c chain, sharing only the `kine/src/lib.rs` module line.
- S12: window checks use M2-a5's `ui::testkit::Headless` (two named tests) before screenshots.
- F4, F5, F8, F9, F10, F12, F13, F20: file-order notes added to the packages and the risks.
- N1 / N3: CI coverage stated per package (fmt, clippy, build, tests on Windows, Linux, macOS); bench timings and screenshots stay local.
- N1 (public repository): removed the development PC's core count and "the user's open app" wording; test data described as synthetic, reading no outside file.
- Package split: M3-b1 split into M3-b1a (station-model BVH) and M3-b1b (kine shapes, GJK, TriMesh); M3-b4 split into M3-b4a (engine, file, SC-M3-02) and M3-b4b (window, live, automatic check), each ending compiling and tested.
- Release accessibility audit (`docs/plan/release.md`): the contact highlight carries a text label, not colour alone.
- SC-M3-02 kept (reserved by m3-tests-motion); its test is named `sc_m3_02_collision_check_reports_the_pair_and_contact_time`; the 35° margin is re-checked against M2-d2's generated shells.
