//! What is drawn for a station object, decided in one place.
//!
//! The window's draw list, the renderer's passes and the tests all ask the
//! functions here, so a display mode means the same thing everywhere, and
//! "a display change shows on the next frame" can be checked without a GPU:
//! the draw list is built from the station every frame through
//! [`object_draw`].
//!
//! No GPU type is used here.

use station_model::mesh::Mesh;
use station_model::scene::{DisplayMode, ObjectId, Station};

/// An object whose opacity is below this is drawn in the blended pass,
/// after the solid ones and sorted far to near.
pub const TRANSPARENT_BELOW: f32 = 0.999;

/// Whether an opacity is drawn see-through ([`TRANSPARENT_BELOW`]).
#[must_use]
pub fn is_transparent(opacity: f32) -> bool {
    opacity < TRANSPARENT_BELOW
}

/// Which mesh passes draw an item of this effective display mode. Edges
/// are a pass of their own, drawn whenever the item carries an edge style
/// ([`edge_look`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Passes {
    /// Filled, lit triangles.
    pub fill: bool,
    /// Vertices as points.
    pub points: bool,
}

/// The mesh passes of a display mode.
#[must_use]
pub const fn passes(mode: DisplayMode) -> Passes {
    Passes {
        fill: matches!(mode, DisplayMode::Shaded | DisplayMode::ShadedEdges),
        points: matches!(mode, DisplayMode::Points),
    }
}

/// Why an object's edges are drawn: it decides their colour and width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeLook {
    /// The selection's bold outline.
    Selected,
    /// The outline of the object under the pointer.
    Hovered,
    /// The object's own edges (the edge display modes).
    Own,
}

/// Whether a mesh is outlined when it is selected or under the pointer: a
/// CAD part's real edges, or a mesh small enough that every triangle edge
/// can be shown.
#[must_use]
pub fn outlined(mesh: &Mesh) -> bool {
    mesh.outline().is_some() || mesh.triangle_count() <= 400
}

/// The edges of an object drawn in `mode`, when they are drawn: the
/// selection and the object under the pointer are outlined (when the mesh
/// is `outlined`, and not as points), and the edge display modes draw the
/// object's own edges. A bounding box has no mesh edges.
#[must_use]
pub fn edge_look(
    mode: DisplayMode,
    selected: bool,
    hovered: bool,
    outlined: bool,
) -> Option<EdgeLook> {
    if mode == DisplayMode::BoundingBox {
        return None;
    }
    let outline = outlined && mode != DisplayMode::Points;
    if selected && outline {
        Some(EdgeLook::Selected)
    } else if hovered && outline {
        Some(EdgeLook::Hovered)
    } else if matches!(mode, DisplayMode::ShadedEdges | DisplayMode::Wireframe) {
        Some(EdgeLook::Own)
    } else {
        None
    }
}

/// How one station object is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ObjectDraw {
    /// Not drawn: it is hidden, or it is not in the station.
    Hidden,
    /// Shown, but it has no mesh (a work object: its frame is drawn by the
    /// overlays, not here).
    NoGeometry,
    /// Its bounding box as lines, in place of its mesh (nothing when the
    /// mesh has no vertices).
    BoundingBox {
        /// Drawn in the selection's colour.
        selected: bool,
    },
    /// Its mesh.
    Mesh {
        /// The effective display mode: the station's global mode when one
        /// is set, else the object's own.
        mode: DisplayMode,
        /// Filled triangles are drawn.
        fill: bool,
        /// Vertices are drawn as points.
        points: bool,
        /// Edges are drawn.
        edges: bool,
        /// Opacity, 0 to 1; see-through below [`TRANSPARENT_BELOW`].
        opacity: f32,
    },
}

/// How the object `id` is drawn, from the station as it is now.
///
/// `selected` and `hovered` are the window's (an object that is selected is
/// not also treated as hovered); `outlined` is [`outlined`] of its mesh.
#[must_use]
pub fn object_draw(
    station: &Station,
    id: ObjectId,
    selected: bool,
    hovered: bool,
    outlined: bool,
) -> ObjectDraw {
    let Some(obj) = station.object(id) else {
        return ObjectDraw::Hidden;
    };
    if !obj.display.visible {
        return ObjectDraw::Hidden;
    }
    if obj.mesh.is_none() {
        return ObjectDraw::NoGeometry;
    }
    let mode = station.global_mode.unwrap_or(obj.display.mode);
    if mode == DisplayMode::BoundingBox {
        return ObjectDraw::BoundingBox { selected };
    }
    let Passes { fill, points } = passes(mode);
    ObjectDraw::Mesh {
        mode,
        fill,
        points,
        edges: edge_look(mode, selected, hovered && !selected, outlined).is_some(),
        opacity: obj.display.opacity(),
    }
}

// ASSUMPTION: colours typed as sRGB (`rrggbb`) become the stored linear
// values with a plain 2.2 power, the approximation the line pens already
// use; it is not the piecewise sRGB transfer curve. An OpenStation choice
// (docs/decisions.md, package M2-a2), good enough for display.
const GAMMA: f32 = 2.2;

/// An sRGB colour (0 to 255 a channel) as the stored, linear colour.
#[must_use]
pub fn linear_from_srgb(c: [u8; 3]) -> [f32; 3] {
    c.map(|v| (f32::from(v) / 255.0).powf(GAMMA))
}

/// A stored, linear colour as sRGB (0 to 255 a channel), rounded; the
/// inverse of [`linear_from_srgb`]. Channels outside 0 to 1 are clamped.
#[must_use]
pub fn srgb_from_linear(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| {
        let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        // In 0..=255 by the clamp above.
        (v.powf(1.0 / GAMMA) * 255.0).round() as u8
    })
}

/// A stored, linear colour as `rrggbb` ([`srgb_from_linear`]).
#[must_use]
pub fn hex_from_linear(c: [f32; 3]) -> String {
    let [r, g, b] = srgb_from_linear(c);
    format!("{r:02x}{g:02x}{b:02x}")
}

/// `rrggbb` (a `#` in front allowed) as sRGB channels; `None` when it is
/// not six hexadecimal digits.
#[must_use]
pub fn srgb_from_hex(text: &str) -> Option<[u8; 3]> {
    let hex = text.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use station_model::scene::{ObjectKind, Pose};

    /// A station with one cuboid part and one work object (no mesh).
    fn station() -> (Station, ObjectId, ObjectId) {
        let mut s = Station::new();
        let mesh = s.add_mesh(Mesh::cuboid(glam::Vec3::ZERO, glam::Vec3::ONE));
        let part = s
            .add_object("Part", ObjectKind::Part, Pose::IDENTITY, Some(mesh))
            .unwrap();
        let frame = s
            .add_object("Frame", ObjectKind::WorkObject, Pose::IDENTITY, None)
            .unwrap();
        (s, part, frame)
    }

    #[test]
    fn passes_per_mode() {
        let rows = [
            (DisplayMode::Shaded, true, false),
            (DisplayMode::ShadedEdges, true, false),
            (DisplayMode::Wireframe, false, false),
            (DisplayMode::Points, false, true),
            (DisplayMode::BoundingBox, false, false),
        ];
        // Every mode has a row.
        assert_eq!(rows.map(|r| r.0), DisplayMode::ALL);
        for (mode, fill, points) in rows {
            assert_eq!(passes(mode), Passes { fill, points }, "{mode:?}");
        }
    }

    #[test]
    fn object_draw_follows_own_then_global_mode() {
        let (mut s, part, _) = station();
        let draw = |s: &Station| object_draw(s, part, false, false, true);
        // What each mode draws for a part that is neither selected nor
        // under the pointer: (fill, points, edges).
        let expected = |mode| match mode {
            DisplayMode::Shaded => Some((true, false, false)),
            DisplayMode::ShadedEdges => Some((true, false, true)),
            DisplayMode::Wireframe => Some((false, false, true)),
            DisplayMode::Points => Some((false, true, false)),
            DisplayMode::BoundingBox => None,
        };
        let check = |s: &Station, mode: DisplayMode| match expected(mode) {
            Some((fill, points, edges)) => assert_eq!(
                draw(s),
                ObjectDraw::Mesh {
                    mode,
                    fill,
                    points,
                    edges,
                    opacity: 1.0
                },
                "{mode:?}"
            ),
            None => assert_eq!(draw(s), ObjectDraw::BoundingBox { selected: false }),
        };
        // Its own mode.
        for mode in DisplayMode::ALL {
            s.object_mut(part).unwrap().display.mode = mode;
            check(&s, mode);
        }
        // The global mode wins over its own, whatever that is.
        s.object_mut(part).unwrap().display.mode = DisplayMode::Points;
        for mode in DisplayMode::ALL {
            s.global_mode = Some(mode);
            check(&s, mode);
        }
        // Without a global mode its own is back.
        s.global_mode = None;
        check(&s, DisplayMode::Points);
    }

    #[test]
    fn hidden_and_meshless_objects() {
        let (mut s, part, frame) = station();
        assert_eq!(
            object_draw(&s, frame, false, false, false),
            ObjectDraw::NoGeometry
        );
        s.object_mut(part).unwrap().display.visible = false;
        assert_eq!(object_draw(&s, part, true, false, true), ObjectDraw::Hidden);
        // Hidden wins over the global mode and over having no mesh.
        s.global_mode = Some(DisplayMode::BoundingBox);
        assert_eq!(
            object_draw(&s, part, false, false, true),
            ObjectDraw::Hidden
        );
        s.object_mut(frame).unwrap().display.visible = false;
        assert_eq!(
            object_draw(&s, frame, false, false, false),
            ObjectDraw::Hidden
        );
        // An object that is not in the station is not drawn.
        assert_eq!(
            object_draw(&s, ObjectId(9999), false, false, false),
            ObjectDraw::Hidden
        );
        // A selected bounding box says so (it takes the selection colour).
        s.object_mut(part).unwrap().display.visible = true;
        assert_eq!(
            object_draw(&s, part, true, false, true),
            ObjectDraw::BoundingBox { selected: true }
        );
    }

    #[test]
    fn selection_and_hover_outline_but_not_points_or_large_meshes() {
        use DisplayMode::{BoundingBox, Points, Shaded, ShadedEdges, Wireframe};
        // Selected wins over hovered; both need an outlined mesh.
        assert_eq!(
            edge_look(Shaded, true, true, true),
            Some(EdgeLook::Selected)
        );
        assert_eq!(
            edge_look(Shaded, false, true, true),
            Some(EdgeLook::Hovered)
        );
        assert_eq!(edge_look(Shaded, true, true, false), None);
        assert_eq!(edge_look(Shaded, false, false, true), None);
        // The edge modes draw their own edges when nothing outlines them.
        assert_eq!(
            edge_look(ShadedEdges, false, false, false),
            Some(EdgeLook::Own)
        );
        assert_eq!(
            edge_look(Wireframe, true, false, false),
            Some(EdgeLook::Own)
        );
        assert_eq!(
            edge_look(Wireframe, true, false, true),
            Some(EdgeLook::Selected)
        );
        // Points and bounding boxes never draw mesh edges.
        assert_eq!(edge_look(Points, true, true, true), None);
        assert_eq!(edge_look(BoundingBox, true, true, true), None);
        // The drawn object reports the same.
        let (mut s, part, _) = station();
        let edges = |s: &Station, selected, hovered, outlined| match object_draw(
            s, part, selected, hovered, outlined,
        ) {
            ObjectDraw::Mesh { edges, .. } => edges,
            other => panic!("{other:?}"),
        };
        assert!(!edges(&s, false, false, true));
        assert!(edges(&s, true, false, true));
        assert!(edges(&s, false, true, true));
        assert!(!edges(&s, true, false, false));
        s.object_mut(part).unwrap().display.mode = Points;
        assert!(!edges(&s, true, true, true));
        // The demo cuboid is small: outlined.
        let mesh = s.object(part).unwrap().mesh.unwrap();
        assert!(outlined(s.mesh(mesh).unwrap()));
    }

    #[test]
    fn transparent_below_the_renderer_threshold() {
        assert!(is_transparent(0.9985));
        assert!(!is_transparent(0.9995));
        assert!(!is_transparent(1.0));
        assert!(is_transparent(0.0));
        // The object's opacity is what is reported.
        let (mut s, part, _) = station();
        for opacity in [0.9985_f32, 0.9995, 0.5] {
            s.object_mut(part).unwrap().display.set_opacity(opacity);
            let ObjectDraw::Mesh { opacity: drawn, .. } = object_draw(&s, part, false, false, true)
            else {
                panic!("a mesh");
            };
            assert_eq!(drawn, opacity);
            assert_eq!(is_transparent(drawn), opacity < 0.999);
        }
    }

    #[test]
    fn srgb_linear_round_trip_every_channel() {
        for v in 0..=255_u8 {
            let linear = linear_from_srgb([v, v, v]);
            assert!(linear.iter().all(|c| (0.0..=1.0).contains(c)), "{v}");
            assert_eq!(srgb_from_linear(linear), [v, v, v], "{v}");
        }
        // The ends are exact, and the curve is the 2.2 power.
        assert_eq!(linear_from_srgb([0, 255, 0]), [0.0, 1.0, 0.0]);
        let mid = linear_from_srgb([128, 128, 128])[0];
        assert!((mid - (128.0_f32 / 255.0).powf(2.2)).abs() < 1e-7, "{mid}");
        assert!(mid < 0.5, "darker than a straight line: {mid}");
        // Out-of-range and not-a-number channels do not wrap.
        assert_eq!(srgb_from_linear([-1.0, 2.0, f32::NAN]), [0, 255, 0]);
    }

    #[test]
    fn hex_colours_read_and_write() {
        assert_eq!(srgb_from_hex("ff8000"), Some([255, 128, 0]));
        assert_eq!(srgb_from_hex(" #FF8000 "), Some([255, 128, 0]));
        for bad in ["", "ff80", "ff80000", "gg0000", "#ff80", "ff 800", "ÿÿÿ"] {
            assert_eq!(srgb_from_hex(bad), None, "{bad:?}");
        }
        assert_eq!(
            hex_from_linear(linear_from_srgb([255, 128, 0])),
            "ff8000".to_owned()
        );
    }
}
