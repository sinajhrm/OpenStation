//! The collision scene: the robot's bodies, the parts around it, the
//! matrix of pairs that are checked, and the check of one pose.
//!
//! A [`MovingBody`] is a link, the base or the tool: a union of convex
//! pieces modelled at the zero pose in robot-base coordinates, carried by
//! one link. A [`StaticBody`] is a part: a triangle mesh under a world
//! pose. The [`Matrix`] says which pairs are left out, and why.
//!
//! Pairs that are checked: moving against moving and moving against
//! static, where the matrix has the pair on. Never checked: a body against
//! itself, static against static, and anything carried by link 0 (the
//! base) against a static body or against another body on link 0. Those
//! cannot change while the robot moves, so a robot standing on a floor
//! part does not report a contact on every run.
//!
//! # The motion bound
//!
//! For a body on link `i` and a joint `j <= i`,
//!
//! ```text
//! R[i][j] = sum over k = j .. i-1 of |a(k+1) - a(k)|  +  max over the body's points p of |p - a(i)|
//! ```
//!
//! where `a(k)` is a point on axis `k` at the zero pose
//! ([`crate::model::JointAxis::anchor`]). `a(k)` and `a(k+1)` both ride on
//! link `k`, and `p` and `a(i)` both ride on link `i`, so every term is the
//! same at every configuration, and by the triangle inequality
//! `R[i][j] >= |p - a(j)| >= the distance from p to axis j`. A point's
//! speed is at most the sum over the joints of `|joint speed| x distance
//! to that axis`, so while the joints go from `q` to `q + dq` along a
//! straight line in joint space no point of the body travels further than
//! `sum of R[i][j] * |dq[j]|`. Conservative advancement
//! ([`super::sweep`]) rests on this bound.

use super::aabb::Aabb;
use super::gjk;
use super::shape::{ConvexPolytope, Placed, Support};
use super::trimesh::TriMesh;
use crate::fk;
use crate::model::RobotModel;
use glam::DVec3;
use station_model::scene::Pose;
use std::collections::BTreeMap;
use std::sync::Arc;

// ASSUMPTION: the contact tolerance is OpenStation's choice (the collision
// brief's value). Two bodies whose distance is at most the clearance plus
// this count as in contact. It goes into `docs/decisions.md` with the
// collision assumptions.
/// Contact tolerance (mm): bodies this close count as touching.
pub const CONTACT_TOL_MM: f64 = 0.01;

/// Names a body of the scene.
///
/// The order (links, then the tool, then objects by id) is the order of
/// the two bodies in every reported pair: `a < b`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum BodyKey {
    /// A robot link: 0 is the base, 1 to 6 the links.
    Link(u8),
    /// The tool on the flange.
    Tool,
    /// A station object, by its id.
    Object(u64),
}

impl BodyKey {
    /// The body belongs to the robot itself (base, link or tool).
    #[must_use]
    pub fn is_robot(self) -> bool {
        matches!(self, Self::Link(_) | Self::Tool)
    }
}

/// A body the robot carries: convex pieces at the zero pose in robot-base
/// coordinates, moved by link `link`.
#[derive(Debug, Clone, PartialEq)]
pub struct MovingBody {
    /// The body's name in pairs and in the matrix.
    pub key: BodyKey,
    /// The link that carries it: 0 (the base, which does not move) to 6.
    /// The tool rides on link 6. Values above 6 are taken as 6.
    pub link: u8,
    /// The convex pieces whose union is the body. A link is one piece per
    /// primitive; a hull of the whole link would fill its concave gaps.
    pub pieces: Vec<ConvexPolytope>,
}

impl MovingBody {
    /// The shell of link `k` (0 = the base), from pieces at the zero pose
    /// in robot-base coordinates.
    #[must_use]
    pub fn link(k: u8, pieces: Vec<ConvexPolytope>) -> Self {
        let k = k.min(6);
        Self {
            key: BodyKey::Link(k),
            link: k,
            pieces,
        }
    }

    /// The tool, from pieces given in the flange frame: they are moved by
    /// the model's zero-pose flange into robot-base coordinates, so link 6
    /// carries them like its own shell.
    #[must_use]
    pub fn tool(model: &RobotModel, flange_pieces: &[ConvexPolytope]) -> Self {
        let pieces = flange_pieces
            .iter()
            .filter_map(|piece| {
                ConvexPolytope::new(
                    piece
                        .vertices()
                        .iter()
                        .map(|v| model.flange_zero.transform_point(*v))
                        .collect(),
                )
            })
            .collect();
        Self {
            key: BodyKey::Tool,
            link: 6,
            pieces,
        }
    }
}

/// A part of the station: a triangle mesh that stays where it is.
#[derive(Debug, Clone)]
pub struct StaticBody {
    /// The body's name in pairs and in the matrix.
    pub key: BodyKey,
    /// The part's triangles (shared with the station's mesh).
    pub mesh: Arc<TriMesh>,
    /// Where the mesh stands in the world.
    pub world: Pose,
}

/// Why a pair is not checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffReason {
    /// The two bodies are next to each other on the arm.
    Adjacent,
    /// The two robot bodies touch at the all-zero pose (the shapes are
    /// approximate).
    TouchAtHome,
    /// The user turned the pair off.
    User,
}

/// Which pairs of bodies are checked. Every pair is on unless it is listed
/// here with the reason it is off.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Matrix {
    /// Keys are ordered `(smaller, larger)`.
    off: BTreeMap<(BodyKey, BodyKey), OffReason>,
}

impl Matrix {
    /// A matrix with every pair on.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn key(a: BodyKey, b: BodyKey) -> (BodyKey, BodyKey) {
        (a.min(b), a.max(b))
    }

    /// Whether the pair is checked. The order of `a` and `b` does not
    /// matter. A body is never checked against itself.
    #[must_use]
    pub fn enabled(&self, a: BodyKey, b: BodyKey) -> bool {
        a != b && !self.off.contains_key(&Self::key(a, b))
    }

    /// Why the pair is off, or `None` when it is on.
    #[must_use]
    pub fn reason(&self, a: BodyKey, b: BodyKey) -> Option<OffReason> {
        self.off.get(&Self::key(a, b)).copied()
    }

    /// Turns a pair on or off. Turning a pair on removes its entry, also
    /// when it was off by default: a later reset
    /// ([`CollisionScene::default_matrix`]) brings the default back.
    /// Turning off a pair that is already off keeps its reason. A body
    /// paired with itself is ignored.
    pub fn set(&mut self, a: BodyKey, b: BodyKey, on: bool) {
        if a == b {
            return;
        }
        let key = Self::key(a, b);
        if on {
            self.off.remove(&key);
        } else {
            self.off.entry(key).or_insert(OffReason::User);
        }
    }

    /// The pairs that are off, each as `(smaller, larger, reason)`, in
    /// order.
    pub fn off_pairs(&self) -> impl Iterator<Item = (BodyKey, BodyKey, OffReason)> + '_ {
        self.off.iter().map(|(&(a, b), &why)| (a, b, why))
    }
}

/// One pair in contact at a pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairHit {
    /// The smaller key of the pair.
    pub a: BodyKey,
    /// The larger key of the pair.
    pub b: BodyKey,
    /// The distance between the bodies (mm), never above the true one;
    /// 0 when they overlap or one is inside a closed part.
    pub distance: f64,
    /// Where (world, mm): midway between the nearest points, or a point
    /// of the piece that is inside the part.
    pub point: DVec3,
}

/// The second body of a checked pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Other {
    /// Index into the scene's moving bodies.
    Moving(usize),
    /// Index into the scene's static bodies.
    Static(usize),
}

/// A pair that is checked. For two moving bodies `a` is the one on the
/// lower link (or the same link).
#[derive(Debug, Clone, Copy)]
pub(super) struct Pair {
    /// Index into the scene's moving bodies.
    pub(super) a: usize,
    pub(super) other: Other,
    /// The pair as reported: `(smaller, larger)`.
    pub(super) keys: (BodyKey, BodyKey),
}

/// Where every link stands at one joint vector: entry `i` maps zero-pose
/// geometry of link `i` into the world.
#[derive(Debug, Clone, Copy)]
pub(super) struct Posed {
    pub(super) links: [Pose; 7],
}

/// A distance with the place it was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Near {
    /// A lower bound of the distance (mm); 0 when touching or inside.
    pub(super) dist: f64,
    /// World coordinates.
    pub(super) point: DVec3,
}

/// A clearance as the checks use it: negative or non-finite means none.
pub(super) fn sane_clearance(clearance: f64) -> f64 {
    if clearance.is_finite() && clearance > 0.0 {
        clearance
    } else {
        0.0
    }
}

/// The robot, its tool and the parts around it, ready for collision
/// checks: one pose ([`Self::check_pose`]) or a whole run
/// ([`Self::sweep_range`]).
///
/// Queries only read the scene, so several threads may sweep parts of one
/// run at the same time.
#[derive(Debug, Clone)]
pub struct CollisionScene {
    model: RobotModel,
    base_world: Pose,
    moving: Vec<MovingBody>,
    statics: Vec<StaticBody>,
    /// Which pairs are checked. [`Self::new`] starts it at
    /// [`Self::default_matrix`]; change it freely between checks.
    pub matrix: Matrix,
    /// `lever[body][j]`: how far (mm) any point of moving body `body` can
    /// travel per radian of joint `j + 1`; 0 for joints past its link.
    lever: Vec<[f64; 6]>,
    /// Per static body: the inverse of its world pose.
    from_world: Vec<Pose>,
    /// Per static body: a world box that holds it.
    static_boxes: Vec<Aabb>,
}

impl CollisionScene {
    /// Builds a scene. `base_world` places the robot's base frame in the
    /// world; `moving` are the robot's bodies (see [`MovingBody`]) and
    /// `statics` the parts. The matrix starts at
    /// [`Self::default_matrix`].
    #[must_use]
    pub fn new(
        model: &RobotModel,
        base_world: Pose,
        mut moving: Vec<MovingBody>,
        statics: Vec<StaticBody>,
    ) -> Self {
        for body in &mut moving {
            body.link = body.link.min(6);
        }
        let lever = moving.iter().map(|body| lever_row(model, body)).collect();
        let from_world = statics.iter().map(|s| s.world.inverse()).collect();
        let static_boxes = statics
            .iter()
            .map(|s| s.mesh.aabb().transformed(&s.world))
            .collect();
        let mut scene = Self {
            model: model.clone(),
            base_world,
            moving,
            statics,
            matrix: Matrix::new(),
            lever,
            from_world,
            static_boxes,
        };
        scene.matrix = scene.default_matrix();
        scene
    }

    /// The robot's kinematic model.
    #[must_use]
    pub fn model(&self) -> &RobotModel {
        &self.model
    }

    /// Where the robot's base frame stands in the world.
    #[must_use]
    pub fn base_world(&self) -> Pose {
        self.base_world
    }

    /// The robot's bodies.
    #[must_use]
    pub fn moving(&self) -> &[MovingBody] {
        &self.moving
    }

    /// The parts.
    #[must_use]
    pub fn statics(&self) -> &[StaticBody] {
        &self.statics
    }

    /// The matrix a scene starts with: off are the pairs next to each
    /// other on the arm (link `k` and link `k + 1`, link 6 and the tool)
    /// and every other pair of robot bodies that touches at the all-zero
    /// pose. A pair of a robot body and a part is never off by default,
    /// whatever touches at the zero pose: that pose says nothing about
    /// where parts stand.
    #[must_use]
    pub fn default_matrix(&self) -> Matrix {
        let mut matrix = Matrix::new();
        let has = |key: BodyKey| self.moving.iter().any(|body| body.key == key);
        for k in 0..6_u8 {
            let (a, b) = (BodyKey::Link(k), BodyKey::Link(k + 1));
            if has(a) && has(b) {
                matrix.off.insert(Matrix::key(a, b), OffReason::Adjacent);
            }
        }
        if has(BodyKey::Link(6)) && has(BodyKey::Tool) {
            matrix.off.insert(
                Matrix::key(BodyKey::Link(6), BodyKey::Tool),
                OffReason::Adjacent,
            );
        }
        let home = self.posed(&[0.0; 6]);
        for (i, a) in self.moving.iter().enumerate() {
            for (j, b) in self.moving.iter().enumerate().skip(i + 1) {
                if a.key == b.key || !a.key.is_robot() || !b.key.is_robot() {
                    continue;
                }
                let keys = Matrix::key(a.key, b.key);
                if matrix.off.contains_key(&keys) {
                    continue;
                }
                let pair = self.moving_pair(i, j, keys);
                if self.contact_at(&pair, &home, CONTACT_TOL_MM).is_some() {
                    matrix.off.insert(keys, OffReason::TouchAtHome);
                }
            }
        }
        matrix
    }

    /// The pairs in contact at the joint vector `q`: closer than
    /// `clearance` mm (plus [`CONTACT_TOL_MM`]), or a piece wholly inside
    /// a closed part. Pairs come in a fixed order (robot pairs first). A
    /// negative or non-finite clearance is taken as 0; non-finite joints
    /// give no pairs.
    #[must_use]
    pub fn check_pose(&self, q: &[f64; 6], clearance: f64) -> Vec<PairHit> {
        if q.iter().any(|x| !x.is_finite()) {
            return Vec::new();
        }
        let threshold = sane_clearance(clearance) + CONTACT_TOL_MM;
        let posed = self.posed(q);
        self.pairs()
            .iter()
            .filter_map(|pair| {
                self.contact_at(pair, &posed, threshold)
                    .map(|near| PairHit {
                        a: pair.keys.0,
                        b: pair.keys.1,
                        distance: near.dist,
                        point: near.point,
                    })
            })
            .collect()
    }

    fn moving_pair(&self, i: usize, j: usize, keys: (BodyKey, BodyKey)) -> Pair {
        let lower_first = self.moving[i].link <= self.moving[j].link;
        let (a, b) = if lower_first { (i, j) } else { (j, i) };
        Pair {
            a,
            other: Other::Moving(b),
            keys,
        }
    }

    /// Every pair that is checked, in a fixed order: moving against
    /// moving, then moving against static.
    pub(super) fn pairs(&self) -> Vec<Pair> {
        let mut out = Vec::new();
        for (i, a) in self.moving.iter().enumerate() {
            for (j, b) in self.moving.iter().enumerate().skip(i + 1) {
                // Two bodies on the base never move against each other.
                if (a.link == 0 && b.link == 0) || !self.matrix.enabled(a.key, b.key) {
                    continue;
                }
                out.push(self.moving_pair(i, j, Matrix::key(a.key, b.key)));
            }
        }
        for (i, a) in self.moving.iter().enumerate() {
            // The base against a part is static against static.
            if a.link == 0 {
                continue;
            }
            for (s, part) in self.statics.iter().enumerate() {
                if self.matrix.enabled(a.key, part.key) {
                    out.push(Pair {
                        a: i,
                        other: Other::Static(s),
                        keys: Matrix::key(a.key, part.key),
                    });
                }
            }
        }
        out
    }

    /// Link poses in the world at the joint vector `q`.
    pub(super) fn posed(&self, q: &[f64; 6]) -> Posed {
        Posed {
            links: fk::link_transforms(&self.model, q).map(|link| self.base_world.compose(link)),
        }
    }

    /// World boxes that hold each piece of each moving body at `posed`,
    /// body by body (loose: the box of each piece's own box, moved).
    pub(super) fn piece_boxes(&self, posed: &Posed) -> Vec<Vec<Aabb>> {
        self.moving
            .iter()
            .map(|body| {
                let pose = posed.links[usize::from(body.link)];
                body.pieces
                    .iter()
                    .map(|piece| piece.aabb().transformed(&pose))
                    .collect()
            })
            .collect()
    }

    /// The world box that holds static body `s`.
    pub(super) fn static_box(&self, s: usize) -> &Aabb {
        &self.static_boxes[s]
    }

    /// How far (mm) any point of moving body `body` can travel while the
    /// joints change by `dq` along a straight line in joint space.
    pub(super) fn motion_bound(&self, body: usize, dq: &[f64; 6]) -> f64 {
        self.lever[body]
            .iter()
            .zip(dq)
            .map(|(lever, d)| lever * d.abs())
            .sum()
    }

    /// How far (mm) any point of one moving body can travel as seen from
    /// the other while the joints change by `dq`. Only the joints between
    /// the two links count: the joints below both move them together.
    pub(super) fn relative_motion_bound(&self, a: usize, b: usize, dq: &[f64; 6]) -> f64 {
        let (la, lb) = (
            usize::from(self.moving[a].link),
            usize::from(self.moving[b].link),
        );
        let (low, high, far) = if la <= lb { (la, lb, b) } else { (lb, la, a) };
        (low..high).map(|j| self.lever[far][j] * dq[j].abs()).sum()
    }

    /// The motion bound of a pair over a joint step: of the moving body
    /// against a part, of one body as seen from the other otherwise.
    pub(super) fn pair_motion_bound(&self, pair: &Pair, dq: &[f64; 6]) -> f64 {
        match pair.other {
            Other::Static(_) => self.motion_bound(pair.a, dq),
            Other::Moving(b) => self.relative_motion_bound(pair.a, b, dq),
        }
    }

    /// The smallest distance of the pair below `upper`, by surfaces only
    /// (a piece wholly inside a closed part is not seen here), with where
    /// it is. `None` when nothing is nearer than `upper`. The distance is
    /// a lower bound: never above the true one.
    pub(super) fn nearest(&self, pair: &Pair, posed: &Posed, upper: f64) -> Option<Near> {
        let body = &self.moving[pair.a];
        let mut best = upper;
        let mut out = None;
        match pair.other {
            Other::Static(s) => {
                let part = &self.statics[s];
                // Work in the part's frame: its mesh and BVH stay put.
                let pose = self.from_world[s].compose(posed.links[usize::from(body.link)]);
                let mesh_box = part.mesh.aabb();
                for piece in &body.pieces {
                    if piece.aabb().transformed(&pose).distance(&mesh_box) >= best {
                        continue;
                    }
                    let placed = Placed { shape: piece, pose };
                    let found = part.mesh.distance_to_placed(&placed, best);
                    if found.found() && found.distance < best {
                        best = found.distance;
                        let mid = (found.on_mesh + found.on_shape) * 0.5;
                        out = Some(Near {
                            dist: best,
                            point: part.world.transform_point(mid),
                        });
                    }
                }
            }
            Other::Moving(b) => {
                let other = &self.moving[b];
                let (pose_a, pose_b) = (
                    posed.links[usize::from(body.link)],
                    posed.links[usize::from(other.link)],
                );
                let boxes_b: Vec<Aabb> = other
                    .pieces
                    .iter()
                    .map(|piece| piece.aabb().transformed(&pose_b))
                    .collect();
                for piece_a in &body.pieces {
                    let box_a = piece_a.aabb().transformed(&pose_a);
                    let placed_a = Placed {
                        shape: piece_a,
                        pose: pose_a,
                    };
                    for (piece_b, box_b) in other.pieces.iter().zip(&boxes_b) {
                        if box_a.distance(box_b) >= best {
                            continue;
                        }
                        let placed_b = Placed {
                            shape: piece_b,
                            pose: pose_b,
                        };
                        let found = gjk::distance(&placed_a, &placed_b);
                        if found.lower_bound < best {
                            best = found.lower_bound;
                            out = Some(Near {
                                dist: best,
                                point: (found.on_a + found.on_b) * 0.5,
                            });
                        }
                    }
                }
            }
        }
        out
    }

    /// A point (world) of a piece of the pair's moving body that lies
    /// inside the pair's closed part, if there is one.
    fn inside(&self, pair: &Pair, posed: &Posed) -> Option<DVec3> {
        let Other::Static(s) = pair.other else {
            return None;
        };
        let part = &self.statics[s];
        if !part.mesh.is_closed() {
            return None;
        }
        let body = &self.moving[pair.a];
        let pose = self.from_world[s].compose(posed.links[usize::from(body.link)]);
        let mesh_box = part.mesh.aabb();
        body.pieces.iter().find_map(|piece| {
            let p = pose.transform_point(Support::any_point(piece));
            let in_box = p.cmpge(mesh_box.min).all() && p.cmple(mesh_box.max).all();
            (in_box && part.mesh.contains(p)).then(|| part.world.transform_point(p))
        })
    }

    /// The in-contact rule at one pose: the pair is in contact when its
    /// distance is at most `threshold`, or when a piece lies inside the
    /// closed part (a piece that touches no triangle is wholly inside or
    /// wholly outside, so one of its points decides). `None` when it is
    /// not; otherwise the distance (0 when inside) and the place.
    ///
    /// Every use of the rule goes through this one function with the same
    /// arguments for the same pose, so the answer for a sample does not
    /// depend on which part of a run asked.
    pub(super) fn contact_at(&self, pair: &Pair, posed: &Posed, threshold: f64) -> Option<Near> {
        // `nearest` finds what is strictly below its limit.
        let touching = self
            .nearest(pair, posed, threshold.next_up())
            .filter(|near| near.dist <= threshold);
        if touching.is_some_and(|near| near.dist <= 0.0) {
            return touching;
        }
        match self.inside(pair, posed) {
            Some(point) => Some(Near { dist: 0.0, point }),
            None => touching,
        }
    }
}

/// The lever table row of one body (see the module docs).
fn lever_row(model: &RobotModel, body: &MovingBody) -> [f64; 6] {
    let mut row = [0.0; 6];
    let link = usize::from(body.link.min(6));
    if link == 0 {
        return row;
    }
    // Joint `k` (1-based) is `model.joints[k - 1]`.
    let anchor = |k: usize| model.joints[k - 1].anchor;
    let own = anchor(link);
    let reach = body
        .pieces
        .iter()
        .flat_map(|piece| piece.vertices())
        .map(|p| (*p - own).length())
        .fold(0.0, f64::max);
    let mut chain = 0.0;
    for j in (1..=link).rev() {
        if j < link {
            chain += (anchor(j + 1) - anchor(j)).length();
        }
        row[j - 1] = chain + reach;
    }
    row
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::super::testkit::{box_corners, box_gap, cuboid, scripted_bodies, wall_part};
    use super::*;
    use proptest::prelude::*;

    fn model() -> RobotModel {
        RobotModel::irb4600_40_255()
    }

    /// The scripted bodies with a base whose top touches the lower arm's
    /// box at the zero pose (z = 400).
    fn bodies_with_base(model: &RobotModel) -> Vec<MovingBody> {
        let mut bodies = vec![MovingBody::link(
            0,
            vec![cuboid([-300.0, -300.0, 0.0], [300.0, 300.0, 400.0])],
        )];
        bodies.extend(scripted_bodies(model));
        bodies
    }

    proptest! {
        /// No vertex of a body travels further than the motion bound over
        /// a straight joint step, and none travels further than the
        /// relative bound as seen from a body on a lower link.
        #[test]
        fn lever_bound_holds_for_random_joint_steps(
            q0 in prop::array::uniform6(-2.5_f64..2.5),
            dq in prop::array::uniform6(-1.5_f64..1.5),
            scale in prop_oneof![Just(1.0_f64), Just(0.05), Just(0.001)],
            only in prop::option::of(0_usize..6),
        ) {
            let model = model();
            let scene = CollisionScene::new(&model, Pose::IDENTITY, scripted_bodies(&model), Vec::new());
            // One joint alone, or all six.
            let mut dq = dq.map(|d| d * scale);
            if let Some(j) = only {
                for (k, d) in dq.iter_mut().enumerate() {
                    if k != j {
                        *d = 0.0;
                    }
                }
            }
            let at = |u: f64| -> [f64; 6] { std::array::from_fn(|k| q0[k] + u * dq[k]) };
            let start = fk::link_transforms(&model, &q0);
            const STEPS: u32 = 24;
            for (i, body) in scene.moving().iter().enumerate() {
                let mu = scene.motion_bound(i, &dq);
                let link = usize::from(body.link);
                for step in 1..=STEPS {
                    let u = f64::from(step) / f64::from(STEPS);
                    let now = fk::link_transforms(&model, &at(u));
                    for piece in &body.pieces {
                        for v in piece.vertices() {
                            let moved = (now[link].transform_point(*v) - start[link].transform_point(*v)).length();
                            prop_assert!(
                                moved <= mu * u + 1e-9,
                                "{:?}: moved {moved} mm at u = {u}, bound {}", body.key, mu * u
                            );
                        }
                    }
                    // As seen from every body on a lower or the same link.
                    for (j, base) in scene.moving().iter().enumerate() {
                        let low = usize::from(base.link);
                        if low > link || i == j {
                            continue;
                        }
                        let mu_rel = scene.relative_motion_bound(j, i, &dq);
                        prop_assert_eq!(mu_rel, scene.relative_motion_bound(i, j, &dq));
                        prop_assert!(mu_rel <= mu + 1e-12);
                        let (seen0, seen) = (
                            start[low].inverse().compose(start[link]),
                            now[low].inverse().compose(now[link]),
                        );
                        for piece in &body.pieces {
                            for v in piece.vertices() {
                                let moved = (seen.transform_point(*v) - seen0.transform_point(*v)).length();
                                prop_assert!(
                                    moved <= mu_rel * u + 1e-9,
                                    "{:?} from {:?}: moved {moved} mm at u = {u}, bound {}",
                                    body.key, base.key, mu_rel * u
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn lever_table_matches_hand_values() {
        // A point body on link 3 at the axis-3 anchor: its own reach is 0,
        // so the row is the chain of anchor distances alone.
        let model = model();
        let a = |k: usize| model.joints[k - 1].anchor;
        let body = MovingBody {
            key: BodyKey::Object(9),
            link: 3,
            pieces: vec![ConvexPolytope::new(vec![a(3)]).unwrap()],
        };
        let row = lever_row(&model, &body);
        let (d12, d23) = ((a(2) - a(1)).length(), (a(3) - a(2)).length());
        assert!((d12 - 175.0_f64.hypot(495.0)).abs() < 1e-9);
        assert!((d23 - 1095.0).abs() < 1e-9);
        assert_eq!(row, [d12 + d23, d23, 0.0, 0.0, 0.0, 0.0]);
        // A point 100 mm from the anchor adds 100 to every joint up to
        // its link.
        let body = MovingBody {
            key: BodyKey::Object(9),
            link: 3,
            pieces: vec![ConvexPolytope::new(vec![a(3) + DVec3::new(0.0, 100.0, 0.0)]).unwrap()],
        };
        let far = lever_row(&model, &body);
        for j in 0..3 {
            assert!((far[j] - row[j] - 100.0).abs() < 1e-9);
        }
        assert_eq!(far[3..], [0.0; 3]);
        // The base does not move; a link above 6 is taken as 6.
        assert_eq!(
            lever_row(
                &model,
                &MovingBody::link(0, vec![cuboid([0.0; 3], [1.0; 3])])
            ),
            [0.0; 6]
        );
        let scene = CollisionScene::new(
            &model,
            Pose::IDENTITY,
            vec![MovingBody {
                key: BodyKey::Tool,
                link: 9,
                pieces: vec![cuboid([0.0; 3], [1.0; 3])],
            }],
            Vec::new(),
        );
        assert_eq!(scene.moving()[0].link, 6);
        assert!(scene.motion_bound(0, &[0.0, 0.0, 0.0, 0.0, 0.0, 1.0]) > 0.0);
    }

    #[test]
    fn default_matrix_excludes_adjacent_and_touching_at_home() {
        let model = model();
        // A gripper finger the robot carries, named as a station object,
        // overlapping the tool: not a robot body, so it stays on.
        let mut bodies = bodies_with_base(&model);
        bodies.push(MovingBody {
            key: BodyKey::Object(40),
            link: 6,
            pieces: vec![cuboid([1800.0, -10.0, 1750.0], [1900.0, 10.0, 1780.0])],
        });
        let scene = CollisionScene::new(&model, Pose::IDENTITY, bodies, Vec::new());
        let m = scene.default_matrix();
        assert_eq!(m, scene.matrix, "a new scene starts at the default matrix");
        for k in 0..6_u8 {
            assert_eq!(
                m.reason(BodyKey::Link(k), BodyKey::Link(k + 1)),
                Some(OffReason::Adjacent),
                "link {k} and link {}",
                k + 1
            );
        }
        assert_eq!(
            m.reason(BodyKey::Link(6), BodyKey::Tool),
            Some(OffReason::Adjacent)
        );
        // The base's top (z = 400) meets the lower arm's box (z from 400).
        assert_eq!(
            m.reason(BodyKey::Link(0), BodyKey::Link(2)),
            Some(OffReason::TouchAtHome)
        );
        // Everything else is on: 8 off pairs in all.
        assert_eq!(
            m.off_pairs().count(),
            8,
            "{:?}",
            m.off_pairs().collect::<Vec<_>>()
        );
        assert!(m.enabled(BodyKey::Link(0), BodyKey::Link(3)));
        assert!(m.enabled(BodyKey::Link(4), BodyKey::Link(6)));
        assert!(m.enabled(BodyKey::Link(5), BodyKey::Tool));
        assert!(m.enabled(BodyKey::Tool, BodyKey::Object(40)));
        // Lift the base 1 mm clear of the lower arm: the pair stays on.
        let mut bodies = bodies_with_base(&model);
        bodies[0] = MovingBody::link(
            0,
            vec![cuboid([-300.0, -300.0, 0.0], [300.0, 300.0, 399.0])],
        );
        let scene = CollisionScene::new(&model, Pose::IDENTITY, bodies, Vec::new());
        assert!(scene.matrix.enabled(BodyKey::Link(0), BodyKey::Link(2)));
        assert_eq!(scene.matrix.off_pairs().count(), 7);
        // Without a tool there is no tool pair.
        let mut bodies = scripted_bodies(&model);
        bodies.retain(|b| b.key != BodyKey::Tool);
        let scene = CollisionScene::new(&model, Pose::IDENTITY, bodies, Vec::new());
        assert_eq!(scene.matrix.reason(BodyKey::Link(6), BodyKey::Tool), None);
        assert_eq!(scene.matrix.off_pairs().count(), 5);
    }

    #[test]
    fn matrix_pair_order_does_not_matter() {
        let (a, b) = (BodyKey::Object(7), BodyKey::Link(3));
        let mut m = Matrix::new();
        assert!(m.enabled(a, b) && m.enabled(b, a));
        m.set(a, b, false);
        assert!(!m.enabled(a, b) && !m.enabled(b, a));
        assert_eq!(m.reason(b, a), Some(OffReason::User));
        // Listed once, smaller key first.
        assert_eq!(
            m.off_pairs().collect::<Vec<_>>(),
            vec![(BodyKey::Link(3), BodyKey::Object(7), OffReason::User)]
        );
        m.set(b, a, true);
        assert!(m.enabled(a, b));
        assert_eq!(m.off_pairs().count(), 0);
        // The order of keys: links, the tool, objects.
        assert!(BodyKey::Link(6) < BodyKey::Tool && BodyKey::Tool < BodyKey::Object(0));
        // A body is never checked against itself, and cannot be set.
        assert!(!m.enabled(a, a));
        m.set(a, a, false);
        assert_eq!(m.off_pairs().count(), 0);
    }

    #[test]
    fn user_off_then_reset() {
        let model = model();
        let wall = wall_part(1, 1000.0, 1200.0);
        let mut scene =
            CollisionScene::new(&model, Pose::IDENTITY, scripted_bodies(&model), vec![wall]);
        let defaults = scene.default_matrix();
        let (tool, part) = (BodyKey::Tool, BodyKey::Object(1));
        let at_wall = [0.6, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert!(
            scene
                .check_pose(&at_wall, 0.0)
                .iter()
                .any(|h| (h.a, h.b) == (tool, part))
        );
        // The user turns the tool-wall pair off: it is no longer reported.
        scene.matrix.set(part, tool, false);
        assert_eq!(scene.matrix.reason(tool, part), Some(OffReason::User));
        assert!(
            scene
                .check_pose(&at_wall, 0.0)
                .iter()
                .all(|h| (h.a, h.b) != (tool, part))
        );
        // The user turns a default pair on: its entry goes.
        scene.matrix.set(BodyKey::Link(3), BodyKey::Link(4), true);
        assert!(scene.matrix.enabled(BodyKey::Link(4), BodyKey::Link(3)));
        // Those boxes overlap at the zero pose, so the pair now reports.
        assert!(
            scene
                .check_pose(&[0.0; 6], 0.0)
                .iter()
                .any(|h| (h.a, h.b) == (BodyKey::Link(3), BodyKey::Link(4)))
        );
        // Turning off a default pair again keeps the default's reason.
        scene.matrix.set(BodyKey::Link(1), BodyKey::Link(2), false);
        assert_eq!(
            scene.matrix.reason(BodyKey::Link(1), BodyKey::Link(2)),
            Some(OffReason::Adjacent)
        );
        // Reset: the defaults are back, the user's change is gone.
        scene.matrix = scene.default_matrix();
        assert_eq!(scene.matrix, defaults);
        assert!(scene.matrix.enabled(tool, part));
        assert_eq!(
            scene.matrix.reason(BodyKey::Link(3), BodyKey::Link(4)),
            Some(OffReason::Adjacent)
        );
    }

    #[test]
    fn check_pose_reports_self_collision_when_wrist_bends() {
        let model = model();
        let scene =
            CollisionScene::new(&model, Pose::IDENTITY, scripted_bodies(&model), Vec::new());
        let link4 = box_corners(
            DVec3::new(430.0, -100.0, 1680.0),
            DVec3::new(1460.0, 100.0, 1850.0),
        );
        let link6 = box_corners(
            DVec3::new(1552.0, -63.0, 1702.0),
            DVec3::new(1580.0, 63.0, 1828.0),
        );
        let gap_at = |q: &[f64; 6]| {
            let t = fk::link_transforms(&model, q);
            box_gap(
                &link4.map(|c| t[4].transform_point(c)),
                &link6.map(|c| t[6].transform_point(c)),
            )
        };
        let pair = (BodyKey::Link(4), BodyKey::Link(6));
        // At the zero pose nothing of the robot touches itself.
        assert!(gap_at(&[0.0; 6]) > 90.0);
        assert_eq!(scene.check_pose(&[0.0; 6], 0.0), Vec::new());
        // Bent a right angle, the flange is still clear of the fork.
        for deg in [-90.0_f64, 90.0] {
            let q = [0.0, 0.0, 0.0, 0.0, deg.to_radians(), 0.0];
            assert!(gap_at(&q) > 1.0, "{deg}: gap {}", gap_at(&q));
            assert_eq!(scene.check_pose(&q, 0.0), Vec::new(), "{deg}");
        }
        // Bent 115 degrees either way, the flange box is in the fork end
        // of link 4: first by the independent box test, then by the check.
        for deg in [-115.0_f64, 115.0] {
            let q = [0.0, 0.0, 0.0, 0.0, deg.to_radians(), 0.0];
            let gap = gap_at(&q);
            assert!(gap < -1.0, "{deg}: the boxes should overlap, gap {gap}");
            let hits = scene.check_pose(&q, 0.0);
            assert_eq!(hits.len(), 1, "{deg}: {hits:?}");
            assert_eq!((hits[0].a, hits[0].b), pair, "{deg}");
            assert_eq!(hits[0].distance, 0.0);
            assert!(hits[0].point.is_finite());
        }
        // With the pair off, nothing is reported there.
        let mut off = scene.clone();
        off.matrix.set(pair.1, pair.0, false);
        let q = [0.0, 0.0, 0.0, 0.0, 115.0_f64.to_radians(), 0.0];
        assert_eq!(off.check_pose(&q, 0.0), Vec::new());
    }

    #[test]
    fn check_pose_takes_clearance_and_refuses_bad_joints() {
        let model = model();
        let scene = CollisionScene::new(
            &model,
            Pose::IDENTITY,
            scripted_bodies(&model),
            vec![wall_part(1, 1000.0, 1200.0)],
        );
        // At 0.54 rad the tool's corner (1880, 20) is short of the wall.
        let q = [0.54, 0.0, 0.0, 0.0, 0.0, 0.0];
        let gap = 1000.0 - (1880.0 * 0.54_f64.sin() + 20.0 * 0.54_f64.cos());
        assert!(gap > 16.0 && gap < 17.0, "{gap}");
        assert_eq!(scene.check_pose(&q, 0.0), Vec::new());
        assert_eq!(scene.check_pose(&q, gap - 0.5), Vec::new());
        let near = scene.check_pose(&q, gap + 0.5);
        assert_eq!(near.len(), 1, "{near:?}");
        assert_eq!((near[0].a, near[0].b), (BodyKey::Tool, BodyKey::Object(1)));
        assert!(
            (near[0].distance - gap).abs() < 1e-6,
            "{} against {gap}",
            near[0].distance
        );
        // Midway between the corner and the wall face.
        assert!((near[0].point.y - (1000.0 - gap / 2.0)).abs() < 1e-6);
        // A negative or NaN clearance is no clearance.
        assert_eq!(scene.check_pose(&q, -5.0), Vec::new());
        assert_eq!(scene.check_pose(&q, f64::NAN), Vec::new());
        // Joints that are not numbers give nothing, and no panic.
        assert_eq!(
            scene.check_pose(&[f64::NAN, 0.0, 0.0, 0.0, 0.0, 0.0], 0.0),
            Vec::new()
        );
        assert_eq!(scene.check_pose(&[f64::INFINITY; 6], 50.0), Vec::new());
    }

    #[test]
    fn tool_pieces_are_placed_by_the_flange_and_the_base_frame() {
        let model = model();
        // The scripted tool: x and y -20..20, z 0..300 in the flange frame.
        let tool = MovingBody::tool(&model, &[cuboid([-20.0, -20.0, 0.0], [20.0, 20.0, 300.0])]);
        assert_eq!(
            (tool.key, tool.link, tool.pieces.len()),
            (BodyKey::Tool, 6, 1)
        );
        let bb = tool.pieces[0].aabb();
        assert!(
            (bb.min - DVec3::new(1580.0, -20.0, 1745.0)).length() < 1e-9,
            "{bb:?}"
        );
        assert!(
            (bb.max - DVec3::new(1880.0, 20.0, 1785.0)).length() < 1e-9,
            "{bb:?}"
        );
        // A robot standing 5 m along world X meets a wall that stands
        // there, and not one at the origin.
        let base = Pose::from_translation(DVec3::new(5000.0, 0.0, 0.0));
        let q = [0.6, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut far_wall = wall_part(1, 1000.0, 1200.0);
        far_wall.world = base;
        let scene = CollisionScene::new(&model, base, scripted_bodies(&model), vec![far_wall]);
        assert_eq!(scene.base_world(), base);
        let hits = scene.check_pose(&q, 0.0);
        assert!(
            hits.iter()
                .any(|h| (h.a, h.b) == (BodyKey::Tool, BodyKey::Object(1))),
            "{hits:?}"
        );
        assert!(hits.iter().all(|h| h.point.x > 5000.0), "{hits:?}");
        let scene = CollisionScene::new(
            &model,
            base,
            scripted_bodies(&model),
            vec![wall_part(1, 1000.0, 1200.0)],
        );
        // The wall at the origin spans x 0..3000: the arm at x >= 5000 -
        // 200 is clear of it.
        assert_eq!(scene.check_pose(&q, 0.0), Vec::new());
    }
}
