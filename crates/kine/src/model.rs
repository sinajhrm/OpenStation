//! Robot model data: joint axes, limits, speeds — verified constants only.
//!
//! The numbers of the built-in robots live in the robot catalog,
//! [`station_model::robots`], each next to its source document per
//! `docs/references.md`; [`RobotModel::from_description`] turns a catalog
//! entry into the kinematic model. Anything not verifiable is marked
//! `// ASSUMPTION:` and logged in `docs/decisions.md`.

use glam::{DQuat, DVec3};
use station_model::robots::{self, RobotDescription};
use station_model::scene::Pose;

/// One revolute joint at the zero (calibration) pose, in the robot base frame.
///
/// Together the six entries are the screw axes of a product-of-exponentials
/// model: joint `i` rotates the distal part of the robot about the line
/// through [`JointAxis::anchor`] along [`JointAxis::direction`], right-hand
/// rule, by the joint angle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointAxis {
    /// Unit direction of the positive rotation axis.
    pub direction: DVec3,
    /// A point the axis passes through (mm).
    pub anchor: DVec3,
}

/// Motion limits of one joint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointLimit {
    /// Smallest legal angle (rad).
    pub min: f64,
    /// Largest legal angle (rad).
    pub max: f64,
    /// Maximum speed (rad/s).
    pub max_speed: f64,
}

impl JointLimit {
    /// Whether `angle` lies within the limit, with a small tolerance for
    /// values produced by floating-point math exactly at a bound.
    #[must_use]
    pub fn contains(&self, angle: f64) -> bool {
        const EPS: f64 = 1e-9;
        angle >= self.min - EPS && angle <= self.max + EPS
    }
}

/// Link parameters of a 6R arm with an in-plane shoulder offset and an
/// elbow-offset spherical wrist (axes 4, 5, 6 intersect in one point, the
/// wrist center). This is the structure of the IRB 4600 family and most
/// 6-axis industrial arms; [`crate::ik`] solves it in closed form.
///
/// All values in mm, measured at the zero pose:
///
/// ```text
///         d4      d6
///       ●────────◆──▶   ◆ = wrist center, ▶ = flange (faces +X)
///    a3 │
///       ● axis 3
///       │
///    a2 │  (lower arm, vertical at zero)
///       │
///       ● axis 2
///    d1 │◀ a1 ▶ (axis 2 sits a1 forward of the axis-1 line)
///   ────┴──── base, Z up along axis 1
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OffsetWristParams {
    /// Base height: Z of axis 2 above the base frame origin.
    pub d1: f64,
    /// Horizontal (radial, +X at zero) offset from axis 1 to axis 2.
    pub a1: f64,
    /// Lower-arm length: axis 2 to axis 3.
    pub a2: f64,
    /// Elbow offset: axis 3 up (+Z at zero) to the axis-4 line.
    pub a3: f64,
    /// Upper-arm length: from above axis 3 along the axis-4 line (+X at
    /// zero) to the wrist center.
    pub d4: f64,
    /// Wrist center to mounting-flange face along the flange normal.
    pub d6: f64,
}

impl OffsetWristParams {
    /// Length of the elbow→wrist-center segment, `√(a3² + d4²)`.
    #[must_use]
    pub fn l2(&self) -> f64 {
        self.a3.hypot(self.d4)
    }

    /// Angle from vertical of the elbow→wrist-center segment at zero pose,
    /// `atan2(d4, a3)`.
    #[must_use]
    pub fn chi(&self) -> f64 {
        self.d4.atan2(self.a3)
    }

    /// Wrist-center position at the zero pose.
    #[must_use]
    pub fn wrist_center_zero(&self) -> DVec3 {
        DVec3::new(self.a1 + self.d4, 0.0, self.d1 + self.a2 + self.a3)
    }
}

/// The kinematic family a model belongs to, carrying the family's closed-form
/// parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Family {
    /// See [`OffsetWristParams`].
    OffsetSphericalWrist(OffsetWristParams),
}

/// A serial 6-axis robot: geometry, limits, and the closed-form family.
#[derive(Clone, Debug, PartialEq)]
pub struct RobotModel {
    /// Display name, e.g. `IRB 4600-40/2.55`.
    pub name: String,
    /// The six joints, proximal to distal, at the zero pose.
    pub joints: [JointAxis; 6],
    /// Per-joint limits and speeds.
    pub limits: [JointLimit; 6],
    /// Mounting-flange pose at the zero pose (base frame).
    pub flange_zero: Pose,
    /// Closed-form parameters for [`crate::ik`].
    pub family: Family,
    /// Maximum Cartesian TCP acceleration in controlled motion at nominal
    /// load (mm/s²), from the robot's product specification. Planners must
    /// never exceed it; they normally plan well below it (see
    /// [`crate::path::PLANNING_TCP_ACCEL`]).
    pub max_tcp_accel: f64,
}

impl RobotModel {
    /// Build an offset-spherical-wrist model from its link parameters.
    ///
    /// Axis conventions (base frame, zero pose) — verified for ABB 6-axis
    /// robots from 3HAC032885-001 rev AK §1.4.4.2 (calibration movement
    /// directions, "the positive direction is the same for all 6-axis
    /// robots"): axis 1 rotates about +Z (counter-clockwise seen from
    /// above); axes 2, 3 and 5 rotate about +Y (positive tips the arm
    /// forward / the forearm and flange down); axes 4 and 6 rotate about
    /// the forearm/flange line (+X at zero).
    ///
    /// // ASSUMPTION: A14 — the figure's arrows for axes 4 and 6 are too
    /// // small to read a sign from; right-hand rotation about the outgoing
    /// // (+X at zero) axis is assumed (docs/decisions.md).
    #[must_use]
    pub fn offset_spherical_wrist(
        name: impl Into<String>,
        p: OffsetWristParams,
        limits: [JointLimit; 6],
        max_tcp_accel: f64,
    ) -> Self {
        let wrist = p.wrist_center_zero();
        let joints = [
            JointAxis {
                direction: DVec3::Z,
                anchor: DVec3::ZERO,
            },
            JointAxis {
                direction: DVec3::Y,
                anchor: DVec3::new(p.a1, 0.0, p.d1),
            },
            JointAxis {
                direction: DVec3::Y,
                anchor: DVec3::new(p.a1, 0.0, p.d1 + p.a2),
            },
            JointAxis {
                direction: DVec3::X,
                anchor: DVec3::new(p.a1, 0.0, wrist.z),
            },
            JointAxis {
                direction: DVec3::Y,
                anchor: wrist,
            },
            JointAxis {
                direction: DVec3::X,
                anchor: wrist,
            },
        ];
        // Flange frame at zero: Z out of the flange (+X world), Y = +Y
        // world, X down (−Z world) — a +90° rotation about +Y.
        // ASSUMPTION: A16 — ABB's tool0 orientation convention still has to
        // be verified against controller data; this choice is self-consistent
        // within OpenStation (docs/decisions.md).
        let flange_zero = Pose {
            translation: DVec3::new(p.a1 + p.d4 + p.d6, 0.0, wrist.z),
            rotation: DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2),
        };
        Self {
            name: name.into(),
            joints,
            limits,
            flange_zero,
            family: Family::OffsetSphericalWrist(p),
            max_tcp_accel,
        }
    }

    /// Per-axis angular acceleration used for planning (rad/s²).
    ///
    /// // ASSUMPTION: A25 — axis accelerations are not published in the
    /// // product specification; each axis is modeled as ramping to its
    /// // maximum speed in 0.25 s (docs/decisions.md). Upgrade path:
    /// // identify real ramps from controller logs over RWS (M6).
    #[must_use]
    pub fn axis_accel(&self, axis: usize) -> f64 {
        self.limits[axis].max_speed / 0.25
    }

    /// The model of a robot from the catalog
    /// ([`station_model::robots`]): the description's link lengths, working
    /// ranges (degrees to radians), axis speeds and maximum TCP acceleration
    /// (m/s² to mm/s²), with the axis conventions of
    /// [`RobotModel::offset_spherical_wrist`]. The model's name is the
    /// description's [`RobotDescription::name`].
    ///
    /// Every catalog robot is an offset-spherical-wrist arm, so every one
    /// inherits the open assumptions of that constructor and of this crate:
    /// A14 (sign of axes 4 and 6), A16 (flange frame), A17 (`cfx` mapping in
    /// [`crate::ik::conf_data`]) and A25 (axis ramps, [`Self::axis_accel`]).
    /// They were logged for the IRB 4600-40/2.55 and hold for all catalog
    /// models until a controller settles them (`docs/decisions.md`).
    #[must_use]
    pub fn from_description(d: &RobotDescription) -> Self {
        let links = OffsetWristParams {
            d1: d.links.d1,
            a1: d.links.a1,
            a2: d.links.a2,
            a3: d.links.a3,
            d4: d.links.d4,
            d6: d.links.d6,
        };
        let limits = d.axes.map(|axis| JointLimit {
            min: axis.min_deg.to_radians(),
            max: axis.max_deg.to_radians(),
            max_speed: axis.max_speed_deg_s.to_radians(),
        });
        Self::offset_spherical_wrist(d.name, links, limits, d.max_tcp_accel_m_s2 * 1000.0)
    }

    /// IRB 4600-40/2.55 (40 kg payload, 2.55 m reach) on IRC5: the model of
    /// [`robots::IRB4600_40_255`], kept as a shorthand for the many callers
    /// that predate the catalog.
    ///
    /// Sources — ABB Product Specification IRB 4600, 3HAC032885-001 rev AK
    /// (reference log in `docs/decisions.md`):
    /// - Link dimensions: §1.4 dimension drawing, p. 16 — d1 = 495,
    ///   a1 = 175, a2 = 1095 (= working-range table dim D), a3 = 175,
    ///   d4 = 1270, d6 = 135. Cross-checked exactly against the independent
    ///   working-range table, §1.6.2 p. 63: A = d1+a2+√(a3²+d4²) = 2872,
    ///   E = a2+√(a3²+d4²)−a1 = 2202, F = a1+a2+√(a3²+d4²) = 2552.
    /// - Axis working ranges: §1.6.1 p. 62 (default ranges; axes 4 and 6
    ///   are ±400°).
    /// - Axis maximum speeds for the -40/2.55 variant: §1.6.3 p. 65.
    /// - Maximum TCP acceleration, controlled motion at nominal load:
    ///   49 m/s² (§1.5.5 p. 51; the table's value for the -40/2.55).
    #[must_use]
    pub fn irb4600_40_255() -> Self {
        Self::from_description(&robots::IRB4600_40_255)
    }

    /// The family parameters when this model is an offset-spherical-wrist
    /// arm.
    #[must_use]
    pub fn offset_wrist_params(&self) -> Option<&OffsetWristParams> {
        match &self.family {
            Family::OffsetSphericalWrist(p) => Some(p),
        }
    }

    /// Whether every joint of `joints` is within its limits.
    #[must_use]
    pub fn within_limits(&self, joints: &[f64; 6]) -> bool {
        self.limits
            .iter()
            .zip(joints.iter())
            .all(|(l, &a)| l.contains(a))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn irb4600_constants_cross_check() {
        // The working-range table (3HAC032885-001 rev AK p. 63) is an
        // independent source for derived lengths; the drawing's dimensions
        // must reproduce it.
        let model = RobotModel::irb4600_40_255();
        let p = model.offset_wrist_params().unwrap();
        let l2 = p.l2();
        assert!((p.d1 + p.a2 + l2 - 2872.0).abs() < 0.5, "dim A");
        assert!((p.a2 + l2 - p.a1 - 2202.0).abs() < 0.5, "dim E");
        assert!((p.a1 + p.a2 + l2 - 2552.0).abs() < 0.5, "dim F");
    }

    #[test]
    fn from_description_reproduces_irb4600_40_255_bit_for_bit() {
        // The literals below are the IRB 4600-40/2.55 constructor as it was
        // written before the catalog existed. The model built from the
        // catalog entry must equal it in every bit, so no caller of
        // `irb4600_40_255()` sees a different robot.
        let deg = f64::to_radians;
        let p = OffsetWristParams {
            d1: 495.0,
            a1: 175.0,
            a2: 1095.0,
            a3: 175.0,
            d4: 1270.0,
            d6: 135.0,
        };
        let limit = |min: f64, max: f64, speed: f64| JointLimit {
            min: deg(min),
            max: deg(max),
            max_speed: deg(speed),
        };
        let limits = [
            limit(-180.0, 180.0, 175.0),
            limit(-90.0, 150.0, 175.0),
            limit(-180.0, 75.0, 175.0),
            limit(-400.0, 400.0, 250.0),
            limit(-125.0, 120.0, 250.0),
            limit(-400.0, 400.0, 360.0),
        ];
        let want = RobotModel::offset_spherical_wrist("IRB 4600-40/2.55", p, limits, 49_000.0);
        let got = RobotModel::from_description(&robots::IRB4600_40_255);

        let vec_bits = |v: DVec3| v.to_array().map(f64::to_bits);
        assert_eq!(got.name, "IRB 4600-40/2.55");
        for i in 0..6 {
            assert_eq!(
                vec_bits(got.joints[i].direction),
                vec_bits(want.joints[i].direction),
                "axis {} direction",
                i + 1
            );
            assert_eq!(
                vec_bits(got.joints[i].anchor),
                vec_bits(want.joints[i].anchor),
                "axis {} anchor",
                i + 1
            );
            let (g, w) = (got.limits[i], want.limits[i]);
            assert_eq!(g.min.to_bits(), w.min.to_bits(), "axis {} min", i + 1);
            assert_eq!(g.max.to_bits(), w.max.to_bits(), "axis {} max", i + 1);
            assert_eq!(
                g.max_speed.to_bits(),
                w.max_speed.to_bits(),
                "axis {} speed",
                i + 1
            );
        }
        assert_eq!(
            vec_bits(got.flange_zero.translation),
            vec_bits(want.flange_zero.translation)
        );
        assert_eq!(
            got.flange_zero.rotation.to_array().map(f64::to_bits),
            want.flange_zero.rotation.to_array().map(f64::to_bits)
        );
        let Family::OffsetSphericalWrist(g) = got.family;
        for (name, g, w) in [
            ("d1", g.d1, 495.0_f64),
            ("a1", g.a1, 175.0),
            ("a2", g.a2, 1095.0),
            ("a3", g.a3, 175.0),
            ("d4", g.d4, 1270.0),
            ("d6", g.d6, 135.0),
        ] {
            assert_eq!(g.to_bits(), w.to_bits(), "{name}");
        }
        assert_eq!(got.max_tcp_accel.to_bits(), 49_000.0_f64.to_bits());
        // And the shorthand is that same model.
        assert_eq!(RobotModel::irb4600_40_255(), want);
    }

    #[test]
    fn from_description_converts_units_for_every_catalog_model() {
        for d in robots::catalog() {
            let m = RobotModel::from_description(d);
            assert_eq!(m.name, d.name);
            let p = m.offset_wrist_params().unwrap();
            assert_eq!(
                (p.d1, p.a1, p.a2, p.a3, p.d4, p.d6),
                (
                    d.links.d1, d.links.a1, d.links.a2, d.links.a3, d.links.d4, d.links.d6
                ),
                "{}",
                d.name
            );
            for (limit, axis) in m.limits.iter().zip(d.axes.iter()) {
                assert!((limit.min.to_degrees() - axis.min_deg).abs() < 1e-9);
                assert!((limit.max.to_degrees() - axis.max_deg).abs() < 1e-9);
                assert!((limit.max_speed.to_degrees() - axis.max_speed_deg_s).abs() < 1e-9);
            }
            // m/s² in the catalog, mm/s² in the model.
            assert!((m.max_tcp_accel - d.max_tcp_accel_m_s2 * 1000.0).abs() < 1e-9);
            assert!(m.max_tcp_accel >= 35_000.0, "{}", d.name);
            // The home position is a legal posture of the model.
            assert!(
                m.within_limits(&d.home_deg.map(f64::to_radians)),
                "{}",
                d.name
            );
        }
    }

    #[test]
    fn irb4600_variants_match_working_range_table() {
        // 3HAC032885-001 rev AK p. 63, working range of the wrist centre:
        // positions A, E and F per variant (mm). With L2 = √(a3² + d4²):
        // A = d1 + a2 + L2, E = a2 + L2 − a1, F = a1 + a2 + L2. The table is
        // an independent source for the drawing's link lengths.
        let table = [
            (&robots::IRB4600_60_205, 2371.0, 1701.0, 2051.0),
            (&robots::IRB4600_45_205, 2371.0, 1701.0, 2051.0),
            (&robots::IRB4600_40_255, 2872.0, 2202.0, 2552.0),
            (&robots::IRB4600_20_250, 2833.0, 2163.0, 2513.0),
        ];
        for (d, a, e, f) in table {
            let model = RobotModel::from_description(d);
            let p = model.offset_wrist_params().unwrap();
            let l2 = p.l2();
            assert!((p.d1 + p.a2 + l2 - a).abs() < 0.5, "{} dim A", d.name);
            assert!((p.a2 + l2 - p.a1 - e).abs() < 0.5, "{} dim E", d.name);
            assert!((p.a1 + p.a2 + l2 - f).abs() < 0.5, "{} dim F", d.name);
        }
    }

    #[test]
    fn limits_contain_zero_pose() {
        let model = RobotModel::irb4600_40_255();
        assert!(model.within_limits(&[0.0; 6]));
        assert!(!model.within_limits(&[0.0, 0.0, f64::to_radians(76.0), 0.0, 0.0, 0.0]));
    }

    #[test]
    fn flange_zero_matches_drawing() {
        // Flange at (a1+d4+d6, 0, d1+a2+a3) = (1580, 0, 1765); flange Z
        // along world +X (p. 16: axis-4 line height 1765 = 495+1095+175).
        let model = RobotModel::irb4600_40_255();
        let f = model.flange_zero;
        assert!((f.translation - DVec3::new(1580.0, 0.0, 1765.0)).length() < 1e-9);
        let z_world = f.rotation * DVec3::Z;
        assert!((z_world - DVec3::X).length() < 1e-12);
        let x_world = f.rotation * DVec3::X;
        assert!((x_world - DVec3::NEG_Z).length() < 1e-12);
    }
}
