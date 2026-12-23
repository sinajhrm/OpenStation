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
//! position, the cosmetic [`ShellSpec`] envelopes and the way a backup's
//! product line names a robot.
//!
//! Not listed, on purpose: the IRB 1200-7/0.9 (PS IRB 1200 pp. 12, 39, 40
//! name it, but the document gives no dimension drawing, working range, speed
//! or acceleration for it) and the IRB 1200 Hygienic option (PS IRB 1200
//! p. 24: a longer flange; pp. 56, 60: other axis-5 range and speeds).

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

/// The envelope the approximate link shells are drawn from, in mm, robot base
/// frame, zero pose.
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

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
}
