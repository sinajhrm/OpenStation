//! Collision geometry: convex shapes, a distance query between them, and
//! triangle-mesh parts.
//!
//! This is the narrow phase and the shapes of the collision check
//! (`docs/milestones/m3-kinematics.md`: AABB broad phase, convex narrow
//! phase). The scene, the collision matrix and contact times along a run
//! build on it.
//!
//! - [`aabb`]: axis-aligned boxes in `f64`.
//! - [`shape`]: convex shapes as support functions. A robot link or a tool
//!   is a union of [`ConvexPolytope`]s, one per primitive; [`Placed`] puts
//!   one under a pose; [`Tri`] is one triangle of a part.
//! - [`gjk`]: [`distance`], GJK with the signed-volumes sub-algorithm. It
//!   returns an upper bound, a lower bound and the nearest points.
//! - [`trimesh`]: [`TriMesh`], a part as its exact triangles over the
//!   mesh's own BVH: nearest triangle, box query, closedness and an
//!   inside test.
//!
//! # Rules of the module
//!
//! - All collision arithmetic is `f64`, in millimetres. Only the node
//!   boxes of the shared BVH are `f32`; every crossing between the two is
//!   padded by [`F32_PAD_MM`].
//! - There is one BVH, in `station-model`, cached on the mesh
//!   ([`station_model::mesh::Mesh::bvh`]) and shared with picking. This
//!   module has no tree and no mesh cache of its own.
//! - Shapes and queries are in one frame, chosen by the caller: a link
//!   piece against a part is placed into the part's frame.
//! - Single-threaded and deterministic: the same input gives the same
//!   answer bit for bit. A caller may run queries on several threads.
//!
//! # What "in contact" means for a part
//!
//! Triangles see only the surface. A convex piece that touches no
//! triangle of a closed part is wholly inside it or wholly outside, so one
//! point decides:
//!
//! ```text
//! in_contact = distance <= clearance + tol || (mesh.is_closed() && mesh.contains(piece.any_point()))
//! ```

pub mod aabb;
pub mod gjk;
pub mod shape;
pub mod trimesh;

#[cfg(test)]
mod testkit;

pub use aabb::{Aabb, F32_PAD_MM};
pub use gjk::{GjkResult, distance};
pub use shape::{ConvexPolytope, Placed, Support, Tri};
pub use trimesh::{MeshDistance, TriMesh};
