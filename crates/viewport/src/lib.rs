//! UI-agnostic view and interaction math (ADR-007).
//!
//! # Contract
//!
//! Everything the 3D window computes that is not drawing: the orbit
//! [`camera`] (view/projection matrices, view-cube presets, near/far planes,
//! picking rays), ray [`pick`]ing against station geometry, [`snap`]ping
//! a pick to an exact target pose, and the transform [`gizmo`] (which handle
//! is under the pointer, what dragging it does). All results are `f64` and
//! deterministic, so the M2 E2E scenarios can assert exact poses.
//!
//! No rendering or windowing dependency may appear here; the UI crate turns
//! mouse input into calls on these types and draws their results.

pub mod camera;
pub mod edges;
pub mod gizmo;
pub mod pick;
pub mod snap;
