//! Runtime values and the record shapes the engine understands.
//!
//! Every RAPID value reaching the engine is one of four forms: a number, a
//! boolean, a string, or an aggregate (records and arrays both; RAPID's
//! aggregate syntax is positional). Component access by name needs the
//! record's component order; user records come from the module's IR, and
//! the built-in record shapes below are verified from the RAPID
//! Instructions/Functions/Data-types manual 3HAC050917-001 rev AC (each
//! shape cites its section).

use glam::{DQuat, DVec3};
use station_model::scene::Pose;

/// One runtime value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// RAPID `num` (IEEE double semantics per ADR-006).
    Num(f64),
    /// RAPID `bool`.
    Bool(bool),
    /// RAPID `string`.
    Str(String),
    /// A record or array value, components/elements in order.
    Aggregate(Vec<Value>),
}

impl Value {
    /// Human word for error messages.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Num(_) => "num",
            Self::Bool(_) => "bool",
            Self::Str(_) => "string",
            Self::Aggregate(_) => "aggregate",
        }
    }

    /// The number inside, or an error naming what was there.
    pub fn as_num(&self) -> Result<f64, String> {
        match self {
            Self::Num(n) => Ok(*n),
            other => Err(format!("expected a num, got a {}", other.kind())),
        }
    }

    /// The boolean inside, or an error naming what was there.
    pub fn as_bool(&self) -> Result<bool, String> {
        match self {
            Self::Bool(b) => Ok(*b),
            other => Err(format!("expected a bool, got a {}", other.kind())),
        }
    }

    /// The string inside, or an error naming what was there.
    pub fn as_str(&self) -> Result<&str, String> {
        match self {
            Self::Str(s) => Ok(s),
            other => Err(format!("expected a string, got a {}", other.kind())),
        }
    }

    /// The aggregate items inside, or an error naming what was there.
    pub fn as_aggregate(&self) -> Result<&[Value], String> {
        match self {
            Self::Aggregate(items) => Ok(items),
            other => Err(format!("expected an aggregate, got a {}", other.kind())),
        }
    }
}

/// A record type's components, in declaration order, as
/// `(component name, component type name)` — both lowercase.
#[derive(Clone, Copy, Debug)]
pub struct RecordShape {
    /// Type name, lowercase (RAPID identity form).
    pub name: &'static str,
    /// `(name, type)` pairs, in order.
    pub components: &'static [(&'static str, &'static str)],
}

impl RecordShape {
    /// Position and type of a component, by name.
    #[must_use]
    pub fn component(&self, name: &str) -> Option<(usize, &'static str)> {
        self.components
            .iter()
            .position(|(n, _)| *n == name)
            .map(|i| (i, self.components[i].1))
    }
}

/// Built-in record shapes (3HAC050917-001 rev AC): `pos` §3.54, `orient`
/// §3.50 (q1 is the scalar component), `pose` §3.55, `confdata` §3.20,
/// `robjoint`/`extjoint`/`jointtarget` §3.26 (`robax.rax_1` spelling shown
/// in §2.30's example), `robtarget` §3.71, `speeddata` §3.75, `zonedata`
/// §3.102, `loaddata` §3.38 (structure visible in §3.87's `tool0`),
/// `tooldata` §3.87, `wobjdata` §3.99.
pub const BUILTIN_RECORDS: &[RecordShape] = &[
    RecordShape {
        name: "pos",
        components: &[("x", "num"), ("y", "num"), ("z", "num")],
    },
    RecordShape {
        name: "orient",
        components: &[("q1", "num"), ("q2", "num"), ("q3", "num"), ("q4", "num")],
    },
    RecordShape {
        name: "pose",
        components: &[("trans", "pos"), ("rot", "orient")],
    },
    RecordShape {
        name: "confdata",
        components: &[
            ("cf1", "num"),
            ("cf4", "num"),
            ("cf6", "num"),
            ("cfx", "num"),
        ],
    },
    RecordShape {
        name: "robjoint",
        components: &[
            ("rax_1", "num"),
            ("rax_2", "num"),
            ("rax_3", "num"),
            ("rax_4", "num"),
            ("rax_5", "num"),
            ("rax_6", "num"),
        ],
    },
    RecordShape {
        name: "extjoint",
        components: &[
            ("eax_a", "num"),
            ("eax_b", "num"),
            ("eax_c", "num"),
            ("eax_d", "num"),
            ("eax_e", "num"),
            ("eax_f", "num"),
        ],
    },
    RecordShape {
        name: "robtarget",
        components: &[
            ("trans", "pos"),
            ("rot", "orient"),
            ("robconf", "confdata"),
            ("extax", "extjoint"),
        ],
    },
    RecordShape {
        name: "jointtarget",
        components: &[("robax", "robjoint"), ("extax", "extjoint")],
    },
    RecordShape {
        name: "speeddata",
        components: &[
            ("v_tcp", "num"),
            ("v_ori", "num"),
            ("v_leax", "num"),
            ("v_reax", "num"),
        ],
    },
    RecordShape {
        name: "zonedata",
        components: &[
            ("finep", "bool"),
            ("pzone_tcp", "num"),
            ("pzone_ori", "num"),
            ("pzone_eax", "num"),
            ("zone_ori", "num"),
            ("zone_leax", "num"),
            ("zone_reax", "num"),
        ],
    },
    RecordShape {
        name: "loaddata",
        components: &[
            ("mass", "num"),
            ("cog", "pos"),
            ("aom", "orient"),
            ("ix", "num"),
            ("iy", "num"),
            ("iz", "num"),
        ],
    },
    RecordShape {
        name: "tooldata",
        components: &[
            ("robhold", "bool"),
            ("tframe", "pose"),
            ("tload", "loaddata"),
        ],
    },
    RecordShape {
        name: "wobjdata",
        components: &[
            ("robhold", "bool"),
            ("ufprog", "bool"),
            ("ufmec", "string"),
            ("uframe", "pose"),
            ("oframe", "pose"),
        ],
    },
];

/// Look up a built-in record shape by lowercase type name.
#[must_use]
pub fn builtin_record(name: &str) -> Option<&'static RecordShape> {
    BUILTIN_RECORDS.iter().find(|r| r.name == name)
}

// ---- Decoders for motion-relevant records ------------------------------

fn three_nums(v: &Value, what: &str) -> Result<DVec3, String> {
    let items = v.as_aggregate().map_err(|e| format!("{what}: {e}"))?;
    if items.len() != 3 {
        return Err(format!(
            "{what}: expected 3 components, got {}",
            items.len()
        ));
    }
    Ok(DVec3::new(
        items[0].as_num().map_err(|e| format!("{what}: {e}"))?,
        items[1].as_num().map_err(|e| format!("{what}: {e}"))?,
        items[2].as_num().map_err(|e| format!("{what}: {e}"))?,
    ))
}

/// Decode a `pos` value (mm).
pub fn decode_pos(v: &Value) -> Result<DVec3, String> {
    three_nums(v, "pos")
}

/// Decode an `orient` value: `[q1, q2, q3, q4]` with q1 the scalar
/// (3HAC050917-001 §3.50: `[1, 0, 0, 0]` is no rotation).
pub fn decode_orient(v: &Value) -> Result<DQuat, String> {
    let items = v.as_aggregate().map_err(|e| format!("orient: {e}"))?;
    if items.len() != 4 {
        return Err(format!(
            "orient: expected 4 components, got {}",
            items.len()
        ));
    }
    let q1 = items[0].as_num().map_err(|e| format!("orient: {e}"))?;
    let q2 = items[1].as_num().map_err(|e| format!("orient: {e}"))?;
    let q3 = items[2].as_num().map_err(|e| format!("orient: {e}"))?;
    let q4 = items[3].as_num().map_err(|e| format!("orient: {e}"))?;
    let q = DQuat::from_xyzw(q2, q3, q4, q1);
    if !q.is_finite() || q.length_squared() < 1e-12 {
        return Err("orient: quaternion is not normalizable".to_owned());
    }
    Ok(q.normalize())
}

/// Decode a `pose` value (`[trans, rot]`).
pub fn decode_pose(v: &Value) -> Result<Pose, String> {
    let items = v.as_aggregate().map_err(|e| format!("pose: {e}"))?;
    if items.len() != 2 {
        return Err(format!("pose: expected 2 components, got {}", items.len()));
    }
    Ok(Pose {
        translation: decode_pos(&items[0])?,
        rotation: decode_orient(&items[1])?,
    })
}

/// A decoded `robtarget` (external axes are carried but not driven).
#[derive(Clone, Debug, PartialEq)]
pub struct RobTarget {
    /// TCP position in the work-object frame (mm).
    pub trans: DVec3,
    /// TCP orientation in the work-object frame.
    pub rot: DQuat,
    /// `[cf1, cf4, cf6, cfx]` as written.
    pub robconf: [f64; 4],
}

impl RobTarget {
    /// The pose part.
    #[must_use]
    pub fn pose(&self) -> Pose {
        Pose {
            translation: self.trans,
            rotation: self.rot,
        }
    }
}

/// Decode a `robtarget` value.
pub fn decode_robtarget(v: &Value) -> Result<RobTarget, String> {
    let items = v.as_aggregate().map_err(|e| format!("robtarget: {e}"))?;
    if items.len() != 4 {
        return Err(format!(
            "robtarget: expected 4 components, got {}",
            items.len()
        ));
    }
    let conf = items[2]
        .as_aggregate()
        .map_err(|e| format!("robtarget.robconf: {e}"))?;
    if conf.len() != 4 {
        return Err(format!(
            "robtarget.robconf: expected 4 components, got {}",
            conf.len()
        ));
    }
    let mut robconf = [0.0; 4];
    for (slot, item) in robconf.iter_mut().zip(conf.iter()) {
        *slot = item
            .as_num()
            .map_err(|e| format!("robtarget.robconf: {e}"))?;
    }
    Ok(RobTarget {
        trans: three_nums(&items[0], "robtarget.trans")?,
        rot: decode_orient(&items[1]).map_err(|e| format!("robtarget.rot: {e}"))?,
        robconf,
    })
}

/// Decode a `jointtarget`'s robot axes (degrees, as written).
pub fn decode_jointtarget(v: &Value) -> Result<[f64; 6], String> {
    let items = v.as_aggregate().map_err(|e| format!("jointtarget: {e}"))?;
    if items.len() != 2 {
        return Err(format!(
            "jointtarget: expected 2 components, got {}",
            items.len()
        ));
    }
    let robax = items[0]
        .as_aggregate()
        .map_err(|e| format!("jointtarget.robax: {e}"))?;
    if robax.len() != 6 {
        return Err(format!(
            "jointtarget.robax: expected 6 components, got {}",
            robax.len()
        ));
    }
    let mut out = [0.0; 6];
    for (slot, item) in out.iter_mut().zip(robax.iter()) {
        *slot = item
            .as_num()
            .map_err(|e| format!("jointtarget.robax: {e}"))?;
    }
    Ok(out)
}

/// A decoded `speeddata` (only the TCP and reorientation parts drive the
/// robot; external-axis speeds are carried for diagnostics).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speed {
    /// TCP speed in mm/s.
    pub v_tcp: f64,
    /// Reorientation speed in degrees/s.
    pub v_ori_deg: f64,
}

/// Decode a `speeddata` value (§3.75: `[v_tcp, v_ori, v_leax, v_reax]`).
pub fn decode_speeddata(v: &Value) -> Result<Speed, String> {
    let items = v.as_aggregate().map_err(|e| format!("speeddata: {e}"))?;
    if items.len() != 4 {
        return Err(format!(
            "speeddata: expected 4 components, got {}",
            items.len()
        ));
    }
    let v_tcp = items[0].as_num().map_err(|e| format!("speeddata: {e}"))?;
    let v_ori = items[1].as_num().map_err(|e| format!("speeddata: {e}"))?;
    if !(v_tcp.is_finite() && v_tcp > 0.0 && v_ori.is_finite() && v_ori > 0.0) {
        return Err("speeddata: v_tcp and v_ori must be positive".to_owned());
    }
    Ok(Speed {
        v_tcp,
        v_ori_deg: v_ori,
    })
}

/// Decode a `zonedata` value to the one bit the v1 engine uses: stop point
/// or fly-by (§3.102: `finep`).
pub fn decode_zone_is_fine(v: &Value) -> Result<bool, String> {
    let items = v.as_aggregate().map_err(|e| format!("zonedata: {e}"))?;
    let Some(first) = items.first() else {
        return Err("zonedata: empty aggregate".to_owned());
    };
    first.as_bool().map_err(|e| format!("zonedata.finep: {e}"))
}

/// The parts of a `zonedata` the motion engine uses (3HAC050917-001
/// rev AC §3.102 pp. 1822–1826). The external-axis components
/// (`pzone_eax`, `zone_leax`, `zone_reax`) are not decoded: the virtual
/// controller drives no external axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    /// Stop point (`finep`): "The remaining components in the zone data
    /// are not used" (p. 1826); they read as 0 here.
    pub fine: bool,
    /// TCP corner-zone radius in mm (`pzone_tcp`).
    pub pzone_tcp: f64,
    /// Radius of the zone for the tool reorientation, in mm of TCP
    /// distance from the programmed point (`pzone_ori`). Never below
    /// `pzone_tcp`: "If a lower value is specified, the size is
    /// automatically increased to make it the same as pzone_tcp"
    /// (p. 1826).
    pub pzone_ori: f64,
    /// Zone size for the tool reorientation in degrees (`zone_ori`).
    pub zone_ori_deg: f64,
}

/// One numeric `zonedata` component by position: present, a number,
/// finite and not negative.
fn zone_component(items: &[Value], index: usize, name: &str, what: &str) -> Result<f64, String> {
    let Some(item) = items.get(index) else {
        return Err(format!("zonedata: missing {name}"));
    };
    let n = item.as_num().map_err(|e| format!("zonedata.{name}: {e}"))?;
    if !n.is_finite() || n < 0.0 {
        return Err(format!(
            "zonedata.{name} must be a non-negative {what}, got {n}"
        ));
    }
    Ok(n)
}

/// Decode a `zonedata` record (§3.102: `[finep, pzone_tcp, pzone_ori,
/// pzone_eax, zone_ori, zone_leax, zone_reax]`). For a stop point every
/// size is 0; for a fly-by point `pzone_tcp`, `pzone_ori` and `zone_ori`
/// must be non-negative numbers, and `pzone_ori` is raised to `pzone_tcp`
/// when it is written smaller.
pub fn decode_zonedata(v: &Value) -> Result<Zone, String> {
    decode_zone(v, None)
}

/// Decode a `zonedata` record for a move that gives its TCP zone radius
/// itself: `tcp_zone_mm` (RAPID `\Z`) is "substituted for the corresponding
/// zone specified in the zone data" (3HAC050917-001 rev AC, MoveL p. 463),
/// that is for `pzone_tcp`. The record is checked as [`decode_zonedata`]
/// checks it, its own `pzone_tcp` included; `zone_ori` stays.
///
/// `pzone_ori` is the size the record writes, raised to the new TCP radius
/// when it is smaller (p. 1826). A stop point stays a stop point.
// ASSUMPTION: A-M3-14 — two readings the manual leaves open
// (docs/decisions.md).
// 1. What `\Z` does on a stop point. With `finep` TRUE "the remaining
//    components in the zone data are not used" (p. 1826), and `\Z` replaces
//    one of those components, so the point is read as still a stop point.
// 2. When `pzone_ori` is raised. "If a lower value is specified, the size
//    is automatically increased to make it the same as pzone_tcp" (p. 1826)
//    does not say whether that happens where the data is defined or where
//    it is used. Read as: where it is used, after the substitution, so the
//    raise starts from the `pzone_ori` the record writes and not from the
//    record's own `pzone_tcp`. `[FALSE,25,5,..]` with `\Z:=10` has a
//    reorientation radius of 10 mm, not 25.
pub fn decode_zonedata_with_tcp_zone(v: &Value, tcp_zone_mm: f64) -> Result<Zone, String> {
    decode_zone(v, Some(tcp_zone_mm))
}

/// [`decode_zonedata`], with `tcp_zone` in the place of the record's
/// `pzone_tcp` when given.
fn decode_zone(v: &Value, tcp_zone: Option<f64>) -> Result<Zone, String> {
    let fine = decode_zone_is_fine(v)?;
    if fine {
        return Ok(Zone {
            fine,
            pzone_tcp: 0.0,
            pzone_ori: 0.0,
            zone_ori_deg: 0.0,
        });
    }
    let items = v.as_aggregate().map_err(|e| format!("zonedata: {e}"))?;
    let written_tcp = zone_component(items, 1, "pzone_tcp", "radius in mm")?;
    let pzone_ori = zone_component(items, 2, "pzone_ori", "radius in mm")?;
    let zone_ori_deg = zone_component(items, 4, "zone_ori", "angle in degrees")?;
    let pzone_tcp = tcp_zone.unwrap_or(written_tcp);
    Ok(Zone {
        fine,
        pzone_tcp,
        pzone_ori: pzone_ori.max(pzone_tcp),
        zone_ori_deg,
    })
}

/// A decoded `tooldata` (only the frame drives motion in v1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tool {
    /// True when the robot holds the tool (§3.87).
    pub robhold: bool,
    /// TCP frame in the wrist (flange) coordinate system.
    pub tframe: Pose,
}

/// Decode a `tooldata` value.
pub fn decode_tooldata(v: &Value) -> Result<Tool, String> {
    let items = v.as_aggregate().map_err(|e| format!("tooldata: {e}"))?;
    if items.len() != 3 {
        return Err(format!(
            "tooldata: expected 3 components, got {}",
            items.len()
        ));
    }
    Ok(Tool {
        robhold: items[0]
            .as_bool()
            .map_err(|e| format!("tooldata.robhold: {e}"))?,
        tframe: decode_pose(&items[1]).map_err(|e| format!("tooldata.tframe: {e}"))?,
    })
}

/// A decoded `wobjdata` (fixed user frames only in v1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wobj {
    /// True when the robot holds the work object (§3.99).
    pub robhold: bool,
    /// True for a fixed user frame.
    pub ufprog: bool,
    /// `uframe ∘ oframe`: the object frame in world coordinates.
    pub object_frame: Pose,
}

/// Decode a `wobjdata` value.
pub fn decode_wobjdata(v: &Value) -> Result<Wobj, String> {
    let items = v.as_aggregate().map_err(|e| format!("wobjdata: {e}"))?;
    if items.len() != 5 {
        return Err(format!(
            "wobjdata: expected 5 components, got {}",
            items.len()
        ));
    }
    let uframe = decode_pose(&items[3]).map_err(|e| format!("wobjdata.uframe: {e}"))?;
    let oframe = decode_pose(&items[4]).map_err(|e| format!("wobjdata.oframe: {e}"))?;
    Ok(Wobj {
        robhold: items[0]
            .as_bool()
            .map_err(|e| format!("wobjdata.robhold: {e}"))?,
        ufprog: items[1]
            .as_bool()
            .map_err(|e| format!("wobjdata.ufprog: {e}"))?,
        object_frame: uframe.compose(oframe),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn num(n: f64) -> Value {
        Value::Num(n)
    }
    fn agg(items: Vec<Value>) -> Value {
        Value::Aggregate(items)
    }

    #[test]
    fn orient_scalar_first() {
        // §3.50: [1, 0, 0, 0] is no rotation.
        let q = decode_orient(&agg(vec![num(1.0), num(0.0), num(0.0), num(0.0)])).unwrap();
        assert!(q.angle_between(DQuat::IDENTITY) < 1e-12);
        // §3.50 example 1: (0.707, 0, 0.707, 0) maps z' to +X (straight
        // ahead).
        let q = decode_orient(&agg(vec![
            num(std::f64::consts::FRAC_1_SQRT_2),
            num(0.0),
            num(std::f64::consts::FRAC_1_SQRT_2),
            num(0.0),
        ]))
        .unwrap();
        let z = q * DVec3::Z;
        assert!((z - DVec3::X).length() < 1e-9);
    }

    #[test]
    fn robtarget_decodes() {
        let rt = decode_robtarget(&agg(vec![
            agg(vec![num(100.0), num(-50.0), num(730.0)]),
            agg(vec![num(0.0), num(0.0), num(1.0), num(0.0)]),
            agg(vec![num(0.0), num(0.0), num(0.0), num(0.0)]),
            agg(vec![num(9e9); 6]),
        ]))
        .unwrap();
        assert_eq!(rt.trans, DVec3::new(100.0, -50.0, 730.0));
        assert_eq!(rt.robconf, [0.0; 4]);
        // [0,0,1,0] = 180° about y.
        assert!((rt.rot * DVec3::Z + DVec3::Z).length() < 1e-9);
    }

    #[test]
    fn malformed_values_error_with_context() {
        let err = decode_speeddata(&agg(vec![num(100.0)])).unwrap_err();
        assert!(err.contains("speeddata"), "{err}");
        let err = decode_orient(&agg(vec![num(0.0); 4])).unwrap_err();
        assert!(err.contains("normalizable"), "{err}");
        let err = decode_pos(&Value::Bool(true)).unwrap_err();
        assert!(err.contains("pos"), "{err}");
    }

    #[test]
    fn builtin_shapes_are_findable() {
        assert_eq!(builtin_record("robtarget").unwrap().components.len(), 4);
        assert_eq!(
            builtin_record("zonedata").unwrap().components[0],
            ("finep", "bool")
        );
        // Nested component typing: robtarget.trans is a pos; pos.z is num.
        let (i, ty) = builtin_record("robtarget")
            .unwrap()
            .component("trans")
            .unwrap();
        assert_eq!((i, ty), (0, "pos"));
        assert_eq!(
            builtin_record("pos").unwrap().component("z").unwrap(),
            (2, "num")
        );
        assert!(builtin_record("nosuchtype").is_none());
    }

    fn zone_value(fine: bool, sizes: [f64; 6]) -> Value {
        let mut items = vec![Value::Bool(fine)];
        items.extend(sizes.iter().map(|n| num(*n)));
        agg(items)
    }

    #[test]
    fn zonedata_decodes_reorientation_components() {
        // The predefined z50 row (§3.102 p. 1825): TCP path 50 mm,
        // orientation 75 mm, orientation 7.5°.
        let z50 = decode_zonedata(&crate::sysdata::lookup("z50").unwrap()).unwrap();
        assert_eq!(
            z50,
            Zone {
                fine: false,
                pzone_tcp: 50.0,
                pzone_ori: 75.0,
                zone_ori_deg: 7.5,
            }
        );
        // The manual's example 1 (p. 1825): [FALSE, 25, 40, 40, 10, 35, 5]
        // is 25 mm for the TCP path, 40 mm and 10° for the reorientation.
        let example = decode_zonedata(&zone_value(false, [25.0, 40.0, 40.0, 10.0, 35.0, 5.0]));
        assert_eq!(
            example.unwrap(),
            Zone {
                fine: false,
                pzone_tcp: 25.0,
                pzone_ori: 40.0,
                zone_ori_deg: 10.0,
            }
        );
        // Read by position: the second, third and fifth components (the
        // fourth, sixth and seventh belong to external axes).
        let by_position = decode_zonedata(&zone_value(false, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]));
        assert_eq!(
            by_position.unwrap(),
            Zone {
                fine: false,
                pzone_tcp: 1.0,
                pzone_ori: 2.0,
                zone_ori_deg: 4.0,
            }
        );
        // A reorientation radius below the TCP radius is raised to it
        // (p. 1826).
        let raised = decode_zonedata(&zone_value(false, [25.0, 5.0, 40.0, 10.0, 35.0, 5.0]));
        assert_eq!(raised.unwrap().pzone_ori, 25.0);
        // A stop point uses none of its sizes.
        let fine = decode_zonedata(&zone_value(true, [25.0, 40.0, 40.0, 10.0, 35.0, 5.0]));
        assert_eq!(
            fine.unwrap(),
            Zone {
                fine: true,
                pzone_tcp: 0.0,
                pzone_ori: 0.0,
                zone_ori_deg: 0.0,
            }
        );
    }

    #[test]
    fn a_zone_size_given_in_the_instruction_replaces_pzone_tcp() {
        let z50 = crate::sysdata::lookup("z50").unwrap();
        let with = |v: &Value, mm: f64| decode_zonedata_with_tcp_zone(v, mm).unwrap();
        // Smaller: only the TCP radius changes.
        assert_eq!(
            with(&z50, 10.0),
            Zone {
                fine: false,
                pzone_tcp: 10.0,
                pzone_ori: 75.0,
                zone_ori_deg: 7.5,
            }
        );
        // Larger than the reorientation radius: that is raised with it
        // (p. 1826), the angle stays.
        assert_eq!(
            with(&z50, 120.0),
            Zone {
                fine: false,
                pzone_tcp: 120.0,
                pzone_ori: 120.0,
                zone_ori_deg: 7.5,
            }
        );
        // A record that writes its reorientation radius below its TCP
        // radius: the raise starts from the 5 mm it writes, after the
        // substitution, not from the record's own 25 mm (A-M3-14).
        let low = zone_value(false, [25.0, 5.0, 5.0, 10.0, 35.0, 5.0]);
        assert_eq!(decode_zonedata(&low).unwrap().pzone_ori, 25.0);
        assert_eq!(
            with(&low, 10.0),
            Zone {
                fine: false,
                pzone_tcp: 10.0,
                pzone_ori: 10.0,
                zone_ori_deg: 10.0,
            }
        );
        // ... and stays the written 5 mm when the new TCP radius is
        // smaller still.
        assert_eq!(with(&low, 2.0).pzone_ori, 5.0);
        assert_eq!(with(&low, 2.0).pzone_tcp, 2.0);
        // A stop point stays one (A-M3-14).
        let fine = crate::sysdata::lookup("fine").unwrap();
        assert_eq!(with(&fine, 10.0), decode_zonedata(&fine).unwrap());
        assert!(with(&fine, 10.0).fine);
        // The record is still checked, the replaced component included.
        let bad = zone_value(false, [-1.0, 40.0, 40.0, 10.0, 35.0, 5.0]);
        let err = decode_zonedata_with_tcp_zone(&bad, 10.0).unwrap_err();
        assert!(err.contains("zonedata.pzone_tcp"), "{err}");
    }

    #[test]
    fn zonedata_errors_name_the_component() {
        let bad = |sizes: [f64; 6]| decode_zonedata(&zone_value(false, sizes)).unwrap_err();
        let err = bad([-1.0, 40.0, 40.0, 10.0, 35.0, 5.0]);
        assert!(
            err.contains("zonedata.pzone_tcp") && err.contains("-1"),
            "{err}"
        );
        let err = bad([25.0, -40.0, 40.0, 10.0, 35.0, 5.0]);
        assert!(
            err.contains("zonedata.pzone_ori") && err.contains("radius"),
            "{err}"
        );
        let err = bad([25.0, 40.0, 40.0, f64::NAN, 35.0, 5.0]);
        assert!(
            err.contains("zonedata.zone_ori") && err.contains("degrees"),
            "{err}"
        );
        // Too short for a fly-by zone, and a component of the wrong kind.
        let err = decode_zonedata(&agg(vec![Value::Bool(false), num(25.0)])).unwrap_err();
        assert_eq!(err, "zonedata: missing pzone_ori");
        let err = decode_zonedata(&agg(vec![
            Value::Bool(false),
            num(25.0),
            num(40.0),
            num(40.0),
            Value::Bool(true),
        ]))
        .unwrap_err();
        assert!(
            err.starts_with("zonedata.zone_ori: expected a num"),
            "{err}"
        );
    }
}
