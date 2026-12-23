//! Faces of a part, as frames and as a summary (M8): what lets a command
//! — and an AI client — say "onto the top of the table" (`Table.top`).
//!
//! Computed from the part's mesh in world coordinates, so it works for
//! every part (boxes, STEP and SAT parts, STL meshes):
//!
//! - a **side** (top, bottom, ±X, ±Y) is the outermost flat region facing
//!   that world direction: the triangles whose normal is within about 5°
//!   of it and that lie on the farthest plane (within a tolerance that
//!   grows with the part); its frame sits at the area-weighted centre of
//!   that region, Z along the outward normal, X along the part's own X
//!   axis laid onto the face;
//! - **center** is the centre of the part's world bounding box, with the
//!   part's own axes;
//! - **largest** is the flat region with the greatest area.

use glam::{DQuat, DVec3};
use station_model::scene::{ObjectId, Pose, Station};

/// Which face.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Facing world +Z.
    Top,
    /// Facing world −Z.
    Bottom,
    /// Facing world +X.
    PosX,
    /// Facing world −X.
    NegX,
    /// Facing world +Y.
    PosY,
    /// Facing world −Y.
    NegY,
    /// The centre of the bounding box.
    Center,
    /// The largest flat region.
    Largest,
}

impl Side {
    /// Every side, in the order they are listed.
    pub const ALL: [Self; 8] = [
        Self::Top,
        Self::Bottom,
        Self::PosX,
        Self::NegX,
        Self::PosY,
        Self::NegY,
        Self::Center,
        Self::Largest,
    ];

    /// The word after the part's name (`Table.top`).
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::PosX => "+x",
            Self::NegX => "-x",
            Self::PosY => "+y",
            Self::NegY => "-y",
            Self::Center => "center",
            Self::Largest => "largest",
        }
    }

    /// The side a word names (`top`, `bottom`, `+x` … `-y`, `center` or
    /// `centre`, `largest`; `face:` in front allowed).
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        let w = word.trim().to_ascii_lowercase();
        let w = w.strip_prefix("face:").unwrap_or(&w);
        match w {
            "top" | "+z" | "z" => Some(Self::Top),
            "bottom" | "-z" => Some(Self::Bottom),
            "+x" | "x" => Some(Self::PosX),
            "-x" => Some(Self::NegX),
            "+y" | "y" => Some(Self::PosY),
            "-y" => Some(Self::NegY),
            "center" | "centre" => Some(Self::Center),
            "largest" => Some(Self::Largest),
            _ => None,
        }
    }

    fn direction(self) -> Option<DVec3> {
        match self {
            Self::Top => Some(DVec3::Z),
            Self::Bottom => Some(DVec3::NEG_Z),
            Self::PosX => Some(DVec3::X),
            Self::NegX => Some(DVec3::NEG_X),
            Self::PosY => Some(DVec3::Y),
            Self::NegY => Some(DVec3::NEG_Y),
            Self::Center | Self::Largest => None,
        }
    }
}

/// A flat region of a part, in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    /// Outward normal (unit).
    pub normal: DVec3,
    /// Area-weighted centre.
    pub centre: DVec3,
    /// Area, mm².
    pub area: f64,
}

/// A triangle in world coordinates: normal (unit), centroid, area.
type Tri = (DVec3, DVec3, f64);

/// A part's triangles in world coordinates, and its pose.
fn world_triangles(station: &Station, id: ObjectId) -> Option<(Vec<Tri>, Pose)> {
    let obj = station.object(id)?;
    let mesh = station.mesh(obj.mesh?)?;
    let pose = station.world_pose(id)?;
    let pos: Vec<DVec3> = mesh
        .positions()
        .iter()
        .map(|p| pose.transform_point(p.as_dvec3()))
        .collect();
    let mut out = Vec::with_capacity(mesh.triangles().len());
    for t in mesh.triangles() {
        let (Some(a), Some(b), Some(c)) = (
            pos.get(t[0] as usize),
            pos.get(t[1] as usize),
            pos.get(t[2] as usize),
        ) else {
            continue;
        };
        let cross = (*b - *a).cross(*c - *a);
        let len = cross.length();
        if len <= 1e-12 {
            continue;
        }
        out.push((cross / len, (*a + *b + *c) / 3.0, len * 0.5));
    }
    Some((out, pose))
}

/// The world bounding box of a part's mesh.
#[must_use]
pub fn world_bounds(station: &Station, id: ObjectId) -> Option<(DVec3, DVec3)> {
    let obj = station.object(id)?;
    let mesh = station.mesh(obj.mesh?)?;
    let pose = station.world_pose(id)?;
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for p in mesh.positions() {
        let w = pose.transform_point(p.as_dvec3());
        lo = lo.min(w);
        hi = hi.max(w);
    }
    lo.is_finite().then_some((lo, hi))
}

/// How far apart two points of one flat face may lie off its plane (mm):
/// half a millimetre, more for big parts.
fn plane_tolerance(lo: DVec3, hi: DVec3) -> f64 {
    ((hi - lo).length() * 1e-4).max(0.5)
}

/// A frame with Z along `normal` and X along the part's own X axis laid
/// onto the face (its Y when X is along the normal).
fn frame_on(normal: DVec3, centre: DVec3, part: DQuat) -> Pose {
    let z = normal.normalize_or(DVec3::Z);
    let mut x = part * DVec3::X;
    x -= z * x.dot(z);
    if x.length() < 1e-6 {
        x = part * DVec3::Y;
        x -= z * x.dot(z);
    }
    let x = x.normalize_or(DVec3::X);
    let y = z.cross(x);
    let m = glam::DMat3::from_cols(x, y, z);
    Pose {
        translation: centre,
        rotation: DQuat::from_mat3(&m).normalize(),
    }
}

/// The frame on a side of a part; `None` when it has no shape (or no
/// face that way).
#[must_use]
pub fn face_frame(station: &Station, id: ObjectId, side: Side) -> Option<Pose> {
    let (tris, pose) = world_triangles(station, id)?;
    let (lo, hi) = world_bounds(station, id)?;
    match side {
        Side::Center => Some(Pose {
            translation: (lo + hi) * 0.5,
            rotation: pose.rotation,
        }),
        Side::Largest => {
            let f = faces(station, id).into_iter().next()?;
            Some(frame_on(f.normal, f.centre, pose.rotation))
        }
        _ => {
            let d = side.direction()?;
            let tol = plane_tolerance(lo, hi);
            let facing: Vec<&Tri> = tris.iter().filter(|(n, _, _)| n.dot(d) > 0.996).collect();
            let far = facing
                .iter()
                .map(|(_, c, _)| c.dot(d))
                .fold(f64::NEG_INFINITY, f64::max);
            if !far.is_finite() {
                return None;
            }
            let (mut sum, mut area, mut normal) = (DVec3::ZERO, 0.0, DVec3::ZERO);
            for (n, c, a) in facing {
                if (c.dot(d) - far).abs() <= tol {
                    sum += *c * *a;
                    area += *a;
                    normal += *n * *a;
                }
            }
            (area > 0.0).then(|| frame_on(normal, sum / area, pose.rotation))
        }
    }
}

/// The flat regions of a part, largest first (normals within about 3°
/// and on one plane are one region; regions under 1 % of the largest are
/// left out).
#[must_use]
pub fn faces(station: &Station, id: ObjectId) -> Vec<Face> {
    let Some((tris, _)) = world_triangles(station, id) else {
        return Vec::new();
    };
    let Some((lo, hi)) = world_bounds(station, id) else {
        return Vec::new();
    };
    let tol = plane_tolerance(lo, hi);
    let mut regions: Vec<(DVec3, f64, DVec3, f64)> = Vec::new(); // normal·area, offset, centre·area, area
    for (n, c, a) in &tris {
        let offset = c.dot(*n);
        if let Some(r) = regions.iter_mut().find(|r| {
            let rn = r.0.normalize_or(DVec3::Z);
            rn.dot(*n) > 0.9986 && (r.1 - offset).abs() <= tol
        }) {
            r.0 += *n * *a;
            r.2 += *c * *a;
            r.3 += *a;
        } else {
            regions.push((*n * *a, offset, *c * *a, *a));
        }
    }
    regions.sort_by(|a, b| b.3.total_cmp(&a.3));
    let biggest = regions.first().map_or(0.0, |r| r.3);
    regions
        .into_iter()
        .filter(|r| r.3 >= biggest * 0.01)
        .map(|r| Face {
            normal: r.0.normalize_or(DVec3::Z),
            centre: r.2 / r.3,
            area: r.3,
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_tables_top_and_sides() {
        let state = crate::state::AppState::demo();
        let table = state.object_by_name("Table").unwrap();
        // The table: x 1200..2000, y -300..300, z 0..720 in the world.
        let top = face_frame(&state.station, table, Side::Top).unwrap();
        assert!((top.translation - DVec3::new(1600.0, 0.0, 720.0)).length() < 1e-6);
        assert!((top.rotation * DVec3::Z - DVec3::Z).length() < 1e-9);
        let px = face_frame(&state.station, table, Side::PosX).unwrap();
        assert!((px.translation - DVec3::new(2000.0, 0.0, 360.0)).length() < 1e-6);
        assert!((px.rotation * DVec3::Z - DVec3::X).length() < 1e-9);
        let bottom = face_frame(&state.station, table, Side::Bottom).unwrap();
        assert!((bottom.rotation * DVec3::Z - DVec3::NEG_Z).length() < 1e-9);
        let c = face_frame(&state.station, table, Side::Center).unwrap();
        assert!((c.translation - DVec3::new(1600.0, 0.0, 360.0)).length() < 1e-6);
        // Six faces; the largest are the ±Y sides (800 × 720), then the top
        // and bottom (800 × 600).
        let f = faces(&state.station, table);
        assert_eq!(f.len(), 6);
        assert!((f[0].area - 576_000.0).abs() < 1e-3);
        assert!((f[2].area - 480_000.0).abs() < 1e-3);
        assert_eq!(Side::from_word("face:Top"), Some(Side::Top));
        assert_eq!(Side::from_word("centre"), Some(Side::Center));
        assert_eq!(Side::from_word("side"), None);
    }
}
