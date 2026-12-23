//! The ribbon's icons, drawn as vector shapes (the bundled fonts carry no
//! icon glyphs): each is a few lines, circles and polygons in a unit
//! square, stroked in the text colour with the accent for highlights.

use eframe::egui;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke};

/// Every icon the ribbon uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub(super) enum Icon {
    New,
    Open,
    Save,
    Import,
    Target,
    Teach,
    Path,
    AutoPath,
    Repeat,
    Frame,
    Optimize,
    Sync,
    Export,
    Select,
    Move,
    Rotate,
    Scale,
    Place,
    Box,
    Cylinder,
    Cone,
    Sphere,
    Measure,
    Delete,
    Hide,
    ShowAll,
    Fit,
    Play,
    Pause,
    Stop,
    Rewind,
    Collision,
    Camera,
    Motors,
    Reset,
    Check,
    Code,
    Insert,
    Find,
    Definition,
    Tool,
    Snap,
    Align,
    Log,
    Io,
    Gear,
    Backup,
    Undo,
    Redo,
    Copy,
    Cut,
    Paste,
    Duplicate,
    Theme,
    Panels,
    Reach,
    Zoom,
    /// Code → Station: code brackets, an arrow, a part.
    ToStation,
    /// Align to a frame: a part's frame carried onto another frame.
    AlignFrame,
    /// The Move window: a box and its see-through copy where it goes.
    MoveWindow,
    /// Box / marquee selection: dashed rectangle with selection dots.
    BoxSelect,
    /// Program a plate: a plate with its cut path, holes and a click.
    Plate,
    /// The assistant: a speech bubble with a spark.
    Assistant,
    /// AI applications (MCP): a plug into the station.
    Apps,
}

/// Draw `icon` in `rect` (square).
#[allow(clippy::too_many_lines)]
pub(super) fn paint(painter: &Painter, rect: Rect, icon: Icon, fg: Color32, accent: Color32) {
    let s = rect.width().min(rect.height());
    let o = rect.center() - egui::vec2(s / 2.0, s / 2.0);
    let p = |x: f32, y: f32| Pos2::new(o.x + x * s, o.y + y * s);
    let w = (s / 14.0).max(1.4);
    let st = Stroke::new(w, fg);
    let sa = Stroke::new(w, accent);
    let line = |a: (f32, f32), b: (f32, f32), stroke: Stroke| {
        painter.line_segment([p(a.0, a.1), p(b.0, b.1)], stroke);
    };
    let poly = |pts: &[(f32, f32)], stroke: Stroke, closed: bool| {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| p(*x, *y)).collect();
        if closed {
            painter.add(Shape::closed_line(v, stroke));
        } else {
            painter.add(Shape::line(v, stroke));
        }
    };
    let fill = |pts: &[(f32, f32)], color: Color32| {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| p(*x, *y)).collect();
        painter.add(Shape::convex_polygon(v, color, Stroke::NONE));
    };
    let circle = |c: (f32, f32), r: f32, stroke: Stroke| {
        painter.circle_stroke(p(c.0, c.1), r * s, stroke);
    };
    let dot = |c: (f32, f32), r: f32, color: Color32| {
        painter.circle_filled(p(c.0, c.1), r * s, color);
    };
    let arrow = |a: (f32, f32), b: (f32, f32), stroke: Stroke| {
        line(a, b, stroke);
        let d = egui::vec2(b.0 - a.0, b.1 - a.1);
        let len = d.length().max(1e-3);
        let u = d / len;
        let n = egui::vec2(-u.y, u.x);
        let h = 0.16;
        let back = egui::vec2(b.0, b.1) - u * h;
        line(b, ((back + n * h * 0.6).x, (back + n * h * 0.6).y), stroke);
        line(b, ((back - n * h * 0.6).x, (back - n * h * 0.6).y), stroke);
    };
    let cube = |stroke: Stroke| {
        poly(
            &[(0.2, 0.35), (0.5, 0.2), (0.8, 0.35), (0.5, 0.5)],
            stroke,
            true,
        );
        poly(
            &[(0.2, 0.35), (0.2, 0.7), (0.5, 0.85), (0.5, 0.5)],
            stroke,
            false,
        );
        poly(&[(0.8, 0.35), (0.8, 0.7), (0.5, 0.85)], stroke, false);
    };
    match icon {
        Icon::New => {
            poly(
                &[
                    (0.25, 0.1),
                    (0.6, 0.1),
                    (0.78, 0.28),
                    (0.78, 0.9),
                    (0.25, 0.9),
                ],
                st,
                true,
            );
            line((0.6, 0.1), (0.6, 0.28), st);
            line((0.6, 0.28), (0.78, 0.28), st);
            line((0.4, 0.6), (0.62, 0.6), sa);
            line((0.51, 0.49), (0.51, 0.71), sa);
        }
        Icon::Open => {
            poly(
                &[
                    (0.1, 0.25),
                    (0.38, 0.25),
                    (0.45, 0.33),
                    (0.85, 0.33),
                    (0.85, 0.8),
                    (0.1, 0.8),
                ],
                st,
                true,
            );
            fill(
                &[(0.18, 0.45), (0.95, 0.45), (0.85, 0.8), (0.1, 0.8)],
                accent.gamma_multiply(0.7),
            );
        }
        Icon::Save => {
            poly(
                &[
                    (0.15, 0.15),
                    (0.75, 0.15),
                    (0.85, 0.25),
                    (0.85, 0.85),
                    (0.15, 0.85),
                ],
                st,
                true,
            );
            painter.rect_stroke(
                Rect::from_min_max(p(0.3, 0.15), p(0.65, 0.38)),
                0.0,
                st,
                egui::StrokeKind::Middle,
            );
            painter.rect_filled(
                Rect::from_min_max(p(0.28, 0.55), p(0.72, 0.85)),
                1.0,
                accent,
            );
        }
        Icon::Import => {
            arrow((0.5, 0.1), (0.5, 0.6), sa);
            poly(
                &[(0.15, 0.55), (0.15, 0.85), (0.85, 0.85), (0.85, 0.55)],
                st,
                false,
            );
        }
        Icon::Target => {
            circle((0.5, 0.5), 0.28, st);
            line((0.5, 0.08), (0.5, 0.92), st);
            line((0.08, 0.5), (0.92, 0.5), st);
            dot((0.5, 0.5), 0.09, accent);
        }
        Icon::Teach => {
            circle((0.35, 0.65), 0.18, st);
            dot((0.35, 0.65), 0.06, accent);
            arrow((0.85, 0.15), (0.48, 0.52), sa);
        }
        Icon::Path => {
            poly(
                &[(0.12, 0.8), (0.35, 0.35), (0.6, 0.65), (0.88, 0.2)],
                st,
                false,
            );
            for c in [(0.12, 0.8), (0.35, 0.35), (0.6, 0.65), (0.88, 0.2)] {
                dot(c, 0.06, accent);
            }
        }
        Icon::AutoPath => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.15, 0.25), p(0.85, 0.75)),
                3.0,
                Stroke::new(w * 1.6, accent),
                egui::StrokeKind::Middle,
            );
            line((0.15, 0.25), (0.35, 0.1), st);
            dot((0.35, 0.1), 0.06, fg);
        }
        Icon::Repeat => {
            for (dx, dy) in [(0.0, 0.0), (0.33, 0.0), (0.0, 0.33), (0.33, 0.33)] {
                painter.rect_stroke(
                    Rect::from_min_max(p(0.12 + dx, 0.12 + dy), p(0.38 + dx, 0.38 + dy)),
                    2.0,
                    if dx == 0.0 && dy == 0.0 { sa } else { st },
                    egui::StrokeKind::Middle,
                );
            }
        }
        Icon::Frame => {
            arrow(
                (0.25, 0.8),
                (0.85, 0.8),
                Stroke::new(w, Color32::from_rgb(230, 80, 80)),
            );
            arrow(
                (0.25, 0.8),
                (0.25, 0.15),
                Stroke::new(w, Color32::from_rgb(90, 150, 255)),
            );
            arrow(
                (0.25, 0.8),
                (0.6, 0.45),
                Stroke::new(w, Color32::from_rgb(90, 200, 110)),
            );
        }
        Icon::Optimize => {
            for (i, x) in [0.15, 0.35, 0.55, 0.75].iter().enumerate() {
                for (j, y) in [0.15, 0.35, 0.55, 0.75].iter().enumerate() {
                    let c = if (i + j) % 3 == 0 {
                        Color32::from_rgb(214, 168, 48)
                    } else {
                        Color32::from_rgb(56, 158, 92)
                    };
                    painter.rect_filled(
                        Rect::from_min_size(p(*x, *y), egui::vec2(0.17 * s, 0.17 * s)),
                        1.0,
                        c,
                    );
                }
            }
            poly(
                &[(0.12, 0.62), (0.4, 0.45), (0.62, 0.5), (0.9, 0.28)],
                Stroke::new(w * 1.3, fg),
                false,
            );
        }
        Icon::Sync => {
            painter.add(Shape::line(
                (0..=12)
                    .map(|k| {
                        #[allow(clippy::cast_precision_loss)]
                        let a = std::f32::consts::PI * (0.15 + 0.8 * k as f32 / 12.0);
                        p(0.5 + 0.32 * a.cos(), 0.5 - 0.32 * a.sin())
                    })
                    .collect(),
                st,
            ));
            painter.add(Shape::line(
                (0..=12)
                    .map(|k| {
                        #[allow(clippy::cast_precision_loss)]
                        let a = std::f32::consts::PI * (1.15 + 0.8 * k as f32 / 12.0);
                        p(0.5 + 0.32 * a.cos(), 0.5 - 0.32 * a.sin())
                    })
                    .collect(),
                sa,
            ));
            arrow((0.6, 0.12), (0.8, 0.28), st);
            arrow((0.4, 0.88), (0.2, 0.72), sa);
        }
        Icon::Export => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.15, 0.35), p(0.85, 0.85)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            line((0.15, 0.5), (0.85, 0.5), st);
            arrow((0.5, 0.6), (0.5, 0.08), sa);
        }
        Icon::Select => {
            fill(
                &[
                    (0.25, 0.12),
                    (0.25, 0.8),
                    (0.42, 0.64),
                    (0.55, 0.9),
                    (0.66, 0.85),
                    (0.53, 0.6),
                    (0.75, 0.6),
                ],
                fg,
            );
        }
        Icon::Move => {
            arrow((0.5, 0.5), (0.5, 0.08), st);
            arrow((0.5, 0.5), (0.5, 0.92), st);
            arrow((0.5, 0.5), (0.08, 0.5), st);
            arrow((0.5, 0.5), (0.92, 0.5), st);
            dot((0.5, 0.5), 0.07, accent);
        }
        Icon::Rotate => {
            painter.add(Shape::line(
                (0..=16)
                    .map(|k| {
                        #[allow(clippy::cast_precision_loss)]
                        let a = std::f32::consts::PI * (0.3 + 1.5 * k as f32 / 16.0);
                        p(0.5 + 0.33 * a.cos(), 0.5 - 0.33 * a.sin())
                    })
                    .collect(),
                st,
            ));
            arrow((0.7, 0.85), (0.83, 0.62), sa);
        }
        Icon::Scale => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.12, 0.45), p(0.55, 0.88)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
            arrow((0.45, 0.55), (0.88, 0.12), sa);
        }
        Icon::Place => {
            poly(
                &[(0.1, 0.75), (0.5, 0.92), (0.9, 0.75), (0.5, 0.58)],
                st,
                true,
            );
            arrow((0.5, 0.1), (0.5, 0.7), sa);
        }
        Icon::Box => cube(st),
        Icon::Cylinder => {
            painter.add(Shape::ellipse_stroke(
                p(0.5, 0.25),
                egui::vec2(0.3 * s, 0.1 * s),
                st,
            ));
            line((0.2, 0.25), (0.2, 0.75), st);
            line((0.8, 0.25), (0.8, 0.75), st);
            painter.add(Shape::line(
                (0..=12)
                    .map(|k| {
                        #[allow(clippy::cast_precision_loss)]
                        let a = std::f32::consts::PI * k as f32 / 12.0;
                        p(0.5 + 0.3 * a.cos(), 0.75 + 0.1 * a.sin())
                    })
                    .collect(),
                st,
            ));
        }
        Icon::Cone => {
            line((0.5, 0.12), (0.18, 0.78), st);
            line((0.5, 0.12), (0.82, 0.78), st);
            painter.add(Shape::ellipse_stroke(
                p(0.5, 0.78),
                egui::vec2(0.32 * s, 0.1 * s),
                st,
            ));
        }
        Icon::Sphere => {
            circle((0.5, 0.5), 0.36, st);
            painter.add(Shape::ellipse_stroke(
                p(0.5, 0.5),
                egui::vec2(0.36 * s, 0.12 * s),
                st,
            ));
            dot((0.38, 0.36), 0.07, accent);
        }
        Icon::Measure => {
            poly(
                &[(0.1, 0.65), (0.75, 0.15), (0.9, 0.35), (0.25, 0.85)],
                st,
                true,
            );
            for k in 0..5 {
                #[allow(clippy::cast_precision_loss)]
                let f = 0.2 + 0.13 * k as f32;
                let a = (0.1 + (0.75 - 0.1) * f, 0.65 + (0.15 - 0.65) * f);
                line(a, (a.0 + 0.06, a.1 + 0.08), sa);
            }
        }
        Icon::Delete => {
            line(
                (0.22, 0.22),
                (0.78, 0.78),
                Stroke::new(w * 1.4, Color32::from_rgb(220, 80, 80)),
            );
            line(
                (0.78, 0.22),
                (0.22, 0.78),
                Stroke::new(w * 1.4, Color32::from_rgb(220, 80, 80)),
            );
        }
        Icon::Hide => {
            painter.add(Shape::ellipse_stroke(
                p(0.5, 0.5),
                egui::vec2(0.38 * s, 0.2 * s),
                st,
            ));
            dot((0.5, 0.5), 0.09, fg);
            line((0.15, 0.85), (0.85, 0.15), sa);
        }
        Icon::ShowAll => {
            painter.add(Shape::ellipse_stroke(
                p(0.5, 0.5),
                egui::vec2(0.38 * s, 0.2 * s),
                st,
            ));
            dot((0.5, 0.5), 0.1, accent);
        }
        Icon::Fit => {
            for (a, b, c) in [
                ((0.1, 0.32), (0.1, 0.1), (0.32, 0.1)),
                ((0.68, 0.1), (0.9, 0.1), (0.9, 0.32)),
                ((0.9, 0.68), (0.9, 0.9), (0.68, 0.9)),
                ((0.32, 0.9), (0.1, 0.9), (0.1, 0.68)),
            ] {
                poly(&[a, b, c], st, false);
            }
            painter.rect_filled(
                Rect::from_min_max(p(0.32, 0.32), p(0.68, 0.68)),
                2.0,
                accent,
            );
        }
        Icon::Play => fill(
            &[(0.28, 0.15), (0.85, 0.5), (0.28, 0.85)],
            Color32::from_rgb(70, 190, 110),
        ),
        Icon::Pause => {
            painter.rect_filled(Rect::from_min_max(p(0.25, 0.18), p(0.42, 0.82)), 1.0, fg);
            painter.rect_filled(Rect::from_min_max(p(0.58, 0.18), p(0.75, 0.82)), 1.0, fg);
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_min_max(p(0.22, 0.22), p(0.78, 0.78)),
                2.0,
                Color32::from_rgb(220, 80, 80),
            );
        }
        Icon::Rewind => {
            fill(&[(0.5, 0.2), (0.15, 0.5), (0.5, 0.8)], fg);
            fill(&[(0.85, 0.2), (0.5, 0.5), (0.85, 0.8)], fg);
        }
        Icon::Collision => {
            cube(st);
            fill(
                &[
                    (0.62, 0.05),
                    (0.72, 0.3),
                    (0.95, 0.3),
                    (0.77, 0.45),
                    (0.85, 0.7),
                    (0.62, 0.55),
                    (0.42, 0.7),
                ],
                Color32::from_rgb(235, 110, 50),
            );
        }
        Icon::Camera => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.1, 0.3), p(0.9, 0.82)),
                3.0,
                st,
                egui::StrokeKind::Middle,
            );
            poly(
                &[(0.32, 0.3), (0.4, 0.18), (0.6, 0.18), (0.68, 0.3)],
                st,
                false,
            );
            circle((0.5, 0.56), 0.15, sa);
        }
        Icon::Motors => {
            circle((0.5, 0.5), 0.3, st);
            for k in 0..6 {
                #[allow(clippy::cast_precision_loss)]
                let a = std::f32::consts::TAU * k as f32 / 6.0;
                line(
                    (0.5 + 0.3 * a.cos(), 0.5 + 0.3 * a.sin()),
                    (0.5 + 0.42 * a.cos(), 0.5 + 0.42 * a.sin()),
                    st,
                );
            }
            dot((0.5, 0.5), 0.1, accent);
        }
        Icon::Reset => {
            painter.add(Shape::line(
                (0..=16)
                    .map(|k| {
                        #[allow(clippy::cast_precision_loss)]
                        let a = std::f32::consts::PI * (0.5 + 1.6 * k as f32 / 16.0);
                        p(0.5 + 0.32 * a.cos(), 0.5 - 0.32 * a.sin())
                    })
                    .collect(),
                st,
            ));
            arrow((0.32, 0.2), (0.5, 0.18), sa);
        }
        Icon::Check => {
            poly(
                &[(0.15, 0.52), (0.4, 0.78), (0.88, 0.22)],
                Stroke::new(w * 1.5, Color32::from_rgb(70, 190, 110)),
                false,
            );
        }
        Icon::Code => {
            poly(&[(0.35, 0.22), (0.1, 0.5), (0.35, 0.78)], st, false);
            poly(&[(0.65, 0.22), (0.9, 0.5), (0.65, 0.78)], st, false);
            line((0.58, 0.15), (0.42, 0.85), sa);
        }
        Icon::ToStation => {
            // Code brackets on the left …
            poly(&[(0.2, 0.2), (0.06, 0.35), (0.2, 0.5)], st, false);
            poly(&[(0.3, 0.2), (0.44, 0.35), (0.3, 0.5)], st, false);
            // … carried into a part on the right.
            arrow((0.22, 0.62), (0.5, 0.62), sa);
            poly(
                &[(0.55, 0.55), (0.72, 0.47), (0.9, 0.55), (0.72, 0.63)],
                st,
                true,
            );
            poly(
                &[(0.55, 0.55), (0.55, 0.8), (0.72, 0.88), (0.72, 0.63)],
                st,
                false,
            );
            poly(&[(0.9, 0.55), (0.9, 0.8), (0.72, 0.88)], st, false);
        }
        Icon::AlignFrame => {
            // The part's frame (grey) …
            line((0.12, 0.88), (0.4, 0.88), st);
            line((0.12, 0.88), (0.12, 0.6), st);
            dot((0.12, 0.88), 0.05, fg);
            // … carried onto the target frame (red X, green Y, blue Z).
            arrow((0.2, 0.75), (0.5, 0.45), sa);
            arrow(
                (0.6, 0.38),
                (0.92, 0.38),
                Stroke::new(w, Color32::from_rgb(230, 80, 80)),
            );
            arrow(
                (0.6, 0.38),
                (0.6, 0.06),
                Stroke::new(w, Color32::from_rgb(90, 150, 255)),
            );
            arrow(
                (0.6, 0.38),
                (0.82, 0.18),
                Stroke::new(w, Color32::from_rgb(90, 200, 110)),
            );
        }
        Icon::MoveWindow => {
            // Where it is (grey) …
            poly(
                &[(0.1, 0.5), (0.45, 0.5), (0.45, 0.88), (0.1, 0.88)],
                st,
                true,
            );
            // … where it goes (accent, see-through), and the way there.
            poly(
                &[(0.55, 0.12), (0.9, 0.12), (0.9, 0.5), (0.55, 0.5)],
                sa,
                true,
            );
            arrow((0.3, 0.44), (0.52, 0.32), sa);
        }
        Icon::Insert => {
            for y in [0.2, 0.4, 0.8] {
                line((0.12, y), (0.88, y), st);
            }
            line((0.12, 0.6), (0.6, 0.6), sa);
            line((0.75, 0.48), (0.75, 0.72), sa);
            line((0.63, 0.6), (0.87, 0.6), sa);
        }
        Icon::Find => {
            circle((0.42, 0.42), 0.24, st);
            line((0.6, 0.6), (0.88, 0.88), Stroke::new(w * 1.6, accent));
        }
        Icon::Definition => {
            line((0.1, 0.3), (0.55, 0.3), st);
            line((0.1, 0.5), (0.45, 0.5), st);
            line((0.1, 0.7), (0.55, 0.7), st);
            arrow((0.55, 0.5), (0.92, 0.5), sa);
        }
        Icon::Tool => {
            painter.rect_filled(Rect::from_min_max(p(0.3, 0.1), p(0.7, 0.25)), 2.0, fg);
            fill(&[(0.38, 0.25), (0.62, 0.25), (0.56, 0.7), (0.44, 0.7)], fg);
            fill(&[(0.44, 0.7), (0.56, 0.7), (0.5, 0.92)], accent);
        }
        Icon::Snap => {
            line((0.15, 0.85), (0.85, 0.15), st);
            dot((0.5, 0.5), 0.1, accent);
            circle((0.5, 0.5), 0.2, st);
        }
        Icon::Align => {
            line((0.1, 0.15), (0.1, 0.85), sa);
            painter.rect_filled(Rect::from_min_max(p(0.18, 0.2), p(0.8, 0.4)), 2.0, fg);
            painter.rect_filled(Rect::from_min_max(p(0.18, 0.55), p(0.6, 0.75)), 2.0, fg);
        }
        Icon::Log => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.18, 0.1), p(0.82, 0.9)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            for (k, y) in [0.3, 0.45, 0.6, 0.75].iter().enumerate() {
                let c = if k == 1 { accent } else { fg };
                line((0.3, *y), (0.7, *y), Stroke::new(w, c));
            }
        }
        Icon::Io => {
            for (k, y) in [0.25, 0.5, 0.75].iter().enumerate() {
                line((0.15, *y), (0.6, *y), st);
                let c = if k == 1 {
                    Color32::from_rgb(70, 190, 110)
                } else {
                    fg.gamma_multiply(0.4)
                };
                dot((0.75, *y), 0.08, c);
            }
        }
        Icon::Gear => {
            circle((0.5, 0.5), 0.22, st);
            for k in 0..8 {
                #[allow(clippy::cast_precision_loss)]
                let a = std::f32::consts::TAU * k as f32 / 8.0;
                line(
                    (0.5 + 0.28 * a.cos(), 0.5 + 0.28 * a.sin()),
                    (0.5 + 0.4 * a.cos(), 0.5 + 0.4 * a.sin()),
                    Stroke::new(w * 1.6, fg),
                );
            }
            dot((0.5, 0.5), 0.08, accent);
        }
        Icon::Backup => {
            painter.add(Shape::ellipse_stroke(
                p(0.5, 0.25),
                egui::vec2(0.3 * s, 0.1 * s),
                st,
            ));
            line((0.2, 0.25), (0.2, 0.75), st);
            line((0.8, 0.25), (0.8, 0.75), st);
            painter.add(Shape::ellipse_stroke(
                p(0.5, 0.5),
                egui::vec2(0.3 * s, 0.1 * s),
                sa,
            ));
            painter.add(Shape::ellipse_stroke(
                p(0.5, 0.75),
                egui::vec2(0.3 * s, 0.1 * s),
                st,
            ));
        }
        Icon::Undo | Icon::Redo => {
            // A hooked arrow: the arc, then its head.
            let flip = |x: f32| if icon == Icon::Undo { x } else { 1.0 - x };
            let mut pts = Vec::new();
            for k in 0..=12 {
                #[allow(clippy::cast_precision_loss)]
                let a = std::f32::consts::PI * (1.0 - k as f32 / 12.0);
                pts.push((flip(0.5 + 0.28 * a.cos()), 0.55 - 0.25 * a.sin()));
            }
            pts.push((flip(0.78), 0.78));
            poly(&pts, st, false);
            let tip = (flip(0.22), 0.55);
            line(tip, (flip(0.1), 0.42), sa);
            line(tip, (flip(0.36), 0.45), sa);
        }
        Icon::Copy | Icon::Duplicate => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.18, 0.12), p(0.62, 0.66)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                Rect::from_min_max(p(0.38, 0.34), p(0.82, 0.88)),
                2.0,
                sa,
                egui::StrokeKind::Middle,
            );
            if icon == Icon::Duplicate {
                line((0.6, 0.52), (0.6, 0.7), sa);
                line((0.51, 0.61), (0.69, 0.61), sa);
            }
        }
        Icon::Cut => {
            circle((0.3, 0.75), 0.12, st);
            circle((0.7, 0.75), 0.12, st);
            line((0.37, 0.65), (0.72, 0.12), sa);
            line((0.63, 0.65), (0.28, 0.12), sa);
        }
        Icon::Paste => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.2, 0.18), p(0.8, 0.9)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            fill(&[(0.38, 0.1), (0.62, 0.1), (0.62, 0.26), (0.38, 0.26)], fg);
            for y in [0.45, 0.6, 0.75] {
                line((0.32, y), (0.68, y), sa);
            }
        }
        Icon::Theme => {
            // Half sun, half moon.
            circle((0.5, 0.5), 0.2, st);
            painter.add(Shape::convex_polygon(
                (0..=16)
                    .map(|k| {
                        #[allow(clippy::cast_precision_loss)]
                        let a =
                            -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * k as f32 / 16.0;
                        p(0.5 + 0.2 * a.cos(), 0.5 + 0.2 * a.sin())
                    })
                    .collect(),
                accent,
                Stroke::NONE,
            ));
            for k in 0..8 {
                #[allow(clippy::cast_precision_loss)]
                let a = std::f32::consts::TAU * k as f32 / 8.0;
                line(
                    (0.5 + 0.3 * a.cos(), 0.5 + 0.3 * a.sin()),
                    (0.5 + 0.4 * a.cos(), 0.5 + 0.4 * a.sin()),
                    st,
                );
            }
        }
        Icon::Panels => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.1, 0.18), p(0.9, 0.82)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            line((0.32, 0.18), (0.32, 0.82), sa);
            line((0.68, 0.18), (0.68, 0.82), sa);
        }
        Icon::Reach => {
            circle((0.45, 0.5), 0.3, st);
            circle((0.45, 0.5), 0.12, st);
            line((0.58, 0.72), (0.7, 0.86), sa);
            line((0.7, 0.86), (0.92, 0.5), sa);
        }
        Icon::Zoom => {
            circle((0.42, 0.42), 0.26, st);
            line((0.61, 0.61), (0.86, 0.86), sa);
            line((0.3, 0.42), (0.54, 0.42), st);
            line((0.42, 0.3), (0.42, 0.54), st);
        }
        Icon::BoxSelect => {
            // Dashed selection rectangle with two highlighted targets inside.
            for (a, b) in [
                ((0.14, 0.16), (0.34, 0.16)),
                ((0.46, 0.16), (0.66, 0.16)),
                ((0.76, 0.16), (0.86, 0.16)),
                ((0.14, 0.84), (0.34, 0.84)),
                ((0.46, 0.84), (0.66, 0.84)),
                ((0.14, 0.16), (0.14, 0.36)),
                ((0.14, 0.48), (0.14, 0.68)),
                ((0.86, 0.16), (0.86, 0.36)),
                ((0.86, 0.48), (0.86, 0.64)),
            ] {
                line(a, b, st);
            }
            dot((0.38, 0.42), 0.08, accent);
            dot((0.6, 0.56), 0.08, accent);
            // Small cursor corner at bottom-right.
            line((0.72, 0.72), (0.9, 0.9), sa);
            line((0.72, 0.72), (0.86, 0.72), sa);
            line((0.72, 0.72), (0.72, 0.86), sa);
        }
        Icon::Plate => {
            // A plate in perspective, its outline cut path in the accent,
            // two holes, and the click that programs it.
            poly(
                &[(0.08, 0.5), (0.48, 0.28), (0.92, 0.46), (0.52, 0.7)],
                st,
                true,
            );
            line((0.08, 0.5), (0.08, 0.58), st);
            line((0.52, 0.7), (0.52, 0.78), st);
            line((0.92, 0.46), (0.92, 0.54), st);
            line((0.08, 0.58), (0.52, 0.78), st);
            line((0.52, 0.78), (0.92, 0.54), st);
            poly(
                &[(0.16, 0.5), (0.48, 0.33), (0.84, 0.46), (0.52, 0.64)],
                Stroke::new(w * 0.8, accent),
                true,
            );
            circle((0.38, 0.47), 0.05, sa);
            circle((0.6, 0.5), 0.05, sa);
            arrow((0.7, 0.08), (0.56, 0.3), st);
        }
        Icon::Assistant => {
            // A speech bubble, its tail at the lower left, a four-point
            // spark in the accent.
            poly(
                &[
                    (0.12, 0.22),
                    (0.7, 0.22),
                    (0.7, 0.66),
                    (0.36, 0.66),
                    (0.2, 0.84),
                    (0.22, 0.66),
                    (0.12, 0.66),
                ],
                st,
                true,
            );
            for x in [0.28, 0.41, 0.54] {
                dot((x, 0.44), 0.035, fg);
            }
            let (cx, cy, r) = (0.8, 0.2, 0.16);
            fill(
                &[(cx, cy - r), (cx + 0.04, cy), (cx, cy + r), (cx - 0.04, cy)],
                accent,
            );
            fill(
                &[(cx - r, cy), (cx, cy - 0.04), (cx + r, cy), (cx, cy + 0.04)],
                accent,
            );
        }
        Icon::Apps => {
            // A plug: two pins, the body, the cable to a station block.
            line((0.3, 0.12), (0.3, 0.28), st);
            line((0.5, 0.12), (0.5, 0.28), st);
            poly(
                &[
                    (0.2, 0.28),
                    (0.6, 0.28),
                    (0.6, 0.46),
                    (0.4, 0.58),
                    (0.2, 0.46),
                ],
                st,
                true,
            );
            poly(&[(0.4, 0.58), (0.4, 0.72), (0.62, 0.72)], sa, false);
            poly(
                &[(0.62, 0.6), (0.9, 0.6), (0.9, 0.86), (0.62, 0.86)],
                sa,
                true,
            );
        }
    }
}
