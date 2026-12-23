//! Synthetic SAT 7.0 parts for tests: the same plate as
//! [`crate::step::sample`] — a box with round through-holes — written as an
//! ACIS boundary representation.
//!
//! Nothing here comes from a user's CAD. Each hole wall is one cylindrical
//! face bounded by its two rim circles (the layout AutoCAD writes), whatever
//! the plate's `style`. Loops keep the face on their left seen from the
//! face's outward side: outer loops counter-clockwise, holes clockwise.

use crate::step::sample::Plate;
use std::fmt::Write as _;

/// How the records are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// The 7.0 chapter's layout, ended by `End-of-ACIS-data`.
    Spec,
    /// As [`Dialect::Spec`], each record led by its sequence number.
    SpecNumbered,
    /// The layout AutoCAD files show (A36): one more pointer before each
    /// entity's data, edge parameters and convexity, an attribute on the
    /// body, and no end marker.
    Asm,
}

/// Changes to the written plate, for tests of what the reader refuses or
/// reports.
#[derive(Debug, Clone, PartialEq)]
pub struct Tweaks {
    /// The header's version number.
    pub version: u32,
    /// The header's millimetres per unit (≤ 0: not stated).
    pub mm_per_unit: f64,
    /// A body transform's data (twelve matrix and translation numbers, the
    /// scale and the three flags).
    pub transform: Option<String>,
    /// Put the top face on a spline surface (not read).
    pub spline_top: bool,
    /// Write the top face's plane at this height instead of the plate's.
    pub top_plane_z: Option<f64>,
}

impl Default for Tweaks {
    fn default() -> Self {
        Self {
            version: 700,
            mm_per_unit: 1.0,
            transform: None,
            spline_top: false,
            top_plane_z: None,
        }
    }
}

/// A SAT number: shortest round-trip form.
fn num(v: f64) -> String {
    format!("{v:?}")
}

fn vec3(v: [f64; 3]) -> String {
    format!("{} {} {}", num(v[0]), num(v[1]), num(v[2]))
}

fn ptr(i: Option<usize>) -> String {
    i.map_or_else(|| "$-1".to_owned(), |i| format!("${i}"))
}

/// Record slots allocated before they are filled, so records can point
/// forward.
struct Records {
    slots: Vec<(String, String)>,
}

impl Records {
    fn alloc(&mut self) -> usize {
        self.slots.push((String::new(), String::new()));
        self.slots.len() - 1
    }

    fn set(&mut self, i: usize, kind: &str, data: String) {
        self.slots[i] = (kind.to_owned(), data);
    }
}

struct EdgeDef {
    rec: usize,
    start: usize,
    end: usize,
    curve: usize,
    /// Parameter range, for the Asm dialect's edge data.
    range: (f64, f64),
}

/// The plate as SAT 7.0 text in `dialect`.
#[must_use]
pub fn plate_sat(plate: &Plate, dialect: Dialect) -> String {
    plate_sat_with(plate, dialect, &Tweaks::default())
}

/// The plate as SAT 7.0 text in `dialect`, with `tweaks`.
#[must_use]
pub fn plate_sat_with(plate: &Plate, dialect: Dialect, tweaks: &Tweaks) -> String {
    let (w, d, t) = (plate.width, plate.depth, plate.thickness);
    let asm = dialect == Dialect::Asm;
    let mut rec = Records { slots: Vec::new() };
    let body = rec.alloc();
    let attrib = asm.then(|| rec.alloc());
    let lump = rec.alloc();
    let shell = rec.alloc();

    // Vertices and their points.
    let vertex = |rec: &mut Records, p: [f64; 3]| {
        let v = rec.alloc();
        let pt = rec.alloc();
        rec.set(pt, "point", vec3(p));
        (v, pt)
    };
    let corners = [[0.0, 0.0], [w, 0.0], [w, d], [0.0, d]];
    let bottom: Vec<(usize, usize)> = corners
        .iter()
        .map(|c| vertex(&mut rec, [c[0], c[1], 0.0]))
        .collect();
    let top: Vec<(usize, usize)> = corners
        .iter()
        .map(|c| vertex(&mut rec, [c[0], c[1], t]))
        .collect();
    let rims: Vec<[(usize, usize); 2]> = plate
        .holes
        .iter()
        .map(|&(x, y, dia)| {
            let r = dia / 2.0;
            [
                vertex(&mut rec, [x + r, y, 0.0]),
                vertex(&mut rec, [x + r, y, t]),
            ]
        })
        .collect();

    // Edges and their curves.
    let mut edges: Vec<EdgeDef> = Vec::new();
    let line = |rec: &mut Records,
                edges: &mut Vec<EdgeDef>,
                a: [f64; 3],
                b: [f64; 3],
                start: usize,
                end: usize| {
        let er = rec.alloc();
        let c = rec.alloc();
        let dir = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        let unit = dir.map(|x| x / len);
        let range = if asm {
            format!(" F 0 F {}", num(len))
        } else {
            " I I".to_owned()
        };
        rec.set(
            c,
            "straight-curve",
            format!("{} {}{range}", vec3(a), vec3(unit)),
        );
        edges.push(EdgeDef {
            rec: er,
            start,
            end,
            curve: c,
            range: (0.0, len),
        });
        edges.len() - 1
    };
    let at = |c: [f64; 2], z: f64| [c[0], c[1], z];
    let mut bot_lines = [0usize; 4];
    let mut top_lines = [0usize; 4];
    let mut verticals = [0usize; 4];
    for k in 0..4 {
        let n = (k + 1) % 4;
        bot_lines[k] = line(
            &mut rec,
            &mut edges,
            at(corners[k], 0.0),
            at(corners[n], 0.0),
            bottom[k].0,
            bottom[n].0,
        );
        top_lines[k] = line(
            &mut rec,
            &mut edges,
            at(corners[k], t),
            at(corners[n], t),
            top[k].0,
            top[n].0,
        );
        verticals[k] = line(
            &mut rec,
            &mut edges,
            at(corners[k], 0.0),
            at(corners[k], t),
            bottom[k].0,
            top[k].0,
        );
    }
    let mut circles: Vec<[usize; 2]> = Vec::new();
    for (h, &(x, y, dia)) in plate.holes.iter().enumerate() {
        let r = dia / 2.0;
        let mut pair = [0usize; 2];
        for (level, z) in [0.0, t].into_iter().enumerate() {
            let er = rec.alloc();
            let c = rec.alloc();
            let range = if asm {
                format!(" F 0 F {}", num(std::f64::consts::TAU))
            } else {
                " I I".to_owned()
            };
            rec.set(
                c,
                "ellipse-curve",
                format!("{} 0 0 1 {} 1{range}", vec3([x, y, z]), vec3([r, 0.0, 0.0])),
            );
            let v = rims[h][level].0;
            edges.push(EdgeDef {
                rec: er,
                start: v,
                end: v,
                curve: c,
                range: (0.0, std::f64::consts::TAU),
            });
            pair[level] = edges.len() - 1;
        }
        circles.push(pair);
    }

    // Faces: (surface kind, surface data, face sense, loops of (edge,
    // coedge forward)).
    type Loop = Vec<(usize, bool)>;
    let plane = |root: [f64; 3], n: [f64; 3], u: [f64; 3]| {
        (
            "plane-surface",
            format!("{} {} {} forward_v I I I I", vec3(root), vec3(n), vec3(u)),
        )
    };
    let top_z = tweaks.top_plane_z.unwrap_or(t);
    let mut faces: Vec<((&str, String), bool, Vec<Loop>)> = Vec::new();
    let top_surface = if tweaks.spline_top {
        (
            "spline-surface",
            "forward { exactsur 0 } I I I I".to_owned(),
        )
    } else {
        plane([0.0, 0.0, top_z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])
    };
    let mut top_loops: Vec<Loop> = vec![(0..4).map(|k| (top_lines[k], true)).collect()];
    top_loops.extend(circles.iter().map(|c| vec![(c[1], false)]));
    faces.push((top_surface, true, top_loops));
    let mut bot_loops: Vec<Loop> = vec![(0..4).rev().map(|k| (bot_lines[k], false)).collect()];
    bot_loops.extend(circles.iter().map(|c| vec![(c[0], true)]));
    faces.push((
        plane([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        false,
        bot_loops,
    ));
    let sides: [([f64; 3], [f64; 3]); 4] = [
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0]),
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]),
    ];
    for (k, (n, u)) in sides.into_iter().enumerate() {
        let next = (k + 1) % 4;
        faces.push((
            plane(at(corners[k], 0.0), n, u),
            true,
            vec![vec![
                (bot_lines[k], true),
                (verticals[next], true),
                (top_lines[k], false),
                (verticals[k], false),
            ]],
        ));
    }
    for (h, &(x, y, dia)) in plate.holes.iter().enumerate() {
        let r = dia / 2.0;
        faces.push((
            (
                "cone-surface",
                format!(
                    "{} 0 0 1 {} 1 I I 0 1 {} forward I I I I",
                    vec3([x, y, 0.0]),
                    vec3([r, 0.0, 0.0]),
                    num(r)
                ),
            ),
            false,
            vec![vec![(circles[h][1], true)], vec![(circles[h][0], false)]],
        ));
    }

    // Topology records.
    let face_recs: Vec<usize> = faces.iter().map(|_| rec.alloc()).collect();
    // Coedges of each edge, for the partner pointers.
    let mut uses: Vec<Vec<usize>> = vec![Vec::new(); edges.len()];
    struct CoDef {
        rec: usize,
        edge: usize,
        forward: bool,
        next: usize,
        prev: usize,
        lp: usize,
    }
    let mut coedges: Vec<CoDef> = Vec::new();
    let mut face_data = Vec::new();
    for (f, (surface, forward, loops)) in faces.iter().enumerate() {
        let srec = rec.alloc();
        rec.set(srec, surface.0, surface.1.clone());
        let loop_recs: Vec<usize> = loops.iter().map(|_| rec.alloc()).collect();
        for (l, lp) in loops.iter().enumerate() {
            let co_recs: Vec<usize> = lp.iter().map(|_| rec.alloc()).collect();
            let n = lp.len();
            for (k, &(edge, fwd)) in lp.iter().enumerate() {
                uses[edge].push(co_recs[k]);
                coedges.push(CoDef {
                    rec: co_recs[k],
                    edge,
                    forward: fwd,
                    next: co_recs[(k + 1) % n],
                    prev: co_recs[(k + n - 1) % n],
                    lp: loop_recs[l],
                });
            }
            let next = loop_recs.get(l + 1).copied();
            rec.set(
                loop_recs[l],
                "loop",
                format!("{} ${} ${}", ptr(next), co_recs[0], face_recs[f]),
            );
        }
        face_data.push((srec, loop_recs[0], *forward));
    }
    for co in &coedges {
        let partner = uses[co.edge].iter().copied().find(|&c| c != co.rec);
        rec.set(
            co.rec,
            "coedge",
            format!(
                "${} ${} {} ${} {} ${} $-1",
                co.next,
                co.prev,
                ptr(partner),
                edges[co.edge].rec,
                if co.forward { "forward" } else { "reversed" },
                co.lp
            ),
        );
    }
    for (e, def) in edges.iter().enumerate() {
        let first_use = uses[e].first().copied();
        let data = if asm {
            format!(
                "${} {} ${} {} {} ${} forward @7 unknown",
                def.start,
                num(def.range.0),
                def.end,
                num(def.range.1),
                ptr(first_use),
                def.curve
            )
        } else {
            format!(
                "${} ${} {} ${} forward",
                def.start,
                def.end,
                ptr(first_use),
                def.curve
            )
        };
        rec.set(def.rec, "edge", data);
    }
    // Each vertex points at one edge that starts or ends there.
    let mut vertex_edge = std::collections::HashMap::new();
    for def in &edges {
        vertex_edge.entry(def.start).or_insert(def.rec);
        vertex_edge.entry(def.end).or_insert(def.rec);
    }
    for &(v, pt) in bottom
        .iter()
        .chain(top.iter())
        .chain(rims.iter().flat_map(|r| r.iter()))
    {
        rec.set(
            v,
            "vertex",
            format!("{} ${pt}", ptr(vertex_edge.get(&v).copied())),
        );
    }
    for (f, &(srec, first_loop, forward)) in face_data.iter().enumerate() {
        let next = face_recs.get(f + 1).copied();
        rec.set(
            face_recs[f],
            "face",
            format!(
                "{} ${first_loop} ${shell} $-1 ${srec} {} single",
                ptr(next),
                if forward { "forward" } else { "reversed" }
            ),
        );
    }
    rec.set(
        shell,
        "shell",
        format!("$-1 $-1 ${} $-1 ${lump}", face_recs[0]),
    );
    rec.set(lump, "lump", format!("$-1 ${shell} ${body}"));
    let transform = tweaks.transform.as_ref().map(|data| {
        let i = rec.alloc();
        rec.set(i, "transform", data.clone());
        i
    });
    rec.set(body, "body", format!("${lump} $-1 {}", ptr(transform)));
    if let Some(a) = attrib {
        rec.set(
            a,
            "string_attrib-name_attrib-gen-attrib",
            format!("$-1 $-1 ${body} @11 sample part"),
        );
    }

    // Text.
    let count = if asm { rec.slots.len() } else { 0 };
    let mut out = String::new();
    let _ = writeln!(out, "{} {count} 1 0", tweaks.version);
    let _ = writeln!(
        out,
        "@18 OpenStation sample @12 ACIS 7.00 NT @24 Thu Jan 01 00:00:00 2026"
    );
    let _ = writeln!(
        out,
        "{} 9.9999999999999995e-007 1e-010",
        num(tweaks.mm_per_unit)
    );
    for (i, (kind, data)) in rec.slots.iter().enumerate() {
        let attr = if i == body {
            ptr(attrib)
        } else {
            "$-1".to_owned()
        };
        let seq = if dialect == Dialect::SpecNumbered {
            format!("-{i} ")
        } else {
            String::new()
        };
        let is_attrib = kind.ends_with("-attrib");
        let extra = if asm && !is_attrib { " $-1" } else { "" };
        let _ = writeln!(out, "{seq}{kind} {attr} -1{extra} {data} #");
    }
    if !asm {
        out.push_str("End-of-ACIS-data\n");
    }
    out
}
