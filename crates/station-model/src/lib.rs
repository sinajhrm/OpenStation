//! Station data model, persistence, versioning, and migration.
//!
//! # Contract
//!
//! The in-memory model of a station — robots, tools, fixtures, work objects,
//! geometry references, signal wiring — and its on-disk form: a versioned
//! archive (`station.json` + assets) with an explicit schema version and a
//! documented migration path between versions. No undocumented binary blobs
//! (see `docs/architecture.md`, "Persistence").
//!
//! This crate owns *what a station is*; it knows nothing about how a station
//! is rendered (that is the UI crate's job) nor how robots move (`kine`).
//!
//! UI-agnostic: no rendering or windowing dependency may ever appear here.
//!
//! # M2 status
//!
//! [`mesh`]: indexed triangle meshes (millimetres, `f32`), bounds, normals,
//! unique edges. [`import`]: glTF 2.0 / STL / OBJ into one mesh per file in
//! the station convention (mm, Z up). [`scene`]: the station scene graph —
//! objects with kinds, `f64` poses, parent links, per-object display
//! properties, a global display override, and targets. The on-disk archive
//! format lands later in M2. [`robots`]: the catalog of robot descriptions
//! (link lengths, axis ranges and speeds, home position, each with its
//! source) that `kine` builds its models from, and the approximate link
//! shapes generated from a description (not the maker's CAD): convex pieces
//! per link and their merge into one mesh per link. [`gltf_sample`]: a
//! generated torus as a binary glTF of any size, the test model of the
//! performance check.

pub mod bvh;
pub mod curves;
pub mod export;
pub mod gltf_sample;
pub mod import;
pub mod mesh;
pub mod robots;
pub mod sat;
pub mod scene;
pub mod shapes;
pub mod step;
pub mod toolpath;

#[cfg(test)]
mod testutil;

/// This crate's version as compiled into the binary.
#[must_use]
pub fn crate_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_nonempty() {
        assert!(!super::crate_version().is_empty());
    }
}
