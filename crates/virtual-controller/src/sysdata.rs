//! Predefined system data (RAPID system module `BASE`), verified from
//! 3HAC050917-001 rev AC: speeddata §3.75 (v5…v7000 are
//! `[N, 500, 5000, 1000]`; vrotN `[0, 0, 0, N]`; vlinN `[0, 0, N, 0]`),
//! zonedata §3.102 (`fine` is the stop point; the z0…z200 fly-by table),
//! tooldata §3.87 (`tool0`), wobjdata §3.99 (`wobj0`).
//!
//! `vmax` is deliberately absent: its value is robot-type dependent
//! (§3.75's footnote), so using it reports an honest error instead of a
//! made-up speed.

use crate::value::Value;

fn num(n: f64) -> Value {
    Value::Num(n)
}

fn speed(v_tcp: f64, v_ori: f64, v_leax: f64, v_reax: f64) -> Value {
    Value::Aggregate(vec![num(v_tcp), num(v_ori), num(v_leax), num(v_reax)])
}

fn zone(pzone_tcp: f64, pzone_ori: f64, zone_ori: f64) -> Value {
    // §3.102 table: pzone_eax = pzone_ori, zone_leax = pzone_ori,
    // zone_reax = zone_ori for every predefined zN row.
    Value::Aggregate(vec![
        Value::Bool(false),
        num(pzone_tcp),
        num(pzone_ori),
        num(pzone_ori),
        num(zone_ori),
        num(pzone_ori),
        num(zone_ori),
    ])
}

fn pose_value(x: f64, y: f64, z: f64) -> Value {
    Value::Aggregate(vec![
        Value::Aggregate(vec![num(x), num(y), num(z)]),
        Value::Aggregate(vec![num(1.0), num(0.0), num(0.0), num(0.0)]),
    ])
}

/// The predefined TCP speeds of §3.75 (the `vN` names).
const V_TCP_STEPS: &[f64] = &[
    5.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 80.0, 100.0, 150.0, 200.0, 300.0, 400.0, 500.0, 600.0,
    800.0, 1000.0, 1500.0, 2000.0, 2500.0, 3000.0, 4000.0, 5000.0, 6000.0, 7000.0,
];

/// The predefined fly-by zones of §3.102 as (name, pzone_tcp, pzone_ori,
/// zone_ori); pzone_eax/zone_leax equal pzone_ori and zone_reax equals
/// zone_ori in every row.
const ZONES: &[(&str, f64, f64, f64)] = &[
    ("z0", 0.3, 0.3, 0.03),
    ("z1", 1.0, 1.0, 0.1),
    ("z5", 5.0, 8.0, 0.8),
    ("z10", 10.0, 15.0, 1.5),
    ("z15", 15.0, 23.0, 2.3),
    ("z20", 20.0, 30.0, 3.0),
    ("z30", 30.0, 45.0, 4.5),
    ("z40", 40.0, 60.0, 6.0),
    ("z50", 50.0, 75.0, 7.5),
    ("z60", 60.0, 90.0, 9.0),
    ("z80", 80.0, 120.0, 12.0),
    ("z100", 100.0, 150.0, 15.0),
    ("z150", 150.0, 225.0, 23.0),
    ("z200", 200.0, 300.0, 30.0),
];

/// Look up a predefined data object by its lowercase RAPID name.
#[must_use]
pub fn lookup(identity: &str) -> Option<Value> {
    // vN speed names.
    if let Some(rest) = identity.strip_prefix('v')
        && let Ok(n) = rest.parse::<u32>()
        && V_TCP_STEPS.contains(&f64::from(n))
    {
        return Some(speed(f64::from(n), 500.0, 5000.0, 1000.0));
    }
    // vrotN / vlinN (external-axis speeds, §3.75).
    if let Some(rest) = identity.strip_prefix("vrot")
        && let Ok(n) = rest.parse::<u32>()
        && [1, 2, 5, 10, 20, 50, 100].contains(&n)
    {
        return Some(speed(0.0, 0.0, 0.0, f64::from(n)));
    }
    if let Some(rest) = identity.strip_prefix("vlin")
        && let Ok(n) = rest.parse::<u32>()
        && [10, 20, 50, 100, 200, 500, 1000].contains(&n)
    {
        return Some(speed(0.0, 0.0, f64::from(n), 0.0));
    }
    if let Some(&(_, tcp, ori, ang)) = ZONES.iter().find(|(name, ..)| *name == identity) {
        return Some(zone(tcp, ori, ang));
    }
    match identity {
        // §3.102: fine is the stop point; its numeric components are not
        // used when finep is TRUE.
        "fine" => Some(Value::Aggregate(vec![
            Value::Bool(true),
            num(0.0),
            num(0.0),
            num(0.0),
            num(0.0),
            num(0.0),
            num(0.0),
        ])),
        // §3.87: PERS tooldata tool0 := [TRUE, [[0,0,0],[1,0,0,0]],
        //        [0.001, [0,0,0.001], [1,0,0,0], 0, 0, 0]];
        "tool0" => Some(Value::Aggregate(vec![
            Value::Bool(true),
            pose_value(0.0, 0.0, 0.0),
            Value::Aggregate(vec![
                num(0.001),
                Value::Aggregate(vec![num(0.0), num(0.0), num(0.001)]),
                Value::Aggregate(vec![num(1.0), num(0.0), num(0.0), num(0.0)]),
                num(0.0),
                num(0.0),
                num(0.0),
            ]),
        ])),
        // §3.99: PERS wobjdata wobj0 := [FALSE, TRUE, "", [[0,0,0],
        //        [1,0,0,0]], [[0,0,0],[1,0,0,0]]];
        "wobj0" => Some(Value::Aggregate(vec![
            Value::Bool(false),
            Value::Bool(true),
            Value::Str(String::new()),
            pose_value(0.0, 0.0, 0.0),
            pose_value(0.0, 0.0, 0.0),
        ])),
        _ => None,
    }
}

/// The RAPID type name of a predefined data object, for component access.
#[must_use]
pub fn type_of(identity: &str) -> Option<&'static str> {
    let value = lookup(identity)?;
    drop(value);
    match identity {
        "fine" => Some("zonedata"),
        "tool0" => Some("tooldata"),
        "wobj0" => Some("wobjdata"),
        z if z.starts_with('z') => Some("zonedata"),
        _ => Some("speeddata"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::value::{decode_speeddata, decode_tooldata, decode_wobjdata, decode_zone_is_fine};

    #[test]
    fn types_follow_names() {
        assert_eq!(type_of("v100"), Some("speeddata"));
        assert_eq!(type_of("z10"), Some("zonedata"));
        assert_eq!(type_of("fine"), Some("zonedata"));
        assert_eq!(type_of("tool0"), Some("tooldata"));
        assert_eq!(type_of("wobj0"), Some("wobjdata"));
        assert_eq!(type_of("vmax"), None);
    }

    #[test]
    fn v1000_matches_the_manual_row() {
        let v = lookup("v1000").unwrap();
        let s = decode_speeddata(&v).unwrap();
        assert_eq!(s.v_tcp, 1000.0);
        assert_eq!(s.v_ori_deg, 500.0);
        // The full aggregate carries the external-axis columns too.
        assert_eq!(
            v,
            Value::Aggregate(vec![
                Value::Num(1000.0),
                Value::Num(500.0),
                Value::Num(5000.0),
                Value::Num(1000.0),
            ])
        );
    }

    #[test]
    fn zones_and_fine() {
        assert!(decode_zone_is_fine(&lookup("fine").unwrap()).unwrap());
        assert!(!decode_zone_is_fine(&lookup("z50").unwrap()).unwrap());
        // z50 row: [FALSE, 50, 75, 75, 7.5, 75, 7.5].
        let z50 = lookup("z50").unwrap();
        let items = z50.as_aggregate().unwrap();
        assert_eq!(items[1], Value::Num(50.0));
        assert_eq!(items[4], Value::Num(7.5));
    }

    #[test]
    fn tool0_and_wobj0() {
        let t = decode_tooldata(&lookup("tool0").unwrap()).unwrap();
        assert!(t.robhold);
        assert!(t.tframe.translation.length() < 1e-12);
        let w = decode_wobjdata(&lookup("wobj0").unwrap()).unwrap();
        assert!(!w.robhold);
        assert!(w.ufprog);
        assert!(w.object_frame.translation.length() < 1e-12);
    }

    #[test]
    fn unknown_names_and_vmax_stay_unknown() {
        assert!(lookup("vmax").is_none());
        assert!(lookup("v123").is_none());
        assert!(lookup("tool1").is_none());
    }
}
