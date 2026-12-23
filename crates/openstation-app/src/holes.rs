//! Program targets checked against the exact hole centres of CAD parts:
//! which targets sit on a hole centre, which sit near one (and can be
//! snapped onto it), and which lie on a hole's rim. Plain geometry in
//! world coordinates over [`station_model::mesh::CircleFeature`]s; every
//! tolerance here is OpenStation's choice, not an ABB value, and the UI
//! labels them so.

use glam::DVec3;
use station_model::mesh::CircleFeature;
use station_model::scene::ObjectId;

/// A target this close to a hole centre is on it (mm). Positions are
/// written back with five decimals, so a snapped target lands far inside.
pub const ON_CENTRE_MM: f64 = 0.01;
/// A target farther than this from a hole's plane is not compared with
/// that hole (mm): approach points above a hole are not pierce points.
pub const PLANE_BAND_MM: f64 = 0.5;
/// Within this fraction of the radius from the centre a target is "near
/// the centre" — inside the hole's inner half, where a pierce point meant
/// for the centre sits; rim and lead-in points lie farther out.
pub const NEAR_FRACTION: f64 = 0.5;
/// A target this close to the rim's radius lies on the rim (mm).
pub const RIM_BAND_MM: f64 = 0.5;

/// How a target sits relative to a hole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoleFit {
    /// Within [`ON_CENTRE_MM`] of the centre.
    OnCentre,
    /// In the hole's plane and inside [`NEAR_FRACTION`] of its radius,
    /// but not on the centre: a snap candidate.
    NearCentre,
    /// In the hole's plane, within [`RIM_BAND_MM`] of its radius.
    OnRim,
}

/// A target's best relation to the CAD holes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoleMatch {
    /// The target (index into the cell's targets).
    pub target: usize,
    /// The target's position, in world coordinates.
    pub point: DVec3,
    /// The part the hole belongs to.
    pub part: ObjectId,
    /// The hole's circle, in world coordinates.
    pub circle: CircleFeature,
    /// How the target sits.
    pub fit: HoleFit,
    /// Distance from the target to the hole centre (mm).
    pub distance: f64,
    /// Distance from the axis minus the radius (mm): positive outside the
    /// rim, negative inside it.
    pub radial: f64,
}

/// How point `p` relates to circle `c`: the fit, the distance to the
/// centre and the radial offset from the rim; `None` when unrelated.
#[must_use]
pub fn fit(p: DVec3, c: &CircleFeature) -> Option<(HoleFit, f64, f64)> {
    let d = p - c.centre;
    let height = d.dot(c.axis);
    let rho = (d - c.axis * height).length();
    let distance = d.length();
    let radial = rho - c.radius;
    if !(distance.is_finite() && radial.is_finite()) {
        return None;
    }
    if distance <= ON_CENTRE_MM {
        return Some((HoleFit::OnCentre, distance, radial));
    }
    if height.abs() > PLANE_BAND_MM {
        return None;
    }
    if rho <= NEAR_FRACTION * c.radius {
        Some((HoleFit::NearCentre, distance, radial))
    } else if radial.abs() <= RIM_BAND_MM {
        Some((HoleFit::OnRim, distance, radial))
    } else {
        None
    }
}

/// Each target's best match among `circles`, in target order; targets
/// near no hole are left out. On a centre beats near a centre beats on a
/// rim; among equals the nearer centre (or the smaller rim offset) wins.
#[must_use]
pub fn matches(
    targets: impl IntoIterator<Item = (usize, DVec3)>,
    circles: &[(ObjectId, CircleFeature)],
) -> Vec<HoleMatch> {
    let rank = |m: &HoleMatch| match m.fit {
        HoleFit::OnCentre => (0u8, m.distance),
        HoleFit::NearCentre => (1, m.distance),
        HoleFit::OnRim => (2, m.radial.abs()),
    };
    let mut out = Vec::new();
    for (target, p) in targets {
        let best = circles
            .iter()
            .filter_map(|(part, c)| {
                fit(p, c).map(|(fit, distance, radial)| HoleMatch {
                    target,
                    point: p,
                    part: *part,
                    circle: *c,
                    fit,
                    distance,
                    radial,
                })
            })
            .min_by(|a, b| {
                let (ra, rb) = (rank(a), rank(b));
                ra.0.cmp(&rb.0).then(ra.1.total_cmp(&rb.1))
            });
        out.extend(best);
    }
    out
}

/// Counts for a summary line.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HoleSummary {
    /// Targets on a hole centre.
    pub on_centre: usize,
    /// Targets near a hole centre (snap candidates).
    pub near_centre: usize,
    /// Targets on a hole rim.
    pub on_rim: usize,
    /// The largest |radial offset| among the rim targets (mm).
    pub worst_rim_mm: f64,
}

impl HoleSummary {
    /// Summarise `matches`.
    #[must_use]
    pub fn of(matches: &[HoleMatch]) -> Self {
        let mut s = Self::default();
        for m in matches {
            match m.fit {
                HoleFit::OnCentre => s.on_centre += 1,
                HoleFit::NearCentre => s.near_centre += 1,
                HoleFit::OnRim => {
                    s.on_rim += 1;
                    s.worst_rim_mm = s.worst_rim_mm.max(m.radial.abs());
                }
            }
        }
        s
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn hole(centre: DVec3, radius: f64) -> CircleFeature {
        CircleFeature {
            centre,
            axis: DVec3::Z,
            radius,
            sweep: std::f64::consts::TAU,
        }
    }

    #[test]
    fn fits_on_near_rim_and_unrelated() {
        let c = hole(DVec3::new(100.0, 0.0, 10.0), 15.0);
        let at = |x: f64, y: f64, z: f64| fit(DVec3::new(x, y, z), &c);
        assert_eq!(at(100.0, 0.0, 10.0).unwrap().0, HoleFit::OnCentre);
        assert_eq!(at(100.005, 0.0, 10.0).unwrap().0, HoleFit::OnCentre);
        let (f, d, _) = at(100.8, -0.3, 10.0).unwrap();
        assert_eq!(f, HoleFit::NearCentre);
        assert!((d - 0.73f64.sqrt()).abs() < 1e-12);
        // Inside the inner half (7.5 mm) is near; beyond it, not yet rim.
        assert_eq!(at(107.4, 0.0, 10.0).unwrap().0, HoleFit::NearCentre);
        assert!(at(110.0, 0.0, 10.0).is_none());
        let (f, _, radial) = at(100.0, 15.2, 10.0).unwrap();
        assert_eq!(f, HoleFit::OnRim);
        assert!((radial - 0.2).abs() < 1e-12);
        // Above the plane (an approach point) or far away: unrelated.
        assert!(at(100.8, 0.0, 90.0).is_none());
        assert!(at(400.0, 0.0, 10.0).is_none());
        assert!(at(f64::NAN, 0.0, 10.0).is_none());
    }

    #[test]
    fn each_target_keeps_its_best_hole() {
        let part = ObjectId(7);
        let circles = [
            (part, hole(DVec3::new(0.0, 0.0, 0.0), 15.0)),
            // Its rim passes through (1.5, 0, 0).
            (part, hole(DVec3::new(6.5, 0.0, 0.0), 5.0)),
            (part, hole(DVec3::new(0.0, 0.0, -10.0), 15.0)),
        ];
        let targets = [
            // Near the first hole's centre and on the second's rim: near wins.
            (0, DVec3::new(1.5, 0.0, 0.0)),
            // On the first hole's rim only.
            (1, DVec3::new(0.0, 15.1, 0.0)),
            // On the bottom circle's centre (the top one is 10 mm away).
            (2, DVec3::new(0.0, 0.0, -10.0)),
            // Nowhere.
            (3, DVec3::new(500.0, 0.0, 0.0)),
        ];
        let m = matches(targets, &circles);
        assert_eq!(m.len(), 3);
        assert_eq!((m[0].target, m[0].fit), (0, HoleFit::NearCentre));
        assert_eq!((m[0].point, m[0].part), (DVec3::new(1.5, 0.0, 0.0), part));
        assert_eq!(m[0].circle.radius, 15.0);
        assert_eq!((m[1].target, m[1].fit), (1, HoleFit::OnRim));
        assert_eq!((m[2].target, m[2].fit), (2, HoleFit::OnCentre));
        assert_eq!(m[2].circle.centre.z, -10.0);
        let s = HoleSummary::of(&m);
        assert_eq!((s.on_centre, s.near_centre, s.on_rim), (1, 1, 1));
        assert!((s.worst_rim_mm - 0.1).abs() < 1e-9);
    }
}
