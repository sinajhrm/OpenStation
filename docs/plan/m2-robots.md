# Robot families as data: IRB 1200 and the IRB 4600 variants, link shapes - brief

**Packages:** M2-d (split below into M2-d1, M2-d2, M2-d3) - **Closes:** no acceptance box by itself; it closes the scope items "Robot support begins with built-in descriptions of the **ABB IRB 1200 and IRB 4600 families** (kinematic structure, joint limits, geometry). If official meshes are unavailable, generate clean approximations and mark them as such." (m2-3d-station.md, Scope) and "Robot descriptions as data (joint frames, limits, max speeds, home position) consumed from `station-model`." (m3-kinematics.md, Scope), and it is the robot that north-star scenario 1 needs ("ABB IRB 1200; table with a fixture; two work objects.", north-star.md). M3-a (proptest over every model) and M4-d (the PickAndPlace-01 files) build on it. - **Researched:** 2026-12-23

**Checked by a second pass 2026-12-23:** 18 facts confirmed, 1 corrected (Fact 14 strengthened: d6 = 85 now has an independent text source, p. 48), 1 moved to unverified (the cosmetic meaning of drawing numbers read only from page images: overall heights, housing rear, base footprint). Both PDFs were re-downloaded and their text layers re-read with pypdf; the IRB 1200 table cross-check (Fact 7) and the IRB 4600 identities (Fact 15) were recomputed. Design corrections made in place: IK whole-turn expansion limited to axes whose range leaves [-180, 180] (otherwise the IRB 4600 gains duplicate +-180 deg axis-1 solutions); `.ostation` version logic (`archive.rs` l. 359 uses `VERSION` for version-4 content); the New station table is out of the IRB 1200's reach and now has a per-family layout; a home position in the description (m3 scope); backup robot default when the line matches nothing; a linked backup whose robot differs; the backup test needs reachable targets; scenario id SC-M2-21 (SC-M2-14 is taken); coordination with the m5-visual, northstar, m2-display-snap and m3-collision briefs.

**Reconciled with the plan 2026-12-23:** the catalog and the shell generator live in station-model (D4) and the generator now also exposes the unmerged convex pieces `shell_pieces` that M3-b3's collisions use (C7), the `.ostation` version is allocated at integration with the version-4 line fixed here (D19, C9), `station.new robotware=` and `station.robotware` are left to M2-a4 (D28), SC-M2-21 is confirmed (D30), the checks are placed in CI, and private-cell details were removed for the public repository (N1).

## What exists

- `crates/kine/src/model.rs`
  - `JointAxis { direction, anchor }` (l. 16-22): one screw axis at the zero pose, base frame, mm.
  - `JointLimit { min, max, max_speed }` in rad, rad/s (l. 25-43), `contains` with 1e-9 tolerance.
  - `OffsetWristParams { d1, a1, a2, a3, d4, d6 }` (l. 64-79): base height to axis 2, radial axis-1 to axis-2 offset, lower arm, elbow offset (axis 3 up to the axis-4 line), upper arm along the axis-4 line to the wrist centre, wrist centre to flange face. `l2()`, `chi()`, `wrist_center_zero()` (l. 81-100).
  - `Family::OffsetSphericalWrist(OffsetWristParams)`, `#[non_exhaustive]` (l. 104-109).
  - `RobotModel { name, joints: [JointAxis; 6], limits: [JointLimit; 6], flange_zero: Pose, family, max_tcp_accel }` (l. 112-129). `max_tcp_accel` is mm/s2.
  - `RobotModel::offset_spherical_wrist(name, p, limits, max_tcp_accel)` (l. 146-196) builds the screws: axis 1 +Z through the origin; axes 2, 3 +Y through (a1, 0, d1) and (a1, 0, d1+a2); axis 4 +X through (a1, 0, d1+a2+a3); axes 5 (+Y) and 6 (+X) through the wrist centre (a1+d4, 0, d1+a2+a3). Flange at (a1+d4+d6, 0, d1+a2+a3), rotation +90 deg about Y (flange Z along world +X, X down): assumption A16. Axis 4/6 sign: assumption A14.
  - `axis_accel(axis) = max_speed / 0.25` (l. 205-207): assumption A25.
  - `irb4600_40_255()` (l. 224-267): the only model. d1 495, a1 175, a2 1095, a3 175, d4 1270, d6 135; ranges 1: +-180, 2: -90..150, 3: -180..75, 4: +-400, 5: -125..120, 6: +-400 deg; speeds 175/175/175/250/250/360 deg/s; 49 000 mm/s2.
  - Tests (l. 293-324): drawing vs working-range table identities, limits, flange at zero.
- `crates/kine/src/fk.rs`: product of exponentials, `link_transforms` (l. 32-40) gives `E1..Ei` per link, so shells modelled at the zero pose are posed directly; `flange_pose`, `wrist_center`.
- `crates/kine/src/ik.rs`: closed form for the family. `let Family::OffsetSphericalWrist(p) = model.family;` (l. 152). Two shoulder, two elbow, two wrist branches; `theta3 = wrap_angle(c - chi)` and `theta2 = wrap_angle(..)` (l. 201-202) put axes 2 and 3 in [-180 deg, 180 deg); then `within_limits` filters (l. 251-253). `conf_data` (l. 71-93): cf1/cf4/cf6 quadrants, cfx from axis-5 sign, `sin(theta3 + chi) >= 0` (elbow front, A17) and the wrist centre's radial sign. `solve_with_conf` tries axes 4 and 6 at +-1 turn (l. 385-391); `nearest_to_seed` unwraps axes with ranges over one turn (l. 285-303).
- Every other crate calls `RobotModel::irb4600_40_255()` directly: kine tests, `virtual-controller` tests (`exec.rs` l. 2243, `inspect.rs`), and the app.
- App, `crates/openstation-app/src/robot.rs`
  - `link_shells()` (l. 198-253): seven hand-placed shells with IRB 4600-40/2.55 numbers written in (1590, 1765, 1445, 1580 ...). Module doc (l. 4-10) already says they are "visual approximations ... not CAD".
  - `spawn_irb4600(station, base_pose)` (l. 261-301): base object `"IRB4600"` (`ObjectKind::Robot`), links `"IRB4600_link1".."IRB4600_link6"` (`ObjectKind::RobotLink`), children of the base.
  - `RobotInstance { model, base, links, joints, tool, tool_object }` (l. 135-149); `set_joint(s)` clamp to limits; `move_to_flange_world` uses `ik::nearest_to_seed`.
  - `ToolDef` (l. 30-130): RAPID tooldata, drawn on link 6.
- App, `crates/openstation-app/src/modeling.rs`: `RobotChoice { Irb4600_40_255 }`, `ALL: [Self; 1]`, `label()` "ABB IRB 4600-40/2.55" (l. 83-104); `NewStation { name, robot, robotware: "6.10.01", base, table, tool }` (l. 107-135); `AppState::new_station` matches on the choice and calls `spawn_irb4600` (l. 188-231).
- App, the New station dialog `crates/openstation-app/src/ui/work.rs` l. 249-265 lists `RobotChoice::ALL` with the hint `NewStationRobotHint` ("Only robots whose kinematics and axis limits this build carries from ABB's data are listed.", `i18n.rs` l. 1290).
- App, engine `crates/openstation-app/src/api/commands.rs`: `station.new` takes `name`, `table` only (l. 107-116, run fn l. 1693-1707); `robot.joints deg=` and `robot.home` (l. 754-767).
- App, `.ostation` (`archive.rs`): writes `robot.model = "IRB4600-40/2.55"` as a constant (l. 233); the loader ignores `model` and always calls `spawn_irb4600` (l. 679). `VERSION = 4.0` (l. 44), versions are written as the lowest that holds the content (doc l. 40-43), and the loader accepts exactly `[1.0, 2.0, 3.0, VERSION]` (l. 511).
- App, backups: `imported.rs` `MODELED_ROBOT = "IRB 4600-40/2.55"` (l. 46); `ImportedCell::open` takes the products line `info.robot_type()` (`crates/backup/src/irc5.rs` l. 240-248: the first product starting with `"IRB "` that is not a drive system, e.g. `IRB 4600-40/2.55 Type C`), sets `robot_modeled = t.contains(MODELED_ROBOT)` and always builds `RobotModel::irb4600_40_255()` (l. 1264-1283). `CellError::RobotMismatch` blocks simulation/reach for other robots (l. 131-135, 3016 ff.). `AppState::from_backup` (`state.rs` l. 239) and the background open (`ui/tasks.rs` l. 171) spawn an IRB 4600 in 3D.
- App, other hard-wired spots: Controller tab prints `MODELED_ROBOT` (`ui/controller.rs` l. 263); the program package index names `MODELED_ROBOT` (`workflow.rs` l. 626-627); the optimizer's joint chart builds `RobotModel::irb4600_40_255()` (`ui/optimizer.rs` l. 471). The reach overlay is already parametric (`ui.rs` l. 2495-2508, radius a1+a2+l2 about (0, 0, d1)).
- More that changes the design (added by the second pass):
  - `kine` already depends on `station-model` (`model.rs` l. 8 `use station_model::scene::Pose;`), so a catalog in station-model adds no new crate edge.
  - `.ostation` version choice, `archive.rs` l. 349-362: `let version = if <calls | instructions | process | confs | speeds> { VERSION } else { 3.0 };`. It uses the constant `VERSION` for "version-4 content". Raising `VERSION` to 5.0 without touching this line would write every station with calls as version 5.
  - New station table, `modeling.rs` l. 137-139 `const TABLE_AT: DVec3 = DVec3::new(1600.0, 0.0, 720.0);` and l. 211-227 (an 800 x 600 cuboid from z -720 to 0 placed at `spec.base + TABLE_AT`). For an IRB 1200 (stretched reach 703.5 mm, shoulder at z 399.1) a table 1.6 m away with its top at 720 mm is unreachable: with the default 300 mm tool pointing down the wrist centre would have to be at z 1102 (720 + 300 + 82), the IRB 1200-7/0.7's absolute maximum wrist height (Fact 7, Pos1).
  - Default tool, `robot.rs` l. 42-51: `ToolDef::default()` is 300 mm along flange Z, 3 kg; both IRB 1200 variants carry at least 5 kg (Fact 2), so it stays valid.
  - The New station dialog does NOT go through the engine: `ui/work.rs` l. 319-321 calls `AppState::new_station(&spec)` directly (the dialog also sets base and tool, which `station.new` does not take). Pre-existing deviation; this package keeps both paths on the one `AppState::new_station` and the one `robots::find`.
  - A station file can link a backup: `archive.rs` l. 874-906 reopens `backup.origin` with `ImportedCell::open` after the robot entry (l. 660-704) has spawned the station's robot. With several models the two can disagree.
  - The synthetic sample backup, `imported.rs` l. 4241-4299 (`SAMPLE_FILES`): products line "IRB 4600-40/2.55 Type C", `wTable` at (1300, -250, 500), `pHome` at (1100, 0, 1300), torch 300 mm. All out of an IRB 1200's reach.
  - The IK round-trip proptest, `ik.rs` l. 602-633, hard-codes the IRB 4600 ranges shrunk by 0.1 deg.
  - Planning acceleration, `kine/src/path.rs` l. 45 `PLANNING_TCP_ACCEL: f64 = 15_000.0` and l. 393/507 `.min(model.max_tcp_accel)`: each model's value is honoured with no change (lowest catalog value 35 000 mm/s2).
  - `wrap_angle` is called only inside `ik.rs` (l. 171-244); no other crate re-wraps joints, so axis-3 values below -180 deg survive downstream.
  - `crates/openstation-app/examples/cell_report.rs` l. 85 and l. 327 read `cell.robot_modeled` and `cell.robot()`; both stay.
  - m3-kinematics.md Scope also names a **home position** in the robot description; `robot.home` today means "all-zero pose" (`api/commands.rs` l. 762-767, 3122-3125).
- `crates/station-model` has no robot data today (only `Pose`, meshes with `Mesh::capped_cylinder`, `Mesh::cuboid`, `append_transformed`, `bounds`, `triangle_count`, `mesh.rs` l. 318-499). `docs/architecture.md` crate map: station-model "Station data model, persistence, versioning, migration"; kine "Kinematics, motion generation, collision".
- docs: `references.md` l. 18 "The IRB 1200 specification is not on file yet."; decisions.md "Reference log - IRB 4600 product specification" (l. 669-682) and "Reference log - IRB 4600-40/2.55 kinematics from the PS figures" (l. 825-835: figures read by rasterizing pages with Windows.Data.Pdf); A14-A17 (l. 839-847); A25; A32 (l. 1338-1347).

## What is missing

- No second model. The IRB 1200 (north-star 1) and the IRB 4600-60/2.05, -45/2.05, -20/2.50 are absent.
- Robot data is code (one constructor), not data; nothing in station-model; nothing a station file can name.
- IK drops valid solutions when an axis range goes beyond [-180, 180): the IRB 1200 axis 3 goes to -200 deg (Fact 6); `wrap_angle` maps -195 deg to +165 deg, which then fails the +70 deg limit (`ik.rs` l. 201, 251). The IRB 4600 never hit this (axis 3 min is exactly -180).
- Shells are hand-placed for one model; no generator from dimensions; the UI does not say "approximate shape" anywhere a user looks.
- New station, `station.new`, `.ostation` and backups know one robot; the saved `model` is never read.
- No engine command lists the robots or says which one a station has.
- No IRB 1200 reference log, references.md still says "not on file".
- No home position in any robot data (m3-kinematics.md Scope names it).
- New station's optional table is placed for the IRB 4600 only (see What exists).

## Facts

IRB 1200 source: *Product specification - IRB 1200*, **3HAC046982-001 Revision V** (title page "IRB 1200-5/0.9, IRB 1200-7/0.7, IRC5"; trace-back "Workspace 26-1 ... Checked in 2026-04-30"), opened this session from ABB's library: `https://library.e.abb.com/public/1d83d6154b384b0d9106e9cca48cbb5c/3HAC046982%20PS%20IRB%201200%20on%20IRC5-en.pdf` (the link carries an `x-sign` query that may expire; ABB Library search "3HAC046982" finds it again). The PDF page numbers equal the printed page numbers. Tables were read from the text layer and confirmed against rendered page images (pp. 23, 25, 41, 56, 57, 60), because the text layer lists table columns right to left (p. 60 image: "Axis number | IRB 1200-5/0.9 | IRB 1200-7/0.7 | with Hygienic option").

IRB 4600 source: *Product specification - IRB 4600*, **3HAC032885-001 Revision AK** (trace-back "Workspace 26-1 version a8 ... Checked in 2026-04-15"), re-opened this session: `https://library.e.abb.com/public/2de81585a37949b4b1a6b43aaeb79ee3/3HAC032885%20PS%20IRB%204600%20on%20IRC5-en.pdf` (another library copy, `.../10034996491d4f71ada387ba8c175ac5/...`, answered 403). Its page numbers match those cited in decisions.md (16, 51, 62, 63, 65). Pages 16 and 17 were rendered and read as images.

Second pass: both URLs above downloaded again on 2026-12-23 (IRB 1200: 76 pages, title page "Document ID: 3HAC046982-001 Revision: V", trace-back "Workspace 26-1 version a30 Checked in 2026-04-30"; IRB 4600: 90 pages, "Document ID: 3HAC032885-001 Revision: AK"). Every quote below was found again in the pypdf text layer; table column order was re-derived from the reversed header lines (for example p. 56 text "IRB 1200-5/0.9IRB 1200-7/0.7Type of motionLocation of motion" with row "+130° to -100°+135° to -100°Arm motionAxis 2", which agrees with the p. 57/58 working-range tables using +135 for the 7/0.7 and +130 for the 5/0.9). The second pass had no PDF renderer, so it did not re-read the drawings as images; the kinematic numbers on the drawings are nevertheless present in the text layer and are fixed independently by the working-range tables (Fact 7, Fact 15) and the axis-5 inertia formulas (Facts 5, 14).

1. **IRB 1200 controller line.** PS 1200 p. 7: "The specification covers the manipulator using the IRC5 controller."; its reference table names "3HAC052355-001 Product specification - Robot user documentation, IRC5 with RobotWare 6". p. 13: "The robot is equipped with the IRC5 Compact (IRC5C) or IRC5 (Single cabinet) controller and robot control software, RobotWare."
2. **IRB 1200 variants.** p. 65, "Manipulator variant [435]": "0.7 m 7 kg 435-121" and "0.9 m 5 kg 435-122". p. 12 "Available variants": "The IRB 1200 is available in three variants" and also lists "0.9 m 7 kg IRB 1200", and pp. 39, 40 name an "IRB 1200-7/0.9" (p. 40: "7 kg 6.2 Nm 12.5 Nm IRB 1200-7/0.9"), but no dimension drawing, working range, speed or acceleration is given for it.
3. **IRB 1200-7/0.7 link dimensions** (p. 23, drawing xx1300000366, "Dimensions IRB 1200-7/0.7", read from the rendered image): 399,1 from the floor to axis 2; 350 from axis 2 to axis 3; 42 from axis 3 up to the axis-4 line; 351 from the axis-1 centre line to the wrist centre along the upper arm; 82 from the wrist centre to the flange face; overall 869 high (top of the upper-arm housing) and 530 from the rear of the upper-arm housing to the flange. The 351 dimension starts on the vertical centre line through axes 1, 2 and 3, so **a1 = 0**. Legend: "Minimum turning radius axis 4 R=79 mm", "Minimum turning radius axis 3 R=139 mm", "Minimum turning radius axis 1 R=138 mm". Base: side view 269 deep with its front edge 105 in front of the axis-1 line; front view 210 wide (105 each side). Second pass: the p. 23 text layer holds exactly these numbers ("(A) 351 869 42 105 210 269 399,1 350 82 530 105 210 ...", "xx1300000366", and the three legend lines quoted above). Which number is which was read from the image by the first pass only; for the kinematic ones (399.1, 350, 42, 351, 0, 82) the assignment is independently fixed by Fact 7 and Fact 5. The cosmetic ones (869, 530, 269, 105, 210) are image-only: see Assumptions. The Hygienic drawing (p. 24, xx2100001277) carries "91" and "539" where p. 23 has 82 and 530, i.e. a longer Hygienic flange; another reason the Hygienic option is not modelled.
4. **IRB 1200-5/0.9 link dimensions** (p. 25, drawing xx1400000339, image): 399,1; 448; 42; 451; 82; overall 967 high, 613 rear of housing to flange; "Minimum turning radius axis 3 R=111 mm", axis 4 R=79, axis 1 R=138; same base views. Second pass: the p. 25 text layer holds "967 42 451 105 269 210 82 448399,1 613" and "Minimum turning radius axis 3 R=111 mm"; kinematic assignment fixed by Fact 7 as for Fact 3.
5. **d6 = 82 independently.** p. 39: "J5 = Mass x ((Z + 0.082) 2 + L 2) + max (Jox, Joy) <= 0.45 kgm 2" (Z is measured from the flange; 0.082 m is the axis-5 to flange distance), for all variants.
6. **IRB 1200 working ranges** (p. 56, "Robot motion", image-checked column order): axis 1 "+170 deg to -170 deg" both; axis 2 "+135 deg to -100 deg" (7/0.7), "+130 deg to -100 deg" (5/0.9); axis 3 "+70 deg to -200 deg" both; axis 4 "+270 deg to -270 deg"; axis 5 "+-130 deg (not Hygienic robots) +-128 deg (Hygienic robots)"; axis 6 "Default: +400 deg to -400 deg Maximum revolution: +-242", footnote "The default working range for axis 6 can be extended by changing parameter values in the software."
7. **IRB 1200 working-range tables** (p. 57 for 7/0.7, p. 58 for 5/0.9; columns Position, X, Z, axis 2, axis 3; wrist-centre positions in mm). 7/0.7: Pos0 (0, 0) X 351 Z 791; Pos1 (0, -83) X 0 Z 1102; Pos2 (0, +70) X 160 Z 434; Pos3 (+90, -83) X 703 Z 398; Pos4 (+135, -83) X 497 Z -99; Pos5 (-100, -200) X -133 Z 55; Pos6 (-100, +70) X -62 Z 550; Pos7 (-90, -83) X -703 Z 400; Pos8 (-100, -83) X -693 Z 278; Pos9 (+135, -200) X 358 Z 488. 5/0.9: Pos0 X 451 Z 889; Pos1 (0, -85) X 0 Z 1300; Pos2 (0, +70) X 194 Z 438; Pos3 (+90, -85) X 901 Z 402; Pos4 (+130, -85) X 692 Z -178; Pos5 (-100, -200) X -179 Z -48; Pos6 (-100, +70) X -72 Z 583; Pos7 (-90, -85) X -901 Z 397; Pos8 (-100, -85) X -887 Z 240; Pos9 (+130, -200) X 458 Z 549. Checked by hand this session against the model with Fact 3/4 numbers and the existing axis conventions (Pos0 (351, 791.1), Pos3 (703.5, 398.0), Pos4 (496.7, -99.1), Pos5 (-132.8, 55.4), Pos6 (-61.7, 550.2), Pos8 (-693.0, 278.0), Pos9 (357.8, 487.5) for 7/0.7; 5/0.9 Pos3 (900.9, 401.6), Pos4 (691.7, -178.2)): all within 1.1 mm, except rows whose axis-3 value is the rounded "stretched" angle (7/0.7 -83 vs exact -83.18; 5/0.9 -85 vs exact -84.68), where X differs by up to 2.6 mm (5/0.9 Pos1: model X -2.5). This also confirms for the IRB 1200 that positive axis 2 tips the arm forward (+X) and positive axis 3 tips the forearm down. Second pass recomputed all 20 rows (x = a1 + a2 sin t2 + d4 cos(t2+t3) + a3 sin(t2+t3), z = d1 + a2 cos t2 - d4 sin(t2+t3) + a3 cos(t2+t3)): largest deviation 1.09 mm on 7/0.7 (Pos1) and 2.53 mm on 5/0.9 (Pos1, X -2.5); every other row within 0.6 mm. The tables alone determine the parameters to about 1 mm: Pos0 gives a1 + d4 = 351 and d1 + a2 + a3 = 791; Pos1 (wrist straight above axis 1, X 0) gives a1 = 0; Pos3 gives d1 near 398 and a2 + L2 near 703.
8. **Zero (calibration) position.** p. 57/58 row Pos0, axis 2 = 0 deg and axis 3 = 0 deg, wrist centre at X 351 / Z 791 (7/0.7) and X 451 / Z 889 (5/0.9) = (a1 + d4, d1 + a2 + a3): lower arm vertical, upper arm horizontal, as in the p. 23/25 drawings. The PS describes calibration methods (p. 50-52, "The calibrated robot is positioned at calibration position.") without a numeric pose; the drawing posture is the one used.
9. **IRB 1200 maximum axis speeds** (p. 60, 3-phase power supply, image): 5/0.9 and 7/0.7 identical: axis 1 288, axis 2 240, axis 3 297, axis 4 400, axis 5 405, axis 6 600 deg/s; Hygienic 280/230/290/380/380/600. 1-phase: "When the robot uses a single phase power supply, like with IRC5 Compact controller, the performance regarding max axis speed is reduced": axis 4 376 (5/0.9) / 378 (7/0.7), axis 5 399 / 405, the rest unchanged; "Note that the robot acceleration is not affected by the single phase power supply."
10. **IRB 1200 maximum TCP acceleration** (p. 41, image: "Robot type | E-stop ... | Controlled Motion Max acceleration at nominal load COG [m/s2]"): IRB 1200-7/0.7 E-stop 88, controlled 68; IRB 1200-5/0.9 E-stop 94, controlled 79. "Acceleration levels for emergency stop and controlled motion includes acceleration due to gravitational forces."
11. **Axis directions apply to every ABB 6-axis robot.** PS 4600 p. 39, 1.4.4.2: "Note! The graphic shows an IRB 7600. The positive direction is the same for all 6-axis robots, except the positive direction of axis 3 for IRB 6400R, which is in the opposite direction!" (The IRB 1200 PS has no such figure; Fact 7 confirms axes 2 and 3 for it.)
12. **IRB 4600 variants.** PS 4600 p. 15: "2.05 60 IRB 4600-60/2.05", "2.05 45 IRB 4600-45/2.05", "2.55 40 IRB 4600-40/2.55", "2.50 20 IRB 4600-20/2.50" (reach m, handling capacity kg).
13. **IRB 4600 60/45/40 dimensions** (p. 16, drawing xx0800000430, image, titled "Dimensions IRB 4600-60(45)/2.05 and IRB 4600-40/2.55"): one drawing for the three variants with fixed 495 (floor to axis 2), 175 (axis-1 line to axis 2), 175 (axis 3 to the axis-4 line), 135 (wrist centre to flange face), and variant letters: D = axis 2 to axis 3, F = axis-4-line length to the wrist centre, C = overall height, E = rear of the upper-arm housing to the flange. Table: "IRB 4600-60/2.05 1,727 mm 900 mm 1,276 mm 960 mm", same for -45/2.05, "IRB 4600-40/2.55 1,922 mm 1,095 mm 1,586 mm 1,270 mm" (C, D, E, F). Base 676 deep with its front 275 ahead of the axis-1 line, 255,7 + 255,7 wide; "R 400 Minimum turning radius of axis 1", "R 138 Minimum turning radius of axis 4". Second pass: text layer p. 16 "FEDCVariant" / "960 mm1,276 mm900 mm1,727 mmIRB 4600-60/2.05" / "1,270 mm1,586 mm1,095 mm1,922 mmIRB 4600-40/2.55" (columns reversed, so C 1727, D 900, E 1276, F 960). The letter meanings come from the image; D and F are confirmed by today's verified 40/2.55 model (a2 1095, d4 1270) and for 2.05 by Fact 15. The base numbers (676, 275, 255,7) are image-only (cosmetic).
14. **IRB 4600-20/2.50 dimensions** (p. 17, drawing xx0800000428, image): 495, 1095, 175 (axis 3 to the axis-4 line), 175 (axis-1 line to axis 2), 1230,5 (axis-4 line to the wrist centre), 85 (wrist centre to flange face), 1922 overall, 1496,5 rear of housing to flange; legend "R 98 Minimum turning radius of axis 4" and "For all other dimensions see 40-60 kg variants". Second pass: the p. 17 text layer has only the legend (the numbers are in the image). The two values that matter are confirmed elsewhere in text: d4 = 1230.5 by Fact 15 (A = 2833 needs L2 = 1243, d4 = sqrt(1243^2 - 175^2) = 1230.6); **d6 = 85 by p. 48**, "1.5.3 Maximum load and moment of inertia for full and limited axis 5": "Ja5 = Load x ((Z + 0,085) 2 + L 2) + max (J0x, J0y) <= 2 kgm 2" for "20/2.50", against "Ja5 = Load x ((Z + 0,135) 2 + L 2) ..." for "60/2.05, 45/2.05" and "40/2.55" (which also confirms d6 = 135 for those three). 1922 and 1496,5 (cosmetic) are image-only.
15. **IRB 4600 working-range table** (p. 63): Pos A..F per variant: 60/2.05 and 45/2.05 "2051 1701 593 1028 1260 2371" (F E D C B A); 40/2.55 "2552 2202 680 1393 1735 2872"; 20/2.50 "2513 2163 665 1361 1696 2833". With the identities already used in `model::tests` (A = d1+a2+L2, E = a2+L2-a1, F = a1+a2+L2): 2.05 gives L2 = sqrt(175^2+960^2) = 975.8, A 2370.8, E 1700.8, F 2050.8; 20/2.50 gives L2 = sqrt(175^2+1230.5^2) = 1242.9, A 2832.9, E 2162.9, F 2512.9. All within 0.5 mm (computed this session).
16. **IRB 4600 axis ranges** (p. 62): axis 1 "+ 180 deg to - 180 deg", 2 "+ 150 deg to - 90 deg", 3 "+ 75 deg to - 180 deg", 4 "+ 400 deg to - 400 deg Default", 5 "+ 120 deg to - 125 deg b", 6 "+ 400 deg to - 400 deg Default"; footnote "b. IRB 4600-20/2.50, + 120 deg to -120 deg."
17. **IRB 4600 axis speeds** (p. 65): -60/2.05, -45/2.05, -40/2.55: axes 1-3 175, axes 4-5 250, axis 6 360 deg/s; "500 deg/s 360 deg/s 360 deg/s 175 deg/s 175 deg/s 175 deg/s IRB 4600 - 20/2.50" (axis 6 to axis 1).
18. **IRB 4600 maximum TCP acceleration** (p. 51; same table layout as Fact 10, controlled motion read first in the text layer): controlled / E-stop: -60/2.05 35 / 69, -45/2.05 35 / 69, -40/2.55 49 / 77 (the value the code already uses), -20/2.50 65 / 96 m/s2.
19. **Backups name the robot in the products list.** `crates/backup/src/irc5.rs` l. 240-248 (`robot_type`), test fixture l. 797 and the synthetic sample backup (`imported.rs` `SAMPLE_FILES`): "IRB 4600-40/2.55 Type C". decisions.md already records that a real IRC5 (RobotWare 6.10) backup's products list names its IRB 4600-40/2.55 the same way: the PS designation followed by a revision suffix.

## Assumptions / unverified

- **A14, A16, A17 extend to every new model.** Axis 4/6 sign, the flange frame orientation (tool0) and the cfx front/behind mapping were assumptions for the IRB 4600 and stay so; Fact 11 gives no more for axes 4/6. The new models reuse `offset_spherical_wrist`, so they inherit them. Verify with a RobotStudio virtual controller or the real cell (M6).
- **A25 extends** (axis ramps 0.25 s): neither PS gives axis accelerations.
- **New A41 (take the next free number at integration; other briefs are adding entries too) - how a backup's products list names an IRB 1200 or another IRB 4600 variant.** The backups seen so far show the IRB 4600-40/2.55 designation followed by a revision suffix (Fact 19). That other robots appear as "IRB <family>-<payload>/<reach> ..." is not verified. Matching therefore uses the PS designation as a substring, and a backup whose robot line matches nothing keeps today's behaviour (`RobotMismatch`). Settle with an IRB 1200 backup from a RobotStudio virtual controller.
- **IRB 1200-7/0.9 is not modelled.** It is named (Fact 2) but has no dimensions, ranges, speeds or acceleration in this PS. It is not listed until an ABB source gives them.
- **Hygienic option and IRC5 Compact speeds are not modelled.** The catalog carries the 3-phase standard values (Fact 9). A user with an IRC5 Compact gets slightly fast axis-4/5 times. Decision to log, not a domain assumption; see Questions.
- **The 1 mm rounding of the PS tables** limits the cross-checks to about 1 mm (2.6 mm on rows that use a rounded axis-3 angle). The link dimensions themselves are drawing values to 0.1 mm.
- **Cosmetic drawing numbers are image-read only** (moved here by the second pass): the meaning of 869/967 (overall height), 530/613 (rear of upper-arm housing to flange), 269/105/210 (IRB 1200 base), C/E and 676/275/255,7 (IRB 4600) was read from rendered drawings by the first pass and could not be re-checked without a PDF renderer. They feed only `ShellSpec` (cosmetic shells), never kinematics. To verify: render pp. 23, 25 (PS 1200) and 16, 17 (PS 4600) and read the dimension lines.
- **Home position = all axes 0** is OpenStation's convention (today's `robot.home`, A17's "conventional home configuration"), equal to the drawing and Pos0 posture (Fact 8). Neither PS gives a numeric "home"; the PS only says "The calibrated robot is positioned at calibration position." (PS 1200 p. 50). The description carries `home_deg: [0.0; 6]` with that comment.
- **New-station table layout per family is an OpenStation choice**, not ABB data (Approach, "App").
- **Link shapes are approximations** chosen by OpenStation from the drawings' overall dimensions and turning radii (Facts 3, 4, 13, 14); radii and wall thicknesses are not ABB data. No ABB CAD is bundled. They are cosmetic and must be labelled so; collision against them (M3-b) is approximate.
- **Type A/B/C robot revisions** (the synthetic sample's products line says "Type C") are not distinguished by either PS's kinematic data; not modelled.

## Approach

### Where the data lives

Plain description data goes into **station-model** (new module `crates/station-model/src/robots.rs`), as m3-kinematics.md asks ("consumed from `station-model`") and as the plan decided (D4). `kine` keeps the maths and gains one constructor from a description. The existing dependency direction (kine -> station-model) is kept; station-model gains no dependency. The shell generator also goes into station-model (it only needs `Mesh`), out of the app, and exposes both the merged shells (display, picking) and the unmerged convex pieces (collisions, M3-b3). This crosses crate boundaries (CLAUDE.md rule 6): the user's yes to the critic's merged question Q4 is recorded in decisions.md before M2-d1 is coded.

**Fallback (only if the user declines D4):** the catalog consts go into `kine` (`kine::robots`, same types and functions), and `shells`/`shell_pieces` stay in the app's `robot.rs` with the same signatures, so M3-b3 calls `robot::shell_pieces(desc)` instead of `station_model::robots::shell_pieces(desc)`. Nothing else in this brief changes.

Rejected: a data file (JSON) loaded at run time. The catalog is six verified entries with sources and must not be editable into "verified"; a Rust `const` table keeps the numbers next to their citations and in tests. User-defined robots are out of this package.

### Data structures (station-model)

```rust
//! crates/station-model/src/robots.rs
/// Link lengths of an offset-spherical-wrist arm at the zero pose, mm
/// (meaning as kine::model::OffsetWristParams).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmLinks { pub d1: f64, pub a1: f64, pub a2: f64, pub a3: f64, pub d4: f64, pub d6: f64 }

/// One axis: working range (deg) and maximum speed (deg/s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisData { pub min_deg: f64, pub max_deg: f64, pub max_speed_deg_s: f64 }

/// Where the numbers come from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Source {
    pub document: &'static str,   // "3HAC046982-001"
    pub revision: &'static str,   // "V"
    pub links: &'static str,      // "p. 23 drawing xx1300000366"
    pub ranges: &'static str,     // "p. 56"
    pub speeds: &'static str,     // "p. 60, 3-phase"
    pub accel: &'static str,      // "p. 41, controlled motion"
}

/// Cosmetic envelope for the approximate shells (mm). NOT ABB geometry:
/// overall sizes from the drawing, radii chosen by OpenStation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellSpec {
    pub base_min_x: f64, pub base_max_x: f64, pub base_half_y: f64, pub foot_h: f64,
    pub turret_r: f64, pub shoulder_r: f64, pub lower_arm_r: (f64, f64),
    pub elbow_r: f64, pub housing_top_z: f64, pub housing_rear_x: f64,
    pub forearm_r: (f64, f64), pub wrist_r: f64, pub flange_r: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RobotDescription {
    pub id: &'static str,          // "irb1200-7-0.7"  (lowercase, '-', '.', digits)
    pub name: &'static str,        // "IRB 1200-7/0.7" (the PS designation; also the backup match)
    pub family: &'static str,      // "IRB 1200" | "IRB 4600" (grouping, table layout)
    pub maker: &'static str,       // "ABB"
    pub object_name: &'static str, // "IRB1200" (base object; links "<object_name>_link1..6")
    pub payload_kg: f64,
    pub reach_m: f64,
    pub controller: &'static str,  // "IRC5"
    pub links: ArmLinks,
    pub axes: [AxisData; 6],
    /// Home position (deg). [0; 6] for every entry: OpenStation's convention
    /// (calibration/drawing posture), see Assumptions.
    pub home_deg: [f64; 6],
    pub max_tcp_accel_m_s2: f64,   // controlled motion at nominal load
    pub source: Source,
    pub shell: ShellSpec,
    pub aliases: &'static [&'static str], // "IRB4600-40/2.55" (the string .ostation 1-4 wrote)
}

pub const IRB1200_7_07: RobotDescription = ...;
pub const IRB1200_5_09: RobotDescription = ...;
pub const IRB4600_60_205: RobotDescription = ...;
pub const IRB4600_45_205: RobotDescription = ...;
pub const IRB4600_40_255: RobotDescription = ...;
pub const IRB4600_20_250: RobotDescription = ...;
pub const CATALOG: [RobotDescription; 6] = [IRB1200_7_07, IRB1200_5_09, IRB4600_60_205, IRB4600_45_205, IRB4600_40_255, IRB4600_20_250];
pub const DEFAULT_ID: &str = "irb4600-40-2.55";

pub fn catalog() -> &'static [RobotDescription];
/// By id, name or alias; ASCII case-insensitive, surrounding spaces ignored.
pub fn find(key: &str) -> Option<&'static RobotDescription>;
/// The description a backup's products line names (substring match on
/// `name`; the longest name wins). ASSUMPTION: A41.
pub fn for_product_line(line: &str) -> Option<&'static RobotDescription>;
/// The convex primitives (cuboids and capped cylinders/frustums) of the seven
/// approximate shells (base, links 1-6), unmerged, at the zero pose, robot base
/// frame. Every piece is convex; collisions (M3-b3, GJK) use these (D4, C7).
pub fn shell_pieces(d: &RobotDescription) -> [Vec<Mesh>; 7];
/// Seven approximate shells: each link's `shell_pieces` merged into one mesh
/// with `append_transformed` (identity). Display and picking use these.
pub fn shells(d: &RobotDescription) -> [Mesh; 7];
```

### The catalog values (each cited in a doc comment on the const)

| id | name | d1 | a1 | a2 | a3 | d4 | d6 | ranges 1..6 (deg) | speeds 1..6 (deg/s) | accel m/s2 |
|---|---|---|---|---|---|---|---|---|---|---|
| irb1200-7-0.7 | IRB 1200-7/0.7 | 399.1 | 0 | 350 | 42 | 351 | 82 | +-170; -100..135; -200..70; +-270; +-130; +-400 | 288 240 297 400 405 600 | 68 |
| irb1200-5-0.9 | IRB 1200-5/0.9 | 399.1 | 0 | 448 | 42 | 451 | 82 | +-170; -100..130; -200..70; +-270; +-130; +-400 | 288 240 297 400 405 600 | 79 |
| irb4600-60-2.05 | IRB 4600-60/2.05 | 495 | 175 | 900 | 175 | 960 | 135 | +-180; -90..150; -180..75; +-400; -125..120; +-400 | 175 175 175 250 250 360 | 35 |
| irb4600-45-2.05 | IRB 4600-45/2.05 | same as 60/2.05 | | | | | | same | same | 35 |
| irb4600-40-2.55 | IRB 4600-40/2.55 | 495 | 175 | 1095 | 175 | 1270 | 135 | as 60/2.05 | 175 175 175 250 250 360 | 49 |
| irb4600-20-2.50 | IRB 4600-20/2.50 | 495 | 175 | 1095 | 175 | 1230.5 | 85 | as 60/2.05 but axis 5 +-120 | 175 175 175 360 360 500 | 65 |

Payload/reach: 7/0.7, 5/0.9, 60/2.05, 45/2.05, 40/2.55, 20/2.50. Sources: Facts 3-10 (IRB 1200), 13-18 (IRB 4600). The IRB 4600-40/2.55 numbers are exactly today's; `RobotModel::from_description(&IRB4600_40_255)` must reproduce `irb4600_40_255()` bit for bit (49.0 * 1000.0 = 49 000.0, `f64::to_radians` as now).

Shell envelopes (OpenStation's approximations; overall numbers from the drawings): IRB 4600 all: base x -401..275, half-y 255.7 (Fact 13), foot 120, turret r 185, shoulder r 140, lower arm r (115, 90), elbow r 110, forearm r (84, 66), wrist r 80, flange r 62.5 (today's `link_shells` radii); housing top z = C (1727 for 2.05, 1922 for 2.55 and 2.50), housing rear x = a1 + d4 + d6 - E = -6 (all variants). IRB 1200: base x -164..105, half-y 105 (Fact 3), foot 60, turret r 95, shoulder r 75, lower arm r (55, 45), elbow r 70, forearm r (45, 35), wrist r 40, flange r 25; housing top 869 / 967, housing rear x -97 (7/0.7: 351 + 82 - 530) / -80 (5/0.9: 451 + 82 - 613).

### Shell generator (station-model)

`shell_pieces(d)` places convex primitives from `links` and `shell` only (no model-specific literals), at the zero pose, so `fk::link_transforms` poses them as today. Each bullet item below is one piece (one `Mesh::cuboid` or one `Mesh::capped_cylinder`, never a merge), so each piece is convex by construction:
- base: foot cuboid (base_min_x, -half_y, 0)..(base_max_x, half_y, foot_h) + frustum along Z from foot_h - 10 to `d1 - shoulder_r`, radius turret_r*1.3 to turret_r.
- link 1: turret cylinder about Z from `d1 - shoulder_r` to `d1 + 0.4*shoulder_r`, radius turret_r; shoulder housing along Y at (a1, 0, d1), radius shoulder_r, half-length 1.35*shoulder_r; a carrier cuboid bridging them. With a1 = 0 (IRB 1200) the housing sits on the turret axis; that is correct.
- link 2: hub at axis 2 (r 0.75*shoulder_r), frustum from (a1, 0, d1) to (a1, 0, d1 + a2) with `lower_arm_r`, hub at axis 3 (r elbow_r*0.85).
- link 3: elbow housing along Y at axis 3 (elbow_r); a block from x = housing_rear_x to a1 + 0.25*d4, z from axis-3 height to housing_top_z, half-width elbow_r; the first piece of the forearm tube along X at the axis-4 line.
- link 4: frustum along X from a1 + 0.25*d4 to wrist_x - 1.2*wrist_r (`forearm_r`), two yoke plates at y = +-(wrist_r*0.9 .. wrist_r*1.3) from wrist_x - 1.8*wrist_r to wrist_x + 0.1*wrist_r.
- link 5: drum along Y at the wrist centre (wrist_r, half-length 0.7*wrist_r), stub along X to wrist_x + d6 - 0.2*d6 (radius 0.72*wrist_r).
- link 6: hub then flange disc whose face lies exactly at x = a1 + d4 + d6 (radius flange_r).
- 28 segments per cylinder as today (`Mesh::capped_cylinder(p0, p1, r0, r1, 28)`).
- `shells(d)` merges each link's pieces with `append_transformed` (identity transform), in piece order; a failed append returns the partial mesh (never panics). There is no second copy of the placement code: `shells` only merges `shell_pieces`.
- The meshes are plain `Mesh` values. When M2-b2's lazily built, `Mesh`-cached BVH lands (D5), the robot links get it like every other mesh; this brief adds no cache of its own.

The app keeps `RobotInstance` and its colours; it calls `station_model::robots::shells(desc)` for the 3D objects. It does not store the pieces: M3-b3 calls `station_model::robots::shell_pieces(robot.description)` when it builds its collision scene. The robot's Properties card and the New station dialog show one line (i18n): "Shape: an approximation drawn from the product specification's dimensions, not ABB CAD." The engine row of `robot.models` carries `shape=approximate`.

### kine

```rust
impl RobotModel {
    /// A model from a catalog description (station_model::robots).
    #[must_use]
    pub fn from_description(d: &RobotDescription) -> Self;
    /// IRB 4600-40/2.55; kept for the ~50 existing call sites.
    #[must_use]
    pub fn irb4600_40_255() -> Self { Self::from_description(&robots::IRB4600_40_255) }
}
```

IK fix (needed by the IRB 1200, a no-op for the IRB 4600): in `solve_flange_seeded`, in the filter loop (l. 251), replace the single `within_limits` test by a whole-turn expansion of axes 1, 2, 3 and 5 **only for an axis whose limit leaves [-pi, pi]**:

```rust
/// Axes 1, 2, 3, 5 whose working range goes beyond +-180 deg get their
/// raw value shifted by whole turns into the range. Axes whose range lies
/// within [-pi, pi] (with the 1e-9 tolerance) are left exactly as today.
fn turn_variants(v: f64, lim: &JointLimit) -> [Option<f64>; 2] { ... }
```

For joint i in {0, 1, 2, 4}: if `lim.min >= -PI - 1e-9 && lim.max <= PI + 1e-9`, the only candidate is `v` (today's behaviour); otherwise the candidates are those of `{v, v - TAU, v + TAU}` that satisfy `lim.contains` (at most two for ranges up to 540 deg). Emit the cartesian product, then today's dedup and `conf_data`. Why the guard matters: `theta1 = w.y.atan2(w.x)` (l. 173) is NOT wrapped and returns exactly +pi for a wrist centre on the negative X axis (y = 0, x < 0); an unguarded expansion would add -pi as a second, physically identical IRB 4600 solution (its axis-1 limit is exactly +-180, and the dedup compares raw values with 1e-7), changing solution counts and `nearest_to_seed` ties for the IRB 4600. With the guard, only IRB 1200 axis 3 (min -200 deg) is expanded in the catalog. Axes 4 and 6 keep today's handling. `conf_data` is unaffected (cf1 uses axis 1, which stays within +-180 in the catalog; the elbow test `sin(theta3 + chi)` is 2pi-periodic).

### App

- `RobotInstance` gains `pub description: &'static RobotDescription`. `spawn_irb4600` becomes `spawn_robot(station, desc, base_pose)`; keep `spawn_irb4600(station, pose)` as a one-line wrapper for the existing tests. Object names from `desc.object_name` (the IRB 4600 variants keep `"IRB4600"`, so every hook test and E2E is unchanged).
- `modeling::RobotChoice` is replaced by `NewStation.robot: &'static RobotDescription` (default `&IRB4600_40_255`); the dialog lists `robots::catalog()` with "ABB " + name, payload kg, reach m. The hint text stays true.
- New station table per family (OpenStation layout, not ABB data; replaces the single `TABLE_AT`): `fn table_layout(desc: &RobotDescription) -> TableLayout { centre_top: DVec3 /* relative to the base */, size_xy: (f64, f64) }`. Family "IRB 4600": exactly today's (1600, 0, 720), 800 x 600, so every existing test and E2E is unchanged. Family "IRB 1200": centre (400, 0, 250), 300 x 400 (x spans 250..550, clear of the base front at 105; top below the 399.1 shoulder). The mesh becomes `Mesh::cuboid((-sx/2, -sy/2, -top_z), (sx/2, sy/2, 0))` placed at `spec.base + centre_top`. Hand check for the IRB 1200-7/0.7 with the default tool pointing down: table centre needs the wrist centre at radial 400, z 632 (250 + 300 + 82), 463 mm from the shoulder (reach band 3.5..703.5); the far corners (550, +-200) are 630 mm away. The unit test below proves it with IK; keep the numbers if it passes, otherwise move the table closer and record the final numbers in decisions.md.
- `robot.home` and `AppState::robot_home` set `description.home_deg` (all zero in the catalog, so behaviour is unchanged); keep the engine message as it is.
- `.ostation`: write `robot.model = desc.id`, except the IRB 4600-40/2.55, which keeps writing `"IRB4600-40/2.55"` (byte-identical old files). A station whose robot is not the IRB 4600-40/2.55 is written with a new format version, so an older build refuses it instead of showing the wrong robot (the "lowest version that holds the content" rule in `archive.rs` l. 27-43). **Version number (D19, C9):** allocated at integration. The integrator re-reads `VERSION` in `archive.rs` and takes the highest plus one; with today's `VERSION = 4.0` and M2-d3 the first format change to land (wave 2), that is **5.0** (M3-b4, M4-d1 and M5-a2 then take 6, 7, 8 in the same way). In code: `const V4: f64 = 4.0; const V_ROBOT_MODEL: f64 = 5.0; pub const VERSION: f64 = V_ROBOT_MODEL;`, loader accepts `[1.0, 2.0, 3.0, V4, V_ROBOT_MODEL]`. Tests compare against `V_ROBOT_MODEL` and `V4`, never a typed `5.0`, so a renumbering at integration touches one line. **Fix l. 359 here (D19 names this package):** it returns `VERSION` for version-4 content; make it `V4` and compute `let version = if robot_is_not_irb4600_40_255 { V_ROBOT_MODEL } else if v4_content { V4 } else { 3.0 };`, so stations with calls stay version 4 byte for byte. Extend the module doc (l. 27-43) with a paragraph for the robot-model version. Later format changes add their own condition above this one (highest version first).
- Linked backup in a station file (`archive.rs` l. 874-906): after the cell is restored, if `cell.robot_desc.id != robot.description.id`, push a load note "The station's robot is <a>; the linked backup's robot is <b>. The station's robot is kept." Keep the station's robot (it is what the user saved); the backup's simulation uses the cell's model as it does today. Loading: `robots::find(model)`; a missing `model` means IRB 4600-40/2.55 (files before this change always wrote it, but be lenient); an unknown model is a schema error: "robot model '<x>' is not one this build carries (Help: the robot models)". After spawning, `set_joints` clamps as today.
- Backups: drop `MODELED_ROBOT`; `ImportedCell` gains `robot_desc: &'static RobotDescription`; `robot_modeled` = `robot_type.and_then(robots::for_product_line).is_some()`; no robot line -> IRB 4600-40/2.55 with today's note and `robot_modeled = true` (as today); a robot line that matches nothing -> `robot_desc = &IRB4600_40_255` (today's 3D robot), `robot_modeled = false` (today's `RobotMismatch` behaviour); build `RobotModel::from_description(robot_desc)`. `CellError::RobotMismatch` text lists the carried names. `state.rs` l. 239 and `ui/tasks.rs` l. 171 spawn `cell.robot_desc`. Controller tab shows `cell.robot_desc.name`; the program package index (`workflow.rs` l. 627) writes the station robot's name; `ui/optimizer.rs` l. 471 takes the model of the station's robot or the cell's.
- Same window rule: station, `.ostation` and backup all go through `spawn_robot`, so all three show the same robot shapes and Properties line.
- The New station dialog keeps calling `AppState::new_station` directly (pre-existing: it also sets base and tool, which the engine does not take). Both the dialog and `station.new` resolve the robot only through `robots::find` / the `&'static RobotDescription`, and the dialog's list comes from a pure function `modeling::robot_choices() -> &'static [RobotDescription]` (= `robots::catalog()`) that a unit test checks. Routing the whole dialog through the engine (`station.new base= tool=...`) is a separate package; do not widen this one.
- The IRB 4600-40/2.55 shells change from today's hand-placed `link_shells` to generated ones. That is intended (one generator), but run the full app suite: picking, hover and right-click tests that click on the robot in 3D, and `--demo-menu` screenshots, can move. `robot.rs::link_shells` is removed here; M3-b3 (docs/plan/m3-collision.md) lands after M2-d2/M2-d3 (C7, F12: M2-d3 -> M3-b3 -> M5-a5), uses `station_model::robots::shell_pieces` and does not migrate `link_shells`. Any collision number derived from today's hand-placed shell vertices must be recomputed from `shell_pieces` (M3-b3's oracles are computed from the pieces, not typed in).

### Engine commands (crates/openstation-app/src/api/commands.rs)

- `station.new`: add `opt("robot", Kind::Text, "the robot: an id or name from robot.models")` (Text, resolved with `robots::find`, so `robot="IRB 1200-7/0.7"` and `robot=irb1200-7-0.7` both work; an unknown value fails with the list of ids). Default `irb4600-40-2.55`. Message: "new station <name> with an ABB <robot name>". This package adds only `robot=`: `station.new robotware=` and `station.robotware` belong to M2-a4 (D28; docs/plan/m2-display-snap.md section 5), which lands after M2-d3 and appends its parameter to the same spec. `station.new` stays in `agent::always_asks` (it replaces the station).
- `robot.models` (edits: false, no params): one row per catalog entry: `id`, `name`, `payload kg`, `reach m`, `controller`, `source` ("3HAC046982-001 rev V"), `shape approximate`, and `current` on the station's or cell's robot. It becomes an MCP tool automatically (agent tool layer). This package owns the name (D28); M8-ev2 reuses it.
- Command kinds (D15): when `api::Spec` gains its explicit `kind`, `robot.models` is `Read` and `station.new` is `File`; until then `edits: false` and the `always_asks` entry express the same.
- No `robot.replace` here (see Questions, item 4).

## Work packages

Order and lanes (critic's waves, D2/F2/F3/F12): M2-d1 -> M2-d2 run in wave 1 in a small-crate lane (they build only station-model, kine and, for the check, virtual-controller); M2-d3 runs in wave 2 in the spine app lane and is the first `.ostation` format change. M2-d1 edits `kine/src/ik.rs` and `model.rs`; it is integrated before any M3-c package that touches those files (F2: M2-d1 first, then the M3-c chain). M2-d3 is integrated before M3-b3 (C7, F12) and before M4-d3 and M5-c2 (they need the IRB 1200). M3-a's IK proptest over every model builds on M2-d1's catalog.

CI (N1, N3): `.github/workflows/ci.yml` runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build` and `cargo test --workspace --locked` on ubuntu-latest, windows-latest and macos-latest for every push. Every automated test named below is headless (unit, proptest, `AppAutomation` E2E) and so runs on all three systems; a package's box is ticked for Linux and macOS only with a green CI run quoted in progress.md. Before pushing, the coder may run cross-target clippy on the small crates (D9: `cargo clippy -p station-model -p kine --target x86_64-unknown-linux-gnu` and `--target aarch64-apple-darwin`). The one manual check (the New station window screenshot) is done on the development PC (Windows) and is not a CI check.

### M2-d1 - catalog in station-model, `kine::RobotModel::from_description`, IK beyond +-180 (S, small crates only, does not build the app)

Depends on: nothing in the plan (D4 placement; the user's yes to Q4 recorded first, see "Where the data lives").
Files: add `crates/station-model/src/robots.rs` (data, `find`, `for_product_line`; no shells yet), `crates/station-model/src/lib.rs` (`pub mod robots;`); change `crates/kine/src/model.rs` (`from_description`, `irb4600_40_255` delegates), `crates/kine/src/ik.rs` (whole-turn expansion), `crates/kine/src/lib.rs` doc.
Steps: write the six consts with doc comments citing document, revision and page for every number; implement `find` and `for_product_line`; `from_description`; IK expansion.
Tests (unit, names as given):
- station-model `robots::tests::ids_are_unique_and_engine_safe` (lowercase letters, digits, '-', '.'; no id, name or alias is a substring of another entry's name, so `for_product_line` cannot pick the wrong one).
- `robots::tests::home_is_within_limits` (every `home_deg` inside its axis range).
- `robots::tests::find_accepts_id_name_alias_any_case` (incl. "IRB4600-40/2.55", " irb1200-7-0.7 ").
- `robots::tests::product_line_matches_longest_name` ("IRB 4600-40/2.55 Type C" -> 40/2.55; "IRB 4600-20/2.50 Type B" -> 20/2.50; "IRB 6700-200/2.60" -> None).
- `robots::tests::ranges_contain_zero_and_are_ordered`.
- kine `model::tests::from_description_reproduces_irb4600_40_255_bit_for_bit` (compare every field with literals copied from today's constructor).
- `model::tests::irb4600_variants_match_working_range_table` (A, E, F of Fact 15 within 0.5 mm for 60/2.05, 45/2.05, 40/2.55, 20/2.50).
- `fk::tests::irb1200_working_range_tables` (all 20 rows of Fact 7, wrist centre via `fk::wrist_center` with the table's angles: |dX|, |dZ| < 3.0 mm), and `fk::tests::irb1200_zero_and_stretched_reach` (zero pose wrist (351, 0, 791.1) and (451, 0, 889.1) within 1e-9; stretched forward reach a2 + L2 = 703.5 / 900.95 against the table's 703 / 901 within 1.0 mm; flange at zero (433, 0, 791.1) / (533, 0, 889.1)).
- `ik::tests::irb1200_axis3_below_minus_180_is_solved` (FK of [0, -90 deg, -195 deg, 0, 30 deg, 0] for 7/0.7 - axis 2 kept off its -100 deg bound; `solve_flange` returns a solution whose joints equal these within 1e-7 rad; the same pose through `solve_with_conf` with its own `conf_data` is `ConfMatch::Exact`; and `nearest_to_seed` seeded with the generating joints returns them within 1e-6). This test fails on today's code (the -195 deg candidate is wrapped to +165 deg and dropped by the +70 deg limit), so it proves the fix.
- `ik::tests::irb4600_solutions_unchanged_on_the_axis1_seam` (IRB 4600-40/2.55, a flange pose whose wrist centre lies on the negative X axis, y = 0: no two solutions are equal modulo whole turns on every axis, i.e. no physically duplicate solution; fails if the expansion guard is removed).
- `ik::tests::ik_round_trip_every_catalog_model` (the existing proptest `ik_fk_roundtrip`, l. 602-633, generalised: a model index strategy over `robots::catalog()` plus joint strategies from each model's limits shrunk by 0.1 deg; keep the existing IRB 4600 test as it is). M3-a later widens it.
Verify: `cargo test -p station-model -p kine -p virtual-controller` (virtual-controller only to prove the delegate keeps its tests green), `cargo clippy -p station-model -p kine --all-targets -- -D warnings`, `cargo fmt --check`. The app is not rebuilt locally (`irb4600_40_255()` keeps its signature); CI's workspace build covers it.
Docs: decisions.md "Reference log - IRB 1200 product specification 3HAC046982-001 rev V - <date>" (Facts 1-10 with pages; how pages were read: text layer plus rendered images via Windows.Data.Pdf; the right-to-left column order of the text layer; that the PDF is not committed) and "Reference log - IRB 4600 variants" (Facts 12-18); A14/A16/A17/A25 lines extended to "all catalog models"; A41 (next free number); the decisions "IRB 1200-7/0.9 not listed", "3-phase speeds, Hygienic not modelled"; references.md robot-data bullet: IRB 1200 PS on file (3HAC046982-001 rev V), cite as `PS IRB 1200 p. N`; architecture.md crate map: station-model "... robot descriptions (catalog) and their approximate link shells" (D4).

### M2-d2 - approximate shells and their convex pieces from the description (S, small crates only, does not build the app)

Depends on M2-d1. Files: `crates/station-model/src/robots.rs` (`ShellSpec` values filled, `shell_pieces`, `shells` as the merge of the pieces).
Tests:
- `robots::tests::shells_are_finite_and_bounded` for every model: all vertices finite; union bounds at zero pose: min z >= 0, max x == a1 + d4 + d6 (flange face, within 1e-3, f32), max z <= housing_top_z + 1, min x >= min(base_min_x, housing_rear_x) - 1.
- `robots::tests::each_link_shell_holds_its_joints` (link 2 bounds contain the axis-2 and axis-3 anchors; link 3 contains axis 3 and the axis-4 line point (a1 + 0.25*d4, 0, d1+a2+a3); link 5 contains the wrist centre; link 6 bounds' x range ends at the flange face).
- `robots::tests::shell_triangle_budget` (sum of `triangle_count` < 12 000 per robot; perf budget in quality.md is per station, keep robots small).
- `robots::tests::shell_pieces_are_convex` for every model and every piece: for each triangle's plane, all of the piece's vertices lie on one side within 1e-3 mm (winding-independent), and every piece has at least 4 vertices and a non-zero volume of bounds. This is the property M3-b3's GJK relies on.
- `robots::tests::shells_merge_the_pieces` for every model and link: the shell's vertex positions and triangle count equal the concatenation of that link's pieces (same order), and its bounds equal the union of the pieces' bounds. (Replaces m3-collision's former `link_pieces_merge_to_the_old_shells`.)
Verify: `cargo test -p station-model`, clippy -D and fmt on station-model.
Docs: none beyond the module doc ("approximations, not ABB CAD; radii chosen by OpenStation; `shell_pieces` are convex, `shells` merges them").

### M2-d3 - the app: every robot in New station, files, backups, engine, E2E (M, builds the app)

Depends on M2-d1, M2-d2. No dependency on M2-a4 (it lands later and appends `robotware=`). Files: `crates/openstation-app/src/robot.rs` (`description` field, `spawn_robot`, wrapper, remove `link_shells`), `modeling.rs` (replace `RobotChoice`, `table_layout`, `robot_choices`, `robot_home` from `home_deg`), `ui/work.rs` (dialog list + approximate-shape line), `archive.rs` (model id, robot-model version and the l. 359 fix, unknown model error), `imported.rs` (`robot_desc`, matching, model build), `state.rs` l. 239, `ui/tasks.rs` l. 171, `ui/controller.rs` l. 263, `workflow.rs` l. 627, `ui/optimizer.rs` l. 471, the robot's Properties card (find it with Grep `ObjectKind::Robot` under `src/ui/`), `api/commands.rs` (`station.new robot=`, `robot.models`), `i18n.rs` (new strings: `RobotShapeApprox`, `RobotModelsTitle`, `UnknownRobotModel`; no "->", "▸", curly quotes, "²"), `e2e/scenarios/SC-M2-21-robot-catalog.md`, `crates/openstation-app/tests/e2e_scenarios.rs`, `tests/api_engine.rs`. Shared files (F3, F7, F8, F20): `archive.rs`, `state.rs`, `ui/controller.rs`, `ui/tasks.rs`, `ui/work.rs` are spine-lane serial files, so no other package touching them is integrated in the same wave; `api/commands.rs`, `i18n.rs`, `tests/e2e_scenarios.rs`, `tests/api_engine.rs` are append-only registries (rerun the glyph test after merging). This package does not touch `hook.rs` or `ui.rs`. Scenario id **SC-M2-21** is this brief's (D30; m2-display-snap holds SC-M2-13..19, m2-perf SC-M2-20, m2-step SC-M2-22 and SC-M2-23).
Unit/integration tests:
- `robot::tests::spawn_every_catalog_model` (7 objects, names `<object_name>`, `<object_name>_link1..6`, flange at zero equals the model's `flange_zero`, joints clamp to each model's ranges).
- `archive::tests::irb1200_station_round_trips_at_the_robot_model_version` (written `version == V_ROBOT_MODEL`); `archive::tests::irb4600_40_255_station_still_writes_old_model_string` (a station without calls is written as version 3 and one with a path call as `V4`, both with `"model": "IRB4600-40/2.55"`; fails if l. 359 still returns `VERSION`); `archive::tests::irb4600_variant_station_uses_the_robot_model_version` (IRB 4600-20/2.50, model `irb4600-20-2.50`, `version == V_ROBOT_MODEL`); `archive::tests::loader_accepts_every_listed_version` (1, 2, 3, `V4`, `V_ROBOT_MODEL` load; `V_ROBOT_MODEL + 1` is refused with the newer-version message); `archive::tests::unknown_robot_model_is_refused`; `archive::tests::missing_model_means_irb4600_40_255`.
- `modeling::tests::new_station_table_is_reachable_for_every_model` (for each catalog entry: `new_station` with `table: true` and the default tool; the table's top centre as a target with tool Z pointing down (target rotation `DQuat::from_rotation_x(PI)`) is reached by `move_to_flange_world(&flange_for_target(..))`; and for the IRB 1200 entries the four top corners as well). `modeling::tests::irb4600_table_is_unchanged` (centre (1600, 0, 720), 800 x 600).
- `modeling::tests::robot_choices_are_the_catalog`.
- `imported::tests::backup_robot_line_selects_the_model`: write the sample with `write_sample_backup(dir)` (`imported.rs` l. 4221) into a temp dir, then rewrite three things in the files: the products line to "IRB 1200-7/0.7", `wTable` to `[[150,-200,100],[1,0,0,0]]` and `pHome` to `[[350,0,500],[0,0,1,0],...]` (today's values, `imported.rs` l. 4261 and l. 4292, are out of an IRB 1200's reach). Hand check with the 300 mm torch pointing down: the targets then lie 270..660 mm from axis 1 with the wrist centre 83..563 mm above the shoulder, inside the 703.5 mm reach; the test first asserts every programmed target has an `ik::solve_flange` solution, then that `cell.robot_modeled`, `cell.robot().name == "IRB 1200-7/0.7"`, and a simulation of `main` finishes without `RobotMismatch` and with no unreachable move. If a target is unreachable, move `wTable` closer and keep the reach assertion. `imported::tests::unknown_robot_line_still_refuses_simulation` ("IRB 6700-200/2.60 Type B": `robot_modeled == false`, the 3D robot is the IRB 4600-40/2.55, simulate returns `RobotMismatch`).
- `archive::tests::linked_backup_with_another_robot_adds_a_note`.
- `api_engine.rs`: `robot_models_lists_the_catalog` and `station_new_takes_a_robot` (bad id -> error naming the ids; one-thing command, no list semantics needed).
E2E **SC-M2-21 - "A station with an IRB 1200 from the robot catalog"** (test `sc_m2_21_a_station_with_an_irb_1200_from_the_catalog`):
- GIVEN a fresh app (`AppAutomation`, no user settings touched).
- WHEN the engine runs `robot.models`, THEN six rows come back, the IRB 1200-7/0.7 row names "3HAC046982-001 rev V" and "approximate".
- WHEN `station.new name=PickCell robot=irb1200-7-0.7 table=true` runs, THEN the entities include `IRB1200` and `IRB1200_link1..6` and `Table`, the robot base is at the world origin (default base), and the flange (via `app.state.robot`) is at (433, 0, 791.1) within 1e-9; `robot.models` now marks the IRB 1200-7/0.7 row `current`.
- WHEN `robot.joints deg=0,90,-83,0,30,0` runs, THEN the wrist centre (flange minus 82 mm along flange Z) is at X 703 +- 1.5, Z 398 +- 1.5 (PS IRB 1200 p. 57, Pos3).
- WHEN `robot.joints deg=0,140,0,300,0,0` runs, THEN the probed joints are clamped to axis 2 = 135 deg and axis 4 = 270 deg.
- WHEN the station is saved to a scratch folder and reopened, THEN the file's `version` is the robot-model version (`archive::V_ROBOT_MODEL`; 5 when this package is the first format change to land, D19), `robot.model` is `irb1200-7-0.7`, and the reopened robot has the same joints and name.
- WHEN a copy of the file with `robot.model` set to `irb9999` is opened, THEN the open fails with the unknown-model message and the previous station stays.
- Window check (manual, screenshot in the session on the development PC, via `--demo-work new`): File > New station lists six robots with the approximate-shape line; the IRB 1200 draws at its size beside its table. Record it in progress.md as screenshot-verified, not as an automated test (the dialog list itself is covered by `robot_choices_are_the_catalog`). If M2-a5's headless window harness (`ui::testkit::Headless`, S12) has landed by then, add a headless test that the dialog shows six rows and the approximate-shape line; otherwise the screenshot stands.
Engine commands: `station.new [name] [table] [robot]` (M2-a4 later appends `robotware`), `robot.models`.
Verify: `cargo test -p openstation-app` (in a separate verification target folder), clippy -D and fmt on the workspace, then `openstation.cmd smoke` and `openstation.cmd doctor`.
Docs: decisions.md entries "New-station table layout per robot family (OpenStation choice)" with the final numbers, "Home position = all axes 0 (OpenStation convention)", and ".ostation version <V_ROBOT_MODEL>: robot model other than the IRB 4600-40/2.55 (number allocated at integration, D19), plus the fix of the version-4 line"; roadmap (M2 scope line: IRB 1200 and IRB 4600 families done, shells approximate; M3 scope "robot descriptions as data" done), progress.md, CHANGELOG, USER_GUIDE (New station: the six robots, where their numbers come from, "shapes are approximations"), m2-3d-station.md and m3-kinematics.md status lines, CLAUDE.md status line (the integration step).

## Risks and what stays [UNVERIFIED]

- Axis 4/6 sign (A14), tool0 orientation (A16), cfx mapping (A17) for all models; axis ramps (A25). Only a controller settles them (M6).
- A41: backup product-line naming for anything but the IRB 4600-40/2.55.
- The PS tables are rounded to 1 mm; the model matches them within 1.1 mm except where the table rounds the axis-3 angle (up to 2.6 mm). If a later ABB source disagrees, the drawing values win only after a new log entry.
- Shells are approximations; any collision result against robot links (M3-b) inherits that and must say so.
- The IK change touches every caller of `solve_flange_seeded`. The IRB 4600 never produced shifted candidates (its axis ranges for 1-3 and 5 lie in [-180, 180]), so its results must stay identical; the bit-for-bit and existing tests guard that.
- Signed ABB library links expire; the brief names document ids and revisions so a reviewer can find the PDFs again through ABB Library search. The PDFs are not committed (both say "This manual and parts thereof must not be reproduced or copied without ABB's written permission.").
- Linux and macOS: every automated test here runs in CI on all three systems (see Work packages); until a green CI run for the package is quoted in progress.md, the Linux/macOS result is [UNVERIFIED]. The New station screenshot is Windows-only.
- The cosmetic drawing numbers (overall heights, housing rear, base footprints) were read from images by the first pass only; a wrong one makes a shell look wrong, never a motion wrong.
- File conflicts with other briefs, settled by the plan: `.ostation` version allocated at integration (D19; M3-b4, M4-d1, M5-a2 follow), `station.new robotware=` owned by M2-a4 (D28), `robot.rs` shells and `shell_pieces` used by M3-b3 (C7), SC-M2-21 (D30). Still check `archive.rs` `VERSION` and `e2e/scenarios/` at integration time.
- IRB 1200 programs on a real IRC5 Compact run axes 4/5 slightly slower than the catalog's 3-phase speeds (Fact 9); simulated cycle times can be a little short [UNVERIFIED against a controller].

## Reconciliation notes

- D4: catalog and shell generator in station-model is now the design, with `shells` and `shell_pieces`; the placement question became a recorded confirmation (critic Q4) with a one-paragraph fallback.
- C7 (and F12): added `shell_pieces(desc) -> [Vec<Mesh>; 7]` (convex primitives), `shells` merges them; new tests `shell_pieces_are_convex`, `shells_merge_the_pieces`; M3-b3 uses the pieces and lands after M2-d3; `link_shells` migration removed from M3-b3's path.
- D5: no robot-specific mesh cache; robot link meshes get M2-b2's `Mesh`-cached BVH like any mesh.
- D19 and C9 (and F3): version allocated at integration (`V_ROBOT_MODEL`, 5 if first), l. 359 fix kept in M2-d3, tests renamed to not hard-code 5, new test `loader_accepts_every_listed_version`.
- D28 (and C17): `station.new robotware=` and `station.robotware` removed from this brief (M2-a4 owns them); `robot.models` stays owned here; M2-d3 no longer depends on M2-a4.
- D15 (and C23, S17): kinds stated (`robot.models` Read, `station.new` File).
- D30 (and C14): SC-M2-21 confirmed; the note about northstar.md's stale reference left to that brief.
- N1, N3: CI placement of every check (three systems), "[UNVERIFIED] until a remote" wording replaced; cross-target clippy per D9.
- N1 (public repository): removed the private backup's MOC.cfg robot type quote and the owner's robot revision; Fact 19 now cites the synthetic sample and the anonymous public fact.
- F2, F7, F8, F20, waves W1/W2: order and shared-file rules added under Work packages; packages state whether they build the app.
- S12: optional headless dialog test once M2-a5's harness exists.
- D6, D11, D18 and the M8, M4, M6 items: no effect on this brief (no network, no shared primitive, no golden files).

## Questions for the user

These are merged into the critic's questions Q4 and Q23 (docs/completion-plan.md); none blocks M2-d1 except the recorded yes to Q4.

1. **The IRB 1200 specification was fetched by an agent from ABB's public library, not supplied by you.** It is the official PDF (3HAC046982-001 rev V, 2026). May it be logged as "on file" like the manuals you linked? Recommendation: yes; the reference log records the URL and revision.
2. **IRB 1200 speeds: 3-phase IRC5 (single cabinet) values, or IRC5 Compact (1-phase, axes 4/5 a few deg/s slower)?** North-star 1 does not say which cabinet. Recommendation: 3-phase now; an IRC5 Compact choice later if you use one.
3. **IRB 1200-7/0.9** is named in the specification but has no dimensions or ranges there. Recommendation: leave it out until an ABB source gives its data.
4. **Should a station's robot be replaceable later** (keep parts, paths and targets; swap the robot, one undo step), as RobotStudio users expect? Recommendation: not in this package; a separate small package after M2-d3 if you want it.
