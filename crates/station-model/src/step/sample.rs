//! Synthetic STEP parts for tests and the demo: a rectangular plate with
//! round through-holes, written as an AP214 boundary representation.
//!
//! Nothing here comes from a user's CAD: dimensions are parameters, and
//! [`plasma_plate`] is the north-star "PlasmaCut-01" plate (300 × 200 ×
//! 10 mm, four Ø30 mm holes; docs/north-star.md).
//!
//! The geometry entities follow the attribute orders checked against the
//! ISO 10303-42 schema documentation (decisions.md, "Reference log — STEP
//! entities"). Loops run counter-clockwise around the face normal for
//! outer bounds and clockwise for holes. ASSUMPTION (A35): that loop
//! convention, and the product/context entities around the shape (the
//! layout common exporters write, so other CAD tools open the file);
//! OpenStation itself reads only the geometry.

use std::f64::consts::FRAC_1_SQRT_2;
use std::fmt::Write as _;

/// How a hole's wall and rims are written — layouts CAD exporters write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoleStyle {
    /// One cylindrical face with a seam line (one loop).
    Seam,
    /// One cylindrical face bounded by its two rim circles (two loops).
    Band,
    /// Two half-cylinder faces, each bounded by two arcs and two lines.
    Halves,
    /// As [`HoleStyle::Seam`], but each rim is a rational B-spline curve
    /// instead of a `CIRCLE`. Such a hole is drawn round, yet the file
    /// holds no circle for it, so its centre is not a snap point.
    SplineRims,
}

/// A plate lying on z = 0 with its corner at the origin.
#[derive(Debug, Clone, PartialEq)]
pub struct Plate {
    /// Size along x, mm.
    pub width: f64,
    /// Size along y, mm.
    pub depth: f64,
    /// Size along z, mm.
    pub thickness: f64,
    /// Through-holes: centre x, centre y, diameter (mm).
    pub holes: Vec<(f64, f64, f64)>,
    /// How each hole's wall is written.
    pub style: HoleStyle,
}

/// The north-star "PlasmaCut-01" plate: 300 × 200 × 10 mm with four
/// Ø30 mm through-holes (hole positions chosen for this project).
#[must_use]
pub fn plasma_plate() -> Plate {
    Plate {
        width: 300.0,
        depth: 200.0,
        thickness: 10.0,
        holes: vec![
            (60.0, 55.0, 30.0),
            (150.0, 50.0, 30.0),
            (240.0, 55.0, 30.0),
            (150.0, 150.0, 30.0),
        ],
        style: HoleStyle::Seam,
    }
}

/// A STEP real: always with a decimal point.
fn real(v: f64) -> String {
    let s = format!("{v:?}");
    if s.contains('.') {
        s
    } else if let Some((m, e)) = s.split_once('e') {
        format!("{m}.E{e}")
    } else {
        format!("{s}.")
    }
}

/// A Part 21 data-section writer (crate-internal: tests build their own
/// parts with it).
pub(crate) struct Writer {
    out: String,
    next: u64,
}

impl Writer {
    pub(crate) fn new() -> Self {
        Self {
            out: String::new(),
            next: 0,
        }
    }

    pub(crate) fn add(&mut self, body: &str) -> u64 {
        self.next += 1;
        let _ = writeln!(self.out, "#{}={body};", self.next);
        self.next
    }

    /// Millimetre/radian units and their representation context.
    pub(crate) fn mm_context(&mut self) -> u64 {
        let mm = self.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        let rad = self.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
        let sr = self.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
        let unc = self.add(&format!(
            "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-07),#{mm},\
             'distance_accuracy_value','confusion accuracy')"
        ));
        self.add(&format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{unc}))\
             GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm},#{rad},#{sr}))\
             REPRESENTATION_CONTEXT('Context #1','3D Context with UNIT and UNCERTAINTY'))"
        ))
    }

    /// The whole file around the data written so far.
    pub(crate) fn finish(self) -> String {
        format!(
            "ISO-10303-21;\nHEADER;\n\
             FILE_DESCRIPTION(('OpenStation synthetic test part'),'2;1');\n\
             FILE_NAME('plate.step','2026-12-04T00:00:00',('OpenStation'),('OpenStation'),\
             'OpenStation','OpenStation','');\n\
             FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));\n\
             ENDSEC;\nDATA;\n{}ENDSEC;\nEND-ISO-10303-21;\n",
            self.out
        )
    }

    pub(crate) fn point(&mut self, p: [f64; 3]) -> u64 {
        self.add(&format!(
            "CARTESIAN_POINT('',({},{},{}))",
            real(p[0]),
            real(p[1]),
            real(p[2])
        ))
    }

    pub(crate) fn dir(&mut self, d: [f64; 3]) -> u64 {
        self.add(&format!(
            "DIRECTION('',({},{},{}))",
            real(d[0]),
            real(d[1]),
            real(d[2])
        ))
    }

    pub(crate) fn placement(&mut self, o: [f64; 3], z: [f64; 3], x: [f64; 3]) -> u64 {
        let (o, z, x) = (self.point(o), self.dir(z), self.dir(x));
        self.add(&format!("AXIS2_PLACEMENT_3D('',#{o},#{z},#{x})"))
    }

    pub(crate) fn vertex(&mut self, p: [f64; 3]) -> u64 {
        let p = self.point(p);
        self.add(&format!("VERTEX_POINT('',#{p})"))
    }

    pub(crate) fn line_edge(&mut self, a: (u64, [f64; 3]), b: (u64, [f64; 3])) -> u64 {
        let d = [b.1[0] - a.1[0], b.1[1] - a.1[1], b.1[2] - a.1[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let p = self.point(a.1);
        let dir = self.dir([d[0] / len, d[1] / len, d[2] / len]);
        let v = self.add(&format!("VECTOR('',#{dir},{})", real(len)));
        let line = self.add(&format!("LINE('',#{p},#{v})"));
        self.add(&format!("EDGE_CURVE('',#{},#{},#{line},.T.)", a.0, b.0))
    }

    pub(crate) fn arc_edge(&mut self, start: u64, end: u64, circle: u64) -> u64 {
        self.add(&format!("EDGE_CURVE('',#{start},#{end},#{circle},.T.)"))
    }

    /// A B-spline curve of `degree` through the control `points`, with
    /// the multiplicity `mults` of each distinct knot in `knots`; its form
    /// is written as unspecified. See [`Writer::bspline_curve_form`].
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "outside tests, first used by the spline faces' sample (M2-c3)"
        )
    )]
    pub(crate) fn bspline_curve(
        &mut self,
        degree: usize,
        points: &[[f64; 3]],
        weights: Option<&[f64]>,
        mults: &[usize],
        knots: &[f64],
    ) -> u64 {
        self.bspline_curve_form("UNSPECIFIED", degree, points, weights, mults, knots)
    }

    /// A B-spline curve whose `curve_form` is `form` (without the dots).
    /// Without weights it is a simple `B_SPLINE_CURVE_WITH_KNOTS`; with
    /// weights it is rational and written as a complex instance, each
    /// partial record holding only its own entity's attributes. The
    /// closed flag says whether the first and last control points are
    /// equal (the flags are for information only).
    ///
    /// Attribute orders: `b_spline_curve` degree, control_points_list,
    /// curve_form, closed_curve, self_intersect; `…_with_knots` adds
    /// knot_multiplicities, knots, knot_spec; `rational_b_spline_curve`
    /// adds weights_data (STEP Tools merged AP schema pages, opened
    /// 2026-12-23). ASSUMPTION (STEP splines): the records around them in
    /// the complex instance (`BOUNDED_CURVE`, `CURVE`,
    /// `GEOMETRIC_REPRESENTATION_ITEM`, `REPRESENTATION_ITEM`) follow the
    /// layout seen for a rational surface in a public exporter file, by
    /// analogy; OpenStation finds records by name and reads none of
    /// these four.
    pub(crate) fn bspline_curve_form(
        &mut self,
        form: &str,
        degree: usize,
        points: &[[f64; 3]],
        weights: Option<&[f64]>,
        mults: &[usize],
        knots: &[f64],
    ) -> u64 {
        let join = |items: Vec<String>| items.join(",");
        let ids = join(
            points
                .iter()
                .map(|&p| format!("#{}", self.point(p)))
                .collect(),
        );
        let closed = if points.first() == points.last() {
            ".T."
        } else {
            ".F."
        };
        let base = format!("{degree},({ids}),.{form}.,{closed},.F.");
        let listed = format!(
            "({}),({}),.UNSPECIFIED.",
            join(mults.iter().map(ToString::to_string).collect()),
            join(knots.iter().map(|&k| real(k)).collect())
        );
        match weights {
            None => self.add(&format!("B_SPLINE_CURVE_WITH_KNOTS('',{base},{listed})")),
            Some(w) => self.add(&format!(
                "(BOUNDED_CURVE()B_SPLINE_CURVE({base})B_SPLINE_CURVE_WITH_KNOTS({listed})\
                 CURVE()GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_CURVE(({}))\
                 REPRESENTATION_ITEM(''))",
                join(w.iter().map(|&x| real(x)).collect())
            )),
        }
    }

    /// A full circle of radius `r` about +z through `centre`, as a
    /// rational B-spline curve of degree 2: four quarter arcs, nine
    /// control points, starting at `centre + (r, 0, 0)` and running
    /// counter-clockwise seen from +z. Written without any trigonometric
    /// function, so the text is the same on every system.
    ///
    /// ASSUMPTION (STEP splines, U6 in docs/plan/m2-step.md): the
    /// construction (corner points of the square around the circle with
    /// weight cos 45°, knots 0, ¼, ½, ¾, 1 with multiplicities 3, 2, 2,
    /// 2, 3) is textbook geometry, not from an opened source; a test
    /// checks every sampled point of it against the radius.
    pub(crate) fn spline_circle(&mut self, centre: [f64; 3], r: f64) -> u64 {
        const SQUARE: [[f64; 2]; 9] = [
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
            [-1.0, 1.0],
            [-1.0, 0.0],
            [-1.0, -1.0],
            [0.0, -1.0],
            [1.0, -1.0],
            [1.0, 0.0],
        ];
        let points = SQUARE.map(|[x, y]| [centre[0] + r * x, centre[1] + r * y, centre[2]]);
        let mut weights = [1.0; 9];
        for w in weights.iter_mut().skip(1).step_by(2) {
            *w = FRAC_1_SQRT_2;
        }
        self.bspline_curve_form(
            "CIRCULAR_ARC",
            2,
            &points,
            Some(&weights),
            &[3, 2, 2, 2, 3],
            &[0.0, 0.25, 0.5, 0.75, 1.0],
        )
    }

    pub(crate) fn oriented(&mut self, edge: u64, forward: bool) -> u64 {
        let o = if forward { ".T." } else { ".F." };
        self.add(&format!("ORIENTED_EDGE('',*,*,#{edge},{o})"))
    }

    /// A loop of (edge, forward) pairs; returns the EDGE_LOOP id.
    pub(crate) fn edge_loop(&mut self, edges: &[(u64, bool)]) -> u64 {
        let ids: Vec<String> = edges
            .iter()
            .map(|&(e, f)| format!("#{}", self.oriented(e, f)))
            .collect();
        self.add(&format!("EDGE_LOOP('',({}))", ids.join(",")))
    }

    pub(crate) fn bound(&mut self, lp: u64, outer: bool) -> u64 {
        let kind = if outer {
            "FACE_OUTER_BOUND"
        } else {
            "FACE_BOUND"
        };
        self.add(&format!("{kind}('',#{lp},.T.)"))
    }

    pub(crate) fn face(&mut self, bounds: &[u64], surface: u64, same_sense: bool) -> u64 {
        let b: Vec<String> = bounds.iter().map(|x| format!("#{x}")).collect();
        let s = if same_sense { ".T." } else { ".F." };
        self.add(&format!(
            "ADVANCED_FACE('',({}),#{surface},{s})",
            b.join(",")
        ))
    }
}

/// The plate as a complete STEP (AP214) file.
#[must_use]
pub fn plate_step(plate: &Plate) -> String {
    let (w, d, t) = (plate.width, plate.depth, plate.thickness);
    let mut s = Writer::new();
    // Product structure and units.
    let app = s.add("APPLICATION_CONTEXT('automotive design')");
    s.add(&format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app})"
    ));
    let pc = s.add(&format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
    let pdc = s.add(&format!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
    ));
    let product = s.add(&format!("PRODUCT('plate','plate','',(#{pc}))"));
    s.add(&format!(
        "PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{product}))"
    ));
    let pdf = s.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
    let pd = s.add(&format!("PRODUCT_DEFINITION('design','',#{pdf},#{pdc})"));
    let pds = s.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{pd})"));
    let ctx = s.mm_context();
    let origin = s.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);

    // Box corners: 0–3 bottom (z = 0), 4–7 top (z = t), counter-clockwise
    // seen from +z.
    let corners = [
        [0.0, 0.0, 0.0],
        [w, 0.0, 0.0],
        [w, d, 0.0],
        [0.0, d, 0.0],
        [0.0, 0.0, t],
        [w, 0.0, t],
        [w, d, t],
        [0.0, d, t],
    ];
    let v: Vec<(u64, [f64; 3])> = corners.iter().map(|&p| (s.vertex(p), p)).collect();
    let line = |s: &mut Writer, a: usize, b: usize| s.line_edge(v[a], v[b]);
    let (e01, e12, e23, e30) = (
        line(&mut s, 0, 1),
        line(&mut s, 1, 2),
        line(&mut s, 2, 3),
        line(&mut s, 3, 0),
    );
    let (e45, e56, e67, e74) = (
        line(&mut s, 4, 5),
        line(&mut s, 5, 6),
        line(&mut s, 6, 7),
        line(&mut s, 7, 4),
    );
    let (e04, e15, e26, e37) = (
        line(&mut s, 0, 4),
        line(&mut s, 1, 5),
        line(&mut s, 2, 6),
        line(&mut s, 3, 7),
    );

    let mut faces = Vec::new();
    let mut top_bounds = vec![{
        let lp = s.edge_loop(&[(e45, true), (e56, true), (e67, true), (e74, true)]);
        s.bound(lp, true)
    }];
    let mut bottom_bounds = vec![{
        let lp = s.edge_loop(&[(e30, false), (e23, false), (e12, false), (e01, false)]);
        s.bound(lp, true)
    }];

    for &(cx, cy, dia) in &plate.holes {
        let r = dia / 2.0;
        // A rim at height z: a CIRCLE, or the same circle as a B-spline.
        let rim = |s: &mut Writer, z: f64| {
            if plate.style == HoleStyle::SplineRims {
                s.spline_circle([cx, cy, z], r)
            } else {
                let p = s.placement([cx, cy, z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
                s.add(&format!("CIRCLE('',#{p},{})", real(r)))
            }
        };
        let top_c = rim(&mut s, t);
        let bot_c = rim(&mut s, 0.0);
        let cyl = {
            let p = s.placement([cx, cy, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
            s.add(&format!("CYLINDRICAL_SURFACE('',#{p},{})", real(r)))
        };
        let pt = |angle_x: f64, z: f64| [cx + r * angle_x, cy, z];
        // The wall faces the hole's axis: against the surface normal.
        match plate.style {
            HoleStyle::Seam | HoleStyle::Band | HoleStyle::SplineRims => {
                let vt = (s.vertex(pt(1.0, t)), pt(1.0, t));
                let vb = (s.vertex(pt(1.0, 0.0)), pt(1.0, 0.0));
                let ct = s.arc_edge(vt.0, vt.0, top_c);
                let cb = s.arc_edge(vb.0, vb.0, bot_c);
                let wall_bounds = if plate.style != HoleStyle::Band {
                    let seam = s.line_edge(vb, vt);
                    let lp = s.edge_loop(&[(ct, true), (seam, false), (cb, false), (seam, true)]);
                    vec![s.bound(lp, true)]
                } else {
                    let l1 = s.edge_loop(&[(ct, true)]);
                    let l2 = s.edge_loop(&[(cb, false)]);
                    vec![s.bound(l1, true), s.bound(l2, false)]
                };
                faces.push(s.face(&wall_bounds, cyl, false));
                let lt = s.edge_loop(&[(ct, false)]);
                top_bounds.push(s.bound(lt, false));
                let lb = s.edge_loop(&[(cb, true)]);
                bottom_bounds.push(s.bound(lb, false));
            }
            HoleStyle::Halves => {
                let vt0 = (s.vertex(pt(1.0, t)), pt(1.0, t));
                let vtp = (s.vertex(pt(-1.0, t)), pt(-1.0, t));
                let vb0 = (s.vertex(pt(1.0, 0.0)), pt(1.0, 0.0));
                let vbp = (s.vertex(pt(-1.0, 0.0)), pt(-1.0, 0.0));
                let a1 = s.arc_edge(vt0.0, vtp.0, top_c);
                let a2 = s.arc_edge(vtp.0, vt0.0, top_c);
                let b1 = s.arc_edge(vb0.0, vbp.0, bot_c);
                let b2 = s.arc_edge(vbp.0, vb0.0, bot_c);
                let l0 = s.line_edge(vb0, vt0);
                let lp = s.line_edge(vbp, vtp);
                let h1 = s.edge_loop(&[(a1, true), (lp, false), (b1, false), (l0, true)]);
                let h1 = s.bound(h1, true);
                faces.push(s.face(&[h1], cyl, false));
                let h2 = s.edge_loop(&[(a2, true), (l0, false), (b2, false), (lp, true)]);
                let h2 = s.bound(h2, true);
                faces.push(s.face(&[h2], cyl, false));
                let lt = s.edge_loop(&[(a2, false), (a1, false)]);
                top_bounds.push(s.bound(lt, false));
                let lb = s.edge_loop(&[(b1, true), (b2, true)]);
                bottom_bounds.push(s.bound(lb, false));
            }
        }
    }

    // Planes: top faces +z; bottom uses the same +z plane against it.
    let top_plane = {
        let p = s.placement([0.0, 0.0, t], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        s.add(&format!("PLANE('',#{p})"))
    };
    let bottom_plane = {
        let p = s.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        s.add(&format!("PLANE('',#{p})"))
    };
    faces.push(s.face(&top_bounds, top_plane, true));
    faces.push(s.face(&bottom_bounds, bottom_plane, false));
    // Sides, outward: −y, +x, +y, −x.
    let sides = [
        (
            [0.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [1.0, 0.0, 0.0],
            [(e01, true), (e15, true), (e45, false), (e04, false)],
        ),
        (
            [w, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [(e12, true), (e26, true), (e56, false), (e15, false)],
        ),
        (
            [w, d, 0.0],
            [0.0, 1.0, 0.0],
            [-1.0, 0.0, 0.0],
            [(e23, true), (e37, true), (e67, false), (e26, false)],
        ),
        (
            [0.0, d, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [(e30, true), (e04, true), (e74, false), (e37, false)],
        ),
    ];
    for (o, n, x, edges) in sides {
        let p = s.placement(o, n, x);
        let plane = s.add(&format!("PLANE('',#{p})"));
        let lp = s.edge_loop(&edges);
        let b = s.bound(lp, true);
        faces.push(s.face(&[b], plane, true));
    }

    let fl: Vec<String> = faces.iter().map(|f| format!("#{f}")).collect();
    let shell = s.add(&format!("CLOSED_SHELL('',({}))", fl.join(",")));
    let solid = s.add(&format!("MANIFOLD_SOLID_BREP('plate',#{shell})"));
    let rep = s.add(&format!(
        "ADVANCED_BREP_SHAPE_REPRESENTATION('',(#{origin},#{solid}),#{ctx})"
    ));
    s.add(&format!("SHAPE_DEFINITION_REPRESENTATION(#{pds},#{rep})"));
    s.finish()
}
