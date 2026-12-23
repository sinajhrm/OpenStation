//! The robot catalog: descriptions of the robot models this build carries.
//!
//! A [`RobotDescription`] is plain data: link lengths, axis working ranges,
//! axis speeds, the home position and where each number comes from. `kine`
//! builds its kinematic model from a description; the station, the file
//! format and the engine name a robot by its [`RobotDescription::id`].
//!
//! The catalog is a `const` table, not a file read at run time: an entry is
//! listed only when its numbers were read from the maker's product
//! specification, and every number sits next to its citation.
//!
//! Sources (reference logs in `docs/decisions.md`; the PDFs are not part of
//! the repository):
//!
//! - **PS IRB 1200**: *Product specification - IRB 1200*, 3HAC046982-001
//!   revision V.
//! - **PS IRB 4600**: *Product specification - IRB 4600*, 3HAC032885-001
//!   revision AK.
//!
//! What is not from those documents is marked `ASSUMPTION` below: the home
//! position, the cosmetic [`ShellSpec`] envelopes, the link shapes drawn
//! from them and the way a backup's product line names a robot.
//!
//! Not listed, on purpose: the IRB 1200-7/0.9 (PS IRB 1200 pp. 12, 39, 40
//! name it, but the document gives no dimension drawing, working range, speed
//! or acceleration for it) and the IRB 1200 Hygienic option (PS IRB 1200
//! p. 24: a longer flange; pp. 56, 60: other axis-5 range and speeds).
//!
//! # Link shapes
//!
//! The shapes a robot is drawn with are **approximations, not ABB CAD**: no
//! maker's geometry is bundled. They are generated from a description alone
//! (its [`ArmLinks`] and its [`ShellSpec`]): boxes, cylinders and cone
//! frustums placed on the joints, with radii chosen by OpenStation. Whatever
//! shows them or measures against them must say that they are approximate.
//!
//! - [`shell_pieces`] gives, for the base and each of the six links, the
//!   separate solids the link is made of. Every piece is convex, which is
//!   what a collision check needs.
//! - [`shells`] merges each link's pieces into one mesh, for display and
//!   picking. It adds no geometry of its own.

use crate::mesh::Mesh;
use glam::{DVec3, Mat4, Vec3};

/// Link lengths of an offset-spherical-wrist arm at the zero (calibration)
/// pose, in mm. The meaning of each length is that of
/// `kine::model::OffsetWristParams`:
///
/// ```text
///         d4      d6
///       o--------*-->   * = wrist centre, > = flange (faces +X)
///    a3 |
///       o axis 3
///       |
///    a2 |  (lower arm, vertical at zero)
///       |
///       o axis 2
///    d1 |< a1 > (axis 2 sits a1 in front of the axis-1 line)
///   ----+---- base, Z up along axis 1
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmLinks {
    /// Height of axis 2 above the base mounting surface.
    pub d1: f64,
    /// Horizontal offset from the axis-1 line to axis 2 (0 when axis 2
    /// crosses the axis-1 line).
    pub a1: f64,
    /// Lower arm: axis 2 to axis 3.
    pub a2: f64,
    /// Elbow offset: axis 3 up to the axis-4 line.
    pub a3: f64,
    /// Upper arm: along the axis-4 line to the wrist centre.
    pub d4: f64,
    /// Wrist centre to the mounting-flange face.
    pub d6: f64,
}

/// One axis: its working range (degrees) and its maximum speed (degrees per
/// second).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisData {
    /// Lower end of the working range (deg).
    pub min_deg: f64,
    /// Upper end of the working range (deg).
    pub max_deg: f64,
    /// Maximum axis speed (deg/s).
    pub max_speed_deg_s: f64,
}

/// Where the numbers of a description come from: the document and, per group
/// of numbers, the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Source {
    /// Document number, for example `3HAC046982-001`.
    pub document: &'static str,
    /// Document revision, for example `V`.
    pub revision: &'static str,
    /// Where the link lengths are: page and drawing number.
    pub links: &'static str,
    /// Where the axis working ranges are.
    pub ranges: &'static str,
    /// Where the axis speeds are.
    pub speeds: &'static str,
    /// Where the maximum TCP acceleration is.
    pub accel: &'static str,
}

/// The envelope the approximate link shells ([`shell_pieces`], [`shells`])
/// are drawn from, in mm, robot base frame, zero pose.
///
/// **Cosmetic, and not ABB geometry.** The overall sizes (base footprint,
/// housing height and rear) are dimension lines of the product
/// specification's drawings; every radius and the foot height are chosen by
/// OpenStation so the robot looks right. Nothing here feeds the kinematics.
// ASSUMPTION: the meaning of the overall drawing numbers (which dimension
// line is the overall height, the housing rear, the base footprint) was read
// from the rendered drawings only; the radii and the foot height are
// OpenStation's own choices (docs/decisions.md). A wrong value makes a shell
// look wrong, never a motion wrong.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellSpec {
    /// Rear edge of the base footprint (x, negative: behind the axis-1 line).
    pub base_min_x: f64,
    /// Front edge of the base footprint (x).
    pub base_max_x: f64,
    /// Half the width of the base footprint (y).
    pub base_half_y: f64,
    /// Height of the foot plate.
    pub foot_h: f64,
    /// Radius of the turret that turns about axis 1.
    pub turret_r: f64,
    /// Radius of the shoulder housing around axis 2.
    pub shoulder_r: f64,
    /// Radius of the lower arm at axis 2 and at axis 3.
    pub lower_arm_r: (f64, f64),
    /// Radius of the elbow housing around axis 3.
    pub elbow_r: f64,
    /// Top of the upper-arm housing (z): the drawing's overall height.
    pub housing_top_z: f64,
    /// Rear of the upper-arm housing (x): the flange face minus the
    /// drawing's housing-rear-to-flange length.
    pub housing_rear_x: f64,
    /// Radius of the forearm tube at the housing and at the wrist.
    pub forearm_r: (f64, f64),
    /// Radius of the wrist drum around axis 5.
    pub wrist_r: f64,
    /// Radius of the mounting flange.
    pub flange_r: f64,
}

/// One robot model of the catalog.
///
/// Two descriptions are the same robot when their [`id`](Self::id) is equal;
/// compare ids, not addresses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RobotDescription {
    /// Stable identifier for files and commands: lowercase letters, digits,
    /// `-` and `.` only, for example `irb1200-7-0.7`.
    pub id: &'static str,
    /// The product specification's designation, for example
    /// `IRB 1200-7/0.7`. Also what a backup's product line is matched
    /// against ([`for_product_line`]).
    pub name: &'static str,
    /// The robot family, for example `IRB 1200` (grouping).
    pub family: &'static str,
    /// The maker, for example `ABB`.
    pub maker: &'static str,
    /// Name of the robot's base object in a station; its links are
    /// `<object_name>_link1` to `<object_name>_link6`.
    pub object_name: &'static str,
    /// Handling capacity (kg).
    pub payload_kg: f64,
    /// Reach (m).
    pub reach_m: f64,
    /// The controller line the cited specification covers, for example
    /// `IRC5`.
    pub controller: &'static str,
    /// Link lengths (mm).
    pub links: ArmLinks,
    /// Axes 1 to 6: working range and maximum speed.
    pub axes: [AxisData; 6],
    /// Home position (deg), axes 1 to 6.
    // ASSUMPTION: neither product specification gives a numeric home
    // position. Every entry uses all axes at 0, OpenStation's convention:
    // the calibration posture of the dimension drawings (lower arm vertical,
    // upper arm horizontal; PS IRB 1200 pp. 57-58 row Pos0, PS IRB 4600
    // p. 16) (docs/decisions.md).
    pub home_deg: [f64; 6],
    /// Maximum TCP acceleration in controlled motion at nominal load
    /// (m/s²).
    pub max_tcp_accel_m_s2: f64,
    /// Where the numbers come from.
    pub source: Source,
    /// The envelope of the approximate link shells (cosmetic).
    pub shell: ShellSpec,
    /// Other spellings that name this robot, for example the model string
    /// older station files wrote.
    pub aliases: &'static [&'static str],
}

const fn axis(min_deg: f64, max_deg: f64, max_speed_deg_s: f64) -> AxisData {
    AxisData {
        min_deg,
        max_deg,
        max_speed_deg_s,
    }
}

/// Shell envelope shared by the two IRB 1200 variants; the housing numbers
/// are set per variant.
///
/// Base footprint from the drawings of PS IRB 1200 pp. 23 and 25: 269 deep
/// with its front edge 105 in front of the axis-1 line (so the rear is at
/// 105 − 269 = −164), 210 wide. Radii and foot height: OpenStation's choice.
const IRB1200_SHELL: ShellSpec = ShellSpec {
    base_min_x: -164.0,
    base_max_x: 105.0,
    base_half_y: 105.0,
    foot_h: 60.0,
    turret_r: 95.0,
    shoulder_r: 75.0,
    lower_arm_r: (55.0, 45.0),
    elbow_r: 70.0,
    housing_top_z: 0.0,
    housing_rear_x: 0.0,
    forearm_r: (45.0, 35.0),
    wrist_r: 40.0,
    flange_r: 25.0,
};

/// Shell envelope shared by the IRB 4600 variants; the housing height is set
/// per variant.
///
/// Base footprint from the drawing of PS IRB 4600 p. 16: 676 deep with its
/// front 275 ahead of the axis-1 line (rear at 275 − 676 = −401), 255.7 to
/// each side. Housing rear: the flange face minus the drawing's length E
/// (p. 16 table) or 1496.5 (p. 17), which is −6 for every variant
/// (175 + 960 + 135 − 1276, 175 + 1270 + 135 − 1586,
/// 175 + 1230.5 + 85 − 1496.5). Radii and foot height: OpenStation's choice.
const IRB4600_SHELL: ShellSpec = ShellSpec {
    base_min_x: -401.0,
    base_max_x: 275.0,
    base_half_y: 255.7,
    foot_h: 120.0,
    turret_r: 185.0,
    shoulder_r: 140.0,
    lower_arm_r: (115.0, 90.0),
    elbow_r: 110.0,
    housing_top_z: 0.0,
    housing_rear_x: -6.0,
    forearm_r: (84.0, 66.0),
    wrist_r: 80.0,
    flange_r: 62.5,
};

/// ABB IRB 1200-7/0.7 (7 kg, 0.7 m) on IRC5.
///
/// Every number is from PS IRB 1200 (3HAC046982-001 revision V):
///
/// - Variant: p. 65, "Manipulator variant \[435\]", 0.7 m / 7 kg. Controller:
///   p. 7, "The specification covers the manipulator using the IRC5
///   controller."
/// - Links: p. 23, drawing xx1300000366 "Dimensions IRB 1200-7/0.7":
///   399.1 from the floor to axis 2 (`d1`); axis 2 lies on the axis-1 centre
///   line (`a1` = 0: the 351 dimension starts on the line through axes 1, 2
///   and 3); 350 from axis 2 to axis 3 (`a2`); 42 from axis 3 up to the
///   axis-4 line (`a3`); 351 to the wrist centre (`d4`); 82 from the wrist
///   centre to the flange face (`d6`, also the axis-5 load formula on p. 39,
///   "(Z + 0.082)"). The working-range table on p. 57 is the independent
///   cross-check (`kine`'s `fk::tests::irb1200_working_range_tables`).
/// - Working ranges: p. 56, "Robot motion": axis 1 +170° to −170°, axis 2
///   +135° to −100°, axis 3 +70° to −200°, axis 4 +270° to −270°, axis 5
///   ±130° (not Hygienic), axis 6 +400° to −400° by default.
/// - Speeds: p. 60, 3-phase power supply: 288, 240, 297, 400, 405, 600 °/s.
///   With a single-phase supply (IRC5 Compact) axis 4 is 378 °/s; that case
///   is not modelled.
/// - Maximum TCP acceleration: p. 41, controlled motion at nominal load,
///   68 m/s².
/// - Shell (cosmetic): p. 23, overall height 869; 530 from the rear of the
///   upper-arm housing to the flange (351 + 82 − 530 = −97).
pub const IRB1200_7_07: RobotDescription = RobotDescription {
    id: "irb1200-7-0.7",
    name: "IRB 1200-7/0.7",
    family: "IRB 1200",
    maker: "ABB",
    object_name: "IRB1200",
    payload_kg: 7.0,
    reach_m: 0.7,
    controller: "IRC5",
    links: ArmLinks {
        d1: 399.1,
        a1: 0.0,
        a2: 350.0,
        a3: 42.0,
        d4: 351.0,
        d6: 82.0,
    },
    axes: [
        axis(-170.0, 170.0, 288.0),
        axis(-100.0, 135.0, 240.0),
        axis(-200.0, 70.0, 297.0),
        axis(-270.0, 270.0, 400.0),
        axis(-130.0, 130.0, 405.0),
        axis(-400.0, 400.0, 600.0),
    ],
    home_deg: [0.0; 6],
    max_tcp_accel_m_s2: 68.0,
    source: Source {
        document: "3HAC046982-001",
        revision: "V",
        links: "p. 23, drawing xx1300000366",
        ranges: "p. 56",
        speeds: "p. 60, 3-phase power supply",
        accel: "p. 41, controlled motion",
    },
    shell: ShellSpec {
        housing_top_z: 869.0,
        housing_rear_x: -97.0,
        ..IRB1200_SHELL
    },
    aliases: &[],
};

/// ABB IRB 1200-5/0.9 (5 kg, 0.9 m) on IRC5.
///
/// Every number is from PS IRB 1200 (3HAC046982-001 revision V):
///
/// - Variant: p. 65, "Manipulator variant \[435\]", 0.9 m / 5 kg. Controller:
///   p. 7.
/// - Links: p. 25, drawing xx1400000339: 399.1 (`d1`); axis 2 on the axis-1
///   centre line (`a1` = 0); 448 (`a2`); 42 (`a3`); 451 (`d4`); 82 (`d6`,
///   also p. 39). Cross-check: the working-range table on p. 58.
/// - Working ranges: p. 56: as the IRB 1200-7/0.7 except axis 2, +130° to
///   −100°.
/// - Speeds: p. 60, 3-phase power supply: 288, 240, 297, 400, 405, 600 °/s
///   (single phase: axis 4 376, axis 5 399 °/s; not modelled).
/// - Maximum TCP acceleration: p. 41, controlled motion at nominal load,
///   79 m/s².
/// - Shell (cosmetic): p. 25, overall height 967; 613 from the rear of the
///   upper-arm housing to the flange (451 + 82 − 613 = −80).
pub const IRB1200_5_09: RobotDescription = RobotDescription {
    id: "irb1200-5-0.9",
    name: "IRB 1200-5/0.9",
    family: "IRB 1200",
    maker: "ABB",
    object_name: "IRB1200",
    payload_kg: 5.0,
    reach_m: 0.9,
    controller: "IRC5",
    links: ArmLinks {
        d1: 399.1,
        a1: 0.0,
        a2: 448.0,
        a3: 42.0,
        d4: 451.0,
        d6: 82.0,
    },
    axes: [
        axis(-170.0, 170.0, 288.0),
        axis(-100.0, 130.0, 240.0),
        axis(-200.0, 70.0, 297.0),
        axis(-270.0, 270.0, 400.0),
        axis(-130.0, 130.0, 405.0),
        axis(-400.0, 400.0, 600.0),
    ],
    home_deg: [0.0; 6],
    max_tcp_accel_m_s2: 79.0,
    source: Source {
        document: "3HAC046982-001",
        revision: "V",
        links: "p. 25, drawing xx1400000339",
        ranges: "p. 56",
        speeds: "p. 60, 3-phase power supply",
        accel: "p. 41, controlled motion",
    },
    shell: ShellSpec {
        housing_top_z: 967.0,
        housing_rear_x: -80.0,
        ..IRB1200_SHELL
    },
    aliases: &[],
};

/// ABB IRB 4600-60/2.05 (60 kg, 2.05 m) on IRC5.
///
/// Every number is from PS IRB 4600 (3HAC032885-001 revision AK):
///
/// - Variant: p. 15 (reach 2.05 m, handling capacity 60 kg).
/// - Links: p. 16, drawing xx0800000430 "Dimensions IRB 4600-60(45)/2.05
///   and IRB 4600-40/2.55": 495 from the floor to axis 2 (`d1`); 175 from
///   the axis-1 line to axis 2 (`a1`); D = 900 from axis 2 to axis 3
///   (`a2`); 175 from axis 3 to the axis-4 line (`a3`); F = 960 to the wrist
///   centre (`d4`); 135 from the wrist centre to the flange face (`d6`, also
///   the axis-5 load formula on p. 48, "(Z + 0,135)"). Cross-check: the
///   working-range table on p. 63 (A 2371, E 1701, F 2051; `kine`'s
///   `model::tests::irb4600_variants_match_working_range_table`).
/// - Working ranges: p. 62: axis 1 +180° to −180°, axis 2 +150° to −90°,
///   axis 3 +75° to −180°, axis 4 +400° to −400° (default), axis 5 +120° to
///   −125°, axis 6 +400° to −400° (default).
/// - Speeds: p. 65: axes 1 to 3 175 °/s, axes 4 and 5 250 °/s, axis 6
///   360 °/s.
/// - Maximum TCP acceleration: p. 51, controlled motion at nominal load,
///   35 m/s².
/// - Shell (cosmetic): p. 16 table, overall height C = 1727.
pub const IRB4600_60_205: RobotDescription = RobotDescription {
    id: "irb4600-60-2.05",
    name: "IRB 4600-60/2.05",
    family: "IRB 4600",
    maker: "ABB",
    object_name: "IRB4600",
    payload_kg: 60.0,
    reach_m: 2.05,
    controller: "IRC5",
    links: ArmLinks {
        d1: 495.0,
        a1: 175.0,
        a2: 900.0,
        a3: 175.0,
        d4: 960.0,
        d6: 135.0,
    },
    axes: [
        axis(-180.0, 180.0, 175.0),
        axis(-90.0, 150.0, 175.0),
        axis(-180.0, 75.0, 175.0),
        axis(-400.0, 400.0, 250.0),
        axis(-125.0, 120.0, 250.0),
        axis(-400.0, 400.0, 360.0),
    ],
    home_deg: [0.0; 6],
    max_tcp_accel_m_s2: 35.0,
    source: Source {
        document: "3HAC032885-001",
        revision: "AK",
        links: "p. 16, drawing xx0800000430",
        ranges: "p. 62",
        speeds: "p. 65",
        accel: "p. 51, controlled motion",
    },
    shell: ShellSpec {
        housing_top_z: 1727.0,
        ..IRB4600_SHELL
    },
    aliases: &[],
};

/// ABB IRB 4600-45/2.05 (45 kg, 2.05 m) on IRC5.
///
/// PS IRB 4600 (3HAC032885-001 revision AK) gives this variant the same
/// drawing and table rows as the IRB 4600-60/2.05: dimensions p. 16 (the
/// drawing's title names "60(45)/2.05"; the table row equals the 60/2.05
/// row), working ranges p. 62, working-range table p. 63, speeds p. 65,
/// maximum TCP acceleration 35 m/s² (p. 51). Variant: p. 15 (2.05 m, 45 kg).
pub const IRB4600_45_205: RobotDescription = RobotDescription {
    id: "irb4600-45-2.05",
    name: "IRB 4600-45/2.05",
    payload_kg: 45.0,
    ..IRB4600_60_205
};

/// ABB IRB 4600-40/2.55 (40 kg, 2.55 m) on IRC5.
///
/// Every number is from PS IRB 4600 (3HAC032885-001 revision AK):
///
/// - Variant: p. 15 (reach 2.55 m, handling capacity 40 kg).
/// - Links: p. 16, drawing xx0800000430: 495 (`d1`); 175 (`a1`); D = 1095
///   (`a2`); 175 (`a3`); F = 1270 (`d4`); 135 (`d6`, also p. 48).
///   Cross-check: the working-range table on p. 63 (A 2872, E 2202,
///   F 2552).
/// - Working ranges: p. 62, as the IRB 4600-60/2.05.
/// - Speeds: p. 65: axes 1 to 3 175 °/s, axes 4 and 5 250 °/s, axis 6
///   360 °/s.
/// - Maximum TCP acceleration: p. 51, controlled motion at nominal load,
///   49 m/s².
/// - Shell (cosmetic): p. 16 table, overall height C = 1922.
///
/// The alias `IRB4600-40/2.55` is the model string station files wrote
/// before the catalog existed.
pub const IRB4600_40_255: RobotDescription = RobotDescription {
    id: "irb4600-40-2.55",
    name: "IRB 4600-40/2.55",
    family: "IRB 4600",
    maker: "ABB",
    object_name: "IRB4600",
    payload_kg: 40.0,
    reach_m: 2.55,
    controller: "IRC5",
    links: ArmLinks {
        d1: 495.0,
        a1: 175.0,
        a2: 1095.0,
        a3: 175.0,
        d4: 1270.0,
        d6: 135.0,
    },
    axes: [
        axis(-180.0, 180.0, 175.0),
        axis(-90.0, 150.0, 175.0),
        axis(-180.0, 75.0, 175.0),
        axis(-400.0, 400.0, 250.0),
        axis(-125.0, 120.0, 250.0),
        axis(-400.0, 400.0, 360.0),
    ],
    home_deg: [0.0; 6],
    max_tcp_accel_m_s2: 49.0,
    source: Source {
        document: "3HAC032885-001",
        revision: "AK",
        links: "p. 16, drawing xx0800000430",
        ranges: "p. 62",
        speeds: "p. 65",
        accel: "p. 51, controlled motion",
    },
    shell: ShellSpec {
        housing_top_z: 1922.0,
        ..IRB4600_SHELL
    },
    aliases: &["IRB4600-40/2.55"],
};

/// ABB IRB 4600-20/2.50 (20 kg, 2.50 m) on IRC5.
///
/// Every number is from PS IRB 4600 (3HAC032885-001 revision AK):
///
/// - Variant: p. 15 (reach 2.50 m, handling capacity 20 kg).
/// - Links: p. 17, drawing xx0800000428: 495 (`d1`); 175 (`a1`); 1095
///   (`a2`); 175 (`a3`); 1230.5 to the wrist centre (`d4`); 85 from the
///   wrist centre to the flange face (`d6`, also the axis-5 load formula on
///   p. 48, "(Z + 0,085)" for the 20/2.50). Cross-check: the working-range
///   table on p. 63 (A 2833, E 2163, F 2513).
/// - Working ranges: p. 62, as the IRB 4600-60/2.05 except axis 5:
///   footnote b, "IRB 4600-20/2.50, + 120° to −120°".
/// - Speeds: p. 65: axes 1 to 3 175 °/s, axes 4 and 5 360 °/s, axis 6
///   500 °/s.
/// - Maximum TCP acceleration: p. 51, controlled motion at nominal load,
///   65 m/s².
/// - Shell (cosmetic): p. 17, overall height 1922.
pub const IRB4600_20_250: RobotDescription = RobotDescription {
    id: "irb4600-20-2.50",
    name: "IRB 4600-20/2.50",
    family: "IRB 4600",
    maker: "ABB",
    object_name: "IRB4600",
    payload_kg: 20.0,
    reach_m: 2.5,
    controller: "IRC5",
    links: ArmLinks {
        d1: 495.0,
        a1: 175.0,
        a2: 1095.0,
        a3: 175.0,
        d4: 1230.5,
        d6: 85.0,
    },
    axes: [
        axis(-180.0, 180.0, 175.0),
        axis(-90.0, 150.0, 175.0),
        axis(-180.0, 75.0, 175.0),
        axis(-400.0, 400.0, 360.0),
        axis(-120.0, 120.0, 360.0),
        axis(-400.0, 400.0, 500.0),
    ],
    home_deg: [0.0; 6],
    max_tcp_accel_m_s2: 65.0,
    source: Source {
        document: "3HAC032885-001",
        revision: "AK",
        links: "p. 17, drawing xx0800000428",
        ranges: "p. 62",
        speeds: "p. 65",
        accel: "p. 51, controlled motion",
    },
    shell: ShellSpec {
        housing_top_z: 1922.0,
        ..IRB4600_SHELL
    },
    aliases: &[],
};

/// Every robot model this build carries, smallest family first.
pub const CATALOG: [RobotDescription; 6] = [
    IRB1200_7_07,
    IRB1200_5_09,
    IRB4600_60_205,
    IRB4600_45_205,
    IRB4600_40_255,
    IRB4600_20_250,
];

/// The id of the robot used when nothing names one: the IRB 4600-40/2.55,
/// the only robot before the catalog existed.
pub const DEFAULT_ID: &str = "irb4600-40-2.55";

/// Every robot model this build carries.
#[must_use]
pub fn catalog() -> &'static [RobotDescription] {
    &CATALOG
}

/// The description with this id, name or alias. ASCII letter case and
/// surrounding white space are ignored, so `irb1200-7-0.7`,
/// `IRB 1200-7/0.7` and ` IRB4600-40/2.55 ` all find their robot.
#[must_use]
pub fn find(key: &str) -> Option<&'static RobotDescription> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    catalog().iter().find(|d| {
        d.id.eq_ignore_ascii_case(key)
            || d.name.eq_ignore_ascii_case(key)
            || d.aliases.iter().any(|a| a.eq_ignore_ascii_case(key))
    })
}

/// The description a controller backup's product line names, for example
/// `IRB 4600-40/2.55 Type C`: the entry whose [`RobotDescription::name`]
/// the line contains. When several names fit, the longest wins. `None` when
/// the line names no robot of the catalog.
///
/// Today no name of the catalog sits inside another (a test keeps it so),
/// so at most one name fits a line that names one robot; the longest-name
/// rule is what keeps the answer right when a later entry's name contains
/// an earlier one's.
// ASSUMPTION: A41 (number allocated when the entry reaches
// docs/decisions.md) - backups seen so far name the IRB 4600-40/2.55 by its
// product-specification designation followed by a revision suffix. That
// other robots appear the same way is not verified; a line that matches
// nothing is reported as an unknown robot, never guessed.
#[must_use]
pub fn for_product_line(line: &str) -> Option<&'static RobotDescription> {
    longest_name_in(catalog(), line)
}

/// Of `entries`, the one with the longest [`RobotDescription::name`] that
/// `line` contains; of names equally long, the first in `entries`. `None`
/// when `line` contains no name.
fn longest_name_in<'a>(
    entries: &'a [RobotDescription],
    line: &str,
) -> Option<&'a RobotDescription> {
    let mut best: Option<&'a RobotDescription> = None;
    for d in entries {
        if line.contains(d.name) && best.is_none_or(|b| d.name.len() > b.name.len()) {
            best = Some(d);
        }
    }
    best
}

/// Sides of every round shell piece (cylinders and cone frustums).
const SHELL_SEGMENTS: u32 = 28;

/// A box piece between two corners. A corner that is not a finite number
/// as the `f32` a mesh stores (possible only for a description that is not
/// from the catalog) becomes the origin, so a piece never carries a
/// non-finite vertex: a box's vertices are its corners' own coordinates,
/// nothing is computed from them.
fn shell_box(min: DVec3, max: DVec3) -> Mesh {
    let finite = |v: DVec3| {
        let v = v.as_vec3();
        if v.is_finite() { v } else { Vec3::ZERO }
    };
    Mesh::cuboid(finite(min), finite(max))
}

/// A round piece from `p0` (radius `r0`) to `p1` (radius `r1`): a cylinder
/// when the radii are equal, a cone frustum otherwise.
///
/// A piece never carries a non-finite vertex. [`Mesh::capped_cylinder`]
/// replaces non-finite input by small finite values, but finite input can
/// still overflow inside it (ends 4e38 apart, or a length whose square is
/// past the largest `f32`, from about 1.8e19). A piece that comes out with a
/// non-finite vertex is replaced by a 1 mm stand-in at the origin with the
/// same number of vertices and triangles. Like the box's rule this is
/// possible only for a description that is not from the catalog.
fn shell_round(p0: DVec3, r0: f64, p1: DVec3, r1: f64) -> Mesh {
    // Millimetre sizes of a robot: far inside the range of f32.
    #[allow(clippy::cast_possible_truncation)]
    let (r0, r1) = (r0 as f32, r1 as f32);
    let piece = Mesh::capped_cylinder(p0.as_vec3(), p1.as_vec3(), r0, r1, SHELL_SEGMENTS);
    if piece.positions().iter().all(|p| p.is_finite()) {
        piece
    } else {
        Mesh::capped_cylinder(Vec3::ZERO, Vec3::Z, 0.5, 0.5, SHELL_SEGMENTS)
    }
}

/// A cylinder of radius `r` along Y, centred on `centre`, reaching
/// `half_len` to each side: the housing of a joint that turns about Y.
fn shell_drum(centre: DVec3, half_len: f64, r: f64) -> Mesh {
    let half = DVec3::new(0.0, half_len, 0.0);
    shell_round(centre - half, r, centre + half, r)
}

/// The convex pieces of the seven approximate shells of a robot: entry 0 is
/// the base, entries 1 to 6 are links 1 to 6. Every piece is one box, one
/// cylinder or one cone frustum, so every piece is convex; pieces of one link
/// may overlap each other.
///
/// The pieces stand at the zero pose in the robot's base frame (mm), so the
/// transform of link *i* at any pose (`kine::fk::link_transforms`) places
/// entry *i* directly.
///
/// **Approximations, not ABB CAD.** Everything is placed from the
/// description's [`ArmLinks`] and [`ShellSpec`] alone; the proportions
/// written in this function (how long a housing is, how thick the flange) are
/// OpenStation's own choices. What the shapes do keep from the description:
/// the foot plate's footprint, the top and the rear of the upper-arm housing,
/// each joint inside the links it connects, and the flange face exactly at
/// `a1 + d4 + d6`.
///
/// Collision checks use these pieces; [`shells`] merges them for display.
// ASSUMPTION: the link shapes are OpenStation's approximations
// (docs/decisions.md), drawn from the overall dimensions of the product
// specifications' drawings. They are cosmetic: a contact found against them
// is approximate.
#[must_use]
pub fn shell_pieces(d: &RobotDescription) -> [Vec<Mesh>; 7] {
    let (l, s) = (d.links, d.shell);
    let at = DVec3::new;

    // The arm's landmarks at the zero pose; all of them lie in the plane
    // y = 0.
    let x2 = l.a1; // axes 2 and 3 (both along Y)
    let z2 = l.d1; // axis 2
    let z3 = z2 + l.a2; // axis 3
    let z4 = z3 + l.a3; // the axis-4 line, the wrist centre and the flange
    let x_roll = x2 + 0.25 * l.d4; // the housing ends, the rolling forearm begins
    let x_wrist = x2 + l.d4; // the wrist centre (axis 5)
    let x_flange = x_wrist + l.d6; // the mounting-flange face
    let pedestal_top = z2 - s.shoulder_r; // the base ends, link 1 begins
    let fork_rear = x_wrist - 1.8 * s.wrist_r;
    let tube_end = x_wrist - 1.2 * s.wrist_r;
    let fork_half_z = 0.75 * s.wrist_r;
    let stub_end = x_wrist + 0.8 * l.d6; // link 5 ends, link 6 begins
    let disc_rear = x_wrist + 0.9 * l.d6;

    let base = vec![
        // The foot plate: the drawing's footprint.
        shell_box(
            at(s.base_min_x, -s.base_half_y, 0.0),
            at(s.base_max_x, s.base_half_y, s.foot_h),
        ),
        // The pedestal up to the joint of axis 1, starting just inside the
        // foot plate.
        shell_round(
            at(0.0, 0.0, s.foot_h - 10.0),
            1.3 * s.turret_r,
            at(0.0, 0.0, pedestal_top),
            s.turret_r,
        ),
    ];

    // Link 1 turns about Z (axis 1) and carries axis 2.
    let link1 = vec![
        // The turret on the pedestal.
        shell_round(
            at(0.0, 0.0, pedestal_top),
            s.turret_r,
            at(0.0, 0.0, z2 + 0.4 * s.shoulder_r),
            s.turret_r,
        ),
        // The shoulder housing around axis 2. With a1 = 0 it sits on the
        // turret's own axis.
        shell_drum(at(x2, 0.0, z2), 1.35 * s.shoulder_r, s.shoulder_r),
        // The carrier that joins the two.
        shell_box(
            at(
                -0.2 * s.turret_r,
                -1.18 * s.shoulder_r,
                z2 - 0.68 * s.shoulder_r,
            ),
            at(
                x2 + 0.9 * s.shoulder_r,
                1.18 * s.shoulder_r,
                z2 + 0.64 * s.shoulder_r,
            ),
        ),
    ];

    // Link 2, the lower arm, swings about axis 2 and carries axis 3.
    let link2 = vec![
        // Its hub on axis 2.
        shell_drum(at(x2, 0.0, z2), 1.1 * s.shoulder_r, 0.75 * s.shoulder_r),
        // The arm itself, from axis 2 up to axis 3.
        shell_round(
            at(x2, 0.0, z2),
            s.lower_arm_r.0,
            at(x2, 0.0, z3),
            s.lower_arm_r.1,
        ),
        // Its hub on axis 3.
        shell_drum(at(x2, 0.0, z3), 1.23 * s.elbow_r, 0.85 * s.elbow_r),
    ];

    // Link 3 swings about axis 3 and carries the axis-4 line.
    let link3 = vec![
        // The elbow housing around axis 3.
        shell_drum(at(x2, 0.0, z3), 1.36 * s.elbow_r, s.elbow_r),
        // The upper-arm housing: from the drawing's housing rear to where the
        // forearm begins to roll, from axis 3 up to the drawing's overall
        // height.
        shell_box(
            at(s.housing_rear_x, -s.elbow_r, z3),
            at(x_roll, s.elbow_r, s.housing_top_z),
        ),
        // The collar the forearm turns in, on the axis-4 line.
        shell_round(
            at(x2 + 0.15 * l.d4, 0.0, z4),
            1.03 * s.forearm_r.0,
            at(x_roll + 0.35 * s.forearm_r.0, 0.0, z4),
            1.03 * s.forearm_r.0,
        ),
    ];

    // Link 4, the forearm, rolls about the axis-4 line and carries the wrist
    // fork around axis 5.
    let link4 = vec![
        // The forearm tube.
        shell_round(
            at(x_roll, 0.0, z4),
            s.forearm_r.0,
            at(tube_end, 0.0, z4),
            s.forearm_r.1,
        ),
        // The back of the fork, across the end of the tube: it joins the two
        // plates to the tube.
        shell_box(
            at(fork_rear, -1.3 * s.wrist_r, z4 - fork_half_z),
            at(tube_end, 1.3 * s.wrist_r, z4 + fork_half_z),
        ),
        // The two plates of the fork, one on each side of the wrist drum.
        shell_box(
            at(fork_rear, -1.3 * s.wrist_r, z4 - fork_half_z),
            at(
                x_wrist + 0.1 * s.wrist_r,
                -0.9 * s.wrist_r,
                z4 + fork_half_z,
            ),
        ),
        shell_box(
            at(fork_rear, 0.9 * s.wrist_r, z4 - fork_half_z),
            at(x_wrist + 0.1 * s.wrist_r, 1.3 * s.wrist_r, z4 + fork_half_z),
        ),
    ];

    // Link 5 bends about axis 5 at the wrist centre.
    let link5 = vec![
        // The drum between the fork's plates.
        shell_drum(at(x_wrist, 0.0, z4), 0.7 * s.wrist_r, s.wrist_r),
        // The stub towards the flange.
        shell_round(
            at(x_wrist, 0.0, z4),
            0.72 * s.wrist_r,
            at(stub_end, 0.0, z4),
            0.72 * s.wrist_r,
        ),
    ];

    // Link 6 turns about axis 6 and ends in the mounting flange.
    let link6 = vec![
        // The hub.
        shell_round(
            at(stub_end, 0.0, z4),
            0.72 * s.flange_r,
            at(disc_rear, 0.0, z4),
            0.72 * s.flange_r,
        ),
        // The flange disc; its front face is the mounting-flange face.
        shell_round(
            at(disc_rear, 0.0, z4),
            s.flange_r,
            at(x_flange, 0.0, z4),
            s.flange_r,
        ),
    ];

    [base, link1, link2, link3, link4, link5, link6]
}

/// The seven approximate shells of a robot (entry 0 the base, entries 1 to 6
/// links 1 to 6), each one mesh: the link's [`shell_pieces`] merged in their
/// order, with nothing added and nothing moved. Display and picking use
/// these.
///
/// Like the pieces they are **approximations, not ABB CAD**, at the zero pose
/// in the robot's base frame.
#[must_use]
pub fn shells(d: &RobotDescription) -> [Mesh; 7] {
    shell_pieces(d).map(|pieces| merge_pieces(&pieces))
}

/// One mesh holding `pieces` in order. A piece that cannot be appended ends
/// the merge, and what was merged until then is returned: a shell may come
/// out incomplete, the call never fails.
fn merge_pieces(pieces: &[Mesh]) -> Mesh {
    let mut shell = Mesh::default();
    for piece in pieces {
        // Appending fails only for more vertices than a u32 index holds or
        // for a non-finite vertex; a handful of pieces from `shell_box` and
        // `shell_round`, which are always finite, has neither.
        if shell.append_transformed(piece, Mat4::IDENTITY).is_err() {
            break;
        }
    }
    shell
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::mesh::Aabb;

    /// "IRB 1200-7/0.7" -> (7.0, 0.7).
    fn payload_and_reach_in(name: &str) -> (f64, f64) {
        let (_, tail) = name.rsplit_once('-').unwrap();
        let (payload, reach) = tail.split_once('/').unwrap();
        (payload.parse().unwrap(), reach.parse().unwrap())
    }

    #[test]
    fn ids_are_unique_and_engine_safe() {
        let all = catalog();
        assert_eq!(all.len(), 6);
        for (i, d) in all.iter().enumerate() {
            assert!(!d.id.is_empty());
            assert!(
                d.id.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.'),
                "id '{}' has a character a command value cannot carry bare",
                d.id
            );
            // The id is the designation in lowercase without the space and
            // with '-' for '/', so nobody has to learn two spellings.
            let from_name = d
                .name
                .to_ascii_lowercase()
                .replace(' ', "")
                .replace('/', "-");
            assert_eq!(d.id, from_name, "id of {}", d.name);
            // The designation carries the payload and the reach.
            let (payload, reach) = payload_and_reach_in(d.name);
            assert_eq!((d.payload_kg, d.reach_m), (payload, reach), "{}", d.name);
            assert!(d.name.starts_with(d.family), "{}", d.name);
            assert_eq!(d.object_name, d.family.replace(' ', ""), "{}", d.name);

            let spellings: Vec<&str> = [d.id, d.name]
                .into_iter()
                .chain(d.aliases.iter().copied())
                .collect();
            for s in &spellings {
                assert!(
                    find(s).is_some_and(|f| f.id == d.id),
                    "'{s}' must find {}",
                    d.id
                );
            }
            for (k, other) in all.iter().enumerate() {
                if i == k {
                    continue;
                }
                assert_ne!(d.id, other.id);
                assert_ne!(d.name, other.name);
                // No spelling of one robot may sit inside another robot's
                // name: `for_product_line` could then pick the wrong one.
                let other_name = other.name.to_ascii_lowercase();
                for s in &spellings {
                    assert!(
                        !other_name.contains(&s.to_ascii_lowercase()),
                        "'{s}' ({}) is part of the name '{}'",
                        d.name,
                        other.name
                    );
                }
            }
        }
        assert!(find(DEFAULT_ID).is_some_and(|d| d.id == IRB4600_40_255.id));
    }

    #[test]
    fn home_is_within_limits() {
        for d in catalog() {
            for (axis, home) in d.axes.iter().zip(d.home_deg) {
                assert!(
                    axis.min_deg <= home && home <= axis.max_deg,
                    "{}: home {home} outside {}..{}",
                    d.name,
                    axis.min_deg,
                    axis.max_deg
                );
            }
        }
    }

    #[test]
    fn find_accepts_id_name_alias_any_case() {
        let by = |key: &str| find(key).map(|d| d.id);
        assert_eq!(by("irb1200-7-0.7"), Some("irb1200-7-0.7"));
        assert_eq!(by(" irb1200-7-0.7 "), Some("irb1200-7-0.7"));
        assert_eq!(by("IRB1200-5-0.9"), Some("irb1200-5-0.9"));
        assert_eq!(by("IRB 1200-7/0.7"), Some("irb1200-7-0.7"));
        assert_eq!(by("irb 4600-20/2.50"), Some("irb4600-20-2.50"));
        assert_eq!(by("IRB 4600-45/2.05"), Some("irb4600-45-2.05"));
        // The model string station files wrote before the catalog.
        assert_eq!(by("IRB4600-40/2.55"), Some("irb4600-40-2.55"));
        assert_eq!(by("irb4600-40/2.55\t"), Some("irb4600-40-2.55"));
        // Not a robot, not a partial match, not the unlisted 7/0.9.
        assert_eq!(by(""), None);
        assert_eq!(by("   "), None);
        assert_eq!(by("irb1200"), None);
        assert_eq!(by("IRB 4600"), None);
        assert_eq!(by("IRB 1200-7/0.9"), None);
        assert_eq!(by("irb9999"), None);
    }

    #[test]
    fn product_line_matches_longest_name() {
        let by = |line: &str| for_product_line(line).map(|d| d.name);
        assert_eq!(by("IRB 4600-40/2.55 Type C"), Some("IRB 4600-40/2.55"));
        assert_eq!(by("IRB 4600-20/2.50 Type B"), Some("IRB 4600-20/2.50"));
        assert_eq!(by("IRB 4600-60/2.05"), Some("IRB 4600-60/2.05"));
        assert_eq!(by("IRB 1200-5/0.9"), Some("IRB 1200-5/0.9"));
        assert_eq!(by("IRB 6700-200/2.60"), None);
        assert_eq!(by("IRB 1200-7/0.9"), None);
        assert_eq!(by("IRB 4600"), None);
        assert_eq!(by(""), None);
        // Every entry is found by its own designation with a suffix.
        for d in catalog() {
            let line = format!("{} Type A", d.name);
            assert_eq!(by(&line), Some(d.name));
        }
    }

    #[test]
    fn longest_of_overlapping_names_wins_in_either_order() {
        // The catalog has no name inside another (see
        // `ids_are_unique_and_engine_safe`), so the rule is tried on made-up
        // entries: only `id` and `name` differ from a real one, and the
        // names are no robot's designation.
        let short = RobotDescription {
            id: "short",
            name: "Test 1-2/0.5",
            ..IRB1200_7_07
        };
        let long = RobotDescription {
            id: "long",
            name: "Test 1-2/0.55",
            ..IRB1200_7_07
        };
        let other = RobotDescription {
            id: "other",
            name: "Test 9-9/9.9",
            ..IRB1200_7_07
        };
        let pick =
            |entries: &[RobotDescription], line: &str| longest_name_in(entries, line).map(|d| d.id);

        // A line that carries the long name carries the short one too: the
        // long one is the robot, wherever it stands in the table.
        for entries in [
            [short, long, other],
            [long, short, other],
            [other, short, long],
        ] {
            assert_eq!(pick(&entries, "Test 1-2/0.55 Type A"), Some("long"));
            assert_eq!(pick(&entries, "Test 1-2/0.5 Type A"), Some("short"));
            assert_eq!(pick(&entries, "Test 9-9/9.9"), Some("other"));
            assert_eq!(pick(&entries, "Test 1-2/0.4"), None);
        }
        // Two names equally long in one line: the first of the table.
        let line = "Test 1-2/0.5 and Test 9-9/9.9";
        assert_eq!(pick(&[short, other], line), Some("short"));
        assert_eq!(pick(&[other, short], line), Some("other"));
        assert_eq!(pick(&[], line), None);
    }

    #[test]
    fn ranges_contain_zero_and_are_ordered() {
        for d in catalog() {
            for (i, axis) in d.axes.iter().enumerate() {
                assert!(
                    axis.min_deg < 0.0 && 0.0 < axis.max_deg,
                    "{} axis {}: {}..{}",
                    d.name,
                    i + 1,
                    axis.min_deg,
                    axis.max_deg
                );
                assert!(axis.max_speed_deg_s > 0.0, "{} axis {}", d.name, i + 1);
            }
            assert!(d.max_tcp_accel_m_s2 > 0.0);
            let l = d.links;
            assert!(l.d1 > 0.0 && l.a1 >= 0.0 && l.a2 > 0.0, "{}", d.name);
            assert!(l.a3 > 0.0 && l.d4 > 0.0 && l.d6 > 0.0, "{}", d.name);
        }
    }

    #[test]
    fn stretched_reach_agrees_with_the_designation() {
        // A sanity check against rows pasted under the wrong name: the
        // wrist centre's largest radius, a1 + a2 + sqrt(a3² + d4²), is
        // within 20 mm of the reach in the designation for every entry
        // (703.5, 900.95, 2050.8, 2552.0 and 2512.9 mm here; the
        // working-range tables print 703, 901, 2051, 2552 and 2513). The
        // exact cross-checks against those tables are kine's tests.
        for d in catalog() {
            let l = d.links;
            let reach_mm = l.a1 + l.a2 + l.a3.hypot(l.d4);
            assert!(
                (reach_mm - d.reach_m * 1000.0).abs() < 20.0,
                "{}: stretched reach {reach_mm} mm",
                d.name
            );
        }
    }

    #[test]
    fn sources_name_their_document() {
        for d in catalog() {
            let (document, revision) = match d.family {
                "IRB 1200" => ("3HAC046982-001", "V"),
                "IRB 4600" => ("3HAC032885-001", "AK"),
                other => panic!("no source rule for the family '{other}'"),
            };
            assert_eq!(d.source.document, document, "{}", d.name);
            assert_eq!(d.source.revision, revision, "{}", d.name);
            for page in [
                d.source.links,
                d.source.ranges,
                d.source.speeds,
                d.source.accel,
            ] {
                assert!(page.starts_with("p. "), "{}: '{page}'", d.name);
            }
            assert_eq!(d.maker, "ABB");
            assert_eq!(d.controller, "IRC5");
        }
    }

    #[test]
    fn shell_envelopes_enclose_the_arm() {
        for d in catalog() {
            let (l, s) = (d.links, d.shell);
            // The base footprint surrounds the axis-1 line.
            assert!(s.base_min_x < 0.0 && 0.0 < s.base_max_x, "{}", d.name);
            assert!(s.base_half_y > 0.0 && s.foot_h > 0.0, "{}", d.name);
            assert!(s.foot_h < l.d1, "{}: foot above axis 2", d.name);
            // The housing top is above the axis-4 line, its rear behind
            // axis 3 and in front of the base's rear edge.
            assert!(s.housing_top_z > l.d1 + l.a2 + l.a3, "{}", d.name);
            assert!(s.housing_rear_x < l.a1, "{}", d.name);
            assert!(s.housing_rear_x > s.base_min_x, "{}", d.name);
            for r in [
                s.turret_r,
                s.shoulder_r,
                s.lower_arm_r.0,
                s.lower_arm_r.1,
                s.elbow_r,
                s.forearm_r.0,
                s.forearm_r.1,
                s.wrist_r,
                s.flange_r,
            ] {
                assert!(r > 0.0 && r < l.a2, "{}: radius {r}", d.name);
            }
        }
    }

    // ---- the approximate shells -------------------------------------------

    /// The landmarks the shells are placed on, written out again from the
    /// link lengths: the anchors of axes 2 and 3, the point on the axis-4
    /// line where the forearm begins to roll, the wrist centre, and x of
    /// the flange face.
    struct Landmarks {
        axis2: DVec3,
        axis3: DVec3,
        roll_start: DVec3,
        wrist: DVec3,
        flange_x: f64,
    }

    fn landmarks(d: &RobotDescription) -> Landmarks {
        let l = d.links;
        let z4 = l.d1 + l.a2 + l.a3;
        Landmarks {
            axis2: DVec3::new(l.a1, 0.0, l.d1),
            axis3: DVec3::new(l.a1, 0.0, l.d1 + l.a2),
            roll_start: DVec3::new(l.a1 + 0.25 * l.d4, 0.0, z4),
            wrist: DVec3::new(l.a1 + l.d4, 0.0, z4),
            flange_x: l.a1 + l.d4 + l.d6,
        }
    }

    fn bounds_of(m: &Mesh) -> Aabb {
        m.bounds().expect("a shell mesh has vertices")
    }

    fn union_of<'a>(meshes: impl IntoIterator<Item = &'a Mesh>) -> Aabb {
        meshes
            .into_iter()
            .map(bounds_of)
            .reduce(Aabb::union)
            .expect("at least one mesh")
    }

    /// `p` lies inside `b`, at least `margin` mm away from every face.
    fn holds(b: Aabb, p: DVec3, margin: f64) -> bool {
        let (min, max) = (b.min.as_dvec3(), b.max.as_dvec3());
        (0..3).all(|k| min[k] + margin <= p[k] && p[k] <= max[k] - margin)
    }

    /// The boxes share no point (touching counts as sharing).
    fn apart(a: Aabb, b: Aabb) -> bool {
        (0..3).any(|k| a.max[k] < b.min[k] || b.max[k] < a.min[k])
    }

    /// Why `m` is not a convex solid, or `Ok`: for the plane of every
    /// triangle, every vertex of the mesh lies on one side of it within
    /// 1e-3 mm, whichever way the triangle is wound. Computed in `f64` from
    /// the mesh's `f32` vertices.
    fn convex_check(m: &Mesh) -> Result<(), String> {
        const FLAT_MM: f64 = 1e-3;
        let points: Vec<DVec3> = m.positions().iter().map(|p| p.as_dvec3()).collect();
        for (i, tri) in m.triangles().iter().enumerate() {
            let [a, b, c] = (*tri).map(|v| points[v as usize]);
            let normal = (b - a).cross(c - a);
            if normal.length() < 1e-6 {
                return Err(format!("triangle {i} has no area"));
            }
            let normal = normal.normalize();
            let (mut below, mut above) = (0.0_f64, 0.0_f64);
            for p in &points {
                let h = normal.dot(*p - a);
                below = below.min(h);
                above = above.max(h);
            }
            if below < -FLAT_MM && above > FLAT_MM {
                return Err(format!(
                    "triangle {i} has vertices on both sides of its plane \
                     ({below:.4} mm and {above:.4} mm)"
                ));
            }
        }
        Ok(())
    }

    /// Volume enclosed by the mesh, positive when its triangles face outward.
    fn signed_volume(m: &Mesh) -> f64 {
        (0..m.triangle_count())
            .filter_map(|i| m.triangle(i))
            .map(|t| {
                let [a, b, c] = t.map(|p| p.as_dvec3());
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    #[test]
    fn shells_are_finite_and_bounded() {
        for d in catalog() {
            let shells = shells(d);
            for (i, shell) in shells.iter().enumerate() {
                assert!(shell.triangle_count() > 0, "{} shell {i} is empty", d.name);
                assert!(
                    shell.positions().iter().all(|p| p.is_finite()),
                    "{} shell {i} has a non-finite vertex",
                    d.name
                );
            }
            let all = union_of(&shells);
            let (min, max) = (all.min.as_dvec3(), all.max.as_dvec3());
            let (s, at) = (d.shell, landmarks(d));

            // Nothing below the mounting surface; the foot stands on it.
            assert!(min.z >= 0.0, "{}: lowest z {}", d.name, min.z);
            assert!(min.z < 1e-3, "{}: the foot floats at z {}", d.name, min.z);
            // The foremost point is the flange face, exactly.
            assert!(
                (max.x - at.flange_x).abs() < 1e-3,
                "{}: foremost x {} against the flange face {}",
                d.name,
                max.x,
                at.flange_x
            );
            // Nothing above the drawing's overall height, and the housing
            // reaches it.
            assert!(max.z <= s.housing_top_z + 1.0, "{}: top {}", d.name, max.z);
            assert!(
                (max.z - s.housing_top_z).abs() < 1e-3,
                "{}: top {} against the overall height {}",
                d.name,
                max.z,
                s.housing_top_z
            );
            // Nothing behind the base's rear edge or the housing's rear.
            let rear = s.base_min_x.min(s.housing_rear_x);
            assert!(min.x >= rear - 1.0, "{}: rearmost x {}", d.name, min.x);
            assert!(
                (min.x - rear).abs() < 1e-3,
                "{}: rearmost x {} against {rear}",
                d.name,
                min.x
            );
            // The arm is drawn symmetric about the plane y = 0.
            assert!((min.y + max.y).abs() < 1e-3, "{}: y {min} {max}", d.name);

            // The upper-arm housing spans from its drawn rear to the start
            // of the rolling forearm, up to the overall height.
            let link3 = bounds_of(&shells[3]);
            assert!(
                (f64::from(link3.min.x) - s.housing_rear_x.min(d.links.a1 - s.elbow_r)).abs()
                    < 1e-3,
                "{}: housing rear {}",
                d.name,
                link3.min.x
            );
            // The base keeps the drawing's footprint depth at the rear and
            // its width is at least the footprint's.
            let base = bounds_of(&shells[0]);
            assert!((f64::from(base.min.x) - s.base_min_x).abs() < 1e-3);
            assert!(f64::from(base.max.y) >= s.base_half_y - 1e-3);
        }
    }

    #[test]
    fn each_link_shell_holds_its_joints() {
        // Inside, with at least this much shell around the point.
        const MARGIN_MM: f64 = 1.0;
        for d in catalog() {
            let shells = shells(d);
            let at = landmarks(d);
            let b = |i: usize| bounds_of(&shells[i]);
            let inside = |i: usize, p: DVec3, what: &str| {
                assert!(
                    holds(b(i), p, MARGIN_MM),
                    "{}: shell {i} ({:?}) does not hold {what} {p}",
                    d.name,
                    b(i)
                );
            };
            // Link 1 carries axis 2.
            inside(1, at.axis2, "axis 2");
            // Link 2 runs from axis 2 to axis 3.
            inside(2, at.axis2, "axis 2");
            inside(2, at.axis3, "axis 3");
            // Link 3 runs from axis 3 to the start of the rolling forearm.
            inside(3, at.axis3, "axis 3");
            inside(3, at.roll_start, "the start of the axis-4 line");
            // Link 4's fork and link 5's drum surround the wrist centre.
            inside(4, at.wrist, "the wrist centre");
            inside(5, at.wrist, "the wrist centre");
            // Link 4 begins where link 3 hands over, not before.
            assert!(
                (f64::from(b(4).min.x) - at.roll_start.x).abs() < 1e-3,
                "{}: forearm starts at {}",
                d.name,
                b(4).min.x
            );
            // Link 6 lies in front of the wrist centre and ends at the
            // flange face.
            assert!(
                (f64::from(b(6).max.x) - at.flange_x).abs() < 1e-3,
                "{}: link 6 ends at {} against the flange face {}",
                d.name,
                b(6).max.x,
                at.flange_x
            );
            assert!(f64::from(b(6).min.x) > at.wrist.x, "{}", d.name);
            // The base stays below axis 2.
            assert!(f64::from(b(0).max.z) < at.axis2.z, "{}", d.name);
        }
    }

    #[test]
    fn shell_triangle_budget() {
        for d in catalog() {
            let triangles: usize = shells(d).iter().map(Mesh::triangle_count).sum();
            assert!(
                triangles < 12_000,
                "{}: {triangles} triangles for one robot",
                d.name
            );
            // The pieces carry exactly the same triangles.
            let in_pieces: usize = shell_pieces(d)
                .iter()
                .flatten()
                .map(Mesh::triangle_count)
                .sum();
            assert_eq!(triangles, in_pieces, "{}", d.name);
        }
    }

    #[test]
    fn shell_pieces_are_convex() {
        for d in catalog() {
            for (i, pieces) in shell_pieces(d).iter().enumerate() {
                assert!(!pieces.is_empty(), "{} link {i} has no piece", d.name);
                for (k, piece) in pieces.iter().enumerate() {
                    let what = format!("{} link {i} piece {k}", d.name);
                    assert!(piece.positions().len() >= 4, "{what}: too few vertices");
                    let size = bounds_of(piece).size();
                    assert!(size.min_element() > 0.0, "{what}: flat bounds, size {size}");
                    if let Err(why) = convex_check(piece) {
                        panic!("{what} is not convex: {why}");
                    }
                    // A closed solid whose faces look outward (display).
                    assert!(signed_volume(piece) > 0.0, "{what}: faces look inward");
                }
            }
        }
    }

    #[test]
    fn the_convexity_check_refuses_a_merged_link() {
        // What `shell_pieces_are_convex` relies on, tried on a shape that is
        // not convex: a whole link 4 (tube and fork in one mesh). This is
        // also why collisions take the pieces and not the merged shells.
        let fork = &shells(&IRB4600_40_255)[4];
        let why = convex_check(fork).expect_err("a tube with a fork is not convex");
        assert!(why.contains("both sides"), "{why}");
        // And on a triangle without area.
        let sliver = Mesh::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::new(2.0, 0.0, 0.0), Vec3::Y],
            vec![[0, 1, 2], [0, 1, 3]],
        )
        .unwrap();
        let why = convex_check(&sliver).expect_err("a triangle on a line");
        assert!(why.contains("no area"), "{why}");
    }

    #[test]
    fn shells_merge_the_pieces() {
        for d in catalog() {
            let pieces = shell_pieces(d);
            let shells = shells(d);
            for (i, (shell, pieces)) in shells.iter().zip(&pieces).enumerate() {
                let what = format!("{} link {i}", d.name);
                // The pieces' vertices, one piece after the other.
                let positions: Vec<Vec3> = pieces
                    .iter()
                    .flat_map(|p| p.positions().iter().copied())
                    .collect();
                assert_eq!(
                    shell.positions().len(),
                    positions.len(),
                    "{what}: vertex count"
                );
                if let Some(v) =
                    (0..positions.len()).find(|&v| shell.positions()[v] != positions[v])
                {
                    panic!(
                        "{what}: vertex {v} is {} in the shell and {} in the pieces",
                        shell.positions()[v],
                        positions[v]
                    );
                }
                // The pieces' triangles, in the same order, corner for
                // corner.
                let corners: Vec<[Vec3; 3]> = pieces
                    .iter()
                    .flat_map(|p| (0..p.triangle_count()).filter_map(|t| p.triangle(t)))
                    .collect();
                let merged: Vec<[Vec3; 3]> = (0..shell.triangle_count())
                    .filter_map(|t| shell.triangle(t))
                    .collect();
                let count: usize = pieces.iter().map(Mesh::triangle_count).sum();
                assert_eq!(shell.triangle_count(), count, "{what}: triangle count");
                assert_eq!(merged.len(), count, "{what}: a triangle is out of range");
                if let Some(t) = (0..count).find(|&t| merged[t] != corners[t]) {
                    panic!(
                        "{what}: triangle {t} is {:?} in the shell and {:?} in the pieces",
                        merged[t], corners[t]
                    );
                }
                // Same extent.
                assert_eq!(bounds_of(shell), union_of(pieces), "{what}");
                // A merged shell brings no outline: its edges are drawn
                // like those of its pieces.
                assert!(shell.outline().is_none(), "{what}");
            }
        }
    }

    #[test]
    fn links_that_are_not_neighbours_are_apart_at_the_zero_pose() {
        // Neighbouring links share their joint and overlap there. Any other
        // two shells must not touch when the robot stands at zero, or a
        // collision check would start with a contact inside the robot.
        for d in catalog() {
            let shells = shells(d);
            for i in 0..shells.len() {
                for k in (i + 2)..shells.len() {
                    let (a, b) = (bounds_of(&shells[i]), bounds_of(&shells[k]));
                    assert!(
                        apart(a, b),
                        "{}: shells {i} and {k} overlap at zero: {a:?} {b:?}",
                        d.name
                    );
                }
            }
        }
    }

    #[test]
    fn the_wrist_fork_is_joined_to_the_forearm() {
        // Link 4 is tube, fork back, plate, plate. The plates stand beside
        // the wrist drum, further from the axis than the radius of the
        // tube's end in every catalog robot, so the tube alone does not
        // reach them: the fork's back has to lie across the tube's end and
        // run into both plates, or the plates would hang in the air.
        for d in catalog() {
            let pieces = shell_pieces(d);
            let [tube, back, left, right] = pieces[4].as_slice() else {
                panic!("{}: link 4 has {} pieces", d.name, pieces[4].len());
            };
            let (tube, back) = (bounds_of(tube), bounds_of(back));
            let s = d.shell;
            let tube_end = DVec3::new(
                f64::from(tube.max.x),
                0.0,
                d.links.d1 + d.links.a2 + d.links.a3,
            );
            assert!(
                (tube_end.x - (d.links.a1 + d.links.d4 - 1.2 * s.wrist_r)).abs() < 1e-3,
                "{}: tube ends at {}",
                d.name,
                tube_end.x
            );
            // The back holds the centre of the tube's end face (on its front
            // face in x, well inside in y and z) ...
            let (min, max) = (back.min.as_dvec3(), back.max.as_dvec3());
            assert!(
                min.x < tube_end.x - 1.0 && (max.x - tube_end.x).abs() < 1e-3,
                "{}: fork back x {}..{} against the tube end {}",
                d.name,
                min.x,
                max.x,
                tube_end.x
            );
            assert!(
                min.y < -s.forearm_r.1 && s.forearm_r.1 < max.y,
                "{}: fork back y {}..{} is narrower than the tube end (radius {})",
                d.name,
                min.y,
                max.y,
                s.forearm_r.1
            );
            assert!(
                min.z < tube_end.z && tube_end.z < max.z,
                "{}: fork back z {}..{} misses the axis-4 line at {}",
                d.name,
                min.z,
                max.z,
                tube_end.z
            );
            // ... and shares a volume with each plate.
            for (side, plate) in [("left", left), ("right", right)] {
                let plate = bounds_of(plate);
                let shared = plate.max.min(back.max) - plate.min.max(back.min);
                assert!(
                    shared.min_element() > 1.0,
                    "{}: the {side} plate and the fork's back share {shared}",
                    d.name
                );
                // The plates reach past the wrist centre.
                assert!(
                    f64::from(plate.max.x) > d.links.a1 + d.links.d4,
                    "{}: the {side} plate ends at {} before the wrist centre",
                    d.name,
                    plate.max.x
                );
            }
        }
    }

    #[test]
    fn shells_come_from_the_description_alone() {
        // Two variants with the same links and envelope get the same shells.
        assert!(
            shells(&IRB4600_60_205) == shells(&IRB4600_45_205),
            "the IRB 4600-60/2.05 and -45/2.05 are drawn differently"
        );
        // A longer flange offset moves link 6, and only what hangs on it:
        // the base and links 1 to 4 do not move.
        let longer = RobotDescription {
            links: ArmLinks {
                d6: IRB1200_7_07.links.d6 + 25.0,
                ..IRB1200_7_07.links
            },
            ..IRB1200_7_07
        };
        let (was, now) = (shells(&IRB1200_7_07), shells(&longer));
        for i in 0..5 {
            assert!(was[i] == now[i], "shell {i} moved with the flange offset");
        }
        assert!(was[5] != now[5], "link 5's stub did not follow the flange");
        let face = |s: &[Mesh; 7]| f64::from(bounds_of(&s[6]).max.x);
        assert!(
            (face(&now) - face(&was) - 25.0).abs() < 1e-3,
            "flange face at {} then {}",
            face(&was),
            face(&now)
        );
    }

    /// `broken` (a description changed from the IRB 1200-7/0.7) still gives
    /// every piece of every link, each with as many vertices as the catalog
    /// robot's, all of them finite numbers, and `shells` merges them all.
    fn assert_all_pieces_finite(broken: &RobotDescription, what: &str) {
        let good = shell_pieces(&IRB1200_7_07);
        let pieces = shell_pieces(broken);
        let shells = shells(broken);
        for (i, (shell, pieces)) in shells.iter().zip(&pieces).enumerate() {
            assert_eq!(pieces.len(), good[i].len(), "link {i} with {what}");
            for (k, (piece, model)) in pieces.iter().zip(&good[i]).enumerate() {
                assert_eq!(
                    piece.positions().len(),
                    model.positions().len(),
                    "link {i} piece {k} with {what}"
                );
                assert!(
                    piece.positions().iter().all(|p| p.is_finite()),
                    "link {i} piece {k} with {what}"
                );
            }
            let vertices: usize = pieces.iter().map(|p| p.positions().len()).sum();
            assert_eq!(shell.positions().len(), vertices, "link {i} with {what}");
            assert!(
                shell.positions().iter().all(|p| p.is_finite()),
                "link {i} with {what}"
            );
        }
    }

    #[test]
    fn a_description_with_broken_numbers_still_gives_finite_shells() {
        // Not a catalog entry: whoever builds a description by hand may put
        // anything in it. The shells are then meaningless, but every vertex
        // is a finite number and all seven shells have all their pieces.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300] {
            let broken = RobotDescription {
                links: ArmLinks {
                    d1: bad,
                    d4: bad,
                    ..IRB1200_7_07.links
                },
                shell: ShellSpec {
                    base_min_x: bad,
                    wrist_r: bad,
                    housing_top_z: bad,
                    ..IRB1200_7_07.shell
                },
                ..IRB1200_7_07
            };
            assert_all_pieces_finite(&broken, &format!("{bad}"));
        }
    }

    #[test]
    fn numbers_too_large_for_a_mesh_still_give_finite_shells() {
        // Numbers that are finite, and still finite as the f32 a mesh stores,
        // but so large that the sums and products behind a piece overflow:
        // two ends 2e38 to each side of a joint are 4e38 apart, and the
        // square of a length of 1e20 is 1e40, both past the largest f32.
        // Each number of the description is tried alone, then all together.
        type Set = fn(&mut RobotDescription, f64);
        let fields: [(&str, Set); 20] = [
            ("d1", |d, v| d.links.d1 = v),
            ("a1", |d, v| d.links.a1 = v),
            ("a2", |d, v| d.links.a2 = v),
            ("a3", |d, v| d.links.a3 = v),
            ("d4", |d, v| d.links.d4 = v),
            ("d6", |d, v| d.links.d6 = v),
            ("base_min_x", |d, v| d.shell.base_min_x = v),
            ("base_max_x", |d, v| d.shell.base_max_x = v),
            ("base_half_y", |d, v| d.shell.base_half_y = v),
            ("foot_h", |d, v| d.shell.foot_h = v),
            ("turret_r", |d, v| d.shell.turret_r = v),
            ("shoulder_r", |d, v| d.shell.shoulder_r = v),
            ("lower_arm_r", |d, v| d.shell.lower_arm_r = (v, v)),
            ("elbow_r", |d, v| d.shell.elbow_r = v),
            ("housing_top_z", |d, v| d.shell.housing_top_z = v),
            ("housing_rear_x", |d, v| d.shell.housing_rear_x = v),
            ("forearm_r", |d, v| d.shell.forearm_r = (v, v)),
            ("wrist_r", |d, v| d.shell.wrist_r = v),
            ("flange_r", |d, v| d.shell.flange_r = v),
            ("every number", |_, _| {}),
        ];
        for bad in [1e20, -1e20, 1e30, 2e38, -2e38, 3.3e38] {
            for (name, set) in &fields {
                let mut broken = IRB1200_7_07;
                if *name == "every number" {
                    for (_, set) in &fields {
                        set(&mut broken, bad);
                    }
                } else {
                    set(&mut broken, bad);
                }
                assert_all_pieces_finite(&broken, &format!("{name} = {bad}"));
            }
        }
    }
}
