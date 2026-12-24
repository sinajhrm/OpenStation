# M3 motion: acceptance tests, AccSet, reorientation zones, singularities - brief

**Packages:** M3-a, M3-c (refined below as M3-a1..a3, M3-c1..c9; M3-c5 not scheduled) - **Closes:** "Proptest: for random reachable targets, `IK → FK` reproduces the target within 0.01 mm / 0.01° honoring the requested configuration."; "Golden trajectory fixtures for MoveJ / MoveL / MoveC / blended-corner cases (sampled joint streams within 0.01 mm)."; "Property test: blended paths never exceed programmed speed/acceleration limits (velocity continuity)."; plus the M3 scope lines "wrist / shoulder / elbow singularity detection and reporting", "`zonedata` blending" (Cartesian corners in M3-c1/c2, MoveJ-to-MoveJ corners in M3-c6; mixed joint/linear corners stay stop points with a note), "`\V` and `\T` speed semantics", "acceleration-limited profiles", "per-move and per-path cycle-time estimates" - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 22 facts confirmed, 2 corrected, 0 moved to unverified (one inference split off from Fact 19 into A-M3-10); 3 facts added (25-27). Code claims re-read; added what changes the design: the sampler is linear in time between planner nodes and the Hermite corners are not arc-length parameterized (both would make the M3-a3 property fail for reasons other than physics), station `simulate` regenerates RAPID from the station program (so RAPID motion instructions can only be exercised through a backup), backup runs keep no joint trajectory, and "Closest approaches" exists only in the backup panel. Second-pass changes are marked "(2nd pass)".

**Reconciled with the plan 2026-12-23:** golden fixtures now bless through `OPENSTATION_BLESS=1` with a per-crate `compare_or_bless` helper, VelSet/PathAccLim are recorded but not modelled and SingArea `\Wrist` runs as `\Off` (M3-c5 unscheduled), fly-by on joint moves (M3-c6) is decided and lands before the golden fixtures, the exec.rs packages follow the plan's serial order, and the app-side E2E and UI work moved out of the critical-path chain into three app packages (M3-c7, M3-c8, M3-c9).

Not in this brief: the collision box (M3-b) and robot families (M2-d).

## What exists

### kine (crates/kine/src)

- `model.rs`
  - `RobotModel` (lines 113-129): six `JointAxis` screw axes, `JointLimit {min, max, max_speed}` and `max_tcp_accel` (49 000 mm/s² for the IRB 4600-40/2.55, line 266).
  - `axis_accel(i) = max_speed / 0.25` (lines 205-207, assumption A25).
  - After M2-d1 (docs/plan/m2-robots.md) the model is built from a robot description in `station_model::robots` (`RobotModel::from_description`, `irb4600_40_255()` delegates bit for bit), and IK expands axes whose range exceeds ±180°. The tests below build their models that way.
- `fk.rs`: product-of-exponentials FK. `flange_pose` (44-46), `link_transforms` (32-40), `wrist_center` (52-57). Tests cross-check FK against the product specification's working-range table (102-130).
- `ik.rs`: closed-form IK with up to 8 branches.
  - `solve_flange_seeded` (147-272). Shoulder singularity: wrist centre on the axis-1 line, `r_xy < 1e-9` mm (168-175), θ1 taken from the seed. Elbow stretched or folded: `c0 < 1e-9` (195-199) gives one elbow branch and sets no flag. Wrist singularity: `sin θ5 < 1e-9` (217-230), θ4 taken from the seed; in that case the flipped-wrist representation is not generated.
  - `conf_data` (71-93): cfx bit 1 when θ5 < 0, bit 2 when `sin(θ3+χ) < 0`, bit 4 when radial < 0 (A17).
  - `quadrant` (52-58): counts a hair below a quadrant boundary as on it (`BOUNDARY_EPS` 1e-9).
  - `nearest_to_seed` (312-341); `solve_with_conf` (375-429). `solve_with_conf` returns `Exact` / `Arm` / `Nearest` (A31) and tries axes 4 and 6 one turn either way.
  - The existing proptest `ik_fk_roundtrip` (602-633) generates random in-limit joints, solves with `nearest_to_seed` **seeded with the generating joints**, and asserts FK within 0.01 mm / 0.01° and joints within 1e-6. It never asks for a configuration, so it does not test the acceptance wording "honoring the requested configuration".
  - The unit test `a_programmed_configuration_is_honored_from_any_seed` (446-474) checks 4 fixed postures from a far seed.
- `motion.rs`
  - `Trapezoid` (28-95): normalized trapezoid or triangle, unbounded jerk.
  - `JointMove::plan(model, from, to, speed_scale)` (162-204): synchronized; the most constrained axis sets the speed and acceleration caps (A25 accelerations). It has no acceleration-scale argument.
  - `stretched_to` (210-216): uniform time dilation.
  - `plan_linear` (269-300): a one-segment wrapper over `path::plan_path`.
- `path.rs`
  - `PLANNING_TCP_ACCEL` 15 000 mm/s² and `PLANNING_ORI_ACCEL` 20 rad/s² (45-48, A24).
  - `Segment {geometry, q_from, q_to, v_tcp, v_ori, zone_mm}` (126-143). `Segment::line` (162-179); `Segment::arc` (191-290), with MoveC orientation relative to the path.
  - `PathOptions {a_tcp, a_ori, sample_dt, tcp_to_flange}` (376-399).
  - `plan_path` (485-799) steps:
    1. Corner radii capped at half of each neighbouring segment (520-530, A26).
    2. Cubic Hermite corner pieces (542-559).
    3. A grid of nodes at `ds = max(total/20000, 0.5 mm)` (574-624).
    4. Orientation spans split at the corner apexes, each span one segment's own slerp, so orientation reaches each via orientation at the apex (627-642, A27).
    5. Per-interval cap `min(v_tcp, v_ori·ds/dθ)` (644-665).
    6. Forward and backward passes with `a_tcp` only (677-694).
    7. IK at the output samples, chained with `nearest_to_seed` (696-756).
    8. A **uniform** stretch of the whole path when any sample exceeds an axis speed (758-784).
  - (2nd pass) **The output sampler is linear in time between nodes** (710-724): `g = (tau − t[k]) / dt_k`, `pos = lerp(node_k, node_k+1, g)`, `q = nlerp(quat_k, quat_k+1, g)`. Inside one node interval the sampled velocity is constant and it jumps at every node. Where a node interval lasts longer than `sample_dt` (speed below `ds/sample_dt` = 0.5 mm / 4 ms = 125 mm/s, i.e. every start and stop), second differences of the samples show about `a·dt_k/dt`, up to ~2·a_tcp. Worked example from rest with a = 15 000 mm/s²: v1 = sqrt(2·a·0.5) = 122 mm/s, first interval mean 61 mm/s (8.2 ms), second mean 148 mm/s, so an 87 mm/s step inside one 4 ms window reads as ~21 700 mm/s² > 1.10·a_tcp. Sample positions are also chords between nodes, not points on the curve.
  - (2nd pass) **Hermite corners are not arc-length parameterized.** Nodes inside a `Piece::Corner` are placed at `w = k/steps` (593-600) while the planner treats `s = len·w` as arc length. For the symmetric 90° corner with `m = t·chord` the parameter speed |p'(w)| is 1.414·r at the ends and 1.62·r at the middle against a mean of about 1.55·r (computed by hand from the Hermite basis in `Piece::eval`, 444-451), so the real TCP speed at mid-corner is about 4-5 % above the planned speed and about 9 % below it at the corner ends. A corner between two v1000 moves therefore runs at ~1045 mm/s at its middle.
  - (2nd pass) `Piece::length` (455-469) integrates a corner with 32 chords; `rotation_only` (802-905) also uses a uniform stretch.
  - `rotation_only` (802-905) is the only place that uses `a_ori`.
  - `PathPlan {samples, tcp, duration, time_scale, passed_wrist_singularity, seg_end_times, length}` (403-419).

### virtual-controller (crates/virtual-controller/src/exec.rs)

- `exec_instr` (675-695): flushes the motion queue before any instruction that is not pure logic. Any `CallProcedure` to an external name flushes.
- `exec_instr` matches `CallProcedure { callee: Callee::Routine(_), .. }` as no-flush (690-693); an external call has `Callee::External(Name)` (program-ir/src/ir.rs 441-447) and `Name::identity` is lower case (`"tpwrite"` at 1012).
- `call_external_proc` (1003-1043): knows only `TPWrite` and `Stop`. **`AccSet`, `VelSet`, `SingArea`, `ConfJ`, `ConfL` and `PathAccLim` end the run** with "procedure '…' is not available in the virtual controller yet" (1038-1041). Corpus files under `crates/rapid-core/tests/corpus/valid/`: `04-motion-basic.mod` (lines 14-18: `ConfJ \On`, `ConfL \Off`, `SingArea \Wrist`, `AccSet 70, 70`, `VelSet 50, 800`; line 26 `MoveJ \Conc, p10, v1000 \V:=1200, z50 \Z:=60, …`; line 30 `MoveL … v500 \T:=4, fine, …`), `19-pick-place-cell.mod` (11-13: `ConfJ \On`, `SingArea \Wrist`, `AccSet 80, 80`), `38-whole-cell-demo.mod` (24-25: `ConfL \Off`, `AccSet 90, 90`).
- (2nd pass) `LOOKAHEAD = 50` (1047): the 50th queued Cartesian move forces a flush (1235), and `plan_path` always stops at the last point, so a zoned chain longer than 50 moves gets an artificial stop point every 50 moves. Not fixed by this brief; logged under "What is missing".
- `exec_motion` (1050-1241)
  - `\V`, `\T`, `\Z` and every other motion option are ignored with a one-time warning (1057-1060).
  - Speed: `v_tcp`, `v_ori` × override (1094-1100).
  - `decode_zonedata` gives only `fine` and `pzone_tcp` (value.rs 389-418), although `sysdata::zone` (sysdata.rs 21-31) holds all 7 components of every zN row.
  - Fly-by on MoveJ/MoveAbsJ runs as a stop point (1127-1128, 1171-1172, A18).
  - MoveJ honours the confdata through `solve_with_conf` (1148-1170). The module doc comment at lines 29-30 still says "`confdata` is not enforced"; it is stale.
  - `RunReport` (167-183) carries `log`, `cycle_time_s`, `trajectory: Vec<TrajSample>` (joints), `tcp_trace` (positions only) and `marks`.
- `flush_motion` (1244-1332)
  - Writes one log line per move with its duration, `seg_end_times` per move and `ExecMark`s.
  - On the last move it writes ", joint-speed limited x{time_scale}" (1299-1300).
  - It warns "path passes the wrist singularity" only when `passed_wrist_singularity` is set (1328-1330). That flag is set only when `sin θ5 < 1e-9` exactly, so in practice it almost never fires.
- `play_joint_move` (1368-1409): `JointMove` stretched so the TCP chord respects `v_tcp`/`v_ori` (A20).
- The plan's later exec.rs packages (docs/plan/m4-services.md M4-c2: resumable machine with an explicit stack; docs/plan/m4-signals-interrupts.md M4-a2: `rapid_sys.rs` with all RAPID system-procedure spelling) land **after** M3-c1..c4 and M3-c6. This brief therefore edits `exec_instr`, `call_external_proc`, `exec_motion` and `flush_motion` as they are today; M4-c2 captures their behaviour in its goldens before refactoring.

### openstation-app (the cycle-time and singularity views that exist)

- `imported.rs` 736-806 `PathStats`: peak TCP speed, smallest |axis 5| in Cartesian moves, axis-limit margins.
- `slow_moves` (860-): moves slower than their speed data.
- Per-routine times: `RunInsights::routines` (around line 700).
- Engine command `simulate` (api/commands.rs 725-731, 3026-3039) reports only the cycle time. `RunReport::cycle_time_s` and `marks` carry per-instruction start and end times.
- (2nd pass) **Where a run is kept, per source:**
  - Station: `AppAutomation::simulate` (hook.rs 387-) calls `program::simulate` (program.rs 1210-1217), which **regenerates the RAPID from the station program** (`generate_source`) every time; the full `RunReport` (joint trajectory included) is kept in `AppAutomation::last_sim: Option<Simulation>` (hook.rs 37; `Simulation { source, diagnostics, report }`, program.rs 646-653), not in `app.state`. (Later, northstar's M4-d1 routes every station run through `program::run_station`; `last_sim` stays where the report is kept.)
  - Backup: `ImportedCell::simulate` (imported.rs 3068-3072) keeps only `RunInsights` (imported.rs 979-1006: marks, `tcp_world`, `tcp_speed`, `PathStats`, slow moves) in `ImportedCell::insights` (1143). **The joint trajectory is not kept.**
- (2nd pass) **`rapid.write` in station mode is Code to Station** (api/inspect.rs 645-666 calls `sync_from_code`; codesync.rs 1-33): targets, work objects, the tool and MoveJ/MoveL/MoveC to declared targets with predefined speed/zone data become station objects; everything else "stays in the code" and is **not** in the program that `simulate` regenerates. So `AccSet`, `VelSet`, `SingArea`, `ConfJ`, `ConfL`, `PathAccLim`, `\V`, `\T` and `\Z` can be exercised end to end only through an opened backup: `rapid.write module=<name> text=…` replaces and builds a backup module (inspect.rs 648-659) and `simulate entry=<routine>` runs it as written (hook.rs 388-389). E2E tests already open the synthetic backup with `openstation_app::imported::write_sample_backup(dir)` + `app.load_station(dir)` (e2e_scenarios.rs 612-617).
- (2nd pass) **"Closest approaches" exists only in the backup Run tab** (`ui/cell.rs` 2608-2640, `C::Insights` i18n.rs 636). The station's Run tab (`ui/simview.rs`, `simulation_panel`) has no such section; `PathStats` is computed only in `imported::insights` (imported.rs 3226). Adding singularity rows only there would break the one-window rule.

### Cycle-time estimates (question 6)

They exist:
- per move: `PathPlan::seg_end_times`, `JointMove::duration`, the VC log line "MoveL p10: 0.512 s (t=…)" and `ExecMark`s;
- per path: `PathPlan::duration`;
- per routine and per run: in the app.

They are estimates. Accelerations are assumed (A24, A25), there is no jerk, and the uniform stretch makes a whole blended chain slow when one short stretch is near a singularity. (2nd pass) Whether that stretch caused the long slow stretch recorded in docs/progress.md for one real backup run from a cold start is not established: the record says only that a warm start (starting from where a cycle ends) removed it. Treat the attribution as a hypothesis to check with `--perf-log`/the run log after M3-c1, not as a fact. M3-c1 fixes the stretch; nothing else is missing for this scope line.

## What is missing

1. Acceptance 1: no test asks IK for a configuration from a seed that does not pick it, over random poses with a tool, and no test documents the singular bands.
2. Acceptance 2: there are no golden fixtures and no fixture format. The repository's bless convention is the env var `OPENSTATION_BLESS=1` (already used in station-model, step/mod.rs 1638-1652, sat/mod.rs 1072-1090; adopted plan-wide), while `docs/testing.md` line 21 still asks for "an explicit `--bless` flag and a note in the change"; testing.md is updated to name the env var (by whichever package lands first, see M3-a2).
3. Acceptance 3: there is no property test, and the planner breaks the property today (a test would fail):
   - **Normal (centripetal) acceleration is unbounded.** A z10 90° corner at v2000 has a Hermite curvature radius of a few mm, so v²/r runs to hundreds of m/s², above the verified 49 m/s². path.rs lines 17-19 claim "the planner never exceeds `max_tcp_accel`"; that holds only for the tangential component.
   - **Node speeds overshoot a falling cap.** The forward pass caps node k+1 by interval k's cap only (line 682), and the backward pass applies no cap. Entering a slower piece (for example a corner between v1000 and v100), the first node of the slower piece keeps up to `sqrt(v_next² + 2·a·ds)`, about 158 mm/s against a cap of 100 for ds = 0.5 mm.
   - **Angular acceleration is unbounded.** `a_ori` is never used in `plan_path`; the orientation has a kink at every corner apex (A27), so the angular velocity jumps there and so do the joint velocities.
   - The joint-speed limit is met only through the uniform stretch (it slows the whole path).
   - (2nd pass) **Sampling artefacts** (see What exists): the linear-in-time sampler makes sample second differences read up to ~2·a_tcp at every start and stop, and the non-arc-length Hermite parameter makes mid-corner speed ~4-5 % above the cap. Both must be fixed in M3-c1, or the property test either fails on artefacts or needs tolerances so loose it cannot catch real regressions.
4. Reorientation zone: `pzone_ori` and `zone_ori` are not decoded or used (A27).
5. Motion settings: AccSet (Acc, Ramp, `\FinePointRamp`), VelSet, PathAccLim, SingArea, ConfJ and ConfL are fatal errors in the VC; `\V`, `\T` and `\Z` are ignored.
6. Singularities:
   - The flags are exact-equality flags (1e-9). There is no distance measure and no elbow flag.
   - There is no per-move report and no engine command.
   - `SingArea \Wrist` and `\LockAxis4` are not modelled (and stay so: the plan keeps the `\Wrist` model out; both run as `\Off` with a note, M3-c3).
   - (2nd pass) The only singularity view ("Closest approaches", axis 5 only) is backup-only; the station Run tab has none.
7. Fly-by on joint moves (A18), an M3 scope line ("zonedata blending"), is still stop points. The plan decided to build it (M3-c6) before the north-star golden files are captured.
8. Docs: A15 ("no acceleration model", decisions.md 843) is stale, superseded by A24/A25. The module comment at exec.rs lines 29-30 is stale.
9. (2nd pass) The 50-move look-ahead flush (exec.rs 1047, 1235) inserts a stop point into long zoned chains. Out of this brief's packages; log it in progress.md as a known gap of "zonedata blending" and keep it [UNVERIFIED] against a controller (a real controller's look-ahead is not documented in the opened manual).

## Facts

(2nd pass) Every RAPID quote below was re-checked against a fresh download of the same URL (16 120 263 bytes, SHA-256 0B027A9D…EDA06B1, identical to the first pass's copy), pages extracted with pypdf; the printed page number equals the PDF page index. Fact 22 was re-checked in the IRB 4600 product specification PDF (p. 51).

All RAPID facts come from *Technical reference manual - RAPID Instructions, Functions and Data types*, 3HAC050917-001 **rev AC** (RobotWare 6.16.04). I opened it this session from https://library.e.abb.com/public/c74d669abbda47debfa11262540152d6/3HAC050917%20TRM%20RAPID%20RW%206-en.pdf (signed link, it may expire; the ABB Library entry is https://library.abb.com/r?cid=9AAC182831). The printed page equals the PDF page.

Facts 18, 19 and 25 (VelSet, PathAccLim) stay on record for when they are modelled; the plan keeps their modelling out for now (M3-c3 records them with a note). Facts 24 and 26 (`harness = false`) are no longer used by the golden design, which follows the repository's env-var convention; they stay on record.

1. **AccSet purpose and Acc** - p. 27: "AccSet is used when handling fragile loads or in order to decrease vibrations and path errors. It allows slower acceleration and deceleration"; Acc: "Acceleration and deceleration as a percentage of the normal values. 100% corresponds to maximum acceleration. Input value < 20% gives 20% of maximum acceleration."
2. **AccSet Ramp** - p. 27: "The rate at which acceleration and deceleration increases as a percentage of the normal values. Jerking can be restricted by reducing this value. 100% corresponds to maximum rate. Input value < 10% gives 10% of maximum rate." Example 2: "AccSet 100, 50; The acceleration ramp is limited to 50% of the normal value, which means that the time to reach the acceleration is increased by a factor of 2."
3. **AccSet \FinePointRamp** - p. 28: "The rate at which deceleration decreases as a percentage of the normal values. The parameter only affects the ramp when the robot decelerates towards a finepoint. In a finepoint the deceleration ramp value is a combination of this parameter and the Ramp value, Ramp * FinePointRamp. The parameter must be greater than 0 and be in the interval 0 to 100%. If this optional argument is not used, the FinePointRamp value is set to the default value, 100%."
4. **AccSet scope and defaults** - p. 28: "The acceleration applies for the next executed movement instruction, for both the robot and external axes, until a new AccSet instruction is executed. The default values (AccSet 100, 100) are automatically set" when using ResetRAPID, loading a program or module, "starting program execution from the beginning", or moving the program pointer to main or to a routine. Syntax: `AccSet [Acc ':='] <num> ',' [Ramp ':='] <num> ['\'FinePointRamp ':=' <num>] ';'`.
5. **motsetdata defaults** - p. 1705: `C_MOTSET := [[100, 5000], [100, 100, 100], [FALSE, FALSE, FALSE, TRUE], [TRUE, TRUE, 30, 45, 90], 100, TRUE, 100, TRUE, FALSE, -1, FALSE, -1, 0, FALSE, -1, TRUE, FALSE]` (veldata, accdata, singdata, confsupdata, …). p. 1706: `sing.arm`: "The orientation of the tool is allowed to deviate somewhat in order to prevent arm singularity (not implemented)." p. 1708: "One and only one of the components sing.wrist, sing.arm or sing.base may have a value equal to TRUE."
6. **SingArea arguments** - p. 733: "SingArea [\Wrist] | [\LockAxis4] | [\Off]". (2nd pass, corrected attribution) The two sentences the first pass quoted as argument definitions are the *examples* on p. 733: Example 1 `SingArea \Wrist;` "The orientation of the tool may be changed slightly to pass a singular point (axes 4 and 6 in line)"; Example 3 `SingArea \Off;` "The tool orientation is not allowed to differ from the programmed orientation. If a singular point is passed then one or more axes may perform a sweeping movement resulting in a reduction in TCP velocity." The argument definitions are on p. 734: `\Wrist` "The tool orientation is allowed to differ somewhat to avoid wrist singularity. Used when axes 4 and 6 are parallel (axis 5 at 0 degrees)."; `\Off` "The tool orientation is not allowed to differ. Used when no singular points are passed or when the orientation is not permitted to be changed." Both readings support the design.
7. **SingArea \LockAxis4** - pp. 733-734: "The programmed position is reached with axis 4 locked to 0 or ±180 degrees. If the position was not programmed with axis 4 at 0 or ±180 degrees, it is now reached with a different tool orientation. If the starting position of axis 4 deviates more than 2 degrees from the locked position, then the first movement will behave as if SingArea was called with the argument \Wrist."
8. **SingArea execution** - p. 734: "If none of the arguments are specified the system will be set to \Off." "If the argument \Wrist is specified then the orientation is joint-interpolated to avoid singular points. In this way the TCP follows the correct path, but the orientation of the tool deviates somewhat. This will also happen when a singular point is not passed." "The movement is only affected on execution of linear or circular interpolation. By default, program execution automatically uses the Off argument for robots with six axes." The same reset list as AccSet.
9. **zonedata, two zones** - p. 1822: "A fly-by point means that the programmed position is never attained. Instead, the direction of motion is changed before the position is reached. Two different zones (ranges) can be defined for each position: The position zone for the TCP path. The reorientation and additional axis zone." "A corner path is generated as soon as the edge of the corner zone is reached." The figure labels "Start of reorientation towards next position" and "Start of TCP corner path".
10. **Reorientation zone components** - p. 1823: "pzone_ori - zone radius, in mm TCP movement, for reorientation of the tool"; "zone_ori - angle zone, in degrees of tool reorientation"; "The size of the reorientation and additional axis zone is generally limited by the smallest zone generated from the applicable components above. The zone will be defined as the smallest relative size of the zone based upon the zone components and the programmed motion."
11. **Never smaller than the position zone; the exception** - p. 1823: "If the calculations result in a reorientation and additional axis zone that is smaller than the position zone, the reorientation and additional axis zone will be set to the same size as the position zone. The exception is if there is no (or almost no) TCP position movement. If the reorientation is large and the position movement is small, the position zone can be reduced to the size of the reorientation and additional axis zone."
12. **The relations** - p. 1824: "For all zonedata components that are applicable, the smallest of the following relations determine the size of the reorientation and additional axis zone (as long as it is larger or equal to the position zone)": pzone_ori / "length of movement P1 - P2"; zone_ori / "angle of tool reorientation P1 - P2" (plus the external-axis relations).
13. **Reduced corner zones** - p. 1824: "If programmed positions are close to each other and the corner zones are big, the corner zones can be reduced from the programmed size. See section Interpolation of corner paths in Technical reference manual - RAPID Overview." (That manual is not on file; see the assumptions.)
14. **Components** - p. 1826: finep TRUE: "The remaining components in the zone data are not used." pzone_tcp: "The size (the radius) of the TCP zone in mm." pzone_ori: "The zone size (the radius) for the tool reorientation. The size is defined as the distance of the TCP from the programmed point in mm. The size must be larger than the corresponding value for pzone_tcp. If a lower value is specified, the size is automatically increased to make it the same as pzone_tcp." zone_ori: "The zone size for the tool reorientation in degrees."
15. **Predefined rows** - p. 1825, e.g. z50 = TCP path 50 mm, orientation 75 mm, external axis 75 mm, orientation 7.5°, linear axis 75 mm, rotating axis 7.5°; z10 = 10 / 15 / 15 / 1.5° / 15 / 1.5°. (These match `sysdata::zone`, already in the repository.) Example 1: `[FALSE, 25, 40, 40, 10, 35, 5]`, "The zone size for the TCP path is 25 mm. The zone size for the tool reorientation is 40 mm (TCP movement). … If the TCP is standing still, or there is a large reorientation … The zone size for the tool reorientation is 10 degrees."
16. **MoveL program execution** - p. 465: "The TCP of the tool is moved linearly at constant programmed velocity. The tool is reoriented at equal intervals along the path." "If it is not possible to attain the programmed velocity for the reorientation or for the external axes then the velocity of the TCP will be reduced."
17. **\V, \T, \Z** - p. 463: `\V` "is used to specify the velocity of the TCP in mm/s directly in the instruction. It is then substituted for the corresponding velocity specified in the speed data." `\T` "is used to specify the total time in seconds during which the robot moves. It is substituted for the corresponding speed data. The speed data is computed under the assumption that the speed is constant during the movement. If the robot cannot keep this speed during the whole movement, for example, when the movement starts from a finepoint or ends in a finepoint, the actual movement time will be larger than the programmed time." `\Z` "is used to specify the position accuracy of the robot TCP directly in the instruction. The length of the corner path is given in mm, which is substituted for the corresponding zone specified in the zone data." Syntax p. 466: `Speed [\V] | [\T]`, `Zone [\Z] [\Inpos]`.
18. **VelSet** - p. 1022: "Override: Desired velocity as a percentage of programmed velocity"; "Max: Maximum TCP velocity in mm/s." "The argument Override affects: All velocity components (TCP, orientation, rotating, and linear external axes) in speeddata. The programmed velocity override in the positioning instruction (the argument \V). Timed movements." "The argument Max only limits the velocity of the TCP if it is lower than the programmed velocity." p. 1023: "The default values for Override and Max are 100% and vmax.v_tcp mm/s respectively"; "The maximum speed is not taken into consideration when the time is specified in the movement instruction." Example: `VelSet 50, 800` then `MoveL p3, v1000\T:=5` "takes 10 seconds".
19. **PathAccLim** - pp. 517-519: p. 517 "It is the tangential acceleration/deceleration in the path direction that will be limited." and "The instruction does not limit the total acceleration of the equipment, that is, the acceleration in world frame". p. 518: `PathAccLim AccLim [\AccMax] DecelLim [\DecelMax]`; AccLim/DecelLim are `bool`; `\AccMax` "The absolute value of the acceleration limitation in m/s2. Only to be used when AccLim is TRUE." (same for `\DecelMax`); "The acceleration/deceleration limitations applies for the next executed movement instruction until a new PathAccLim instruction is executed."; "If there is a combination of instructions AccSet and PathAccLim the system reduces the acceleration/deceleration in the following order: • according AccSet • according PathAccLim"; defaults `PathAccLim FALSE, FALSE`, reset like AccSet. p. 519: error table "The parameter \AccMax or \DecelMax is set too low. ERR_ACC_TOO_LOW"; Limitations "The minimum acceleration/deceleration allowed is 0.1 m/s2." (2nd pass, corrected) The manual does not say in one sentence that a value below 0.1 m/s2 raises `ERR_ACC_TOO_LOW`; joining the two is an inference, now A-M3-10.
20. **ConfJ** - pp. 158-159: `\Off`: "The robot moves to the programmed position using the closest axis configuration."; "With ConfJ \Off, the robot cannot switch main axis configuration - it will search for a solution with the same main axis configuration as the current one, but it moves to the closest wrist configuration for axes 4 and 6."; "Control of the configuration (ConfJ \On) is active by default."
21. **ConfL** - pp. 160-161: "During linear or circular movement, the robot always moves to the programmed position and orientation that has the closest possible axis configuration. If the argument \On (or no argument) is used, then the program execution stops as soon as there is a risk that the configuration of the programmed position will not be attained"; "If SingArea \Wrist is used, the robot always moves to the programmed wrist axis configuration." (The 6-axis rule of §3.20 p. 1651 is already logged in decisions.md around lines 2385-2393.)
22. **IRB 4600-40/2.55 maximum TCP acceleration 49 m/s²** (controlled motion, nominal load) - PS 3HAC032885-001 rev AK §1.5.5 p. 51, as recorded in docs/decisions.md lines 1069-1073 and `model.rs` line 266. (2nd pass) Re-opened: p. 51 "1.5.5 Maximum TCP acceleration … Maximum Cartesian design acceleration for nominal loads", columns "Controlled Motion" and "E-stop", row "IRB 4600 - 40/2.55" with 49 and 77 (text extraction runs the two numbers together as "4977"; 49 controlled / 77 E-stop agrees with decisions.md, which rendered the page). Note on the page: "Acceleration levels for emergency stop and controlled motion includes acceleration due to gravitational forces." So 49 m/s² includes gravity, while the planner's path acceleration excludes it; comparing the two directly (assertion 5 below) is an OpenStation choice, not an ABB rule. The binding bound in the tests is the planning value a_tcp = 15 m/s² (A24), far below either reading.
23. **proptest case count** - local source `proptest-1.11.0/src/test_runner/config.rs` lines 230-233: "The default is 256, which can be overridden by setting the `PROPTEST_CASES` environment variable." Setting `cases` explicitly in a `ProptestConfig` overrides the env var, so read it yourself if a soak override is wanted.
24. **Cargo harness = false** - https://doc.rust-lang.org/cargo/reference/cargo-targets.html: "If set to `false`, then you are responsible for defining a `main()` function to run tests and benchmarks." https://doc.rust-lang.org/cargo/commands/cargo-test.html: "all the arguments following the two dashes (`--`) are passed to the test binaries".
25. (2nd pass) **PathAccLim applies per move, from the corner before it** - p. 519 Example 2: `MoveL p1, v1000, fine…; MoveL p2, v1000, z30…; PathAccLim TRUE\AccMax :=3, TRUE\DecelMax := 4; MoveL p3, v1000, fine…` "TCP acceleration is limited to 3 m/s2 between p2' and p3." Example 1 (set before `MoveL p2 … z30`): "TCP acceleration is limited to 4 m/s2 between p1 and p3." So the limit belongs to the moves programmed after it, not to the whole queued chain. (What exactly p2' is lives in figure xx0500002183, not machine-readable; see A-M3-10.)
26. (2nd pass) **cargo test passes the filter and the arguments to every test binary** - https://doc.rust-lang.org/cargo/commands/cargo-test.html: "The test filtering argument `TESTNAME` and all the arguments following the two dashes (`--`) are passed to the test binaries and thus to _libtest_". So `cargo test --workspace -- --test-threads 3` or `cargo test --workspace foo` also reaches the `harness = false` golden binary, which must tolerate libtest options and their values.
27. (2nd pass) **proptest global rejects and env overrides** - local source `proptest-1.11.0/src/test_runner/config.rs` lines 243-250: "The maximum number of combined inputs that may be rejected before the test as a whole aborts. The default is 1024, which can be overridden by setting the `PROPTEST_MAX_GLOBAL_REJECTS` environment variable." `ProptestConfig::with_cases(n)` is `Self { cases, ..Config::default() }` (456-460) and `Config::default()` is the env-contextualized default (191-195, 591-594), so an explicit `cases` replaces the `PROPTEST_CASES` value (Fact 23's second sentence, confirmed in code).

## Assumptions / unverified

New numbers: other agents append assumptions at the same time, so write them as `A-M3-1…` in the code and let the integration step assign the next free A-numbers (A40 is the last used) in one pass.

- **A-M3-1 Total TCP acceleration bound.** ABB documents no rule for corner or arc speed beyond "constant programmed velocity" (Fact 16) and the 49 m/s² maximum (Fact 22). OpenStation bounds total TCP acceleration (tangential plus normal) by the planning acceleration `a_tcp` (A24, after AccSet), using a friction circle: normal share at the cap ≤ 80 % of `a_tcp`; tangential available `sqrt(a_tcp² − a_n²)`. Effect: tight corners and small arcs run slower than programmed. Verify against controller traces (M6).
- **A-M3-2 Angular acceleration bound.** The tool's angular acceleration is bounded by `a_ori` (A24) the same way. ABB publishes no reorientation acceleration.
- **A-M3-3 Reorientation-zone geometry.** Facts 9-14 give the zone's size, not the curve. Assumed:
  - The size is computed per side: `f = min(pzone_ori/len, zone_ori/angle)` against that side's segment (Fact 12 names "movement P1 - P2", not which neighbour).
  - Then `r_ori = max(f·len, r_tcp)`, capped at half the segment (A26).
  - Orientation leaves the incoming segment's interpolation at path distance `r_ori_in` before the apex and joins the outgoing one `r_ori_out` after it. In between it follows a cubic Hermite in the rotation vector relative to the blend start, with angular velocities matched at both ends (C1).
  - The "almost no TCP movement" exception (Fact 11) applies when a side's length is < 1 mm: the position zone shrinks to the reorientation zone.
  - Distance is measured as path length from the apex, while Fact 14 speaks of "the distance of the TCP from the programmed point" (a sphere); the two agree on lines and differ slightly on arcs.
- **A-M3-4 AccSet scope.** Acc scales all three planning accelerations (TCP, orientation, axes) by `max(Acc, 20)/100` (Fact 1 says "for both the robot and external axes"; what "normal values" are rests on A24/A25). Ramp and `\FinePointRamp` are parsed, clamped (Ramp ≥ 10, Facts 2-3) and kept in the motion settings, but **not modelled**: the planner has no jerk limit and ABB's nominal jerk is not published. The run log says so once.
- **A-M3-5 Motion settings between zoned moves do not flush.** AccSet, VelSet, PathAccLim, SingArea, ConfJ and ConfL join the pure-logic list. The new values apply from the next queued move. A corner between two moves with different AccSet values uses the smaller acceleration. Whether a real controller turns the point into a stop point is not documented.
- **A-M3-6 Singularity distances and thresholds.**
  - Distances: wrist = |θ5| folded to [0°, 90°] from 0°/180°; shoulder = wrist-centre distance from the axis-1 line (mm); elbow = |θ3+χ| folded from 0°/180° (arm stretched or folded).
  - Report thresholds 2°, 50 mm, 2° (OpenStation choices).
  - ABB uses "arm singularity" (Fact 5); its definition lives in the RAPID Overview manual (not on file), so mapping it to "shoulder" is unverified.
- **A-M3-7 SingArea \Wrist and \LockAxis4 run as \Off.** Both are recorded and run as `\Off` with a one-time log note (the plan keeps the `\Wrist` model out of scope). Linear and circular moves therefore keep the programmed orientation where a real controller with `\Wrist` would let it deviate (Fact 8), so a program written for `\Wrist` may run slower near a wrist singularity in OpenStation than on the controller. The interpolation model for a later M3-c5, if it is ever approved, is written in Approach 7.
- **A-M3-9 ConfJ \Off.** Uses the in-limit solution nearest the current axes among those with the current cfx bits 2 and 4. "Main axis configuration" (Fact 20) is undefined in this manual.
- **A-M3-11 (2nd pass) Numerical floors of the IK branch tests.** Not from a source; derived from the code: `s5 = sqrt(1 − q00²)` with `q00 = 1 − 2(y² + z²)` from a unit quaternion rounds to exactly 1 for |θ5| below about sqrt(2·1.1e-16) ≈ 1.5e-8 rad, so the singular branch (`s5 < 1e-9`, ik.rs 217-218) actually fires up to |θ5| ≈ 1.5e-8, not 1e-9; `c0 = acos(cos_c)` has the same ~1.5e-8 floor; θ1 = atan2(w.y, w.x) has an error of about 1e-12 mm / r_xy (wrist-centre rounding ~1e-12 mm at 2 m). The bands in Approach 1 are sized from these numbers with margin. If a band proves too narrow in a soak run, widen it and record the failing seed; do not loosen the 1e-6 joint tolerance.
- **A-M3-12 Zone geometry on joint moves (M3-c6).** The manual describes the fly-by point and the zone sizes (Facts 9-15) but not the joint-space corner. Assumed: the corner starts where the TCP enters the `pzone_tcp` sphere around the via point on the incoming joint move and ends at the matching distance on the outgoing one; the corner is a parabolic joint-space blend (constant joint acceleration within `axis_accel`·AccSet scale) matching both joint velocities; the zone is capped at half of each move's TCP chord (A26's rule applied to joint moves). Mixed joint/linear corners stay stop points.
- **Parked while VelSet and PathAccLim are recorded only** (kept for the package that models them; not used by this brief's design):
  - A-M3-8 VelSet Max default. The default is "vmax.v_tcp" (Fact 18), and vmax is robot-dependent (sysdata has none, decisions.md line 865); "no cap" would be the default.
  - A-M3-10 (2nd pass) PathAccLim details. (a) A `\AccMax`/`\DecelMax` below 0.1 m/s2 treated as `ERR_ACC_TOO_LOW` (the manual gives the minimum and the error name separately, Fact 19). (b) A limit applies to the segments queued after the instruction (Fact 25); at a corner whose two segments have different limits the smaller one is used; where ABB's p2' lies is in a figure, not text. (c) `AccLim TRUE` without `\AccMax` (and the same for decel) is an error naming the missing argument.
- **Unverified, needs the RAPID Overview manual 3HAC050947-001**: the reduced-corner-zone rule (A26 stays), the singularity definitions, and the corner interpolation. The ABB Library page https://library.abb.com/d/3HAC050947-001 needs a browser; WebFetch got only its title. Ask the user for the PDF link.

## Approach

### 1. IK honours the requested configuration (M3-a1)

Put the new tests in `crates/kine/tests/ik_conf.rs` (integration test, public API only).

**Models:** every entry of the robot catalogue (`station_model::robots::catalog()`, built with `RobotModel::from_description`, M2-d1). Each property runs over all models (the model index is part of the strategy). A precondition test `axes_without_quadrant_span_less_than_a_turn` asserts that for every model the ranges of axes 2, 3 and 5 span less than 360°, because the "Regular ⇒ Exact" argument below relies on confdata distinguishing every in-limit solution (axes 1, 4 and 6 are distinguished by their quadrants, the others only by cfx).

**Strategy `reachable_target()`** returns `(model, joints, tool, seed)`:
- `joints`: each axis uniform in `[min + 0.05°, max − 0.05°]`. The margin keeps the generator off the exact limit, where the 1e-9 limit tolerance and `wrap_angle`'s half-open range `[−π, π)` (θ1 = 180° comes back as −180°) would make "in limits" depend on rounding.
- `tool`: translation each component in [−150, 150] mm except z in [0, 400] mm; rotation from a random unit axis and angle in [0°, 180°].
- `seed`: an independent uniform in-limit joint vector. A seed far from the target means `nearest_to_seed` alone would often pick another configuration, so the test really checks the request.

The target is the TCP pose `flange_pose(joints) ∘ tool`; it is reachable by construction. The test asks IK for `flange = target ∘ tool⁻¹` (exactly what `exec.rs` does at line 1144).

**Requested configuration:** `want = conf_data(model, &joints)`.

**Property `ik_honours_the_requested_configuration`:**

```text
let (sol, matched) = ik::solve_with_conf(&m, &flange, &seed, want)?.expect(in-limit by construction);
let back = flange_pose(&m, &sol.joints).compose(tool);
assert dist(back.t, target.t) < 0.01 mm and angle(back.q, target.q) < 0.01°   // always
match band(&joints):
  Regular  => matched == Exact, sol.conf == want, |sol.joints - joints|_inf < 1e-6
  Wrist    => cf1, cfx bit 2 and cfx bit 4 equal; θ1..θ3 within 1e-6; (θ4 + θ6) equal mod 2π within 1e-6
              (sum, not difference: axis 5's range is −125°..+120°, so θ5 ≈ π cannot occur)
  Shoulder => cfx bit 2 equal; θ2, θ3 within 1e-6     (2nd pass: θ1 may come from the seed, and
              θ4..θ6 depend on θ1 through R123, so they and cf4/cf6/cfx bit 1 are NOT comparable)
  Elbow    => cf1, cf4, cf6, cfx bits 1 and 4 equal
  QuadrantEdge(axis) => same as Regular but skip that axis's cf comparison
```

(The θ5 ≈ π remark holds for every catalogue model whose axis-5 range stays inside ±180°; the precondition test also asserts that.)

**Second property `every_in_limit_configuration_can_be_requested`:** same targets. For every `s` in `solve_flange(&m, &flange).solutions` (outside the bands): `solve_with_conf(.., s.conf)` returns `Exact`, the same joints within 1e-6 after wrapping axes 4 and 6, and FK within tolerance. This is the stronger reading of "honoring the requested configuration": any configuration the pose has, not only the generator's.

**Bands (written as `fn band(model, joints) -> Band` in the test file, each with its reason in a comment):**

| Band | Test | Why |
|---|---|---|
| Wrist | `|sin θ5| < 1e-7` (2nd pass: was 1e-8) | The code switches to the singular branch at `s5 < 1e-9` (ik.rs 217-218), but `s5 = sqrt(1 − q00²)` is exactly 0 for |θ5| up to ~1.5e-8 (A-M3-11), so the seed-θ4 branch is taken up to ~1.5e-8; 1e-7 leaves ~7× margin. Above the band θ5's error is ~1e-16/θ5 ≤ 1e-9 and θ4/θ6 come from q10, q20 with error ~1e-16/sin θ5. cf4, cf6 and cfx bit 1 are undefined at θ5 = 0. |
| Shoulder | wrist-centre `r_xy < 1e-3` mm (2nd pass: was 1e-6) | ik.rs 168-171: θ1 is arbitrary on the axis-1 line. Off it, θ1 = atan2 has error ~1e-12 mm / r_xy (A-M3-11): at 1e-6 mm that is 1e-6 rad, exactly the joint tolerance, so 1e-6 mm was too narrow. cf1 and cfx bit 4 are undefined. |
| Elbow | `|sin(θ3+χ)| < 1e-6` (2nd pass: was 1e-7) | ik.rs 195: both elbows coincide below c0 = 1e-9; acos has a ~1.5e-8 floor and an error ~5e-16 / sin c0 above it. cfx bit 2 is undefined. |
| QuadrantEdge | `|θ/90° − round(θ/90°)| < 1e-8` for axis 1, 4 or 6 | `quadrant` boundary eps 1e-9 (ik.rs 53); the recovered angle differs by about 1e-12, which can land on the other side. |

The probability of landing in any band with uniform floats is about 1e-7 per case, so the bands are documentation and safety, not a filter that hides failures.

Add **deterministic tests** that hit each band exactly (IRB 4600-40/2.55; the shoulder search runs per model):
- `wrist_singular_target_keeps_the_pose`: joints `[0.3, 0.2, 0.1, 0.4, 0.0, -0.2]` (θ5 = 0 exactly; within limits). FK exact, `wrist_singular` true (expected because q00 = 1 − 2(y² + z²) rounds to exactly 1 when the wrist quaternion's y, z are rounding noise, A-M3-11; reasoned, not run - if the flag does not fire, report it in progress.md and fix the detection, e.g. `s5 = q10.hypot(q20)`, rather than drop the assertion), θ4 = seed θ4, θ4 + θ6 equal to the generator's within 1e-9.
- `shoulder_singular_target_takes_axis1_from_the_seed`: (2nd pass) build the **flange pose directly** rather than from joints, so the wrist centre is exactly on the axis-1 line: choose `rot` (e.g. tool pointing down), set `flange.t = (0, 0, z) + d6·(rot·Z)` (d6 from `model.offset_wrist_params()`), scan z in 5 mm steps over the arm's vertical reach and take the first z whose `solve_flange` has in-limit solutions; if none, try a second `rot`; the test fails with a message if none is found (it must not silently pass). Assert `shoulder_singular`, θ1 = wrapped seed θ1, FK within 0.01 mm / 0.01°.
- `stretched_elbow_target`: θ3 = −χ (χ from `offset_wrist_params().chi()`), other joints mid-range and in limits. One elbow solution (no duplicate with cfx bit 2 flipped), FK exact.

**Case count:** 4096 per property (spread over the catalogue models). `solve_with_conf` does 1 solve plus up to 8×9 `conf_data` calls; measure the debug run time and keep the whole file under 5 s debug. Optionally read `PROPTEST_CASES` into the config (Fact 23) for a 100 000-case soak; quote one soak run in progress.md (local only, not in CI).

**Expected result with today's IK:** outside the bands I expect it to pass. Reasons: each in-limit solution has a distinct cfx (the elbow sign of `sin(±c0)` differs, the wrist sign of ±t5 differs, the shoulder radial sign differs), and the ±1 turn loop covers axes 4 and 6 over ±540°.

In the bands it fails the strong form. At θ5 ≈ −1e-10 the generator's cfx has bit 1 set, but the solver returns θ5 = 0 (bit 1 clear), so `solve_with_conf` falls to `Nearest` with θ4 = seed4. The failure is honest and documented: the band asserts only what is defined.

(2nd pass) Why "Regular ⇒ Exact" is expected, checked against ik.rs: the non-singular branch never reads the seed (seed only feeds θ1 and θ4 on the singular branches, 160-171, 219-230); the up-to-8 in-limit solutions differ in cfx (θ1 front/back flips the sign of `radial`, 173-174 vs 75; ±c0 flips `sin(θ3+χ)`, 198 vs 76; ±t5 flips θ5's sign, 232-246 vs 78); duplicates are merged at 1e-7 (255-262); and the k4/k6 ∈ {−1,0,1} loop (385-389) covers axes 4/6 over [−540°, 540°), wider than their ±400° range. So exactly one candidate has `conf == want`. M2-d1's whole-turn expansion adds candidates only on axes whose range exceeds ±180°; the precondition test above ensures those candidates still differ in confdata. The test can fail if any of these breaks, which is what it is for.

Also keep the existing `ik_fk_roundtrip`.

A17 stays an assumption. The test proves IK and `conf_data` agree with each other, not that `conf_data` matches ABB's figures. Say so in the test's doc comment.

### 2. Golden trajectory fixtures (M3-a2)

- **Location:**
  - test file `crates/kine/tests/golden_trajectories.rs`, an ordinary libtest integration test (no `Cargo.toml` change, no own `main`);
  - helper `crates/kine/tests/common/golden.rs` (`mod common;` in the test file);
  - fixtures `crates/kine/tests/golden/<case>.traj`.
- **One `#[test]` per case** (`golden_movej_sync`, `golden_movel_reorient`, …), each returning `Result<(), String>`. libtest's filters, `--list`, `--test-threads` and the other options then work unchanged when `cargo test --workspace …` reaches this binary.
- **Run:** `cargo test -p kine --test golden_trajectories`.
- **Bless (the repository convention):** set `OPENSTATION_BLESS=1` for one run. PowerShell: `$env:OPENSTATION_BLESS = '1'; cargo test -p kine --test golden_trajectories; Remove-Item Env:OPENSTATION_BLESS`; sh: `OPENSTATION_BLESS=1 cargo test -p kine --test golden_trajectories`. Then run again without it and quote that output. The note required by testing.md goes in the commit message and the CHANGELOG entry, naming every re-blessed case. `.github/workflows/ci.yml` never sets the variable, so CI only compares.
- **Helper** (the plan's shared shape: one small helper per test crate, the same message format everywhere):

```rust
/// Writes `text` when OPENSTATION_BLESS=1, otherwise compares it with the file line by line.
pub fn compare_or_bless(path: &Path, text: &str) -> Result<(), String>;
/// Same, with a per-line comparison (golden line, actual line) for tolerance-based files.
pub fn compare_or_bless_with(path: &Path, text: &str,
    same_line: &dyn Fn(usize, &str, &str) -> Result<(), String>) -> Result<(), String>;
// both read the env var once and call:
fn compare_or_bless_impl(path: &Path, text: &str, bless: bool,
    same_line: &dyn Fn(usize, &str, &str) -> Result<(), String>) -> Result<(), String>;
```

  - Bless: create `tests/golden/` if needed, write `text` (UTF-8, LF), print `blessed <path>`, return Ok.
  - Compare: a missing file gives "no golden file <path>; bless with OPENSTATION_BLESS=1 (see docs/testing.md)". Otherwise the first differing line is reported as `<path>:<line>: expected `<golden line>` got `<actual line>` (<reason>)`; when the line counts differ, the first line past the shorter file is the differing line and both counts are named.
  - The trajectory tests use `compare_or_bless_with` with a comparator: header lines must be equal; data lines are parsed and compared with the tolerances below. On failure the test appends the max delta over the file and the number of offending samples to the helper's message.
- Paths: fixtures at `Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")`, written only when blessing.
- Keep `OPENSTATION_BLESS` working where it already is (station-model).

**Format (UTF-8 text, LF):**

```text
# openstation golden trajectory 1
# case: blended-corner-z50
# model: IRB 4600-40/2.55
# tool: 0 0 200 1 0 0 0          (x y z mm, q1..q4 scalar first)
# sample_dt: 0.004
# columns: t_s q1 q2 q3 q4 q5 q6 (rad)
0.000000000 0.000000000000 0.349065850399 ...
```

Write t with `{:.9}` and joints with `{:.12}` (1e-12 rad × 2.6 m ≈ 3e-9 mm, far below the tolerance). No date or note in the file, so a re-bless changes only lines whose numbers changed.

**Comparison**, per case:
1. Same sample count (same line count).
2. |t − t_g| ≤ 1e-9 s.
3. For every sample, TCP = `flange_pose(q) ∘ tool` against the same for the golden joints: translation ≤ 0.01 mm, rotation ≤ 0.01°. This is the acceptance's "within 0.01 mm".
4. `conf_data` equal, except where |sin θ5| < 1e-6: catches a configuration flip that keeps the pose.

On failure the message names the case, the first differing line (helper), the max delta, the count of offending samples and the bless command.

If a platform difference ever flips `ceil(duration/dt)`, choose case inputs whose duration is not within 1e-6 s of a multiple of dt. The test asserts that when blessing, so a fragile case cannot be committed. CI compares on Windows, Linux and macOS (see "CI" below), so a libm difference larger than the tolerance shows up there; never bless from a CI result, investigate the difference instead.

**Self-tests** (ordinary `#[test]`s in the same file):
- `comparison_catches_a_0_02_mm_change`: perturb one golden sample in memory so its TCP moves 0.02 mm and assert the comparator reports it; a 0.005 mm perturbation passes.
- `golden_helper_reports_the_first_differing_line`: through `compare_or_bless_impl` with `bless = false` on two small files in a fresh folder under `std::env::temp_dir()`: the message names line 3 when line 3 differs, and names both counts when one file is shorter. (The impl takes `bless` as a parameter so the self-test never touches the process environment.)

**Cases (inputs written in the test file; tool (0, 0, 200) mm, identity rotation, in all):**

| Case | What |
|---|---|
| `movej-sync` | `JointMove::plan([0,0.2,−0.3,0,0.6,0] → [1.0,0.5,−0.8,1.5,−0.4,2.0], scale 1.0)`, dt 0.01 |
| `movej-override-stretched` | the same at scale 0.5, then `stretched_to(1.3 × duration)` |
| `movej-flyby-z50` | two joint moves through a z50 via point with M3-c6's `plan_joint_chain`, dt 0.01 |
| `movel-reorient` | one line of 400 mm with 40° about a tilted axis, v500 speeddata ([500 mm/s, 500°/s]), dt 0.004 |
| `movec-quarter` | quarter arc r = 300, cir at 45°, path-relative orientation, v300 |
| `blended-corner-z50` | 3 lines with z50 corners using the full z50 row (50 mm, 75 mm, 7.5°); 20° reorientation at the middle point; v1000 |
| `blended-line-arc-z20` | line → arc → line with z20 corners |
| `fine-junction` | two lines with a stop point between |

**Order:** write the fixtures **after** M3-c1, M3-c2 and M3-c6, which change the Cartesian cases and add the joint fly-by case, so the first fixtures are not re-blessed at once. Each later deliberate change re-blesses with a note in the commit.

### 3. Planner limits and the property test (M3-c1 then M3-a3)

**Planner changes in `path.rs` (M3-c1)**, keeping the public API compatible where possible.

0. (2nd pass) **Make the geometry and the sampler exact first** (prerequisite for assertions 1, 5 and 6 below):
   - **Arc-length corners.** For each `Piece::Corner` build a cumulative table of 64 chord lengths `L(w_j)` (it replaces the 32-chord `length`), and place corner nodes at `w = L⁻¹(s_local)` by monotone linear interpolation in that table instead of `w = k/steps`. Store on each node its `piece` and its local `w` (`struct Node { s, pos, piece, w }`). Bodies (lines, arcs) are already arc-length uniform (`Geometry::point` takes the arc-length fraction).
   - **Constant-acceleration sampler.** For interval k with `a_k = (v_{k+1}² − v_k²) / (2·ds_k)` (the existing time step `2·ds/(v_k + v_{k+1})` is already exactly the constant-acceleration time), a sample at local time τ has `s = s_k + v_k·τ + ½·a_k·τ²`. Evaluate position by `pieces[piece].eval_at_s(s)` (the corner inverse table again) and orientation by the orientation function `q(s)` (the M3-c2 window function, or today's `q_of`), not by lerp/nlerp of node values.
   - Effect: the sampled second difference becomes a triangle-weighted average of the true acceleration vector over [t − dt, t + dt], so its norm cannot exceed the true maximum; this is what makes the 1.10 / 1.15 tolerances in M3-a3 meaningful.
   - Unit tests: `corner_nodes_are_uniform_in_arc_length` (90° z50 corner: consecutive node chords equal within 1 %); `samples_lie_on_the_curve` (every sample within 1e-6 mm of the analytic line/arc/Hermite point at its s); `start_from_rest_reads_the_planned_acceleration` (fine MoveL from rest: max second-difference acceleration ≤ 1.02·a_tcp; expected to fail on today's sampler at ~1.4·a_tcp, quote the before/after numbers in the commit).

1. **Joints at the nodes.** After building nodes and quaternions, solve IK along an adaptive "check grid":
   - every node where the cumulative path since the last check is ≥ 2 mm or the orientation change is ≥ 0.5°, plus every corner node;
   - bisect toward node resolution wherever any axis moves > 0.5° between two check points.

   Chain with `ik::nearest_to_seed` from `start_joints`. Unreachable or out-of-limit errors are now found here, with the same `PathError` and fraction mapping as lines 730-748.
2. **Caps per interval k:**
   - `cap_k = min(v_tcp, v_ori·ds/dθ, v_joint, v_curv, v_oricurv)`;
   - `v_joint = ds · min_i(max_speed_i / |Δq_i|)` over the check interval containing k;
   - `v_curv = sqrt(0.8·a_tcp/κ_k)`, with κ_k = |t̂_{k+1} − t̂_k| / ds from node unit tangents (works the same for lines, arcs and Hermite corners);
   - `v_oricurv = sqrt(0.8·a_ori / λ_k)` (2nd pass: notation made exact), where `ρ⃗_k` = world-frame rotation vector of `q_k⁻¹·q_{k+1}` (expressed in world: `q_k * log(q_k⁻¹ q_{k+1})`) divided by `ds_k` (rad per mm, the orientation's rate along the path), and `λ_k = |ρ⃗_{k+1} − ρ⃗_k| / ds_k` (rad/mm², its change along the path). Angular velocity is ω = v·ρ⃗ and angular acceleration is `a_t·ρ⃗ + v²·dρ⃗/ds`; the cap bounds the second term at 80 % of a_ori.
   - All of `a_tcp`, `a_ori` here are **per interval**: `opts.a_tcp · accel_scale` of the interval's segment (corner: min of both segments). M3-c1 adds `Segment::accel_scale` (default 1.0) so the passes are written once; M3-c3 sets it from AccSet. `opts` itself is never pre-scaled (2nd pass: the first pass scaled both `PathOptions` and `Segment`, which would apply AccSet twice).
3. **Node caps:** `node_cap_k = min(cap_{k−1}, cap_k)`, applied in **both** passes. This fixes the overshoot.
4. **Available tangential acceleration** (2nd pass: the orientation term corrected to a friction circle as well): `a_t(v, k) = min( sqrt(max(a_tcp,k² − (v²κ_k)², 0)), sqrt(max(a_ori,k² − (v²λ_k)², 0)) / |ρ⃗_k| )` (the second term is +∞ when |ρ⃗_k| = 0). Evaluate it with the interval's start speed: forward `v_{k+1} = min(node_cap_{k+1}, sqrt(v_k² + 2·a_t(v_k,k)·ds))`, backward symmetric. Evaluating at the start speed lets the normal share grow within one 0.5 mm interval; that error is a few per cent and is what the 1.10 tolerance of assertion 5 absorbs. (No PathAccLim term: PathAccLim is recorded only, see M3-c3.)
5. **Residual stretch.** Keep the sample IK and the existing uniform stretch as a safety net only. After the local caps it should be ≤ 1.001; a debug assertion in tests checks this.
   - Redefine `time_scale` as that residual.
   - Add `joint_limited_s: f64`: the planned duration minus the duration of the same passes without `v_joint`. The passes are O(n) and cheap.
   - The VC log changes from ", joint-speed limited x1.23" to ", held back by joint speed +0.84 s" per move whose span contains joint-capped intervals.
6. **New outputs on `PathPlan`:**

```rust
pub struct ProfilePoint { pub s: f64, pub t: f64, pub v: f64, pub a_t_max: f64, pub cap: f64 }
pub enum SpeedLimit { Programmed, Reorientation, Curvature, ReorientationCurve, JointSpeed { axis: usize } }
pub struct SlowSpan { pub segment: usize, pub from: f64, pub to: f64, pub limit: SpeedLimit, pub lowest: f64 }
// PathPlan gains:
pub joint_limited_s: f64,
pub slow_spans: Vec<SlowSpan>,           // contiguous intervals where cap < programmed v_tcp
pub profile: Vec<ProfilePoint>,          // empty unless PathOptions::keep_profile
// (M3-c4 adds `closest: Vec<SegmentClosest>`, one per input segment)
// PathOptions gains:
pub keep_profile: bool,
// Segment gains (per segment, not per chain):
pub accel_scale: f64,              // AccSet Acc/100, default 1.0 (set by M3-c3)
// with the builder method `with_accel_scale(f64)`;
// `Segment::line` / `Segment::arc` keep their signatures and set the default.
```

**Speed budget** (speed-first rule): measure `plan_path` before and after, debug and release, on:
1. the VC test suite;
2. a 200-segment zig-zag with z10 corners;
3. the north-star program once it exists.

Target: ≤ 2× today's `plan_path` time. If the check grid costs more, raise its spacing. Quote the numbers in progress.md. (Local measurement; CI timings are not comparable and are not used.)

**Property test `crates/kine/tests/motion_limits.rs` (M3-a3).**

Strategy `blended_path()` produces 2-5 segments with points in the box x ∈ [900, 1700], y ∈ [−600, 600], z ∈ [700, 1500] mm (well inside the IRB 4600-40/2.55 reach; this test uses that model only):
- each segment a line, or an arc with a circle point offset 30-150 mm from the chord midpoint;
- orientation tool-down (`DQuat::from_rotation_y(π)` about world, flange Z −Z) tilted ≤ 30° and spun ≤ 90°;
- speeds drawn from the v-table (v50…v2000 with their 500°/s orientation);
- zones from {fine, z1, z5, z10, z20, z50, z100} with their full rows (after M3-c2);
- `tool` (0, 0, 200);
- `sample_dt` 0.004; `keep_profile = true`.

`prop_assume!` only on `Unreachable` or `NoInLimitSolution`, and count them: if rejections near 1024 (`max_global_rejects`, Fact 27), shrink the box.

(2nd pass) Exclude from the strategy what the planner rejects as invalid by design: arcs whose three points are closer than 0.1 mm or collinear, and segments shorter than 1 mm. Use `prop_assume!` only for `Unreachable` / `NoInLimitSolution`; any other `Err` is a test failure.

Assert, with the plan's own segment timing (`seg_end_times`) to know which segment a sample is in (all sample-based assertions rely on step 0's exact sampler):
1. **Programmed TCP speed:**
   - Profile: every `v ≤ cap·(1+1e-9)`, and `cap ≤ v_tcp` of the active segment (corner: min of both).
   - Samples: chord between consecutive FK TCP positions / dt ≤ v_tcp_active·1.01. The 1 % covers chord versus arc and lerp.
2. **Programmed reorientation speed:** angle between consecutive sample TCP orientations / dt ≤ v_ori_active·1.01.
3. **Axis speeds:** |Δq_i|/dt ≤ max_speed_i·(1+1e-6) (keeps today's check).
4. **Tangential acceleration** on the profile: `|v_{k+1}² − v_k²| / (2 ds) ≤ a_t_max_k·(1+1e-6)` and `a_t_max_k ≤ a_tcp`.
5. **Total TCP acceleration (velocity continuity)** from samples: `|p_{k+1} − 2p_k + p_{k−1}| / dt² ≤ 1.10·a_tcp` (planning, catches regressions) **and** `≤ model.max_tcp_accel` (the verified 49 m/s², Fact 22).
6. **Angular acceleration** from samples via the rotation vectors of consecutive sample pairs: `|ω_{k+1} − ω_k| / dt ≤ 1.15·a_ori`. This needs M3-c2, because without the reorientation blend the apex kink fails it.
7. **Endpoints:** first sample = start joints; last TCP within 0.01 mm of the final target; every fly-by via point never attained (closest > 0.2·r_tcp), and every stop point attained within 0.5 mm.

**Case count:** 96 by default (a plan costs a few ms in release and tens of ms in debug); keep the file under about 15 s debug and measure it. `PROPTEST_CASES` allows a soak (local only).

Add **`joint_moves_respect_axis_limits`** in the same file: random `JointMove`s; joint speeds ≤ max_speed·scale and joint accelerations ≤ `axis_accel` from second differences, with a 2 % tolerance.

**Where today's planner fails this test** (each should be shown failing by a test committed with its fix, or quoted in the commit):
- assertion 5 at corners above roughly `sqrt(a·r)` (no normal cap), and at every start/stop through the linear-in-time sampler (2nd pass);
- assertion 1 at a speed drop (node overshoot), and in the middle of any corner run at its cap (non-arc-length Hermite, ~+4-5 %, 2nd pass);
- assertion 6 at every corner with reorientation (apex kink, `a_ori` unused).

(2nd pass) Run the sample-based assertions (1 on samples, 2, 3, 5, 6, 7; the profile ones need M3-c1's fields) once against today's planner before M3-c1 lands (locally, not committed) and record which assertions fail with their seeds in the M3-c1 commit message; that proves the test can fail.

### 4. Reorientation zones (M3-c2)

- `value.rs`: replace `Zone {fine, pzone_tcp}` with `Zone {fine, pzone_tcp, pzone_ori, zone_ori_deg}`, decoding components 3 and 5 of the 7 (§3.102 order: finep, pzone_tcp, pzone_ori, pzone_eax, zone_ori, zone_leax, zone_reax). Validate them finite and ≥ 0 with named-field errors. Apply `pzone_ori = max(pzone_ori, pzone_tcp)` (Fact 14). External-axis components stay unused (there are no external axes).
- `Segment` gains `pub zone_ori_mm: f64` and `pub zone_ori_rad: f64`. `Segment::line` and `Segment::arc` keep their signatures and set `zone_ori_mm = zone_mm` and `zone_ori_rad = f64::INFINITY` (today's behaviour). Add `fn with_reorientation_zone(self, mm: f64, rad: f64) -> Self`.
- In `plan_path`, per interior junction i compute `r_ori_in`, `r_ori_out` (A-M3-3):
  - `f_side = min(zone_ori_mm/len_side, zone_ori_rad/angle_side)`, using `angle_side = q_from.angle_between(q_to)` of that side's segment;
  - `r_side = clamp(f_side·len_side, r_tcp, len_side/2)`;
  - with the < 1 mm exception.
- Replace the orientation spans (627-642): orientation is the segment's own interpolation outside the blend windows `[s_apex − r_ori_in, s_apex + r_ori_out]`. Inside it, with `qA` = incoming orientation at the window start, `qB` = outgoing orientation at the window end, `ωA` and `ωB` = their per-path-length rotation rates (rotation vectors per mm) and `L` = window length:
  - `r(σ) = H(σ; 0, log(qA⁻¹qB), L·qA⁻¹ωA, L·qA⁻¹ωB)` (cubic Hermite in rotation-vector space);
  - `q = qA·exp(r(σ))`.
  - Ends are exact and angular velocity is continuous.
- Windows of neighbouring junctions never overlap (each is capped at half its segment).
- `exec.rs` 1199-1203: pass `zone.pzone_ori` and `zone.zone_ori_deg.to_radians()` through `with_reorientation_zone`; `\Z` (M3-c3) overrides `pzone_tcp` before the max rule.
- (2nd pass) Distance measure: path length from the apex (A-M3-3's last point).
- (2nd pass) The window's orientation function must be callable at any s (`fn q_at_s(&self, s: f64) -> DQuat` on the planned geometry), because step 0's sampler evaluates orientation at the sample's exact s.
- Unit tests in `path.rs`:
  - `reorientation_starts_at_the_reorientation_zone`: z50 corner, orientation unchanged until 75 mm before the apex, changing after.
  - `zone_ori_shrinks_the_window_for_large_turns`: 90° turn, zone_ori 7.5° gives a window at max(r_tcp, f·len).
  - `orientation_is_c1_through_a_corner`: angular-velocity jump < tolerance.
  - `pzone_ori_below_pzone_tcp_is_raised`.

### 5. Motion settings and motion arguments in the VC (M3-c3)

- New neutral module `crates/virtual-controller/src/motion_settings.rs` (the plan's rule for VC-side instructions: neutral core modules, RAPID spelling in one dispatcher). It holds the state and the rules; `exec.rs` keeps one `MotionSettings` on `Engine`, reset at run start (Facts 4, 5, 8, 20):

```rust
pub enum SingMode { Off, Wrist, LockAxis4 }          // Wrist and LockAxis4 run as Off (A-M3-7)
pub struct MotionSettings {
    pub accel_pct: f64, pub ramp_pct: f64, pub fine_point_ramp_pct: f64, // AccSet: 100, 100, 100
    pub sing: SingMode,                                                  // Off
    pub conf_joint: bool, pub conf_linear: bool,                         // true, true
    pub recorded: Recorded,      // VelSet (override, max) and PathAccLim (acc, decel): parsed, not applied
}
impl MotionSettings {
    pub fn reset(&mut self);                 // the defaults; also called on program-pointer moves (M4-c)
    pub fn accel_scale(&self) -> f64;        // max(accel_pct, 20) / 100
}
```

- Dispatch: `call_external_proc` gains arms for `accset`, `velset`, `pathacclim`, `singarea`, `confj` and `confl` that read the arguments with the existing `ArgIr` helpers (`\FinePointRamp`, `\AccMax` and `\DecelMax` are named) and call `MotionSettings` methods. When M4-a2 creates `rapid_sys.rs` (docs/plan/m4-signals-interrupts.md), it moves these arms and `is_motion_setting` there together with `tpwrite`/`stop`; `motion_settings.rs` stays as it is. Rules:
  - Acc < 20 is used as 20 and Ramp < 10 as 10 (Facts 1-2).
  - `\FinePointRamp` must be in (0, 100], else a fatal error naming the argument.
  - Ramp ≠ 100 or FinePointRamp ≠ 100 → `warn_once` "AccSet Ramp / FinePointRamp are recorded but not modelled (no jerk limit, A-M3-4)".
  - **VelSet and PathAccLim are recorded, not modelled** (the plan keeps their modelling out; no milestone asks for it). Their arguments are read and type-checked (VelSet: two numbers; PathAccLim: two bools and the optional named numbers), stored in `recorded`, and the run continues with programmed speeds and the planning accelerations. `warn_once` per instruction: "VelSet is recorded but not modelled: speeds run as programmed" and "PathAccLim is recorded but not modelled: path acceleration runs at the planning value". A wrong argument type is a fatal error naming the argument, as for other procedures.
  - `SingArea \Wrist` and `SingArea \LockAxis4` → `warn_once` "SingArea \Wrist is recorded; linear and circular moves are interpolated as \Off (A-M3-7)" (and the same wording for `\LockAxis4`), run as `\Off`. `SingArea` without an argument means `\Off`. Corpus 04 and 19 then run with that note.
  - Add these six to the no-flush list in `exec_instr` (A-M3-5) as a guarded arm: `InstrKind::CallProcedure { callee: Callee::External(n), .. } if is_motion_setting(&n.identity)` with `fn is_motion_setting(id: &str) -> bool { matches!(id, "accset" | "velset" | "pathacclim" | "singarea" | "confj" | "confl") }`.
  - Messages use "m/s2", never "m/s²" (the ² glyph is banned in UI strings and run-log lines are shown in the UI).
- **Applying the settings:**
  - Speed: `v_tcp' = v_tcp·ovr`, `v_ori' = v_ori·ovr` with ovr = the run override, as today (M4-c later reads ovr from a machine field).
  - `\V`: replaces `v_tcp` before the override.
  - `\T`: a Cartesian move gets `v_tcp = len/T` and `v_ori = angle/T`; a joint move gets `stretched_to(T)`. The timed values get the override.
  - `\T` on a zero-length (pure reorientation) Cartesian move: `v_ori = angle/T` and keep the speeddata `v_tcp` (it is unused there); `len/T` would be 0, which `plan_path` rejects.
  - `\Z`: replaces `pzone_tcp`.
  - Acceleration (one mechanism only): `PathOptions` keeps the planning values; each queued segment gets `with_accel_scale(settings.accel_scale())` from the settings at the time its instruction executes, and the planner multiplies per interval (corner: min of both). `JointMove` gains `plan_scaled(model, from, to, speed_scale, accel_scale)`; `plan` calls it with 1.0.
  - SingArea changes between queued Cartesian moves would flush before queueing a move whose `SingMode` differs from the pending chain's (as the tool switch does at exec.rs 1189-1193); since every mode runs as `\Off` this keeps the hook for a later model and changes nothing today. Other settings never flush.
  - ConfJ `\Off`: MoveJ uses `nearest_to_seed`, restricted to the current cfx bits 2 and 4 when such a solution exists (A-M3-9).
  - ConfL is recorded only. The app's reach check (A39) is where ConfL matters; it already assumes `\On`. A follow-up can make it read the program's ConfL.
- Remove the `motion option \V/\T/\Z is ignored` warnings for these three. Keep the warning for others (`\Conc`, `\Inpos`, …).
- Program-pointer moves: Fact 4's reset list includes moving the program pointer to main or to a routine. Today a run always starts from the beginning (reset at run start covers it); M4-c's program-pointer commands call `MotionSettings::reset()` (docs/plan/m4-services.md names this hook). M4-c consumes `MotionSettings` and does not re-implement these instructions.
- Engine: no new command. These are RAPID instructions; the UI runs them through `simulate`. `describe` and `rapid.read` already show them.

### 6. Singularity detection and reporting (M3-c4 core, M3-c8 app)

- `ik.rs` (M3-c4):

```rust
pub enum SingularityKind { Wrist, Shoulder, Elbow }
pub struct SingularityDistance { pub wrist_rad: f64, pub shoulder_mm: f64, pub elbow_rad: f64 }
pub fn singularity_distance(model: &RobotModel, joints: &[f64; 6]) -> Option<SingularityDistance>;
pub struct SingularityLimits { pub wrist_rad: f64, pub shoulder_mm: f64, pub elbow_rad: f64 } // Default 2°, 50 mm, 2° (A-M3-6)
```

  Add `IkSolutions::elbow_singular: bool`, set where `elbows` has one entry (line 195).

(2nd pass redesign. Reason: backup runs keep no joint trajectory (What exists), so "re-evaluate the stored trajectory" cannot work for backups, and contiguous-stretch passes add bookkeeping the acceptance text does not need. Keeping **per-move minima** answers "which moves come how close to which singularity" for any threshold, for both sources, at a few numbers per move.)

- `path.rs` (M3-c4):
  - `pub struct SegmentClosest { pub wrist: (f64, f64), pub shoulder: (f64, f64), pub elbow: (f64, f64) }` - per input segment, (smallest distance, local time s from path start) for each kind, computed from `singularity_distance` of every output sample (assign samples to segments with `seg_end_times`; corners belong to the segment they start in). Samples already carry joints, so there is no extra IK; one `singularity_distance` per sample is a few FK operations. `PathPlan` gains `pub closest: Vec<SegmentClosest>`.
  - `passed_wrist_singularity` becomes "some segment's wrist minimum < `SingularityLimits::default().wrist_rad`", which fixes the dead flag.
- `exec.rs` (M3-c4):
  - `pub struct MoveClosest { pub span: Span, pub label: &'static str, pub target: String, pub wrist: (f64, f64), pub shoulder: (f64, f64), pub elbow: (f64, f64) }` with absolute times; `RunReport.closest: Vec<MoveClosest>`, one per MoveL/MoveC executed.
  - For each move below the default limits a deterministic log line per kind: `note: MoveL p20: near the wrist singularity (axis 5 at 1.2°) at t=3.412 s`; the shoulder text reads "wrist centre 31 mm from axis 1", the elbow text "arm nearly stretched (2.0° from straight)".
  - Joint moves are not reported: joint interpolation passes singular points harmlessly, as `PathStats` already reasons at imported.rs 704-707.
  - Remove the old `warn_once` (1328-1330).
- App (M3-c8):
  - `RunInsights` gains `closest: Vec<MoveClosest>` copied from the report in `imported::insights` (imported.rs 3086-); the station keeps it in `last_sim.report.closest`.
  - **One window (2nd pass):** the "Closest approaches" section is today backup-only (`ui/cell.rs` 2608-2640). Move its drawing into a shared function in a new `crates/openstation-app/src/ui/closest.rs` that takes `(&PathStats, &[MoveClosest])` and call it from both the backup Run tab (`ui/cell.rs`) and the station's Run tab (`ui/simview.rs`, `simulation_panel`); compute the `PathStats` for the station run too, with the same function `imported::insights` uses (split it out so it takes the trajectory, `tcp_trace` and `marks` of `last_sim.report`). Add shoulder and elbow rows next to axis 5; each row and each listed move has a Go button like the existing rows.
  - Texts go in `i18n.rs` without the banned glyphs.
- **Engine command `motion.singularities`** (M3-c8; owned by this brief, so later rewiring packages such as M8-ev2 reuse this name; in `api/commands.rs`, `edits: false` - a Read command once `api::Spec` gains its explicit kind; works on the last run of the station or the open backup):
  - params `opt("wrist", Kind::Number, "degrees (2)")`, `opt("shoulder", Kind::Number, "mm (50)")`, `opt("elbow", Kind::Number, "degrees (2)")`; reject negative or non-finite values with the parameter's name;
  - output: one row per (move, kind) whose minimum is below the given limit, in time order: kind, instruction and target name, time, closest value; a summary line with the count;
  - "no simulation has run yet" when there is none; for a backup whose cell changed since the run (`RunInsights::revision` ≠ current), say the run is stale but still list it;
  - the UI section reads the same function the command uses (house rule: UI through the engine).

### 7. SingArea \Wrist (M3-c5, not scheduled)

The plan keeps modelling `SingArea \Wrist` out of scope: it is recorded and run as `\Off` with a note (M3-c3, A-M3-7). This section keeps the researched design so it can be built without new research if the user later asks for it. If approved it lands last in the exec.rs order, after M4-c4, on M4-c2's resumable machine (its motion queue replaces `exec_motion`'s as written today).

Design: inside a reorientation window the wrist joint values are blended with the same cubic Hermite in u as the orientation (C1), so a zoned chain in `\Wrist` mode has continuous wrist-joint velocity. With `PathOptions.wrist_interp = true` (set by the VC from `SingMode::Wrist` for the queued chain; a mode change flushes the queue), node and sample IK use:

```rust
/// θ4..θ6 fixed (linear in u between the span's start and end wrist joints);
/// find θ1..θ3 so the TCP is at `tcp`: iterate R = R123(θ1..3)·R456, w = tcp − R·(tool+d6), arm IK same branch.
pub fn solve_wrist_interpolated(model: &RobotModel, tcp: DVec3, wrist: [f64; 3], tcp_offset: DVec3, seed: &[f64; 6]) -> Result<Option<[f64; 6]>, IkError>;
```

- Model reading of Fact 8 ("joint-interpolated"): θ4-θ6 linear in the path parameter u from the start to the end solution in the programmed wrist configuration (Fact 21), with θ1-θ3 solved so the TCP stays on the path (fixed-point iteration). `\LockAxis4` stays `\Off` with a note.
- Stop when |Δθ| < 1e-10 rad or after 20 iterations; no convergence → `PathError::NoInLimitSolution`.
- The end solution comes from `solve_with_conf` with the target's programmed wrist quadrants (Fact 21).
- The orientation deviation per sample goes into `PathPlan` (`max_ori_deviation_rad`) and the log ("SingArea \Wrist: tool orientation deviated up to 3.1°").

### 8. Fly-by on joint moves (M3-c6)

Decided by the plan: built now, before the north-star golden files are captured; MoveJ/MoveAbsJ to MoveJ/MoveAbsJ only; mixed joint/linear corners stay stop points with a note. Geometry per A-M3-12:
- the corner starts when the TCP enters the `pzone_tcp` sphere around the via point on the first joint move (found by bisection on the joint-space line);
- it ends at the symmetric point of the next move;
- the joint-space blend is parabolic (constant joint acceleration within `axis_accel`·AccSet scale), matching both joint velocities;
- the zone is capped at half of each move's TCP chord.

`kine/src/motion.rs`:

```rust
pub struct JointLeg { pub to: [f64; 6], pub speed_scale: f64, pub zone_mm: f64, pub stretch_to: Option<f64> }
pub struct JointChain { pub samples: Vec<TrajSample>, pub seg_end_times: Vec<f64>, pub duration: f64 }
pub fn plan_joint_chain(model: &RobotModel, from: &[f64; 6], legs: &[JointLeg], tcp_offset: DVec3,
                        accel_scale: f64, sample_dt: f64) -> Result<JointChain, MotionError>;
```

(`TrajSample` is the type `JointMove` already samples into, or a kine-local equivalent; `stretch_to` carries `\T` and the A20 chord stretch.) `exec.rs`: a zoned MoveJ/MoveAbsJ is queued in a joint queue instead of played at once; the queue flushes through `plan_joint_chain` when a fine joint move, a Cartesian move, a flushing instruction or the end of the routine arrives. A zoned joint move followed by a Cartesian move (or the reverse) runs as a stop point with `warn_once` "a zone between a joint move and a linear or circular move runs as a stop point (OpenStation does not blend mixed corners)". The A18 wording in the exec.rs module comment is replaced.

This changes the cycle times of every program with zoned joint moves; that is why it lands before the north-star goldens (M4-d1) and before the M3-a2 fixtures.

## CI

`.github/workflows/ci.yml` runs, on `ubuntu-latest`, `windows-latest` and `macos-latest`: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --locked` and `cargo test --workspace --locked`. So on all three systems CI runs:
- the kine integration tests `ik_conf` (M3-a1), `motion_limits` (M3-a3) and `golden_trajectories` (M3-a2: compare only; CI never blesses), at their default case counts;
- every new unit test in kine and virtual-controller (M3-c1..c4, M3-c6);
- the app tests: `api_engine.rs` (M3-c8) and the E2E scenarios SC-M3-10..13 and SC-M3-15 in `e2e_scenarios.rs` (M3-c7, M3-c8, M3-c9), which drive `AppAutomation` headless and need no window.

The cross-system question this brief used to leave open (do the 0.01 mm golden tolerances absorb libm differences between Windows, Linux and macOS?) is answered by the first CI run after M3-a2: quote that run's result for the three systems in progress.md. Proptest soaks (`PROPTEST_CASES=100000`), the speed-budget measurements and `--perf-log` runs are local only.

## Work packages

**E2E vehicle (2nd pass, applies to SC-M3-10, 12, 13, 15 and to a later SC-M3-14).** Station `simulate` regenerates RAPID from the station program and `rapid.write` in a station is Code to Station (What exists), so motion instructions and `\V`/`\T`/`\Z` would silently vanish there. Every scenario that needs RAPID as written therefore runs in the synthetic backup:
1. `let dir = scratch("sc-m3-xx"); write_sample_backup(&dir.join("cell"))?; let mut app = AppAutomation::default(); app.load_station(&dir.join("cell"))?;` (as e2e_scenarios.rs 612-617; only the synthetic sample, never private files or the user's settings).
2. Write a module with the engine: `rapid.write module=<an existing program module of the sample> text=<MODULE …>` holding robtarget literals and a `PROC` per scenario; then `simulate entry=<proc>`.
3. Targets are computed in the test from joint vectors: `tcp_base = fk::flange_pose(&model, &q) ∘ tool.tframe`, then to world with the base pose the cell simulates with (the `base` of `SimJob`, imported.rs 1027, i.e. `ExecOptions::base_pose`), written into `wobj0` robtargets with the conf from `ik::conf_data`. Check each target with `ik::solve_with_conf` before writing it so a scenario never depends on a lucky pose.
4. Read results from `app.state.cell.insights` (`marks`, `tcp_world`, `tcp_speed`, `closest`) and the run log (`app.last_sim` is station-only).
Where the station must be covered too (one window: SC-M3-11, SC-M3-13), use the station program: `rapid.write text=…` (Code to Station keeps MoveJ/MoveL/MoveC to declared targets with predefined speed and zone data) then `simulate`, and read `app.last_sim.report`.
Each scenario also needs its `e2e/scenarios/SC-M3-<nn>-<slug>.md` file in the project's GIVEN/WHEN/THEN format and a row in the roadmap's feature-scenario map.

**Near-singular move recipe (SC-M3-10, 13):** pick in-limit joints M with θ5 = 0.5°, take its TCP pose P, and program a MoveL from P − 100 mm·x̂ to P + 100 mm·x̂ (world x, orientation of P throughout). Along that line θ5 is 0.5° at the midpoint, so the move comes within 0.5° of the wrist singularity (it may come closer elsewhere; assert "closest ≤ 0.5° + 1e-6"). Check both end poses are reachable in one configuration.

**Order and lanes.** M3-c1, c2, c3, c4 and c6 edit `crates/virtual-controller/src/exec.rs` and run strictly in that order, before M4-a1 and M4-c2 (the plan's serial exec.rs order; this chain is the critical path, so these packages carry no app work). They build only small crates (kine, virtual-controller); each is verified by its unit and VC tests, and the full suite (app included) runs at integration and in CI. The app-side E2E and UI work is in M3-c7, M3-c8 and M3-c9, which run in an app lane. A feature from M3-c1..c3 or c6 is marked "E2E pending M3-c7/c9" in progress.md until its scenario is green (half-done work marked honestly). Planned waves (critic's list, adjusted for the split): W1 M3-c1; W2 M3-c2 → M3-c3; W3 M3-a1 (after M2-d1); W4 M3-c4 (small lane) and M3-c7 → M3-c8 (app lane); W5 M3-c6 → M3-a2 → M3-a3; M3-c9 in the first app slot after M3-c6, before M4-d1.

### M3-a1 - IK honours the requested configuration (S, small crates only)
- Files: add `crates/kine/tests/ik_conf.rs`; update the `ik.rs` doc comment on A17's role.
- Steps: models from the catalogue, strategy, `band()`, both properties, the precondition test, three deterministic singular tests (Approach 1). Measure the run time.
- Tests: `ik_honours_the_requested_configuration`, `every_in_limit_configuration_can_be_requested`, `axes_without_quadrant_span_less_than_a_turn`, `wrist_singular_target_keeps_the_pose`, `shoulder_singular_target_takes_axis1_from_the_seed`, `stretched_elbow_target`.
- E2E: none. It is an acceptance test of the kine crate, not a user-facing feature; the box is closed by the test output.
- CI: runs on Windows, Linux, macOS with `cargo test --workspace`.
- Docs: tick box 1 in `docs/milestones/m3-kinematics.md` and `roadmap.md` at integration with the quoted output; progress.md (case count, run time, soak result).
- Depends on: M2-d1 (catalogue, `RobotModel::from_description`, IK whole-turn expansion; both touch `ik.rs`).

### M3-c1 - planner limits: exact sampler, local joint caps, curvature, reorientation acceleration, node caps (M, small crates only)
- Files: `crates/kine/src/path.rs`, `crates/kine/src/motion.rs` (`plan_linear` passes the new fields through), `crates/virtual-controller/src/exec.rs` (log text at 1299-1300 and use of `joint_limited_s`).
- Steps: Approach 3 points 0-6 (point 0 first: arc-length corners and the constant-acceleration sampler; `Segment::accel_scale` with default 1.0); the speed budget measurement. Estimated 1,200-1,500 new lines with tests; if it grows past that, land point 0 with its three tests as its own commit first (it compiles and passes on its own).
- Tests (path.rs unit tests):
  - `corner_nodes_are_uniform_in_arc_length`, `samples_lie_on_the_curve`, `start_from_rest_reads_the_planned_acceleration` (point 0);
  - `tight_corner_stays_under_the_acceleration_bound` (z10, v2000, total accel ≤ a_tcp·1.05);
  - `speed_drop_does_not_overshoot_the_cap`;
  - `a_short_near_singular_stretch_slows_only_itself`: a long line plus a short pass near θ5 ≈ 1°; the long part keeps its programmed speed within 1 %, and `joint_limited_s > 0`;
  - `profile_is_kept_on_request`;
  - `slow_spans_name_their_limit`;
  - `accel_scale_halves_the_tangential_acceleration` (a segment with `with_accel_scale(0.5)`: the profile's `a_t_max` is 0.5·a_tcp).
  - VC (exec.rs tests): `near_singular_move_in_a_chain_is_held_back_alone` (three zoned MoveLs A, B near-singular, C, as in SC-M3-10: only B's log line carries "held back by joint speed"; none carries "joint-speed limited x").
  - Existing tests must keep passing. `joint_speed_limit_stretches_time` changes meaning: it now asserts local slowdown, `time_scale ≤ 1.001` and `joint_limited_s > 0`. Say so in the commit.
- E2E: SC-M3-10, written in M3-c7.
- CI: kine and VC tests on all three systems.
- Docs: decisions (A-M3-1, A-M3-2; A15 marked superseded by A24/A25), progress (speed numbers; "E2E pending M3-c7"), CHANGELOG.
- Depends on: nothing outside this area. First package of the exec.rs chain.

### M3-c2 - reorientation zones (M, small crates only)
- Files: `virtual-controller/src/value.rs` (`Zone`), `exec.rs` (1199-1203), `kine/src/path.rs` (spans → windows, `q_at_s`).
- Steps: Approach 4.
- Tests: the four unit tests in Approach 4; `value::tests::zonedata_decodes_reorientation_components` (z50 → 50/75/7.5°; Example 1 `[FALSE,25,40,40,10,35,5]` → 25/40/10°; pzone_ori 5 < pzone_tcp 25 raised to 25); VC `zoned_movel_reorients_inside_the_reorientation_zone` (z50 corner with a 30° turn on the outgoing side: from the run's trajectory, orientation unchanged until 75 mm before the apex).
- E2E: SC-M3-11, written in M3-c7.
- CI: kine and VC tests on all three systems.
- Docs: decisions (A-M3-3; A27 marked replaced), progress ("E2E pending M3-c7"), CHANGELOG.
- Depends on: M3-c1.

### M3-c3 - motion settings and motion arguments in the VC (M, small crates only)
- Files: add `virtual-controller/src/motion_settings.rs` (+ `lib.rs` module line); `virtual-controller/src/exec.rs` (dispatch arms, no-flush arm, `\V`/`\T`/`\Z`, accel scale per segment, ConfJ `\Off`); `kine/src/motion.rs` (`JointMove::plan_scaled`).
- Steps: Approach 5.
- Tests (exec.rs / motion_settings.rs unit tests):
  - `accset_halves_acceleration` (ramp time doubles on a fine MoveL);
  - `accset_below_20_uses_20`;
  - `accset_ramp_is_recorded_with_a_note`;
  - `accset_is_not_applied_twice` (AccSet 50 on a fine MoveL from rest: the measured acceleration equals 0.5·a_tcp within 2 %, not 0.25);
  - `timed_move_takes_at_least_t`;
  - `v_argument_replaces_tcp_speed`;
  - `z_argument_replaces_the_zone`;
  - `velset_and_pathacclim_are_recorded_with_a_note` (`VelSet 50, 800` and `PathAccLim TRUE\AccMax:=3, TRUE\DecelMax:=4` before a fine MoveL: no error, one note each, the move's duration equals the same move without them);
  - `singarea_and_conf_instructions_no_longer_fail` (each SingArea form gives its note where defined and runs as `\Off`);
  - `confj_off_keeps_the_arm_configuration`;
  - `settings_do_not_break_a_blend` (AccSet between two zoned MoveLs keeps the corner);
  - `defaults_reset_at_run_start`.
  - Run corpus files `crates/rapid-core/tests/corpus/valid/{04-motion-basic,19-pick-place-cell,38-whole-cell-demo}.mod` through `execute` with the demo robot when their targets are reachable. Where they are not, assert at least that the error is no longer "not available". (Corpus 04 line 26 uses `MoveJ \Conc`; `\Conc` keeps its "ignored" warning.)
- E2E: SC-M3-12, written in M3-c7.
- CI: kine and VC tests on all three systems.
- Docs: decisions (A-M3-4, A-M3-5, A-M3-7, A-M3-9; A-M3-8 and A-M3-10 logged as parked), the exec.rs module comment (remove "confdata is not enforced"), progress ("E2E pending M3-c7"), CHANGELOG, user guide paragraph on supported motion instructions (which are modelled, which are recorded with a note, and that they run only from a backup's or module's code, not from a station program).
- Depends on: M3-c2 (exec.rs order), M3-c1 (`Segment::accel_scale`). M4-c consumes `MotionSettings` and calls `reset()` on program-pointer moves; it does not re-implement these instructions.

### M3-c4 - singularity detection in kine and the VC (S, small crates only)
- Files: `kine/src/ik.rs` (`singularity_distance`, `SingularityLimits`, `elbow_singular`), `kine/src/path.rs` (`SegmentClosest`, `PathPlan::closest`, `passed_wrist_singularity` redefined), `virtual-controller/src/exec.rs` (`MoveClosest`, `RunReport.closest`, log notes, old warning removed).
- Steps: Approach 6, the kine and exec.rs parts.
- Tests:
  - kine: `singularity_distance_at_home_is_wrist_zero`, `shoulder_distance_is_wrist_centre_radius`, `elbow_distance_zero_when_stretched`, `a_line_near_the_wrist_singularity_has_a_small_segment_minimum` (the near-singular recipe; `closest[0].wrist.0 ≤ 0.5° + 1e-6`), `passed_wrist_singularity_fires_near_not_only_at_zero`.
  - VC: `near_singular_move_logs_one_note`, `joint_moves_are_not_reported`, `run_report_has_one_closest_per_cartesian_move`.
- E2E: SC-M3-13, written in M3-c8 (with the app reporting).
- CI: kine and VC tests on all three systems.
- Docs: decisions (A-M3-6), progress ("reporting pending M3-c8"), CHANGELOG.
- Depends on: M3-c3 (exec.rs order), M3-c1 (node joints).

### M3-c6 - fly-by on joint moves (L, small crates only)
- Files: `kine/src/motion.rs` (`JointLeg`, `JointChain`, `plan_joint_chain`), `virtual-controller/src/exec.rs` (joint queue for zoned MoveJ/MoveAbsJ, mixed-corner note, module comment's A18 wording).
- Steps: Approach 8. Develop and test `plan_joint_chain` first (kine only), then the exec.rs queue.
- Tests: kine `movej_zone_is_not_attained`, `movej_blend_respects_axis_acceleration`, `movej_blend_respects_accel_scale`, `movej_fine_still_stops`, `movej_zone_capped_at_half_the_chord`; VC `zoned_movej_chain_flies_by`, `movej_then_movel_corner_is_a_stop_point_with_a_note`, `timed_movej_in_a_chain_keeps_its_time`.
- E2E: SC-M3-15, written in M3-c9.
- CI: kine and VC tests on all three systems.
- Docs: decisions (A-M3-12; A18 marked replaced for joint-to-joint corners), progress ("E2E pending M3-c9"; cycle-time change noted), CHANGELOG, user guide sentence on mixed corners.
- Depends on: M3-c4 (exec.rs order), M3-c3 (`plan_scaled`, accel scale). **Lands before M4-a1/M4-c2 (exec.rs order) and before M4-d1** captures north-star goldens.

### M3-a3 - property: blended paths respect speed and acceleration limits (S, small crates only)
- Files: add `crates/kine/tests/motion_limits.rs`.
- Steps: Approach 3 (strategy and 7 assertions); the joint-move property.
- Tests: `blended_paths_respect_programmed_limits`, `joint_moves_respect_axis_limits`.
- E2E: none (acceptance test of the crate).
- CI: runs on all three systems at 96 cases.
- Docs: tick box 3 at integration; progress (cases, run time).
- Depends on: M3-c1, M3-c2.
- **As built (2026-12-23):** the test is on main and found a planner defect, so box 3 was not ticked. See M3-c10.

### M3-c10 - the tool's angular acceleration near a reversal (M, small crates only; added by the lead 2026-12-23)
- **What M3-a3 found** (its decision 4, in docs/decisions.md once its notes are moved, and in the test file's comments): at a fly-by point where the path turns nearly straight back (more than about 150°, seen from 169° to 179°), the tool's angular acceleration reaches up to 1.94 times the planning value, on about 1 random path in 2 900. The corner is short there (chord `2 r cos(θ/2)`), the reorientation zone spans only a few 0.5 mm steps of the planning grid, and the grid's estimate of how fast the turning rate changes (from differences of neighbouring steps) comes out too low, so the speed cap that should hold the angular acceleration is too high. Smallest case: `known_open_near_reversal_reproduction`; worst seen: `known_open_near_reversal_worst_seen` (both in `crates/kine/tests/motion_limits.rs`).
- **The job:** make the planner hold the planning angular acceleration there, then set `KNOWN_OPEN_SHORT_REORIENTATION_ZONE` to `false`, turn the two reproduction tests into ordinary regression tests that assert the limit, and remove the exclusion from assertion 6.
- **Approach, in order of preference; measure before choosing and say in the notes what was tried:**
  1. Bound the change of the turning rate from the orientation blend itself. The tool turn inside a reorientation window is a known smooth function of the distance along the path (M3-c2), so its second derivative has an exact bound per window; use that bound for the cap in windows that span fewer than a set number of grid steps, instead of differences between steps.
  2. Refine the planning grid inside such a window (sub-steps so that at least that number of points span it), leaving the grid elsewhere as it is.
  3. Not acceptable: widening the reorientation zone beyond what the zone data says, or turning the fly-by point into a stop point, because both change the programmed path.
- **Must not change:** anything outside these windows. Proof: every existing test of `kine` and `virtual-controller` passes unchanged, and the fixed-seed report lines of `motion_limits.rs` for assertions 1 to 5 and 7 are the same before and after (quote both). Cycle times of paths without a near-reversal fly-by point are identical; say by how much the affected paths get slower.
- **Tests:** the two former reproduction tests now assert `angular acceleration <= 1.15 × planning` (the test file's existing margin); the random property and the fixed-seed test run with no excluded region; a release soak of 8 × 5 000 random paths (`PROPTEST_RNG_SEED` 1 to 8, as M3-a3 ran) with zero samples over the bound, quoted in the notes; a planning-time measurement on the 200-segment path of lead note L15 (it must stay within the per-sample target).
- **Files:** `crates/kine/src/path.rs` (and the module that holds the orientation blend), `crates/kine/tests/motion_limits.rs`.
- **Docs:** box 3 ("Property test: blended paths never exceed programmed speed/acceleration limits") is claimed by this package, with the soak lines as evidence; decisions (what was changed and why); progress.
- **Depends on:** M3-a3 (the test), M3-c6 (the same file is being changed by it). M3-a2 comes after this package, so the golden trajectories are blessed once.

### M3-c11 - the time of a singularity minimum that a move holds (S, small crates only; added by the lead 2026-12-24)
- **What was found** (decisions.md, "Golden files across machines", point 7): `SegmentClosest::take` in `crates/kine/src/path.rs` keeps a sample's distance when it is smaller than the one kept, by any amount. A move can hold its minimum for a while: on a vertical `MoveL` the wrist centre stays 1 365 mm from the axis-1 line from start to end, and the samples differ in their last bits only (1364.9999999999998, 1364.9999999999995, ...). The time reported is then that of whichever sample rounds lowest. A debug and an optimized build on one machine put it 0.02 to 0.37 s apart in six runs of the virtual controller's golden files (`settings_do_not_break_a_blend`, `z_argument_replaces_the_zone`, `zoned_moves_blend_and_never_attain_the_via_point`, `run_report_has_one_closest_per_cartesian_move`, `timed_move_takes_at_least_t` run 5, the program `zoned-chain`). The user sees this time in the "Closest approaches" list and in `motion.singularities`; the distance is right either way.
- **The job:** a later sample replaces the kept one only when it is lower by more than a stated margin per kind (start from 1e-9 rad for the wrist and the elbow and 1e-6 mm for the shoulder; say in the notes what was chosen and why), so the time of a held minimum is the first moment it is reached to within that margin. The distance reported stays the lowest seen (keep the lowest value and the first time separately if that is what it takes; say which). The short-segment branch (start, middle, end) follows the same rule.
- **Must not change:** every distance; the time of a minimum that is not held (a pass near a singularity: the notes "near the ... singularity ... at t=" keep their times); anything else of a plan. Proof: the tests of `kine` pass unchanged; in the virtual controller's golden files only times on `closest:` lines change, in runs with a held minimum, each to an earlier time, and the notes list every changed line with its old and new time.
- **Golden files:** blessed on the development PC in a debug build (lead note L28), the affected tests only. Then remove the exception for these times from the close hold (`Kind::Minima` in `crates/virtual-controller/tests/common/golden.rs`, its test in `tests/golden_rules.rs`, the sentences in the module comment and in docs/testing.md), and show with `cargo test --release -p virtual-controller` that the optimized build now agrees on these times within the close hold's tolerance (quote the widest lines of the deviations file before and after). If a run still differs between the two builds, keep the exception and say why in the notes.
- **Tests:** a unit test in `kine` with a held minimum (a vertical line: the shoulder distance is constant) asserting that the reported time is the first sample's time, in a way that holds on every system (working rule 11); a test that a minimum reached later by more than the margin still wins; the existing tests of `segment_closest`.
- **Files:** `crates/kine/src/path.rs`, `crates/virtual-controller/tests/common/golden.rs`, `tests/golden_rules.rs`, the changed golden files, `docs/testing.md` (one sentence).
- **Depends on:** M3-c8 (the reporting), M3-c10 (the same file). The app is not built: `MoveClosest` keeps its shape.

### M3-a2 - golden trajectories with OPENSTATION_BLESS (S, small crates only)
- Files: add `crates/kine/tests/golden_trajectories.rs`, `crates/kine/tests/common/golden.rs` (`compare_or_bless`, `compare_or_bless_with`) and `crates/kine/tests/golden/*.traj` (8 files). No `Cargo.toml` change.
- Steps: Approach 2; bless once with `OPENSTATION_BLESS=1`; run again without it and quote that output; the commit message and CHANGELOG name the eight first fixtures.
- Tests: `golden_movej_sync`, `golden_movej_override_stretched`, `golden_movej_flyby_z50`, `golden_movel_reorient`, `golden_movec_quarter`, `golden_blended_corner_z50`, `golden_blended_line_arc_z20`, `golden_fine_junction`; self-tests `comparison_catches_a_0_02_mm_change`, `golden_helper_reports_the_first_differing_line`.
- E2E: none.
- CI: compare-only on all three systems; quote the first CI run's result per system in progress.md (it settles the libm question).
- Docs: `docs/testing.md` names `OPENSTATION_BLESS=1` and the kine bless command line (if an earlier package, e.g. M1-a1, already replaced "an explicit `--bless` flag", only add the kine line); box 2 at integration; progress; CHANGELOG.
- Depends on: M3-c1, M3-c2, M3-c6 (so the first fixtures are not re-blessed at once).

### M3-c7 - motion scenarios through the app: SC-M3-10, SC-M3-11, SC-M3-12 (S, builds the app)
- Files: `crates/openstation-app/tests/e2e_scenarios.rs` (three tests), `e2e/scenarios/SC-M3-10-near-singular-stretch.md`, `SC-M3-11-reorientation-zone.md`, `SC-M3-12-motion-settings.md`, roadmap feature-scenario rows.
- Steps: the E2E vehicle; the three scenarios below.
- E2E **SC-M3-10** "A short near-singular stretch slows only itself":
  - GIVEN the synthetic backup (E2E vehicle) with a routine of three zoned MoveLs at v1000 z10: A (600 mm, far from singularities), B (the near-singular recipe, 200 mm), C (600 mm, far), ending fine;
  - WHEN `simulate entry=<routine>`;
  - THEN no error; B's log line carries "held back by joint speed" and A's and C's do not; no line carries "joint-speed limited x"; in the middle 80 % of A's time span (from `marks`) the TCP speed (`insights.tcp_speed`) reaches 1000 mm/s within 1 % (under the old uniform stretch the whole chain is slowed by `time_scale` > 1, so this assertion fails on the code before M3-c1 - quote that failure, measured before M3-c1 landed, in the M3-c7 commit if it was recorded then, otherwise state that it was not).
  - Test `sc_m3_10_near_singular_stretch_slows_only_itself`.
- E2E **SC-M3-11** "A large reorientation starts at the reorientation zone":
  - GIVEN the station (`rapid.write` of a module with three declared robtargets P1, P2, P3 and `MoveL P2, v100, z50, tool0; MoveL P3, v100, fine, tool0;` after a MoveJ to P1), P1→P2 400 mm with **no** reorientation, P2→P3 400 mm turning the tool 30° (so the outgoing window is min(75, 7.5°/30°·400) = 75 mm and the incoming one is pzone_ori = 75 mm, A-M3-3);
  - WHEN `simulate`;
  - THEN from `app.last_sim.report.trajectory` (TCP orientation = FK ∘ tool per sample; v100 gives samples 0.4 mm apart): every sample whose TCP is ≥ 77 mm from P2 on the P1→P2 line has P1's orientation within 1e-6°, and the first sample ≤ 70 mm from P2 differs from it by more than 1e-3° (the C1 blend starts quadratically: ~0.02° at 5 mm into a 150 mm window with 5.6° to cover). `last_sim` lives on `AppAutomation` (hook.rs 37), not on `app.state`.
  - Test `sc_m3_11_reorientation_starts_at_the_zone`.
- E2E **SC-M3-12** "Motion settings change the run" (in the synthetic backup: in a station these instructions would be dropped by Code to Station):
  - GIVEN the synthetic backup with a routine: `AccSet 50, 100;` then a fine `MoveL pA, v1000\T:=5, fine, tool0;` over 500 mm and a fine `MoveL pB, v1000 \V:=300, fine, tool0;` over 500 mm; and a second routine identical but without the `AccSet` line;
  - WHEN `simulate entry=<first>` and then `simulate entry=<second>`;
  - THEN both runs have no error; in the first run the timed move takes ≥ 5.0 s and ≤ 5.0 s + 0.2 s (100 mm/s; the remainder is the ramps, Fact 17); the `\V` move's TCP speed in the middle 50 % of its span is 300 mm/s ± 1 %; the first routine's `\V` move takes longer than the second routine's (its ramps run at half the acceleration: the ramp term v/a is 300/7 500 = 0.040 s against 300/15 000 = 0.020 s, about 0.02 s more on ~1.69 s, so compare the f64 durations from `insights.marks`, not the 3-decimal log text).
  - Test `sc_m3_12_motion_settings_change_the_run`.
- CI: the three E2E tests run headless on Windows, Linux, macOS.
- Docs: roadmap feature-scenario map, progress (clear the "E2E pending" marks of M3-c1..c3), CHANGELOG.
- Depends on: M3-c1, M3-c2, M3-c3.

### M3-c8 - singularity reporting in the app: both Run tabs, motion.singularities, SC-M3-13 (M, builds the app)
- Files: `openstation-app/src/imported.rs` (`PathStats` gains shoulder and elbow, `RunInsights.closest`, the `PathStats` computation split out for the station), add `ui/closest.rs` (shared "Closest approaches" section), `ui/cell.rs` (2608-2640 replaced by the call), `ui/simview.rs` (station Run tab calls it), `api/commands.rs` (`motion.singularities`), `i18n.rs`, `tests/api_engine.rs`, `tests/e2e_scenarios.rs`, `e2e/scenarios/SC-M3-13-singularities-per-move.md`.
- Steps: Approach 6, the app part.
- Tests: `api_engine.rs::motion_singularities_lists_moves_below_the_limit`, `motion_singularities_without_a_run_says_so`, `motion_singularities_rejects_a_negative_limit`; the glyph test over the new i18n texts (existing).
- E2E **SC-M3-13** "Singularities are reported per move" (2nd pass: the station half uses no motion instructions, so Code to Station keeps it):
  - GIVEN the station with a program (`rapid.write`, declared robtargets, predefined v500/z10, fine at the end) of four MoveLs: the second is the near-singular recipe (θ5 0.5° at its midpoint), the fourth passes with its wrist centre 30 mm from the axis-1 line (built the same way: joints with the wrist centre at radial 30 mm at the midpoint, a 200 mm line through that TCP pose; assert the shoulder minimum is ≤ 30 mm + 1e-6), the first and third far from all singularities (check their minima in the test: wrist > 5°, shoulder > 200 mm, elbow > 5°);
  - WHEN `simulate`, then `motion.singularities`, then `motion.singularities wrist=0.25`;
  - THEN the first call lists exactly the second move (wrist) and the fourth (shoulder) with time and closest value; the second call lists only the fourth if the second move's wrist minimum is > 0.25° (compute it from `last_sim.report.closest` and assert accordingly, rather than assuming); the run log has one note for each of those two moves and none for the others.
  - AND the same program as a routine in the synthetic backup (E2E vehicle): `simulate entry=<routine>` then `motion.singularities` lists the same two moves (one window, both sources).
  - Test `sc_m3_13_singularities_reported_per_move`.
- Window check: the shared section in both Run tabs through `ui::testkit::Headless` once M2-a5 has landed; before that, screenshots of both tabs (station and backup) verified and named in progress.md.
- CI: api_engine and E2E tests on all three systems.
- Docs: roadmap feature-scenario map, progress, CHANGELOG, user guide (Closest approaches in both Run tabs, `motion.singularities`).
- Depends on: M3-c4.

### M3-c9 - joint fly-by scenario through the app: SC-M3-15 (S, builds the app)
- Files: `crates/openstation-app/tests/e2e_scenarios.rs`, `e2e/scenarios/SC-M3-15-zoned-joint-moves.md`, roadmap row.
- E2E **SC-M3-15** "Zoned joint moves fly by":
  - GIVEN the synthetic backup (E2E vehicle) with a routine `MoveJ p1, v1000, fine, tool0; MoveJ p2, v1000, z50, tool0; MoveJ p3, v1000, fine, tool0;` (p1→p2 and p2→p3 each with a TCP chord ≥ 300 mm), a second routine identical with `fine` at p2, and a third with `MoveJ p2, v1000, z50, tool0; MoveL p3, v1000, fine, tool0;`;
  - WHEN `simulate entry=` each of them;
  - THEN no error; in the first run the closest TCP position (`insights.tcp_world`) to p2 is more than 10 mm (0.2 × 50 mm) away; in the second run p2 is attained within 0.5 mm; the first run's cycle time is shorter than the second's; the third run's log carries the mixed-corner note once.
  - Test `sc_m3_15_zoned_joint_moves_fly_by`.
- CI: headless on all three systems.
- Docs: roadmap feature-scenario map, progress (clear "E2E pending M3-c9"), CHANGELOG.
- Depends on: M3-c6. Run before M4-d1.

### M3-c5 - SingArea \Wrist (M, small crates only; not scheduled)
- Status: out of scope by the plan's decision; built only if the user later approves. Then it is the last exec.rs package (after M4-c4, on M4-c2's machine).
- Files: `kine/src/ik.rs` (`solve_wrist_interpolated`), `kine/src/path.rs` (`wrist_interp`), the VC's motion queue on the machine, `motion_settings.rs` (`SingMode::Wrist` applied).
- Steps: Approach 7.
- Tests: `wrist_interpolated_solve_keeps_the_tcp_on_the_path` (≤ 0.01 mm), `wrist_mode_passes_a_singular_point_at_programmed_speed` (`joint_limited_s` ≈ 0 where `\Off` gives > 0), `wrist_mode_reaches_the_end_orientation`, `lockaxis4_runs_as_off_with_a_note`.
- E2E **SC-M3-14** "SingArea \Wrist keeps the speed through a singular point" (an app package of its own when scheduled): GIVEN the backup routine of SC-M3-13 with `SingArea \Wrist` before the singular move (backup only: a station program cannot hold `SingArea`); WHEN `simulate`; THEN that move holds its programmed speed (no "held back" note), the log states the orientation deviation, and the cycle time is shorter than with `SingArea \Off`. Test `sc_m3_14_singarea_wrist_keeps_speed`.
- Docs: decisions (A-M3-7 rewritten as the model), progress, CHANGELOG.
- Depends on: M4-c4 (exec.rs order), M3-c3 (SingMode), M3-c4.

The scenario ids start at SC-M3-10 so that M3-b (collision) can take SC-M3-02 for its interference scene without a clash.

## Risks and what stays [UNVERIFIED]

- **Cycle times change.** M3-c1 (local caps instead of a uniform stretch, curvature caps), M3-c2 and M3-c6 change every blended run's timing. Existing backup runs will show different (mostly shorter) cycle times; tight corners at high speed get slower; zoned joint moves get shorter. Tests that pin exact durations must be updated deliberately, named in the commit. Golden fixtures and north-star logs come after these packages for that reason.
- **Performance.** IK on the check grid adds work. Measure debug and release before and after (speed-first rule) and use `--perf-log` on a backup run. If it costs more than 2×, coarsen the check grid.
- **A-M3-1 … A-M3-12 are OpenStation models, not ABB behaviour.** The corner curve (A26), the reorientation blend shape, the joint-move corner, the speed in tight corners and jerk (Ramp not modelled) stay [UNVERIFIED] until compared with a RobotStudio virtual controller or a real controller (M6 traces).
- **Recorded-only instructions.** Programs using VelSet, PathAccLim or SingArea `\Wrist` run in OpenStation as if those were at their defaults (with a log note each), so their cycle times can differ from a controller's. The user guide says so.
- **The cfx sign mapping (A17) is still unverified.** The proptest proves internal consistency only.
- **The RAPID Overview manual is not on file:** the reduced-corner-zone rule and ABB's singularity definitions stay assumptions.
- (2nd pass) **Reasoned, not run:** the sampler artefact (~1.45·a_tcp at a start from rest), the ~4-5 % mid-corner overspeed, the IK numerical floors (A-M3-11) and "Regular ⇒ Exact" were derived by hand from the code, not executed (this pass ran no cargo). The tests in M3-c1 point 0 and M3-a1 are written so they confirm or refute these numbers; quote the measured values in progress.md.
- (2nd pass) **E2E reach:** RAPID motion instructions are exercised end to end only through a backup, because a station program cannot hold them (Code to Station drops them). That is today's product behaviour, not something this brief changes; say so in the user guide paragraph.
- (2nd pass) **The 50-move look-ahead stop** stays (What is missing 9).
- **E2E lag.** M3-c1..c3 and M3-c6 land before their scenarios (M3-c7, M3-c9); until those are green the features are marked "E2E pending" in progress.md, not done.
- **Cross-system results** come from CI (see "CI"); until the first CI run after each package, its Linux and macOS results are not known and are not claimed.

## Questions for the user

1. **AccSet Ramp (jerk).** ABB does not publish the nominal jerk. Is it acceptable that `Ramp` and `\FinePointRamp` are read, clamped and kept but not modelled (a log note says so), while `Acc` is fully applied? *Recommendation: yes; model jerk only once controller traces (M6) give a value.* Not blocking.
2. **The RAPID Overview manual (3HAC050947-001, RW 6).** Can you give the PDF link (the ABB Library page needs a browser)? It holds the reduced-corner-zone rule and ABB's singularity definitions, which would turn A26 and part of A-M3-3/A-M3-6 into verified facts. *Recommendation: provide it; until then the assumptions stay marked.* Not blocking.

Settled by the plan (no longer questions): fly-by on joint moves is built now, MoveJ to MoveJ only, before the north-star goldens (M3-c6); SingArea `\Wrist` is recorded and run as `\Off` (M3-c5 not scheduled); VelSet and PathAccLim modelling stays out (recorded with a note); M3-c3 owns the motion-setting instructions and M4-c consumes `MotionSettings`.

## Reconciliation notes

- D2 / F1 (one serial exec.rs order): M3-c1 → c2 → c3 → c4 → c6 stated as a strict chain before M4-a1/M4-c2; M3-c3 now depends on c2, M3-c4 on c3, M3-c6 on c4; M3-c5 moved to the end of the chain (after M4-c4, on the machine) and only if later approved.
- D3 (VC-side instructions, neutral modules, RAPID spelling in one file): motion settings moved to a neutral `motion_settings.rs`; the RAPID-named dispatch arms stay in `call_external_proc` until M4-a2's `rapid_sys.rs` takes them.
- D4 / F2 (robot descriptions in station-model, M2-d1 first): M3-a1 runs over every catalogue model via `RobotModel::from_description`, depends on M2-d1, and gained a precondition test so M2-d1's whole-turn IK expansion cannot break "Regular ⇒ Exact" silently.
- D18 / C26 / S14 (golden files bless through `OPENSTATION_BLESS=1`, a per-crate `compare_or_bless`): M3-a2 rewritten as an ordinary libtest test with one `#[test]` per case and `tests/common/golden.rs`; the `harness = false` main, `--bless --note`, argument parser and their self-tests were removed; the note goes in the commit message and CHANGELOG; the fixture header lost its note line; testing.md update named.
- D24 (VelSet and PathAccLim modelling kept out; SingArea `\Wrist` recorded and run as `\Off`): M3-c1 lost the PathAccLim term and fields; M3-c3 records VelSet/PathAccLim with a note instead of applying them (VelSet/PathAccLim tests replaced by `velset_and_pathacclim_are_recorded_with_a_note`); SC-M3-12 rewritten without VelSet (timed move ≥ 5.0 s, `\V` at 300 mm/s); A-M3-8 and A-M3-10 parked; M3-c5 marked not scheduled; Facts 18, 19, 25 kept.
- D26 (fly-by on joint moves before the north-star goldens; mixed corners stay stop points): M3-c6 is decided and designed concretely (`plan_joint_chain`, joint queue, mixed-corner note, new A-M3-12); the golden fixtures wait for it and gained the case `movej-flyby-z50`; Question 2 removed.
- D28 (engine command names belong to the owner): `motion.singularities` stated as owned by this brief (M3-c8) so later rewiring reuses it.
- D15 (explicit `api::Spec` kind): `motion.singularities` noted as a Read command.
- D20 (one station-run entry point, M4-d1): noted that `last_sim` stays the station's kept report when M4-d1 routes runs through `run_station`; no design change here.
- N1 (public repository): removed the owner's backup run times and the statement about the contents of the owner's backups; "the user's backups" wording replaced by "existing backup runs"; scenario setup says only the synthetic sample is used.
- N1 / N3 (CI exists): new "CI" section naming what ci.yml runs on Windows, Linux and macOS; the "[UNVERIFIED] (no remote)" risk replaced by "first CI run settles the libm question"; each package states its CI coverage.
- Critic section 5 (waves, at most two app packages at once): app-side E2E and UI work split out of the small-crate chain into M3-c7 (SC-M3-10..12), M3-c8 (singularity reporting, `motion.singularities`, SC-M3-13) and M3-c9 (SC-M3-15); M3-c4 is now kine/VC only; every package states whether it builds the app; wave placement written in "Order and lanes".
- Critic section 6 (scope creep in M3-c3 and M3-c5): resolved as in D24 above; ConfJ `\Off` and ConfL recording kept (not excluded by the decisions).
- m4-services (PP-move reset of motion settings): `MotionSettings::reset()` named as the hook M4-c calls; M4-c consumes and does not re-implement.
- S12 (headless window harness from M2-a5): M3-c8's window check uses `ui::testkit::Headless` when available, screenshots otherwise.
- Removed the unverified note about libtest rejecting unknown flags (no longer relevant to the design).
