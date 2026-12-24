//! Axis-aligned boxes in `f64`, the broad phase's only shape.

use glam::DVec3;
use station_model::scene::Pose;

/// Padding (mm) applied wherever an `f64` box meets the shared BVH's `f32`
/// node boxes: query boxes grow by it before they are narrowed to `f32`,
/// and node boxes grow by it before a lower bound is taken from them.
///
/// The conversions are already safe without it: an `f32` widens to `f64`
/// exactly, and narrowing rounds to the nearest `f32`, which never moves a
/// value across an `f32` it was on the right side of. The padding is the
/// margin the collision brief asks for on top of that argument.
pub const F32_PAD_MM: f64 = 1e-3;

/// An axis-aligned box, `min <= max` on every axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    /// Minimum corner (mm).
    pub min: DVec3,
    /// Maximum corner (mm).
    pub max: DVec3,
}

impl Aabb {
    /// The smallest box around every point; `None` for no points.
    #[must_use]
    pub fn from_points(points: impl IntoIterator<Item = DVec3>) -> Option<Self> {
        let mut iter = points.into_iter();
        let first = iter.next()?;
        let mut out = Self {
            min: first,
            max: first,
        };
        for p in iter {
            out.min = out.min.min(p);
            out.max = out.max.max(p);
        }
        Some(out)
    }

    /// The box of a BVH node, widened exactly from its `f32` corners.
    #[must_use]
    pub fn from_f32(min: &[f32; 3], max: &[f32; 3]) -> Self {
        Self {
            min: DVec3::from_array(min.map(f64::from)),
            max: DVec3::from_array(max.map(f64::from)),
        }
    }

    /// The box around both boxes.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// The box grown by `r` mm on every side. A negative or NaN `r` is
    /// taken as 0, so the result is never inside-out.
    #[must_use]
    pub fn inflate(self, r: f64) -> Self {
        let r = DVec3::splat(r.max(0.0));
        Self {
            min: self.min - r,
            max: self.max + r,
        }
    }

    /// Whether the boxes share a point (closed intervals: touching boxes
    /// overlap).
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        self.min.cmple(other.max).all() && self.max.cmpge(other.min).all()
    }

    /// The Euclidean gap between the boxes (mm); 0 when they overlap.
    /// Never above the distance between anything inside them.
    #[must_use]
    pub fn distance(&self, other: &Self) -> f64 {
        (other.min - self.max)
            .max(self.min - other.max)
            .max(DVec3::ZERO)
            .length()
    }

    /// The eight corners (bit 0 = x, bit 1 = y, bit 2 = z; a set bit takes
    /// the max side).
    #[must_use]
    pub fn corners(&self) -> [DVec3; 8] {
        let mut out = [DVec3::ZERO; 8];
        for (i, corner) in out.iter_mut().enumerate() {
            *corner = DVec3::new(
                if i & 1 == 0 { self.min.x } else { self.max.x },
                if i & 2 == 0 { self.min.y } else { self.max.y },
                if i & 4 == 0 { self.min.z } else { self.max.z },
            );
        }
        out
    }

    /// The box around this box's eight corners after `pose` moved them: a
    /// box that holds everything the original held, in the pose's parent
    /// frame (it is larger than the tight box of a rotated shape).
    #[must_use]
    pub fn transformed(&self, pose: &Pose) -> Self {
        let corners = self.corners().map(|c| pose.transform_point(c));
        let [first, rest @ ..] = corners;
        let mut out = Self {
            min: first,
            max: first,
        };
        for c in rest {
            out.min = out.min.min(c);
            out.max = out.max.max(c);
        }
        out
    }

    /// The box grown by `pad` mm and narrowed to `f32`, for
    /// [`station_model::bvh::Bvh::query_aabb`]. Rounding to the nearest
    /// `f32` keeps every `f32` box that overlapped the `f64` box
    /// overlapping (see [`F32_PAD_MM`]).
    #[must_use]
    pub fn to_f32_padded(&self, pad: f64) -> ([f32; 3], [f32; 3]) {
        let grown = self.inflate(pad);
        // Narrowing is the point here: the BVH's node boxes are f32.
        #[allow(clippy::cast_possible_truncation)]
        let narrow = |v: DVec3| v.to_array().map(|x| x as f32);
        (narrow(grown.min), narrow(grown.max))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use glam::DQuat;

    fn bx(min: [f64; 3], max: [f64; 3]) -> Aabb {
        Aabb {
            min: DVec3::from_array(min),
            max: DVec3::from_array(max),
        }
    }

    #[test]
    fn from_points_union_and_inflate() {
        assert!(Aabb::from_points(std::iter::empty()).is_none());
        let a = Aabb::from_points([
            DVec3::new(1.0, 5.0, -2.0),
            DVec3::new(-3.0, 2.0, 4.0),
            DVec3::new(0.0, 9.0, 0.0),
        ])
        .unwrap();
        assert_eq!(a, bx([-3.0, 2.0, -2.0], [1.0, 9.0, 4.0]));
        let u = a.union(bx([0.0, 0.0, 0.0], [10.0, 1.0, 1.0]));
        assert_eq!(u, bx([-3.0, 0.0, -2.0], [10.0, 9.0, 4.0]));
        assert_eq!(a.inflate(0.5), bx([-3.5, 1.5, -2.5], [1.5, 9.5, 4.5]));
        // A negative or NaN radius never turns the box inside-out.
        assert_eq!(a.inflate(-7.0), a);
        assert_eq!(a.inflate(f64::NAN), a);
    }

    #[test]
    fn overlap_is_closed_and_distance_is_the_gap() {
        let a = bx([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
        // Touching on a face, an edge and a corner all count as overlap.
        for b in [
            bx([1.0, 0.0, 0.0], [2.0, 1.0, 1.0]),
            bx([1.0, 1.0, 0.0], [2.0, 2.0, 1.0]),
            bx([1.0, 1.0, 1.0], [2.0, 2.0, 2.0]),
        ] {
            assert!(a.overlaps(&b) && b.overlaps(&a));
            assert_eq!(a.distance(&b), 0.0);
        }
        // One axis apart: the gap along it.
        let b = bx([4.0, 0.25, 0.25], [5.0, 0.75, 0.75]);
        assert!(!a.overlaps(&b) && !b.overlaps(&a));
        assert_eq!(a.distance(&b), 3.0);
        assert_eq!(b.distance(&a), 3.0);
        // Apart on all three axes: the corner-to-corner distance.
        let c = bx([3.0, 5.0, 13.0], [9.0, 9.0, 19.0]);
        assert!(!a.overlaps(&c));
        assert_eq!(a.distance(&c), (4.0_f64 + 16.0 + 144.0).sqrt());
        // A box inside another overlaps it.
        let inner = bx([0.25, 0.25, 0.25], [0.5, 0.5, 0.5]);
        assert!(a.overlaps(&inner) && inner.overlaps(&a));
    }

    #[test]
    fn transformed_holds_every_moved_corner() {
        let a = bx([-1.0, -2.0, -3.0], [4.0, 5.0, 6.0]);
        // A quarter turn about Z then a shift: (x, y, z) -> (-y, x, z) + t.
        let pose = Pose {
            translation: DVec3::new(10.0, 20.0, 30.0),
            rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
        };
        let t = a.transformed(&pose);
        let want = bx([5.0, 19.0, 27.0], [12.0, 24.0, 36.0]);
        assert!((t.min - want.min).length() < 1e-12, "{t:?}");
        assert!((t.max - want.max).length() < 1e-12, "{t:?}");
        // A turn that is not a multiple of 90 degrees grows the box, and
        // the grown box still holds every moved corner.
        let pose = Pose {
            translation: DVec3::ZERO,
            rotation: DQuat::from_axis_angle(DVec3::new(1.0, 2.0, 3.0).normalize(), 0.7),
        };
        let t = a.transformed(&pose);
        for c in a.corners() {
            let m = pose.transform_point(c);
            assert!(m.cmpge(t.min).all() && m.cmple(t.max).all());
        }
        assert!((t.max - t.min).length() > (a.max - a.min).length());
    }

    #[test]
    fn f32_round_trip_never_shrinks_the_box() {
        // Coordinates where an f32 step (about 0.0078 mm at 1e5) is larger
        // than the padding.
        let a = bx(
            [100_000.003, -100_000.003, 0.1],
            [100_000.004, -100_000.001, 0.3],
        );
        let (lo, hi) = a.to_f32_padded(F32_PAD_MM);
        let back = Aabb::from_f32(&lo, &hi);
        // Every f32 value the f64 box reached is still inside.
        for k in 0..3 {
            #[allow(clippy::cast_possible_truncation)]
            let (near_lo, near_hi) = (a.min[k] as f32, a.max[k] as f32);
            assert!(back.min[k] <= f64::from(near_lo));
            assert!(back.max[k] >= f64::from(near_hi));
        }
        // Where f32 is fine enough, the padding shows.
        assert!(back.min.z <= 0.1 - 0.9e-3 && back.max.z >= 0.3 + 0.9e-3);
        assert_eq!(
            Aabb::from_f32(&[1.5, -2.0, 0.0], &[2.5, 3.0, 4.0]).min.x,
            1.5
        );
    }
}
