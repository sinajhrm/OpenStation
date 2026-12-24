//! The robot base frame from a RobotWare 6 `MOC.cfg` (topic Motion, type
//! `ROBOT`), read-only.
//!
//! Sources (docs/decisions.md, package M7-a4):
//!
//! - The base frame is a parameter of the type Robot in the Motion topic:
//!   Base Frame x, y, z, q1..q4 and Moved by (*Technical reference manual -
//!   System parameters*, 3HAC050948-001 rev AD, p. 478). Normally it
//!   coincides with the world frame; "the programmed positions are always
//!   related to the world frame" (same page).
//! - Position in meters, each in -1000..1000 (p. 811); each quaternion
//!   component in -1..1 (p. 812); q1 is the scalar part (p. 478 figure:
//!   floor mounted is `1,0,0,0`).
//! - The cfg attribute names: `base_frame_pos_x|y|z`,
//!   `base_frame_orient_u0..u3` (u0 = q1) and `base_frame_moved_by`;
//!   "Default=0" in the `base_frame_pos_x` and `base_frame_orient_u0` rows
//!   (*Application manual - Additional axes and standalone controller*,
//!   3HAC051016-001 rev N, sec. 8.18, pp. 138-139). An older
//!   manual (*Product manual FlexMT*, 3HAC051768-001, p. 62) spells the
//!   position `base_frame_x|y|z`; both spellings are read, the first one
//!   winning.
//! - A parameter at its default value is not written in the file
//!   (System parameters, p. 34-35).
//!
//! ASSUMPTION: A-moc. The attribute table is headed "Parameters for
//! non-ABB robots"; that ABB robots' `ROBOT` instances use the same names
//! is assumed. The other numeric components (`base_frame_pos_y|z`,
//! `base_frame_orient_u1..u3`) are read the same way as the rows that
//! state "Default=0": a missing position or orientation component reads
//! as 0, and an instance that writes none of the four means no
//! rotation (1, 0, 0, 0): the manual says the base normally coincides with
//! the world frame, and (0, 0, 0, 0) is no rotation at all. Not verified
//! against a real `MOC.cfg` with a moved base.

use super::{CfgFile, CfgInstance};

/// How far from 1 the norm of the four written components may be before
/// the orientation is refused: an OpenStation tolerance, not an ABB one.
// ASSUMPTION: A-moc - room for components rounded to about 7 digits, as in
// the brief's example value 0.7071068; how many digits a real MOC.cfg
// writes is not sourced.
const UNIT_TOLERANCE: f64 = 1e-3;

/// Position limit in meters (System parameters, p. 811).
const POS_LIMIT_M: f64 = 1000.0;

/// One `ROBOT` instance's base frame.
#[derive(Debug, Clone, PartialEq)]
pub struct BaseFrame {
    /// The instance's `-name` (empty when it has none).
    pub robot: String,
    /// Position of the base in the world frame, meters.
    pub pos_m: [f64; 3],
    /// Orientation of the base in the world frame, `[w, x, y, z]` (w = q1 =
    /// u0), normalized.
    pub quat_wxyz: [f64; 4],
    /// `base_frame_moved_by`: the robot or single that moves the base.
    pub moved_by: Option<String>,
    /// Other attributes starting `base_frame` that are not read (and a
    /// second spelling of a position written next to the first).
    pub unread: Vec<String>,
    /// True when the instance writes at least one position or orientation
    /// attribute; false means every value is the default (base = world).
    pub written: bool,
}

/// Why a `ROBOT` instance's base frame cannot be used.
#[derive(Debug, Clone, PartialEq)]
pub enum BaseFrameError {
    /// The attribute's value is not a finite number (or has no value).
    NotFinite(String),
    /// The four orientation components are not a unit quaternion.
    BadQuaternion {
        /// The norm of the four values as written.
        norm: f64,
    },
    /// The attribute's value is outside its documented range.
    OutOfRange(String),
}

impl std::fmt::Display for BaseFrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFinite(attr) => write!(f, "{attr} is not a finite number"),
            Self::BadQuaternion { norm } => write!(
                f,
                "base_frame_orient_u0 to base_frame_orient_u3 are not a unit quaternion \
                 (their norm is {norm:.4}, not 1)"
            ),
            Self::OutOfRange(attr) => write!(f, "{attr} is outside its documented range"),
        }
    }
}

impl std::error::Error for BaseFrameError {}

/// Position attributes per axis: the Additional axes manual's name first,
/// the FlexMT manual's second.
const POSITION: [[&str; 2]; 3] = [
    ["base_frame_pos_x", "base_frame_x"],
    ["base_frame_pos_y", "base_frame_y"],
    ["base_frame_pos_z", "base_frame_z"],
];

/// Orientation attributes, u0 (= q1, the scalar) first.
const ORIENT: [&str; 4] = [
    "base_frame_orient_u0",
    "base_frame_orient_u1",
    "base_frame_orient_u2",
    "base_frame_orient_u3",
];

const MOVED_BY: &str = "base_frame_moved_by";

/// The base frame of every `ROBOT` instance of a `MOC.cfg`, in file order;
/// an instance whose values cannot be used comes back as its robot name and
/// the reason.
#[must_use]
pub fn robot_base_frames(moc: &CfgFile) -> Vec<Result<BaseFrame, (String, BaseFrameError)>> {
    moc.instances("ROBOT")
        .map(|inst| {
            let robot = inst.get("name").unwrap_or_default().to_owned();
            base_frame(inst, robot.clone()).map_err(|e| (robot, e))
        })
        .collect()
}

/// A number attribute: `None` when absent, an error when present but not a
/// finite number or outside `-limit..=limit`.
fn number(inst: &CfgInstance, attr: &str, limit: f64) -> Result<Option<f64>, BaseFrameError> {
    if !inst.has(attr) {
        return Ok(None);
    }
    let value = inst
        .get(attr)
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .ok_or_else(|| BaseFrameError::NotFinite(attr.to_owned()))?;
    if value.abs() > limit {
        return Err(BaseFrameError::OutOfRange(attr.to_owned()));
    }
    Ok(Some(value))
}

fn base_frame(inst: &CfgInstance, robot: String) -> Result<BaseFrame, BaseFrameError> {
    let mut unread = Vec::new();
    let mut written = false;
    let mut pos_m = [0.0; 3];
    for (slot, [first, second]) in pos_m.iter_mut().zip(POSITION) {
        let value = match number(inst, first, POS_LIMIT_M)? {
            Some(v) => {
                if inst.has(second) {
                    unread.push(second.to_owned());
                }
                Some(v)
            }
            None => number(inst, second, POS_LIMIT_M)?,
        };
        if let Some(v) = value {
            *slot = v;
            written = true;
        }
    }
    let mut u = [0.0; 4];
    let mut any_orient = false;
    for (slot, attr) in u.iter_mut().zip(ORIENT) {
        if let Some(v) = number(inst, attr, 1.0)? {
            *slot = v;
            any_orient = true;
        }
    }
    let quat_wxyz = if any_orient {
        written = true;
        let norm = u.iter().map(|c| c * c).sum::<f64>().sqrt();
        // The components are finite (checked above), so the norm is too.
        if (norm - 1.0).abs() > UNIT_TOLERANCE {
            return Err(BaseFrameError::BadQuaternion { norm });
        }
        u.map(|c| c / norm)
    } else {
        [1.0, 0.0, 0.0, 0.0]
    };
    let moved_by = inst.get(MOVED_BY).map(str::to_owned);
    let known = |k: &str| {
        POSITION.iter().flatten().any(|a| a.eq_ignore_ascii_case(k))
            || ORIENT.iter().any(|a| a.eq_ignore_ascii_case(k))
            || k.eq_ignore_ascii_case(MOVED_BY)
    };
    for (key, _) in &inst.attrs {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("base_frame")
            && !known(key)
            && !unread.iter().any(|u: &String| u.eq_ignore_ascii_case(key))
        {
            unread.push(key.clone());
        }
    }
    Ok(BaseFrame {
        robot,
        pos_m,
        quat_wxyz,
        moved_by,
        unread,
        written,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Synthetic text in the layout of ABB's own `moc.cfg` example
    /// (Additional axes manual, p. 74: a type line, indented `-attr value`
    /// pairs, `\` continuations). The robot name, robot type and every
    /// number are invented.
    fn moc(instances: &[&str]) -> CfgFile {
        let mut text = String::from("MOC:CFG_1.0:6:0::\n#\nROBOT:\n");
        for inst in instances {
            text.push('\n');
            text.push_str(inst);
            text.push('\n');
        }
        let f = CfgFile::parse(&text);
        assert!(f.unreadable.is_empty(), "{:?} in\n{text}", f.unreadable);
        f
    }

    fn one(instance: &str) -> Result<BaseFrame, (String, BaseFrameError)> {
        let mut all = robot_base_frames(&moc(&[instance]));
        assert_eq!(all.len(), 1);
        all.remove(0)
    }

    /// The angle of the rotation from `a` to `b` (radians), through atan2
    /// of the relative quaternion, so it is exact near zero on every
    /// platform.
    fn angle_between(a: [f64; 4], b: [f64; 4]) -> f64 {
        // conj(a) * b, scalar first.
        let [aw, ax, ay, az] = a;
        let [bw, bx, by, bz] = b;
        let w = aw * bw + ax * bx + ay * by + az * bz;
        let x = aw * bx - ax * bw - ay * bz + az * by;
        let y = aw * by + ax * bz - ay * bw - az * bx;
        let z = aw * bz - ax * by + ay * bx - az * bw;
        2.0 * (x * x + y * y + z * z).sqrt().atan2(w.abs())
    }

    const HALF: f64 = std::f64::consts::FRAC_1_SQRT_2;

    #[test]
    fn base_frame_read_meters_and_quaternion() {
        let b = one("      -name \"ROB_1\" -use_robot_type \"ROB1_X\"\\\n\
             \x20     -base_frame_pos_x 1.5 -base_frame_pos_y -0.25 -base_frame_pos_z 0.1\\\n\
             \x20     -base_frame_orient_u0 0.7071068 -base_frame_orient_u3 0.7071068")
        .unwrap();
        assert_eq!(b.robot, "ROB_1");
        assert_eq!(b.pos_m, [1.5, -0.25, 0.1]);
        // u1 and u2 missing, read as 0 (A-moc): 90 degrees about Z.
        assert!(angle_between(b.quat_wxyz, [HALF, 0.0, 0.0, HALF]) < 1e-12);
        let norm: f64 = b.quat_wxyz.iter().map(|c| c * c).sum::<f64>().sqrt();
        assert!((norm - 1.0).abs() < 1e-15, "normalized: {norm}");
        assert!(b.written);
        assert_eq!(b.moved_by, None);
        assert!(b.unread.is_empty());
    }

    #[test]
    fn absent_means_identity() {
        let b = one("      -name \"ROB_1\" -use_robot_type \"ROB1_X\"").unwrap();
        assert_eq!(b.pos_m, [0.0; 3]);
        assert_eq!(b.quat_wxyz, [1.0, 0.0, 0.0, 0.0]);
        assert!(!b.written);
        // A file without ROBOT instances lists nothing.
        let empty = CfgFile::parse("MOC:CFG_1.0:6:0::\n# no motion parameters\n");
        assert!(robot_base_frames(&empty).is_empty());
    }

    #[test]
    fn missing_components_default_to_zero() {
        // Only u3 written: u0 stays at its documented default 0, which is
        // 180 degrees about Z, a unit quaternion.
        let b = one("      -name \"ROB_1\" -base_frame_orient_u3 1").unwrap();
        assert_eq!(b.quat_wxyz, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(b.pos_m, [0.0; 3]);
        assert!(b.written);
        // One position axis only: the others are 0.
        let b = one("      -name \"ROB_1\" -base_frame_pos_y 2").unwrap();
        assert_eq!(b.pos_m, [0.0, 2.0, 0.0]);
        assert_eq!(b.quat_wxyz, [1.0, 0.0, 0.0, 0.0]);
        assert!(b.written);
    }

    #[test]
    fn non_unit_quaternion_refused() {
        let (robot, e) =
            one("      -name \"ROB_1\" -base_frame_orient_u0 1 -base_frame_orient_u3 1")
                .unwrap_err();
        assert_eq!(robot, "ROB_1");
        let BaseFrameError::BadQuaternion { norm } = e else {
            panic!("{e:?}");
        };
        assert!((norm - 2f64.sqrt()).abs() < 1e-12);
        let message = e.to_string();
        assert!(message.contains("base_frame_orient_u0"), "{message}");
        assert!(message.contains("1.4142"), "{message}");
        // All four written as zero is not a rotation either.
        let (_, e) = one(
            "      -name \"ROB_1\" -base_frame_orient_u0 0 -base_frame_orient_u1 0\\\n\
             \x20     -base_frame_orient_u2 0 -base_frame_orient_u3 0",
        )
        .unwrap_err();
        assert!(matches!(e, BaseFrameError::BadQuaternion { .. }), "{e:?}");
    }

    #[test]
    fn out_of_range_refused() {
        let (_, e) = one("      -name \"ROB_1\" -base_frame_pos_z 1000.5").unwrap_err();
        assert_eq!(e, BaseFrameError::OutOfRange("base_frame_pos_z".to_owned()));
        assert!(e.to_string().contains("base_frame_pos_z"), "{e}");
        // The limits themselves are inside the range.
        assert!(one("      -name \"ROB_1\" -base_frame_pos_x -1000").is_ok());
        let (_, e) = one("      -name \"ROB_1\" -base_frame_orient_u1 -1.5").unwrap_err();
        assert_eq!(
            e,
            BaseFrameError::OutOfRange("base_frame_orient_u1".to_owned())
        );
        // Not numbers at all, or not finite.
        let (_, e) = one("      -name \"ROB_1\" -base_frame_pos_x \"far\"").unwrap_err();
        assert_eq!(e, BaseFrameError::NotFinite("base_frame_pos_x".to_owned()));
        assert!(e.to_string().contains("base_frame_pos_x"), "{e}");
        let (_, e) = one("      -name \"ROB_1\" -base_frame_pos_y NaN").unwrap_err();
        assert_eq!(e, BaseFrameError::NotFinite("base_frame_pos_y".to_owned()));
        // A position written as a flag, with no value.
        let (_, e) =
            one("      -name \"ROB_1\" -base_frame_pos_y -base_frame_pos_z 0").unwrap_err();
        assert_eq!(e, BaseFrameError::NotFinite("base_frame_pos_y".to_owned()));
    }

    #[test]
    fn both_position_spellings_accepted() {
        let b =
            one("      -name \"ROB_1\" -base_frame_x 0.5 -base_frame_y -0.5 -base_frame_z 0.25")
                .unwrap();
        assert_eq!(b.pos_m, [0.5, -0.5, 0.25]);
        assert!(b.unread.is_empty(), "{:?}", b.unread);
        // Both written: the Additional axes manual's name wins and the other
        // is reported as not read.
        let b = one("      -name \"ROB_1\" -base_frame_pos_x 1 -base_frame_x 2").unwrap();
        assert_eq!(b.pos_m, [1.0, 0.0, 0.0]);
        assert_eq!(b.unread, ["base_frame_x"]);
        // Attribute names are compared without case.
        let b = one("      -name \"ROB_1\" -Base_Frame_Pos_X 0.75").unwrap();
        assert_eq!(b.pos_m, [0.75, 0.0, 0.0]);
    }

    #[test]
    fn unknown_base_frame_attribute_listed() {
        let b = one(
            "      -name \"ROB_1\" -base_frame_pos_x 1 -base_frame_coordinated \"X\"\\\n\
             \x20     -use_robot_calib \"r1_uncalib\"",
        )
        .unwrap();
        assert_eq!(b.unread, ["base_frame_coordinated"]);
        assert_eq!(b.pos_m, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn moved_by_reported() {
        let b = one("      -name \"ROB_1\" -base_frame_pos_x 1 -base_frame_moved_by \"TRACK_1\"")
            .unwrap();
        assert_eq!(b.moved_by.as_deref(), Some("TRACK_1"));
        assert!(b.unread.is_empty());
    }

    #[test]
    fn several_robots_listed() {
        let f = moc(&[
            "      -name \"ROB_1\" -base_frame_pos_x 1",
            "      -name \"ROB_2\" -base_frame_orient_u0 2",
            "      -name \"ROB_3\"",
        ]);
        let all = robot_base_frames(&f);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].as_ref().map(|b| b.robot.as_str()), Ok("ROB_1"));
        assert_eq!(
            all[1].as_ref().map_err(|(r, _)| r.as_str()).unwrap_err(),
            "ROB_2"
        );
        assert!(matches!(
            all[1],
            Err((_, BaseFrameError::OutOfRange(ref a))) if a == "base_frame_orient_u0"
        ));
        assert_eq!(all[2].as_ref().map(|b| b.written), Ok(false));
        // Instances of other types are not robots.
        let mixed = CfgFile::parse(
            "MOC:CFG_1.0:6:0::\nMECHANICAL_UNIT:\n\n      -name \"ROB_1\" -base_frame_pos_x 9\n",
        );
        assert!(robot_base_frames(&mixed).is_empty());
    }
}
