//! B-spline (NURBS) curves and surfaces: the spline mathematics behind
//! the STEP reader. Pure geometry — nothing here knows about STEP records.
//!
//! What is here: knot vectors built from the multiplicity lists a file
//! writes (or from the three default-knot kinds), the basis functions with
//! their first and second derivatives, rational evaluation, closure and
//! poles found from the data, and point inversion (the parameters of the
//! point of a curve or surface nearest to a given point).
//!
//! Sources (ISO 10303-42 as published in the SMRL schema documentation;
//! the full reference log is in decisions.md, "STEP B-spline faces and
//! assembly placements"):
//!
//! - knot array, multiplicity rules and the curve equation: 4.5.34
//!   `b_spline_curve`; the surface equation and the control-point order
//!   (P00, P01, … — the first index runs in u): 4.5.72 `b_spline_surface`;
//! - weights greater than zero: 4.5.77 `rational_b_spline_surface`, WR2;
//! - the closed / form flags are "for information only … the curve data
//!   takes precedence" (4.5.34, 4.5.72), so closure is computed here and
//!   no flag is ever passed in;
//! - default knots of the uniform, quasi-uniform and Bézier subtypes:
//!   4.5.36, 4.5.38, 4.5.74 – 4.5.76;
//! - the basis recurrence is the Cox–de Boor triangle (the recurrence of
//!   de Boor's algorithm applied to the basis functions).
//!
//! ASSUMPTION (STEP splines, U9 in docs/plan/m2-step.md): the derivative
//! formulas of the basis functions and the quotient rule for rational
//! derivatives are textbook results derived here, not quoted from an
//! opened source. The tests compare each against finite differences and
//! against closed-form circles, so a wrong formula fails a test.
//!
//! ASSUMPTION (STEP splines, U5 in docs/plan/m2-step.md): the default
//! knot vectors are built from the prose of those clauses (the schema's
//! own knot functions were not opened), and no public exporter file seen
//! uses these subtypes; a test checks each against the sum rule of 4.5.34.
//!
//! ASSUMPTION (STEP splines, U6 in docs/plan/m2-step.md): the rational
//! quadratic circle used by the tests (weights 1, cos 45°, 1 per quarter)
//! is textbook geometry, not from an opened source; the tests check every
//! evaluated point against the radius.
//!
//! ASSUMPTION (STEP splines, U4 in docs/plan/m2-step.md): the numeric
//! limits below (degree cap, Newton stop, coincidence tolerance, seed
//! grid, how far a stalled inversion looks around) are OpenStation's
//! numbers, not values from a standard.
//!
//! Nothing here panics on file data: a [`Knots`], [`NurbsCurve`] or
//! [`NurbsSurface`] exists only after its constructor checked the shape of
//! the data, and every index is derived from those checked sizes. Bad data
//! is an `Err` with the reason in plain words, which the reader turns into
//! the face's skip reason.

use glam::{DVec2, DVec3};

/// Highest spline degree read. Public exporter files reach 5.
pub(crate) const MAX_DEGREE: usize = 15;
/// Room for the `degree + 1` basis functions that are non-zero on a span.
const ROW: usize = MAX_DEGREE + 1;

/// Newton iterations of a point inversion.
const NEWTON_STEPS: usize = 25;
/// A Newton step shorter than this on the curve or surface ends the
/// inversion (millimetres).
const STEP_TOL_MM: f64 = 1e-10;
/// A point this close to the target ends the inversion (millimetres).
const RESIDUAL_TOL_MM: f64 = 1e-9;
/// Two points coincide when closer than this times (1 + the size of the
/// control net).
const COINCIDE: f64 = 1e-9;
/// Most seed samples per direction for an inversion without a hint.
const SEED_SAMPLES: usize = 64;
/// How often a Newton step that does not come closer is halved.
const HALVINGS: usize = 8;
/// A step counts as "not farther" within this relative rounding slack, so
/// the last Newton steps near a foot point are not thrown away as noise.
const NOT_FARTHER: f64 = 16.0 * f64::EPSILON;
/// When Newton's method cannot move and the point is still off the curve
/// or surface, the inversion looks around: at the seed spacing halved
/// this many times, to every side.
const PROBE_HALVINGS: i32 = 20;

/// The offsets a stalled inversion looks at: `reach` halved once, twice,
/// … [`PROBE_HALVINGS`] times.
fn probe_offsets(reach: f64) -> impl Iterator<Item = f64> {
    (1..=PROBE_HALVINGS).map(move |k| reach * 0.5_f64.powi(k))
}

/// Where one Newton step of an inversion arrives.
struct Step<P, A> {
    /// The new parameters.
    to: P,
    /// The curve or surface there, with its derivatives.
    at: A,
    /// The distance to the target there.
    dist: f64,
    /// How far the step moved along the curve or surface, to first
    /// order (millimetres).
    moved: f64,
}

/// `a / b`, with anything over zero taken as zero (the 0/0 := 0 rule of
/// the basis recurrence).
fn ratio(a: f64, b: f64) -> f64 {
    if b == 0.0 { 0.0 } else { a / b }
}

// ---- Knots -------------------------------------------------------------------

/// An expanded knot vector: `n + d + 1` non-decreasing values for `n`
/// control points of degree `d`, with a non-empty parameter range.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Knots {
    t: Vec<f64>,
    d: usize,
    n: usize,
}

impl Knots {
    fn check_size(d: usize, n: usize) -> Result<(), String> {
        if !(1..=MAX_DEGREE).contains(&d) {
            return Err(format!("its degree {d} is outside 1 to {MAX_DEGREE}"));
        }
        if n <= d {
            return Err(format!(
                "its {n} control points are too few for degree {d} (at least {} are needed)",
                d + 1
            ));
        }
        Ok(())
    }

    /// The knot vector of a `…_WITH_KNOTS` entity: each distinct knot
    /// repeated by its multiplicity.
    ///
    /// # Errors
    /// The reason in plain words when the lists break a rule of ISO
    /// 10303-42 4.5.34: equally long lists of at least two knots,
    /// increasing knots, multiplicities from 1 to the degree (degree + 1
    /// at the two ends) that add up to control points + degree + 1.
    pub(crate) fn from_multiplicities(
        d: usize,
        n: usize,
        mults: &[i64],
        knots: &[f64],
    ) -> Result<Self, String> {
        Self::check_size(d, n)?;
        if mults.len() != knots.len() {
            return Err(format!(
                "it lists {} knot multiplicities for {} knots",
                mults.len(),
                knots.len()
            ));
        }
        if knots.len() < 2 {
            return Err("it has fewer than two knots".to_owned());
        }
        if knots.iter().any(|k| !k.is_finite()) {
            return Err("one of its knots is not a finite number".to_owned());
        }
        if !knots.is_sorted_by(|a, b| a < b) {
            return Err("its knots do not increase".to_owned());
        }
        let last = mults.len() - 1;
        let mut t = Vec::with_capacity(n + d + 1);
        for (i, (&m, &knot)) in mults.iter().zip(knots).enumerate() {
            let most = if i == 0 || i == last { d + 1 } else { d };
            let times = usize::try_from(m)
                .ok()
                .filter(|times| (1..=most).contains(times))
                .ok_or_else(|| {
                    format!("its knot multiplicity {m} is outside 1 to {most} (degree {d})")
                })?;
            t.extend(std::iter::repeat_n(knot, times));
        }
        if t.len() != n + d + 1 {
            return Err(format!(
                "its knot multiplicities add up to {}, not {} ({n} control points + degree {d} \
                 + 1)",
                t.len(),
                n + d + 1
            ));
        }
        if t[d] >= t[n] {
            return Err("its knots leave no parameter range".to_owned());
        }
        Ok(Self { t, d, n })
    }

    /// Default knots of a quasi-uniform spline: multiplicity `d + 1` at
    /// the two ends and 1 between, spacing 1.0 from 0.0 (4.5.75).
    ///
    /// # Errors
    /// When the degree or the number of control points is out of range.
    pub(crate) fn quasi_uniform(d: usize, n: usize) -> Result<Self, String> {
        Self::check_size(d, n)?;
        Self::stepped(d, n, n - d + 1, 1)
    }

    /// Default knots of a uniform spline: every multiplicity 1, spacing
    /// 1.0 starting at `-d` (4.5.36, 4.5.74).
    ///
    /// # Errors
    /// When the degree or the number of control points is out of range.
    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn uniform(d: usize, n: usize) -> Result<Self, String> {
        Self::check_size(d, n)?;
        let count = n + d + 1;
        let knots: Vec<f64> = (0..count).map(|i| i as f64 - d as f64).collect();
        Self::from_multiplicities(d, n, &vec![1; count], &knots)
    }

    /// Default knots of a piecewise Bézier spline: quasi-uniform except
    /// that the knots between the ends have multiplicity `d` (4.5.38,
    /// 4.5.76).
    ///
    /// # Errors
    /// When `n - 1` is not a multiple of the degree (the control points do
    /// not form whole Bézier pieces), or the sizes are out of range.
    pub(crate) fn bezier(d: usize, n: usize) -> Result<Self, String> {
        Self::check_size(d, n)?;
        if !(n - 1).is_multiple_of(d) {
            return Err("its Bezier knots do not fit its control points".to_owned());
        }
        Self::stepped(d, n, (n - 1) / d + 1, d)
    }

    /// Knots 0, 1, … (`distinct` of them) with multiplicity `d + 1` at the
    /// ends and `inner` between.
    #[allow(clippy::cast_precision_loss)]
    fn stepped(d: usize, n: usize, distinct: usize, inner: usize) -> Result<Self, String> {
        let knots: Vec<f64> = (0..distinct).map(|i| i as f64).collect();
        let mults: Vec<i64> = (0..distinct)
            .map(|i| {
                let m = if i == 0 || i + 1 == distinct {
                    d + 1
                } else {
                    inner
                };
                i64::try_from(m).unwrap_or(i64::MAX)
            })
            .collect();
        Self::from_multiplicities(d, n, &mults, &knots)
    }

    /// The degree.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first read by the spline edges (M2-c2)")
    )]
    pub(crate) fn degree(&self) -> usize {
        self.d
    }

    /// The number of control points.
    pub(crate) fn count(&self) -> usize {
        self.n
    }

    /// The expanded knots (the tests check them; nothing else needs the
    /// whole vector).
    #[cfg(test)]
    pub(crate) fn expanded(&self) -> &[f64] {
        &self.t
    }

    /// The parameter range: `(t[d], t[n])`.
    pub(crate) fn domain(&self) -> (f64, f64) {
        (self.t[self.d], self.t[self.n])
    }

    /// `u` brought into the parameter range (a NaN becomes its start).
    pub(crate) fn clamp(&self, u: f64) -> f64 {
        let (lo, hi) = self.domain();
        if u.is_nan() { lo } else { u.clamp(lo, hi) }
    }

    /// The knot span holding `u`: `k` in `d..n` with `t[k] <= u < t[k+1]`.
    /// The end of the range belongs to the last span that is not empty;
    /// values outside the range are clamped into it first.
    pub(crate) fn span(&self, u: f64) -> usize {
        let u = self.clamp(u);
        let (first, last) = (self.d, self.n - 1);
        let above = self.t.partition_point(|&x| x <= u);
        let mut k = above.saturating_sub(1).clamp(first, last);
        while k > first && self.t[k] >= self.t[k + 1] {
            k -= 1;
        }
        k
    }

    /// The number of spans of the parameter range that are not empty.
    pub(crate) fn spans(&self) -> usize {
        (self.d..self.n)
            .filter(|&k| self.t[k] < self.t[k + 1])
            .count()
    }

    /// The distinct knots strictly inside the parameter range, ascending.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline edges (M2-c2)")
    )]
    pub(crate) fn interior_knots(&self) -> impl Iterator<Item = f64> + '_ {
        let (lo, hi) = self.domain();
        let mut last = lo;
        self.t[self.d..=self.n].iter().copied().filter(move |&x| {
            let inside = x > last && x < hi;
            if inside {
                last = x;
            }
            inside
        })
    }

    /// Parameters at which two splines on these knots are compared: both
    /// ends of every span and `2d - 1` points between, the span midpoint
    /// among them. A rational piece of degree `d` that agrees with another
    /// (or with one point) at these `2d + 1` places agrees everywhere:
    /// the difference of two such pieces has a numerator of degree `2d`
    /// (OpenStation's derivation, checked by a test whose boundaries meet
    /// only at the knots and the midpoint).
    #[allow(clippy::cast_precision_loss)]
    fn samples(&self) -> Vec<f64> {
        let per = 2 * self.d;
        let mut out = Vec::with_capacity(self.spans() * per + 1);
        for k in self.d..self.n {
            let (a, b) = (self.t[k], self.t[k + 1]);
            if a < b {
                out.extend((0..per).map(|i| a + (b - a) * (i as f64 / per as f64)));
            }
        }
        out.push(self.t[self.n]);
        out
    }

    /// Evenly spaced seed parameters over the range for an inversion
    /// without a hint: four per span, at most [`SEED_SAMPLES`].
    #[allow(clippy::cast_precision_loss)]
    fn seeds(&self) -> impl Iterator<Item = f64> + '_ {
        let (lo, hi) = self.domain();
        let count = self.seed_count();
        (0..count).map(move |i| lo + (hi - lo) * (i as f64 / (count - 1) as f64))
    }

    /// The number of seed parameters: at least five (one span).
    fn seed_count(&self) -> usize {
        (4 * self.spans() + 1).min(SEED_SAMPLES)
    }

    /// The distance between two neighbouring seed parameters.
    #[allow(clippy::cast_precision_loss)]
    fn seed_step(&self) -> f64 {
        let (lo, hi) = self.domain();
        (hi - lo) / (self.seed_count() - 1) as f64
    }

    /// Whether the knots are clamped at both ends (multiplicity
    /// `d + 1`): the spline then starts at its first control point and
    /// ends at its last.
    fn clamped(&self) -> bool {
        self.t[0] >= self.t[self.d] && self.t[self.n] >= self.t[self.n + self.d]
    }

    /// The basis functions that are non-zero on span `k`, at `u`, for the
    /// degrees `d`, `d - 1` and `d - 2` (Cox–de Boor triangle). Entry `j`
    /// of the row for degree `q` is N of index `k - q + j`.
    fn triangle(&self, k: usize, u: f64) -> [[f64; ROW]; 3] {
        let d = self.d;
        let mut rows = [[0.0; ROW]; 3];
        let mut cur = [0.0; ROW];
        cur[0] = 1.0;
        let mut left = [0.0; ROW];
        let mut right = [0.0; ROW];
        for j in 1..=d {
            // `cur` holds degree j - 1 here.
            if j == d {
                rows[1] = cur;
            }
            if j + 1 == d {
                rows[2] = cur;
            }
            left[j] = u - self.t[k + 1 - j];
            right[j] = self.t[k + j] - u;
            let mut saved = 0.0;
            for r in 0..j {
                let part = ratio(cur[r], right[r + 1] + left[j - r]);
                cur[r] = saved + right[r + 1] * part;
                saved = left[j - r] * part;
            }
            cur[j] = saved;
        }
        rows[0] = cur;
        rows
    }

    /// From values `lower` of the degree `q - 1` functions on span `k`
    /// (entry `r` is index `k - q + 1 + r`), the derivative-shaped
    /// combination for degree `q`:
    /// `q [ L(i) / (t[i+q] - t[i]) - L(i+1) / (t[i+q+1] - t[i+1]) ]` for
    /// `i = k - q + j`. Fed with values it gives first derivatives; fed
    /// with first derivatives of degree `q - 1` it gives second
    /// derivatives.
    #[allow(clippy::cast_precision_loss)]
    fn lift(&self, k: usize, q: usize, lower: &[f64; ROW]) -> [f64; ROW] {
        let mut out = [0.0; ROW];
        for j in 0..=q {
            let mut v = 0.0;
            if j >= 1 {
                v += ratio(lower[j - 1], self.t[k + j] - self.t[k + j - q]);
            }
            if j < q {
                v -= ratio(lower[j], self.t[k + j + 1] - self.t[k + j + 1 - q]);
            }
            out[j] = q as f64 * v;
        }
        out
    }

    /// The values of the `d + 1` basis functions that are non-zero on span
    /// `k`, at `u`: entry `j` is N of index `k - d + j`.
    fn basis(&self, k: usize, u: f64) -> [f64; ROW] {
        let k = k.clamp(self.d, self.n - 1);
        self.triangle(k, u)[0]
    }

    /// The basis functions that are non-zero on span `k` with their first
    /// and second derivatives at `u`: `[N, N', N'']`, entry `j` of each
    /// for index `k - d + j`. At a knot the derivatives are those of the
    /// span `k`'s side.
    pub(crate) fn basis_d2(&self, k: usize, u: f64) -> [[f64; ROW]; 3] {
        let k = k.clamp(self.d, self.n - 1);
        let rows = self.triangle(k, u);
        let d = self.d;
        let first = self.lift(k, d, &rows[1]);
        let second = if d >= 2 {
            let lower = self.lift(k, d - 1, &rows[2]);
            self.lift(k, d, &lower)
        } else {
            [0.0; ROW]
        };
        [rows[0], first, second]
    }
}

/// `u` wrapped into the range of a closed direction, or clamped into the
/// range of an open one.
fn place(k: &Knots, closed: bool, u: f64) -> f64 {
    let (lo, hi) = k.domain();
    if closed && u.is_finite() {
        lo + (u - lo).rem_euclid(hi - lo)
    } else {
        k.clamp(u)
    }
}

/// Checks control points and weights against the number the knots need;
/// returns the size of the control net (the diagonal of its bounds).
fn check_net(count: usize, p: &[DVec3], w: Option<&[f64]>) -> Result<f64, String> {
    if p.len() != count {
        return Err(format!(
            "it has {} control points where its knots need {count}",
            p.len()
        ));
    }
    if p.iter().any(|q| !q.is_finite()) {
        return Err("one of its control points is not a finite position".to_owned());
    }
    if let Some(w) = w {
        if w.len() != p.len() {
            return Err(format!(
                "it has {} weights for {} control points",
                w.len(),
                p.len()
            ));
        }
        // NaN fails the comparison too.
        if w.iter().any(|&x| !(x > 0.0 && x.is_finite())) {
            return Err("one of its weights is not a finite number greater than zero".to_owned());
        }
    }
    let (lo, hi) = p.iter().fold(
        (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
        |(lo, hi), q| (lo.min(*q), hi.max(*q)),
    );
    Ok(lo.distance(hi))
}

// ---- Curves ------------------------------------------------------------------

/// A B-spline curve, rational when it has weights.
#[derive(Debug, Clone)]
pub(crate) struct NurbsCurve {
    k: Knots,
    p: Vec<DVec3>,
    w: Option<Vec<f64>>,
    closed: bool,
}

impl NurbsCurve {
    /// A curve from its knots, control points and weights.
    ///
    /// # Errors
    /// When the number of control points or weights does not fit the
    /// knots, a value is not finite, or a weight is not greater than zero.
    pub(crate) fn new(k: Knots, p: Vec<DVec3>, w: Option<Vec<f64>>) -> Result<Self, String> {
        let size = check_net(k.count(), &p, w.as_deref())?;
        let mut curve = Self {
            k,
            p,
            w,
            closed: false,
        };
        let (lo, hi) = curve.domain();
        curve.closed = curve.eval(lo).distance(curve.eval(hi)) <= COINCIDE * (1.0 + size);
        Ok(curve)
    }

    /// The knot vector.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline edges (M2-c2)")
    )]
    pub(crate) fn knots(&self) -> &Knots {
        &self.k
    }

    /// The parameter range.
    pub(crate) fn domain(&self) -> (f64, f64) {
        self.k.domain()
    }

    /// Whether the curve ends where it starts — found by evaluating it,
    /// never from a file's flag.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline edges (M2-c2)")
    )]
    pub(crate) fn closed(&self) -> bool {
        self.closed
    }

    fn weight(&self, i: usize) -> f64 {
        self.w.as_ref().map_or(1.0, |w| w[i])
    }

    /// The point at `u` (clamped into the parameter range).
    pub(crate) fn eval(&self, u: f64) -> DVec3 {
        let u = self.k.clamp(u);
        let span = self.k.span(u);
        let b = self.k.basis(span, u);
        let first = span - self.k.d;
        let (mut a, mut w) = (DVec3::ZERO, 0.0);
        // The same operations, in the same order, as the value in `d2`:
        // both give the same bits.
        for (j, n) in b.iter().enumerate().take(self.k.d + 1) {
            let wi = self.weight(first + j);
            a += self.p[first + j] * wi * *n;
            w += wi * n;
        }
        if self.w.is_some() { a / w } else { a }
    }

    /// The point and the first and second derivatives at `u`.
    pub(crate) fn d2(&self, u: f64) -> (DVec3, DVec3, DVec3) {
        let u = self.k.clamp(u);
        let span = self.k.span(u);
        let b = self.k.basis_d2(span, u);
        let first = span - self.k.d;
        let mut a = [DVec3::ZERO; 3];
        let mut w = [0.0; 3];
        for j in 0..=self.k.d {
            let wi = self.weight(first + j);
            let wp = self.p[first + j] * wi;
            for r in 0..3 {
                a[r] += wp * b[r][j];
                w[r] += wi * b[r][j];
            }
        }
        if self.w.is_none() {
            return (a[0], a[1], a[2]);
        }
        // Quotient rule on C = A / W.
        let c = a[0] / w[0];
        let c1 = (a[1] - c * w[1]) / w[0];
        let c2 = (a[2] - c1 * (2.0 * w[1]) - c * w[2]) / w[0];
        (c, c1, c2)
    }

    /// The parameter of the point of the curve nearest to `q`, and that
    /// distance. Starts from `hint` when given, else from the nearest of a
    /// row of samples; a closed curve wraps around its range, an open one
    /// stops at its ends. Where Newton's method cannot move and the point
    /// is still off the curve (a parameter where the derivative is zero,
    /// such as an end with two equal control points), the search looks
    /// around within one sample spacing before it gives up. With a poor
    /// hint the answer can be a local minimum: a caller that expects `q`
    /// on the curve checks the distance and asks again without the hint.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline edges (M2-c2)")
    )]
    pub(crate) fn invert(&self, q: DVec3, hint: Option<f64>) -> (f64, f64) {
        let mut u = match hint {
            Some(h) => place(&self.k, self.closed, h),
            None => {
                let (lo, _) = self.domain();
                self.k
                    .seeds()
                    .map(|s| (s, self.eval(s).distance_squared(q)))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map_or(lo, |best| best.0)
            }
        };
        let mut at = self.d2(u);
        let mut dist = at.0.distance(q);
        for _ in 0..NEWTON_STEPS {
            if dist < RESIDUAL_TOL_MM {
                break;
            }
            let step = self.newton(q, u, &at, dist);
            let stalled = step.as_ref().is_none_or(|s| s.moved < STEP_TOL_MM);
            if let Some(s) = step {
                (u, at, dist) = (s.to, s.at, s.dist);
            }
            if !stalled {
                continue;
            }
            // Newton has stopped short of `q`. Where the curve moves, that
            // is the nearest point (a boundary point of a real file lies
            // a little off its curve, and must not cost a search). Where
            // the derivative has all but vanished it says nothing: f' =
            // C'·r is zero wherever C' is, whatever lies next to it. The
            // test: at this speed a whole seed spacing would not cover
            // the distance to `q`. Then look around.
            let slow = at.1.length() * self.k.seed_step() <= dist;
            if dist < RESIDUAL_TOL_MM || !slow {
                break;
            }
            let Some(next) = self.probe(q, u, dist) else {
                break;
            };
            u = next;
            at = self.d2(u);
            dist = at.0.distance(q);
        }
        (u, dist)
    }

    /// One step of Newton's method on f(u) = |C(u) - q|² / 2 from `u`,
    /// where the curve is `at` and `dist` from `q`; the step is halved
    /// until it does not end farther from `q`. `None` when there is no
    /// step to take: the derivative is zero, the curve is held at an end
    /// of its range, or no shortened step comes closer.
    fn newton(
        &self,
        q: DVec3,
        u: f64,
        at: &(DVec3, DVec3, DVec3),
        dist: f64,
    ) -> Option<Step<f64, (DVec3, DVec3, DVec3)>> {
        let r = at.0 - q;
        let gauss = at.1.length_squared();
        let mut h = gauss + at.2.dot(r);
        if h.is_nan() || h <= 1e-14 * gauss {
            h = gauss;
        }
        if h.is_nan() || h <= 0.0 {
            return None;
        }
        let step = -at.1.dot(r) / h;
        let mut scale = 1.0;
        for _ in 0..=HALVINGS {
            let next = place(&self.k, self.closed, u + step * scale);
            if next == u {
                // No step at all, or held at an end of an open curve.
                return None;
            }
            let cand = self.d2(next);
            let nd = cand.0.distance(q);
            if nd <= dist * (1.0 + NOT_FARTHER) {
                return Some(Step {
                    to: next,
                    at: cand,
                    dist: nd,
                    moved: at.1.length() * (step * scale).abs(),
                });
            }
            scale *= 0.5;
        }
        None
    }

    /// The nearest to `q` of the parameters around `u` (the seed spacing
    /// halved again and again, to both sides), when it is closer than
    /// `dist` by more than rounding.
    fn probe(&self, q: DVec3, u: f64, dist: f64) -> Option<f64> {
        let mut best = (None, dist * (1.0 - NOT_FARTHER));
        for off in probe_offsets(self.k.seed_step()) {
            for cand in [u - off, u + off] {
                let cand = place(&self.k, self.closed, cand);
                if cand == u {
                    continue;
                }
                let nd = self.eval(cand).distance(q);
                if nd < best.1 {
                    best = (Some(cand), nd);
                }
            }
        }
        best.0
    }
}

// ---- Surfaces ----------------------------------------------------------------

/// A point of a surface with its first and second partial derivatives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct D2 {
    pub(crate) p: DVec3,
    pub(crate) su: DVec3,
    pub(crate) sv: DVec3,
    pub(crate) suu: DVec3,
    pub(crate) suv: DVec3,
    pub(crate) svv: DVec3,
}

/// A B-spline surface, rational when it has weights. Control point
/// `(i, j)` — `i` along u — is entry `i * nv + j`.
#[derive(Debug, Clone)]
pub(crate) struct NurbsSurface {
    ku: Knots,
    kv: Knots,
    p: Vec<DVec3>,
    w: Option<Vec<f64>>,
    /// Closed in u, in v.
    closed: (bool, bool),
    /// The point a whole boundary collapses to: u = start, u = end,
    /// v = start, v = end.
    poles: [Option<DVec3>; 4],
}

/// `src` as a `nu` × `nv` grid, turned into the `nv` × `nu` grid.
fn transpose<T: Copy>(src: &[T], nu: usize, nv: usize) -> Vec<T> {
    (0..nv)
        .flat_map(|j| (0..nu).map(move |i| src[i * nv + j]))
        .collect()
}

impl NurbsSurface {
    /// A surface from its knots in u and v, its control points (entry
    /// `i * nv + j`) and weights in the same order.
    ///
    /// # Errors
    /// When the control points or weights do not form the grid the knots
    /// need, a value is not finite, or a weight is not greater than zero.
    pub(crate) fn new(
        ku: Knots,
        kv: Knots,
        p: Vec<DVec3>,
        w: Option<Vec<f64>>,
    ) -> Result<Self, String> {
        if p.len() != ku.count() * kv.count() {
            return Err(format!(
                "it has {} control points where its knots need a grid of {} by {}",
                p.len(),
                ku.count(),
                kv.count()
            ));
        }
        let size = check_net(p.len(), &p, w.as_deref())?;
        let mut s = Self {
            ku,
            kv,
            p,
            w,
            closed: (false, false),
            poles: [None; 4],
        };
        // Closure and poles come from the surface itself: the boundary
        // curves are evaluated at the sample parameters and compared.
        // Fast path: on clamped knots with equal first and last control
        // rows the two boundary curves are one curve, so the far one is
        // not evaluated a second time.
        let tol = COINCIDE * (1.0 + size);
        let (lo, hi) = s.domain();
        let (us, vs) = (s.ku.samples(), s.kv.samples());
        let u_side =
            |u: f64| -> Vec<DVec3> { vs.iter().map(|&v| s.eval(DVec2::new(u, v))).collect() };
        let v_side =
            |v: f64| -> Vec<DVec3> { us.iter().map(|&u| s.eval(DVec2::new(u, v))).collect() };
        let fast = s.end_rows_match();
        let u_start = u_side(lo.x);
        let u_end = if fast.0 {
            u_start.clone()
        } else {
            u_side(hi.x)
        };
        let v_start = v_side(lo.y);
        let v_end = if fast.1 {
            v_start.clone()
        } else {
            v_side(hi.y)
        };
        let sides = [u_start, u_end, v_start, v_end];
        let same = |a: &[DVec3], b: &[DVec3]| a.iter().zip(b).all(|(p, q)| p.distance(*q) <= tol);
        let closed = (
            fast.0 || same(&sides[0], &sides[1]),
            fast.1 || same(&sides[2], &sides[3]),
        );
        let poles = sides.map(|side| {
            let first = side.first().copied()?;
            side.iter()
                .all(|p| p.distance(first) <= tol)
                .then_some(first)
        });
        s.closed = closed;
        s.poles = poles;
        Ok(s)
    }

    /// For u, for v: whether the knots are clamped at both ends and the
    /// first and the last control row across that direction hold the same
    /// points with the same weights. The boundary curve of a clamped side
    /// is the spline of that side's control row alone, so the two
    /// boundary curves are then the same curve and the surface closes in
    /// that direction. (Not the other way round: a closed surface on
    /// unclamped knots has different first and last rows, and evaluation
    /// finds its closure.)
    fn end_rows_match(&self) -> (bool, bool) {
        let (nu, nv) = (self.ku.n, self.kv.n);
        let same = |a: usize, b: usize| {
            self.p[a] == self.p[b] && self.w.as_ref().is_none_or(|w| w[a] == w[b])
        };
        (
            self.ku.clamped() && (0..nv).all(|j| same(j, (nu - 1) * nv + j)),
            self.kv.clamped() && (0..nu).all(|i| same(i * nv, i * nv + nv - 1)),
        )
    }

    /// The knot vectors in u and v.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline faces (M2-c3)")
    )]
    pub(crate) fn knots(&self) -> (&Knots, &Knots) {
        (&self.ku, &self.kv)
    }

    /// The parameter range: its (u, v) start and end.
    pub(crate) fn domain(&self) -> (DVec2, DVec2) {
        let (u, v) = (self.ku.domain(), self.kv.domain());
        (DVec2::new(u.0, v.0), DVec2::new(u.1, v.1))
    }

    /// Whether the surface closes on itself in u, in v — found by
    /// evaluating its boundary curves, never from a file's flags. The
    /// period of a closed direction is the length of its range.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline faces (M2-c3)")
    )]
    pub(crate) fn closed(&self) -> (bool, bool) {
        self.closed
    }

    /// For each boundary (u = start, u = end, v = start, v = end): the
    /// point the whole boundary curve collapses to, when it does.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline faces (M2-c3)")
    )]
    pub(crate) fn poles(&self) -> [Option<DVec3>; 4] {
        self.poles
    }

    fn weight(&self, i: usize) -> f64 {
        self.w.as_ref().map_or(1.0, |w| w[i])
    }

    /// The point at `uv` (clamped into the parameter range).
    pub(crate) fn eval(&self, uv: DVec2) -> DVec3 {
        let (u, v) = (self.ku.clamp(uv.x), self.kv.clamp(uv.y));
        let (su, sv) = (self.ku.span(u), self.kv.span(v));
        let (bu, bv) = (self.ku.basis(su, u), self.kv.basis(sv, v));
        let (fu, fv) = (su - self.ku.d, sv - self.kv.d);
        let nv = self.kv.n;
        let (mut a, mut w) = (DVec3::ZERO, 0.0);
        // The same operations, in the same order, as the value in `d2`:
        // both give the same bits.
        for (i, nu) in bu.iter().enumerate().take(self.ku.d + 1) {
            for (j, nvj) in bv.iter().enumerate().take(self.kv.d + 1) {
                let at = (fu + i) * nv + fv + j;
                let (wi, f) = (self.weight(at), nu * nvj);
                a += self.p[at] * wi * f;
                w += wi * f;
            }
        }
        if self.w.is_some() { a / w } else { a }
    }

    /// The point at `uv` with its first and second partial derivatives.
    pub(crate) fn d2(&self, uv: DVec2) -> D2 {
        let (u, v) = (self.ku.clamp(uv.x), self.kv.clamp(uv.y));
        let (su, sv) = (self.ku.span(u), self.kv.span(v));
        let (bu, bv) = (self.ku.basis_d2(su, u), self.kv.basis_d2(sv, v));
        let (fu, fv) = (su - self.ku.d, sv - self.kv.d);
        let nv = self.kv.n;
        // Order: value, ∂u, ∂v, ∂uu, ∂uv, ∂vv.
        let mut a = [DVec3::ZERO; 6];
        let mut w = [0.0; 6];
        for i in 0..=self.ku.d {
            for j in 0..=self.kv.d {
                let at = (fu + i) * nv + fv + j;
                let wi = self.weight(at);
                let wp = self.p[at] * wi;
                let f = [
                    bu[0][i] * bv[0][j],
                    bu[1][i] * bv[0][j],
                    bu[0][i] * bv[1][j],
                    bu[2][i] * bv[0][j],
                    bu[1][i] * bv[1][j],
                    bu[0][i] * bv[2][j],
                ];
                for r in 0..6 {
                    a[r] += wp * f[r];
                    w[r] += wi * f[r];
                }
            }
        }
        if self.w.is_none() {
            return D2 {
                p: a[0],
                su: a[1],
                sv: a[2],
                suu: a[3],
                suv: a[4],
                svv: a[5],
            };
        }
        // Quotient rule on S = A / W.
        let p = a[0] / w[0];
        let su = (a[1] - p * w[1]) / w[0];
        let sv = (a[2] - p * w[2]) / w[0];
        D2 {
            p,
            su,
            sv,
            suu: (a[3] - su * (2.0 * w[1]) - p * w[3]) / w[0],
            suv: (a[4] - sv * w[1] - su * w[2] - p * w[4]) / w[0],
            svv: (a[5] - sv * (2.0 * w[2]) - p * w[5]) / w[0],
        }
    }

    /// `uv` with each closed direction wrapped into its range and each
    /// open one clamped.
    fn place(&self, uv: DVec2) -> DVec2 {
        DVec2::new(
            place(&self.ku, self.closed.0, uv.x),
            place(&self.kv, self.closed.1, uv.y),
        )
    }

    /// The nearest of a grid of samples to `q`.
    fn seed(&self, q: DVec3) -> DVec2 {
        let (lo, _) = self.domain();
        let mut best = (lo, f64::INFINITY);
        for u in self.ku.seeds() {
            for v in self.kv.seeds() {
                let uv = DVec2::new(u, v);
                let d = self.eval(uv).distance_squared(q);
                if d < best.1 {
                    best = (uv, d);
                }
            }
        }
        best.0
    }

    /// The parameters of the point of the surface nearest to `q`, and
    /// that distance. Starts from `hint` when given, else from the nearest
    /// of a grid of samples; closed directions wrap around their range,
    /// open ones stop at their ends. Where Newton's method cannot move and
    /// the point is still off the surface (a corner where both
    /// derivatives are zero, or a pole, where every parameter along the
    /// collapsed side is the same point), the search looks around within
    /// one sample spacing — and all the way along a pole — before it
    /// gives up. With a poor hint the answer can be a local minimum: a
    /// caller that expects `q` on the surface checks the distance and
    /// asks again without the hint.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline faces (M2-c3)")
    )]
    pub(crate) fn invert(&self, q: DVec3, hint: Option<DVec2>) -> (DVec2, f64) {
        let mut uv = match hint {
            Some(h) => self.place(h),
            None => self.seed(q),
        };
        let mut at = self.d2(uv);
        let mut dist = at.p.distance(q);
        for _ in 0..NEWTON_STEPS {
            if dist < RESIDUAL_TOL_MM {
                break;
            }
            let step = self.newton(q, uv, &at, dist);
            let stalled = step.as_ref().is_none_or(|s| s.moved < STEP_TOL_MM);
            if let Some(s) = step {
                (uv, at, dist) = (s.to, s.at, s.dist);
            }
            if !stalled {
                continue;
            }
            // Newton has stopped short of `q`. Where the surface moves in
            // both directions, that is the nearest point (a boundary
            // point of a real file lies a little off its surface, and
            // must not cost a search). Where a derivative has all but
            // vanished — a flat corner, a pole — it says nothing. The
            // test: at this speed a whole seed spacing in u, or in v,
            // would not cover the distance to `q`. Then look around.
            let slow = at.su.length() * self.ku.seed_step() <= dist
                || at.sv.length() * self.kv.seed_step() <= dist;
            if dist < RESIDUAL_TOL_MM || !slow {
                break;
            }
            let Some(next) = self.probe(q, uv, dist) else {
                break;
            };
            uv = next;
            at = self.d2(uv);
            dist = at.p.distance(q);
        }
        (uv, dist)
    }

    /// One step of Newton's method on f(u, v) = |S(u, v) - q|² / 2 from
    /// `uv`, where the surface is `at` and `dist` from `q`; the step is
    /// halved until it does not end farther from `q`. `None` when there is
    /// no step to take: both derivatives are zero, the surface is held at
    /// the edge of its range, or no shortened step comes closer.
    fn newton(&self, q: DVec3, uv: DVec2, at: &D2, dist: f64) -> Option<Step<DVec2, D2>> {
        let r = at.p - q;
        let g = DVec2::new(at.su.dot(r), at.sv.dot(r));
        let (guu, guv, gvv) = (
            at.su.length_squared(),
            at.su.dot(at.sv),
            at.sv.length_squared(),
        );
        let mut h = [
            guu + at.suu.dot(r),
            guv + at.suv.dot(r),
            gvv + at.svv.dot(r),
        ];
        let mut det = h[0] * h[2] - h[1] * h[1];
        let trace = h[0] + h[2];
        let definite = det > 1e-14 * trace * trace && h[0] > 0.0;
        if !definite {
            // Not a minimum's Hessian here: fall back to Gauss-Newton,
            // lifted a little so a pole (∂u = 0) stays solvable.
            let lift = 1e-12 * (guu + gvv);
            h = [guu + lift, guv, gvv + lift];
            det = h[0] * h[2] - h[1] * h[1];
        }
        if det.is_nan() || det <= 0.0 {
            return None;
        }
        let step = DVec2::new(
            -(h[2] * g.x - h[1] * g.y) / det,
            -(h[0] * g.y - h[1] * g.x) / det,
        );
        let mut scale = 1.0;
        for _ in 0..=HALVINGS {
            let next = self.place(uv + step * scale);
            if next == uv {
                // No step at all, or held at the edge of an open surface.
                return None;
            }
            let cand = self.d2(next);
            let nd = cand.p.distance(q);
            if nd <= dist * (1.0 + NOT_FARTHER) {
                return Some(Step {
                    to: next,
                    at: cand,
                    dist: nd,
                    moved: (at.su * step.x + at.sv * step.y).length() * scale,
                });
            }
            scale *= 0.5;
        }
        None
    }

    /// The nearest to `q` of the parameters around `uv`, when it is
    /// closer than `dist` by more than rounding. Looked at: the seed
    /// spacing halved again and again, along u, along v and along both
    /// diagonals; and, within one seed spacing of a pole, the same
    /// distances away from the pole at every seed parameter along it
    /// (at a pole the parameter along the collapsed side is arbitrary, so
    /// the nearest point can lie at any of them).
    fn probe(&self, q: DVec3, uv: DVec2, dist: f64) -> Option<DVec2> {
        const SIDES: [f64; 3] = [-1.0, 0.0, 1.0];
        let reach = DVec2::new(self.ku.seed_step(), self.kv.seed_step());
        let mut best = (None, dist * (1.0 - NOT_FARTHER));
        let mut look = |cand: DVec2| {
            let cand = self.place(cand);
            if cand == uv {
                return;
            }
            let nd = self.eval(cand).distance(q);
            if nd < best.1 {
                best = (Some(cand), nd);
            }
        };
        for scale in probe_offsets(1.0) {
            for du in SIDES {
                for dv in SIDES {
                    look(uv + reach * scale * DVec2::new(du, dv));
                }
            }
        }
        let (lo, hi) = self.domain();
        // (the pole's side, the way from it into the surface) for
        // u = start, u = end, v = start, v = end.
        let sides = [(lo.x, 1.0), (hi.x, -1.0), (lo.y, 1.0), (hi.y, -1.0)];
        for (side, &(edge, inward)) in sides.iter().enumerate() {
            if self.poles[side].is_none() {
                continue;
            }
            // Sides 0 and 1 collapse a line of constant u, running in v.
            let across_u = side < 2;
            let (here, reach, along) = if across_u {
                (uv.x, reach.x, &self.kv)
            } else {
                (uv.y, reach.y, &self.ku)
            };
            if (here - edge).abs() > reach {
                continue;
            }
            for off in probe_offsets(reach) {
                let away = edge + inward * off;
                for s in along.seeds() {
                    look(if across_u {
                        DVec2::new(away, s)
                    } else {
                        DVec2::new(s, away)
                    });
                }
            }
        }
        best.0
    }

    /// The same surface with u and v exchanged: `T(a, b) = S(b, a)`. Its
    /// normal ∂u × ∂v points the other way, so a face that stores the
    /// transposed surface flips its sense.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline faces (M2-c3)")
    )]
    pub(crate) fn transposed(&self) -> Self {
        let (nu, nv) = (self.ku.n, self.kv.n);
        Self {
            ku: self.kv.clone(),
            kv: self.ku.clone(),
            p: transpose(&self.p, nu, nv),
            w: self.w.as_ref().map(|w| transpose(w, nu, nv)),
            closed: (self.closed.1, self.closed.0),
            poles: [self.poles[2], self.poles[3], self.poles[0], self.poles[1]],
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    #![allow(clippy::cast_precision_loss)]

    use super::*;
    use glam::Vec2Swizzles;
    use std::f64::consts::FRAC_1_SQRT_2;

    /// Central-difference step and its relative tolerance.
    const H: f64 = 1e-6;
    const FD_TOL: f64 = 1e-5;

    /// Knot vectors of every kind the reader builds: clamped with single,
    /// double and full interior knots, unclamped, and the three defaults.
    fn knot_sets() -> Vec<Knots> {
        vec![
            Knots::from_multiplicities(3, 7, &[4, 1, 2, 4], &[0.0, 1.0, 2.5, 4.0]).unwrap(),
            Knots::from_multiplicities(2, 9, &[3, 2, 2, 2, 3], &[0.0, 0.25, 0.5, 0.75, 1.0])
                .unwrap(),
            Knots::from_multiplicities(5, 9, &[6, 3, 6], &[-1.0, 0.5, 3.0]).unwrap(),
            Knots::from_multiplicities(1, 4, &[2, 1, 1, 2], &[0.0, 1.0, 3.0, 7.0]).unwrap(),
            Knots::from_multiplicities(
                3,
                6,
                &[1, 1, 2, 1, 1, 1, 1, 1, 1],
                &[0.0, 1.0, 2.5, 4.0, 5.0, 7.0, 8.0, 9.5, 11.0],
            )
            .unwrap(),
            Knots::uniform(4, 9).unwrap(),
            Knots::quasi_uniform(3, 8).unwrap(),
            Knots::bezier(3, 10).unwrap(),
        ]
    }

    /// The Cox–de Boor recurrence written out as its definition, as an
    /// independent check of the triangle.
    fn cox(t: &[f64], i: usize, q: usize, u: f64) -> f64 {
        if q == 0 {
            return if t[i] <= u && u < t[i + 1] { 1.0 } else { 0.0 };
        }
        let mut v = 0.0;
        if t[i + q] > t[i] {
            v += (u - t[i]) / (t[i + q] - t[i]) * cox(t, i, q - 1, u);
        }
        if t[i + q + 1] > t[i + 1] {
            v += (t[i + q + 1] - u) / (t[i + q + 1] - t[i + 1]) * cox(t, i + 1, q - 1, u);
        }
        v
    }

    /// (span, parameter) pairs strictly inside every non-empty span.
    fn inner_points(k: &Knots) -> Vec<(usize, f64)> {
        let t = k.expanded();
        let mut out = Vec::new();
        for s in k.degree()..k.count() {
            if t[s] < t[s + 1] {
                for f in [0.21, 0.5, 0.83] {
                    out.push((s, t[s] + (t[s + 1] - t[s]) * f));
                }
            }
        }
        out
    }

    /// (value, multiplicity) runs of an expanded knot vector.
    fn runs(t: &[f64]) -> Vec<(f64, usize)> {
        let mut out: Vec<(f64, usize)> = Vec::new();
        for &x in t {
            match out.last_mut() {
                Some((v, m)) if *v == x => *m += 1,
                _ => out.push((x, 1)),
            }
        }
        out
    }

    fn circle_knots() -> Knots {
        Knots::from_multiplicities(2, 9, &[3, 2, 2, 2, 3], &[0.0, 0.25, 0.5, 0.75, 1.0]).unwrap()
    }

    /// The nine control points and weights of a full circle of radius `r`
    /// about the Z axis at height `z`, as four rational quadratic quarter
    /// arcs (weights 1, cos 45°, 1).
    fn circle_net(r: f64, z: f64) -> (Vec<DVec3>, Vec<f64>) {
        let xy = [
            (1.0, 0.0),
            (1.0, 1.0),
            (0.0, 1.0),
            (-1.0, 1.0),
            (-1.0, 0.0),
            (-1.0, -1.0),
            (0.0, -1.0),
            (1.0, -1.0),
            (1.0, 0.0),
        ];
        let p = xy
            .iter()
            .map(|&(x, y)| DVec3::new(x * r, y * r, z))
            .collect();
        let w = (0..9)
            .map(|i| if i % 2 == 0 { 1.0 } else { FRAC_1_SQRT_2 })
            .collect();
        (p, w)
    }

    fn quarter_circle(r: f64) -> NurbsCurve {
        let k = Knots::from_multiplicities(2, 3, &[3, 3], &[0.0, 1.0]).unwrap();
        let p = vec![
            DVec3::new(r, 0.0, 0.0),
            DVec3::new(r, r, 0.0),
            DVec3::new(0.0, r, 0.0),
        ];
        NurbsCurve::new(k, p, Some(vec![1.0, FRAC_1_SQRT_2, 1.0])).unwrap()
    }

    fn full_circle(r: f64) -> NurbsCurve {
        let (p, w) = circle_net(r, 0.0);
        NurbsCurve::new(circle_knots(), p, Some(w)).unwrap()
    }

    /// A surface closed in u, linear in v: the circle of radius `r` at
    /// z = 0 joined to the points `top(i)` (the circle at z = `h` for a
    /// cylinder wall, one apex for a cone).
    fn ruled(r: f64, top: impl Fn(DVec3) -> DVec3) -> NurbsSurface {
        let (ring, weights) = circle_net(r, 0.0);
        let mut p = Vec::new();
        let mut w = Vec::new();
        for (q, wi) in ring.iter().zip(&weights) {
            p.extend([*q, top(*q)]);
            w.extend([*wi, *wi]);
        }
        let kv = Knots::quasi_uniform(1, 2).unwrap();
        NurbsSurface::new(circle_knots(), kv, p, Some(w)).unwrap()
    }

    fn wall(r: f64, h: f64) -> NurbsSurface {
        ruled(r, |q| q + DVec3::Z * h)
    }

    fn cone(r: f64, h: f64) -> NurbsSurface {
        ruled(r, |_| DVec3::new(0.0, 0.0, h))
    }

    /// A rational bicubic patch with non-uniform interior knots over a
    /// gently curved 100 × 100 mm sheet.
    fn patch() -> NurbsSurface {
        let ku = Knots::from_multiplicities(3, 5, &[4, 1, 4], &[0.0, 0.4, 1.0]).unwrap();
        let kv = Knots::from_multiplicities(3, 6, &[4, 1, 1, 4], &[0.0, 0.3, 0.7, 1.0]).unwrap();
        let mut p = Vec::new();
        let mut w = Vec::new();
        for i in 0..5 {
            for j in 0..6 {
                let (x, y) = (
                    25.0 * i as f64 + 1.5 * j as f64,
                    20.0 * j as f64 - 2.0 * i as f64,
                );
                let z = 0.004 * (x - 50.0).powi(2) - 0.003 * (y - 50.0).powi(2);
                p.push(DVec3::new(x, y, z));
                w.push(0.6 + 0.1 * ((i + 2 * j) % 5) as f64);
            }
        }
        NurbsSurface::new(ku, kv, p, Some(w)).unwrap()
    }

    fn assert_close(a: DVec3, b: DVec3, tol: f64, what: &str) {
        assert!(
            a.distance(b) <= tol,
            "{what}: {a:?} against {b:?} ({} apart, allowed {tol})",
            a.distance(b)
        );
    }

    #[test]
    fn knots_expand_from_multiplicities_and_reject_bad_sums() {
        let k = Knots::from_multiplicities(3, 7, &[4, 1, 2, 4], &[0.0, 1.0, 2.5, 4.0]).unwrap();
        assert_eq!(
            k.expanded(),
            &[0.0, 0.0, 0.0, 0.0, 1.0, 2.5, 2.5, 4.0, 4.0, 4.0, 4.0]
        );
        assert_eq!((k.degree(), k.count()), (3, 7));
        assert_eq!(k.domain(), (0.0, 4.0));
        assert_eq!(k.spans(), 3);
        assert_eq!(k.interior_knots().collect::<Vec<_>>(), vec![1.0, 2.5]);
        // t[k] <= u < t[k+1]; the end belongs to the last non-empty span,
        // and values outside the range are clamped into it.
        for (u, span) in [
            (0.0, 3),
            (0.5, 3),
            (1.0, 4),
            (2.4, 4),
            (2.5, 6),
            (3.0, 6),
            (4.0, 6),
            (-7.0, 3),
            (9.0, 6),
            (f64::NAN, 3),
        ] {
            assert_eq!(k.span(u), span, "span of {u}");
        }

        // An unclamped vector: the range is (t[d], t[n]), not the ends.
        let open = Knots::from_multiplicities(
            3,
            6,
            &[1, 1, 2, 1, 1, 1, 1, 1, 1],
            &[0.0, 1.0, 2.5, 4.0, 5.0, 7.0, 8.0, 9.5, 11.0],
        )
        .unwrap();
        assert_eq!(open.domain(), (2.5, 7.0));
        assert_eq!(open.span(2.5), 3);
        assert_eq!(open.interior_knots().collect::<Vec<_>>(), vec![4.0, 5.0]);

        let bad = |d, n, m: &[i64], t: &[f64]| Knots::from_multiplicities(d, n, m, t).unwrap_err();
        // The sum rule: multiplicities add up to n + d + 1.
        let sum = bad(3, 7, &[4, 1, 1, 4], &[0.0, 1.0, 2.5, 4.0]);
        assert_eq!(
            sum,
            "its knot multiplicities add up to 10, not 11 (7 control points + degree 3 + 1)"
        );
        assert!(bad(3, 7, &[4, 2, 2, 4], &[0.0, 1.0, 2.5, 4.0]).contains("add up to 12"));
        assert!(bad(3, 7, &[4, 3, 4], &[0.0, 1.0, 2.5, 4.0]).contains("3 knot multiplicities"));
        assert!(bad(3, 7, &[11], &[0.0]).contains("fewer than two knots"));
        assert!(bad(3, 7, &[4, 1, 2, 4], &[0.0, 2.5, 2.5, 4.0]).contains("do not increase"));
        assert!(bad(3, 7, &[4, 1, 2, 4], &[0.0, 3.0, 2.5, 4.0]).contains("do not increase"));
        assert!(bad(3, 7, &[4, 1, 2, 4], &[0.0, f64::NAN, 2.5, 4.0]).contains("finite"));
        // Interior multiplicity at most d, end multiplicity at most d + 1.
        assert!(
            bad(3, 8, &[4, 4, 4], &[0.0, 1.0, 2.0]).contains("multiplicity 4 is outside 1 to 3")
        );
        assert!(bad(3, 6, &[5, 5], &[0.0, 1.0]).contains("multiplicity 5 is outside 1 to 4"));
        assert!(bad(3, 7, &[4, 0, 3, 4], &[0.0, 1.0, 2.5, 4.0]).contains("multiplicity 0"));
        assert!(bad(3, 7, &[4, -1, 4, 4], &[0.0, 1.0, 2.5, 4.0]).contains("multiplicity -1"));
        assert!(bad(3, 3, &[4, 3], &[0.0, 1.0]).contains("too few"));
        // Legal multiplicities that still leave t[d] == t[n].
        assert!(bad(3, 4, &[3, 2, 3], &[0.0, 1.0, 2.0]).contains("no parameter range"));
    }

    #[test]
    fn basis_is_a_partition_of_unity_on_every_span() {
        for k in knot_sets() {
            let d = k.degree();
            let (lo, hi) = k.domain();
            let mut places = inner_points(&k);
            // The range ends and every interior knot, in the span that
            // holds them.
            for u in [lo, hi].into_iter().chain(k.interior_knots()) {
                places.push((k.span(u), u));
            }
            for (span, u) in places {
                let b = k.basis_d2(span, u);
                let sum: f64 = b[0][..=d].iter().sum();
                assert!((sum - 1.0).abs() <= 1e-12, "{k:?} at {u}: sum {sum}");
                assert!(b[0][..=d].iter().all(|&n| n >= -1e-15), "{k:?} at {u}");
                // Nothing leaks past the d + 1 functions of the span.
                assert!(b.iter().all(|row| row[d + 1..].iter().all(|&n| n == 0.0)));
                // The derivatives of a constant sum are zero.
                let scale: f64 = b[1][..=d].iter().map(|n| n.abs()).sum::<f64>() + 1.0;
                assert!(b[1][..=d].iter().sum::<f64>().abs() <= 1e-12 * scale);
                let scale: f64 = b[2][..=d].iter().map(|n| n.abs()).sum::<f64>() + 1.0;
                assert!(b[2][..=d].iter().sum::<f64>().abs() <= 1e-12 * scale);
            }
            // The values equal the recurrence written as its definition.
            for (span, u) in inner_points(&k) {
                let b = k.basis_d2(span, u);
                for (j, &got) in b[0].iter().enumerate().take(d + 1) {
                    let index = span - d + j;
                    let want = cox(k.expanded(), index, d, u);
                    assert!(
                        (got - want).abs() <= 1e-12,
                        "{k:?} N[{index}] at {u}: {got} against {want}"
                    );
                }
            }
        }
    }

    #[test]
    fn basis_derivatives_match_finite_differences() {
        let mut checked = 0;
        for k in knot_sets() {
            let d = k.degree();
            for (span, u) in inner_points(&k) {
                let (b, lo, hi) = (
                    k.basis_d2(span, u),
                    k.basis_d2(span, u - H),
                    k.basis_d2(span, u + H),
                );
                for j in 0..=d {
                    let first = (hi[0][j] - lo[0][j]) / (2.0 * H);
                    let second = (hi[1][j] - lo[1][j]) / (2.0 * H);
                    assert!(
                        (b[1][j] - first).abs() <= FD_TOL * b[1][j].abs().max(1.0),
                        "{k:?} N'[{j}] at {u}: {} against {first}",
                        b[1][j]
                    );
                    assert!(
                        (b[2][j] - second).abs() <= FD_TOL * b[2][j].abs().max(1.0),
                        "{k:?} N''[{j}] at {u}: {} against {second}",
                        b[2][j]
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 200, "only {checked} derivatives were compared");
        // A straight-line basis has no second derivative.
        let line = Knots::quasi_uniform(1, 2).unwrap();
        let b = line.basis_d2(1, 0.25);
        assert_eq!(b[0][..2], [0.75, 0.25]);
        assert_eq!(b[1][..2], [-1.0, 1.0]);
        assert_eq!(b[2][..2], [0.0, 0.0]);
        // Second derivatives of a degree-2 basis are not all zero (a
        // dropped term would pass the sum test above).
        let quad = Knots::quasi_uniform(2, 3).unwrap();
        assert_eq!(quad.basis_d2(2, 0.5)[2][..3], [2.0, -4.0, 2.0]);
    }

    #[test]
    fn rational_quarter_circle_points_lie_on_the_circle() {
        let r = 15.0;
        let c = quarter_circle(r);
        assert_eq!(c.domain(), (0.0, 1.0));
        assert!(!c.closed());
        assert_eq!((c.knots().degree(), c.knots().count()), (2, 3));
        for i in 0..=100 {
            let u = f64::from(i) / 100.0;
            let (p, c1, c2) = c.d2(u);
            assert_eq!(p, c.eval(u));
            assert!(
                (p.length() - r).abs() <= 1e-12,
                "radius {} at {u}",
                p.length()
            );
            assert!(p.x >= -1e-12 && p.y >= -1e-12 && p.z == 0.0);
            // The tangent is square to the radius, and the curvature of
            // the first and second derivative is 1 / r.
            assert!(c1.dot(p).abs() <= 1e-9 * c1.length() * r, "tangent at {u}");
            let curvature = c1.cross(c2).length() / c1.length().powi(3);
            assert!(
                (curvature - 1.0 / r).abs() <= 1e-10,
                "curvature {curvature} at {u}"
            );
        }
        assert_eq!(c.eval(0.0), DVec3::new(r, 0.0, 0.0));
        assert_eq!(c.eval(1.0), DVec3::new(0.0, r, 0.0));
        let mid = c.eval(0.5);
        assert!((mid.x - mid.y).abs() <= 1e-12);
        assert!((mid.x - r * FRAC_1_SQRT_2).abs() <= 1e-12);
        // The derivatives are those of the rational curve, not of its
        // numerator alone.
        for u in [0.2, 0.5, 0.8] {
            let (_, c1, c2) = c.d2(u);
            let fd1 = (c.eval(u + H) - c.eval(u - H)) / (2.0 * H);
            let fd2 = (c.d2(u + H).1 - c.d2(u - H).1) / (2.0 * H);
            assert_close(c1, fd1, FD_TOL * c1.length(), "C'");
            assert_close(c2, fd2, FD_TOL * c2.length(), "C''");
        }
        // An open curve stops at its ends: beyond the start the nearest
        // point is the start itself.
        let (u, dist) = c.invert(DVec3::new(r, -5.0, 0.0), None);
        assert_eq!(u, 0.0);
        assert!((dist - 5.0).abs() <= 1e-12);
        // Without weights the same control points make a parabola, not an
        // arc: the weights are used.
        let k = Knots::from_multiplicities(2, 3, &[3, 3], &[0.0, 1.0]).unwrap();
        let p = vec![
            DVec3::new(r, 0.0, 0.0),
            DVec3::new(r, r, 0.0),
            DVec3::new(0.0, r, 0.0),
        ];
        let parabola = NurbsCurve::new(k, p, None).unwrap();
        assert_eq!(parabola.eval(0.5), DVec3::new(0.75 * r, 0.75 * r, 0.0));
        assert_eq!(parabola.d2(0.5).2, DVec3::new(-2.0 * r, -2.0 * r, 0.0));
    }

    #[test]
    fn full_circle_nine_points_is_closed_and_round() {
        let r = 15.0;
        let c = full_circle(r);
        assert!(c.closed());
        assert_eq!(c.eval(0.0), c.eval(1.0));
        let mut quadrants = [0; 4];
        for i in 0..=400 {
            let u = f64::from(i) / 400.0;
            let p = c.eval(u);
            assert!(
                (p.length() - r).abs() <= 1e-12,
                "radius {} at {u}",
                p.length()
            );
            quadrants[usize::from(p.x < 0.0) + 2 * usize::from(p.y < 0.0)] += 1;
        }
        // It goes all the way round.
        assert!(quadrants.iter().all(|&n| n > 90), "{quadrants:?}");
        assert_close(c.eval(0.25), DVec3::new(0.0, r, 0.0), 1e-12, "quarter");
        assert_close(c.eval(0.5), DVec3::new(-r, 0.0, 0.0), 1e-12, "half");

        // Inversion from the seed row: every point of the circle comes
        // back, and a point off the circle reports its distance.
        for i in 0..40 {
            let u = (f64::from(i) + 0.37) / 40.0;
            let q = c.eval(u);
            let (found, dist) = c.invert(q, None);
            assert!(dist <= 1e-9, "distance {dist} at {u}");
            assert_close(c.eval(found), q, 1e-9, "inverted point");
            assert!((found - u).abs() <= 1e-9, "{found} against {u}");
            let (found, dist) = c.invert(q * 3.0, None);
            assert!((dist - 2.0 * r).abs() <= 1e-9, "distance {dist}");
            assert_close(c.eval(found), q, 1e-6, "foot point");
        }
        // A hint on the other side of the seam: the closed curve wraps
        // around its range instead of stopping at the end.
        let q = c.eval(0.02);
        let (found, dist) = c.invert(q, Some(0.97));
        assert!(dist <= 1e-9, "distance {dist}");
        assert!((found - 0.02).abs() <= 1e-9, "{found}");
        // A hint outside the range is brought into it.
        let (found, dist) = c.invert(q, Some(1.03));
        assert!(
            dist <= 1e-9 && (found - 0.02).abs() <= 1e-9,
            "{found}, {dist}"
        );
        // Three quarters of the same circle are not closed.
        let (p, w) = circle_net(r, 0.0);
        let k = Knots::from_multiplicities(2, 7, &[3, 2, 2, 3], &[0.0, 0.25, 0.5, 0.75]).unwrap();
        let arc = NurbsCurve::new(k, p[..7].to_vec(), Some(w[..7].to_vec())).unwrap();
        assert!(!arc.closed());
    }

    #[test]
    fn surface_derivatives_match_finite_differences() {
        let s = patch();
        let mut checked = 0;
        for u in [0.13, 0.61, 0.77] {
            for v in [0.1, 0.5, 0.9] {
                let uv = DVec2::new(u, v);
                let (du, dv) = (DVec2::new(H, 0.0), DVec2::new(0.0, H));
                let at = s.d2(uv);
                assert_eq!(at.p, s.eval(uv));
                let (u0, u1, v0, v1) = (s.d2(uv - du), s.d2(uv + du), s.d2(uv - dv), s.d2(uv + dv));
                let fd = |a: DVec3, b: DVec3| (b - a) / (2.0 * H);
                let near = |got: DVec3, want: DVec3, what: &str| {
                    assert_close(got, want, FD_TOL * (1.0 + got.length()), what);
                };
                near(at.su, fd(u0.p, u1.p), "Su");
                near(at.sv, fd(v0.p, v1.p), "Sv");
                near(at.suu, fd(u0.su, u1.su), "Suu");
                near(at.svv, fd(v0.sv, v1.sv), "Svv");
                near(at.suv, fd(v0.su, v1.su), "Suv from Su");
                near(at.suv, fd(u0.sv, u1.sv), "Suv from Sv");
                // The sheet really is curved and rational here, so the
                // comparisons above are not of zeros.
                assert!(at.suu.length() > 1.0 && at.svv.length() > 1.0 && at.suv.length() > 0.1);
                checked += 1;
            }
        }
        assert_eq!(checked, 9);

        // Without weights: a bilinear patch in closed form.
        let k = || Knots::quasi_uniform(1, 2).unwrap();
        let corners = vec![
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 10.0, 4.0),
            DVec3::new(20.0, 0.0, 2.0),
            DVec3::new(20.0, 10.0, -6.0),
        ];
        let flat = NurbsSurface::new(k(), k(), corners.clone(), None).unwrap();
        let at = flat.d2(DVec2::new(0.25, 0.5));
        assert_eq!(at.p, DVec3::new(5.0, 5.0, 1.0));
        assert_eq!(at.su, DVec3::new(20.0, 0.0, -4.0));
        assert_eq!(at.sv, DVec3::new(0.0, 10.0, 1.0));
        assert_eq!(at.suv, corners[0] - corners[1] - corners[2] + corners[3]);
        assert_eq!((at.suu, at.svv), (DVec3::ZERO, DVec3::ZERO));
        // The first index runs in u: (1, 0) is the third control point.
        assert_eq!(flat.eval(DVec2::new(1.0, 0.0)), corners[2]);
        assert_eq!(flat.eval(DVec2::new(0.0, 1.0)), corners[1]);
    }

    #[test]
    fn surface_inversion_round_trips_from_grid_and_hint() {
        let s = patch();
        let (lo, hi) = s.domain();
        assert_eq!((lo, hi), (DVec2::ZERO, DVec2::ONE));
        assert_eq!((s.knots().0.count(), s.knots().1.count()), (5, 6));
        let mut checked = 0;
        for i in 0..=6 {
            for j in 0..=6 {
                let uv = DVec2::new(f64::from(i) / 6.0, f64::from(j) / 6.0);
                let q = s.eval(uv);
                // From the seed grid.
                let (found, dist) = s.invert(q, None);
                assert!(dist <= 1e-9, "from the grid at {uv}: {dist} mm");
                assert_close(s.eval(found), q, 1e-9, "from the grid");
                assert!(found.distance(uv) <= 1e-7, "{found} against {uv}");
                // From a hint a few millimetres away.
                let (found, dist) = s.invert(q, Some(uv + DVec2::new(0.07, -0.05)));
                assert!(dist <= 1e-9, "from a hint at {uv}: {dist} mm");
                assert_close(s.eval(found), q, 1e-9, "from a hint");
                assert!(found.distance(uv) <= 1e-7, "{found} against {uv}");
                checked += 1;
            }
        }
        assert_eq!(checked, 49);

        // A point 2 mm above the sheet: its foot point and its distance.
        for uv in [DVec2::new(0.3, 0.6), DVec2::new(0.8, 0.2)] {
            let at = s.d2(uv);
            let normal = at.su.cross(at.sv).normalize();
            let (found, dist) = s.invert(at.p + normal * 2.0, None);
            assert!((dist - 2.0).abs() <= 1e-9, "distance {dist}");
            assert!(found.distance(uv) <= 1e-6, "{found} against {uv}");
        }
        // Outside the sheet the answer stays in the parameter range.
        let (found, dist) = s.invert(s.eval(DVec2::ZERO) - DVec3::new(30.0, 30.0, 0.0), None);
        assert!(found.x >= 0.0 && found.y >= 0.0 && found.x <= 1.0 && found.y <= 1.0);
        assert!(dist > 20.0 && dist.is_finite());

        // A closed direction wraps: the hint sits on the other side of the
        // seam of a cylinder wall.
        let w = wall(15.0, 10.0);
        let q = w.eval(DVec2::new(0.015, 0.4));
        let (found, dist) = w.invert(q, Some(DVec2::new(0.98, 0.5)));
        assert!(dist <= 1e-9, "across the seam: {dist} mm");
        assert!(found.distance(DVec2::new(0.015, 0.4)) <= 1e-9, "{found}");
        // A pole is found too (∂u is zero there).
        let c = cone(15.0, 20.0);
        let (found, dist) = c.invert(DVec3::new(0.0, 0.0, 20.0), None);
        assert!(dist <= 1e-9, "at the apex: {dist} mm");
        assert_eq!(found.y, 1.0);
        let (_, dist) = c.invert(DVec3::new(0.0, 0.0, 20.0), Some(DVec2::new(0.3, 0.9)));
        assert!(dist <= 1e-9, "at the apex from a hint: {dist} mm");
    }

    #[test]
    fn curve_inversion_leaves_a_parameter_where_the_derivative_is_zero() {
        // Two equal control points at the start: C'(0) = 0. A point of
        // the curve just after the start has u = 0 as its nearest seed,
        // and Newton's method has no step to take there.
        let k = || Knots::from_multiplicities(3, 4, &[4, 4], &[0.0, 1.0]).unwrap();
        let x = |x: f64| DVec3::new(x, 0.0, 0.0);
        let c = NurbsCurve::new(k(), vec![x(0.0), x(0.0), x(10.0), x(20.0)], None).unwrap();
        assert_eq!(c.d2(0.0).1, DVec3::ZERO);
        assert!((c.eval(0.05).x - 0.07375).abs() <= 1e-15);
        let mut checked = 0;
        for u in [0.05, 0.11, 0.004, 0.0002] {
            let q = c.eval(u);
            // From the seed row, from the start itself and from a hair
            // beside it (where the derivative is almost zero).
            for hint in [None, Some(0.0), Some(1e-9)] {
                let (found, dist) = c.invert(q, hint);
                assert!(dist <= 1e-9, "u = {u}, hint {hint:?}: {dist} mm away");
                assert!((found - u).abs() <= 1e-6, "u = {u}, hint {hint:?}: {found}");
                checked += 1;
            }
        }
        assert_eq!(checked, 12);
        // The start itself is still found, and a point before the start
        // still reports the start and its distance.
        assert_eq!(c.invert(x(0.0), None), (0.0, 0.0));
        let (found, dist) = c.invert(x(-3.0), None);
        assert_eq!(found, 0.0);
        assert!((dist - 3.0).abs() <= 1e-12);

        // The same at the far end.
        let c = NurbsCurve::new(k(), vec![x(0.0), x(10.0), x(20.0), x(20.0)], None).unwrap();
        assert_eq!(c.d2(1.0).1, DVec3::ZERO);
        for u in [0.95, 0.996] {
            for hint in [None, Some(1.0)] {
                let (found, dist) = c.invert(c.eval(u), hint);
                assert!(dist <= 1e-9, "u = {u}, hint {hint:?}: {dist} mm away");
                assert!((found - u).abs() <= 1e-6, "u = {u}, hint {hint:?}: {found}");
            }
        }

        // And inside the range: three equal control points make a sharp
        // corner at u = 1 where the curve stops and turns.
        let k = Knots::from_multiplicities(2, 5, &[3, 2, 3], &[0.0, 1.0, 2.0]).unwrap();
        let corner = DVec3::new(10.0, 0.0, 0.0);
        let p = vec![
            DVec3::ZERO,
            corner,
            corner,
            corner,
            DVec3::new(10.0, 10.0, 0.0),
        ];
        let c = NurbsCurve::new(k, p, None).unwrap();
        assert_eq!(c.eval(1.0), corner);
        assert_eq!(c.d2(1.0).1, DVec3::ZERO);
        // Just after the corner and just before it: u = 1 is the nearest
        // seed of both.
        for u in [1.1, 0.9, 1.004, 0.996] {
            let q = c.eval(u);
            assert!(q.distance(corner) > 1e-5);
            for hint in [None, Some(1.0)] {
                let (found, dist) = c.invert(q, hint);
                assert!(dist <= 1e-9, "u = {u}, hint {hint:?}: {dist} mm away");
                assert!((found - u).abs() <= 1e-6, "u = {u}, hint {hint:?}: {found}");
            }
        }
    }

    #[test]
    fn surface_inversion_leaves_a_flat_corner_and_a_pole() {
        // A bicubic patch whose four control points at the (0, 0) corner
        // are one point: both derivatives are zero there.
        let k = || Knots::bezier(3, 4).unwrap();
        let mut net = Vec::new();
        for i in 0..4 {
            for j in 0..4 {
                let (x, y) = (10.0 * f64::from(i), 10.0 * f64::from(j));
                let folded = i < 2 && j < 2;
                net.push(if folded {
                    DVec3::ZERO
                } else {
                    DVec3::new(x, y, 0.02 * x * y)
                });
            }
        }
        let s = NurbsSurface::new(k(), k(), net, None).unwrap();
        let corner = s.d2(DVec2::ZERO);
        assert_eq!((corner.su, corner.sv), (DVec3::ZERO, DVec3::ZERO));
        let mut checked = 0;
        for uv in [
            DVec2::new(0.06, 0.04),
            DVec2::new(0.02, 0.09),
            DVec2::new(0.1, 0.0),
            DVec2::new(0.003, 0.004),
        ] {
            let q = s.eval(uv);
            assert!(q.length() > 1e-5, "{uv} is off the corner");
            // From the seed grid (the corner is the nearest seed) and
            // from the corner as a hint.
            for hint in [None, Some(DVec2::ZERO)] {
                let (found, dist) = s.invert(q, hint);
                assert!(dist <= 1e-9, "{uv}, hint {hint:?}: {dist} mm away");
                assert_close(s.eval(found), q, 1e-9, "the point found");
                checked += 1;
            }
        }
        assert_eq!(checked, 8);

        // A shallow cone: at its apex every u is the same point, and a
        // point next to the apex on the far side lies down another
        // meridian than the one the search stands on.
        let c = cone(15.0, 2.0);
        let apex = DVec3::new(0.0, 0.0, 2.0);
        assert_eq!(c.poles()[3], Some(apex));
        for u in [0.5, 0.31, 0.77] {
            for v in [0.97, 0.9995] {
                let q = c.eval(DVec2::new(u, v));
                assert!(q.distance(apex) > 1e-3);
                let hints = [
                    None,
                    Some(DVec2::new(0.0, 1.0)),
                    Some(DVec2::new(0.0, 0.999)),
                ];
                for hint in hints {
                    let (found, dist) = c.invert(q, hint);
                    assert!(dist <= 1e-9, "({u}, {v}), hint {hint:?}: {dist} mm away");
                    assert!(
                        found.distance(DVec2::new(u, v)) <= 1e-6,
                        "({u}, {v}), hint {hint:?}: {found}"
                    );
                }
            }
        }
        // The same with u and v exchanged: the pole is then a side of
        // constant u.
        let t = c.transposed();
        assert_eq!(t.poles()[1], Some(apex));
        for uv in [DVec2::new(0.5, 0.97), DVec2::new(0.31, 0.9995)] {
            let q = c.eval(uv);
            for hint in [None, Some(DVec2::new(1.0, 0.0))] {
                let (found, dist) = t.invert(q, hint);
                assert!(dist <= 1e-9, "transposed {uv}, hint {hint:?}: {dist} mm");
                assert!(found.distance(uv.yx()) <= 1e-6, "transposed {uv}: {found}");
            }
        }
        // The apex itself is still found from anywhere on the pole.
        let (found, dist) = c.invert(apex, Some(DVec2::new(0.6, 1.0)));
        assert_eq!((found.y, dist), (1.0, 0.0));
        // A point above the apex has the apex as its nearest point.
        let (found, dist) = c.invert(apex + DVec3::Z * 4.0, None);
        assert_eq!(found.y, 1.0);
        assert!((dist - 4.0).abs() <= 1e-12);
    }

    #[test]
    fn closed_direction_and_pole_are_detected_from_data_not_flags() {
        // No constructor here takes a closed or form flag at all: the
        // answers below can only come from the control points, weights
        // and knots. (The reader test writes wrong flags into a file.)
        let w = wall(15.0, 10.0);
        assert_eq!(w.closed(), (true, false));
        assert_eq!(w.poles(), [None; 4]);

        let c = cone(15.0, 20.0);
        assert_eq!(c.closed(), (true, false));
        assert_eq!(
            c.poles(),
            [None, None, None, Some(DVec3::new(0.0, 0.0, 20.0))]
        );

        let p = patch();
        assert_eq!(p.closed(), (false, false));
        assert_eq!(p.poles(), [None; 4]);

        // Closed on uniform (unclamped) knots: the control rows wrap
        // around, so the first and the last row are different points and
        // only evaluation shows the closure.
        let square = [
            DVec3::new(10.0, 10.0, 0.0),
            DVec3::new(-10.0, 10.0, 0.0),
            DVec3::new(-10.0, -10.0, 0.0),
            DVec3::new(10.0, -10.0, 0.0),
        ];
        let mut net = Vec::new();
        for i in 0..6 {
            let q = square[i % 4];
            net.extend([q, q + DVec3::Z * 10.0]);
        }
        assert_ne!(net[0], net[10], "first and last control rows differ");
        let ku = Knots::uniform(2, 6).unwrap();
        assert_eq!(ku.domain(), (0.0, 4.0));
        let kv = Knots::quasi_uniform(1, 2).unwrap();
        let tube = NurbsSurface::new(ku.clone(), kv.clone(), net.clone(), None).unwrap();
        assert_eq!(tube.closed(), (true, false));
        assert_eq!(tube.poles(), [None; 4]);
        assert_eq!(
            tube.eval(DVec2::new(0.0, 0.3)),
            tube.eval(DVec2::new(4.0, 0.3))
        );
        // Its period is the length of its range: a hint past the end
        // wraps to the start.
        let q = tube.eval(DVec2::new(0.1, 0.5));
        let (found, dist) = tube.invert(q, Some(DVec2::new(4.05, 0.5)));
        assert!(dist <= 1e-9 && found.distance(DVec2::new(0.1, 0.5)) <= 1e-9);
        // The same rows with the last one moved: equal first and last
        // rows would not have mattered, and now the tube is open.
        let mut gap = net;
        gap[10] += DVec3::X;
        gap[11] += DVec3::X;
        let open = NurbsSurface::new(ku, kv, gap, None).unwrap();
        assert_eq!(open.closed(), (false, false));

        // Boundaries that meet only at the knots and span midpoints are
        // not closed: the comparison covers the whole boundary curve.
        let ku = Knots::quasi_uniform(1, 2).unwrap();
        let kv = Knots::quasi_uniform(3, 4).unwrap();
        let net = vec![
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 10.0, 4.0),
            DVec3::new(0.0, 20.0, -4.0),
            DVec3::new(0.0, 30.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 10.0, 0.0),
            DVec3::new(0.0, 20.0, 0.0),
            DVec3::new(0.0, 30.0, 0.0),
        ];
        let leaf = NurbsSurface::new(ku, kv, net, None).unwrap();
        let at = |u: f64, v: f64| leaf.eval(DVec2::new(u, v));
        for v in [0.0, 0.5, 1.0] {
            assert_close(
                at(0.0, v),
                at(1.0, v),
                1e-12,
                "meets at knots and the midpoint",
            );
        }
        assert!(at(0.0, 0.25).distance(at(1.0, 0.25)) > 0.5);
        assert_eq!(leaf.closed(), (false, false));
        // Each of its v boundaries is one point shared by both rows: a
        // pole, found the same way.
        assert_eq!(leaf.poles()[2], Some(DVec3::ZERO));
        assert_eq!(leaf.poles()[3], Some(DVec3::new(0.0, 30.0, 0.0)));
        assert_eq!(leaf.poles()[..2], [None, None]);

        // The fast path — equal first and last control rows on clamped
        // knots — answers for the wall and the cone; the tube above is
        // closed without it, and the open surfaces do not take it.
        assert_eq!(w.end_rows_match(), (true, false));
        assert_eq!(c.end_rows_match(), (true, false));
        assert_eq!(tube.end_rows_match(), (false, false));
        assert_eq!(p.end_rows_match(), (false, false));
        assert_eq!(leaf.end_rows_match(), (false, false));
        // Equal rows are not enough when their weights differ: the two
        // boundary curves then run along the same line at different
        // rates, and the surface does not close.
        let (ring, weights) = circle_net(15.0, 0.0);
        let mut net = Vec::new();
        let mut net_weights = Vec::new();
        for (i, (q, wi)) in ring.iter().zip(&weights).enumerate() {
            net.extend([*q, *q + DVec3::Z * 10.0]);
            net_weights.extend([*wi, if i == 8 { 3.0 } else { *wi }]);
        }
        assert_eq!(net[..2], net[16..]);
        let kv = || Knots::quasi_uniform(1, 2).unwrap();
        let uneven = NurbsSurface::new(circle_knots(), kv(), net, Some(net_weights)).unwrap();
        assert_eq!(uneven.end_rows_match(), (false, false));
        assert_eq!(uneven.closed(), (false, false));
        let at = |u: f64| uneven.eval(DVec2::new(u, 0.5));
        assert!(at(0.0).distance(at(1.0)) > 1.0);
        // Nor on unclamped knots, where the surface does not reach its
        // first and last rows at all.
        let rows = [square[0], square[1], square[2], square[0]];
        let net: Vec<DVec3> = rows
            .iter()
            .flat_map(|q| [*q, *q + DVec3::Z * 10.0])
            .collect();
        assert_eq!(net[..2], net[6..]);
        let loose = NurbsSurface::new(Knots::uniform(2, 4).unwrap(), kv(), net, None).unwrap();
        assert_eq!(loose.end_rows_match(), (false, false));
        assert_eq!(loose.closed(), (false, false));
    }

    #[test]
    fn default_knots_follow_fact_5_sum_rule() {
        for d in 1..=5_usize {
            for extra in [0_usize, 1, 2, 5, 9] {
                let n = d + 1 + extra;
                // Uniform: every multiplicity 1, spacing 1.0 from -d.
                let k = Knots::uniform(d, n).unwrap();
                let t = k.expanded();
                assert_eq!(t.len(), n + d + 1, "uniform d={d} n={n}");
                assert_eq!(t[0], -(d as f64));
                assert!(t.windows(2).all(|w| w[1] - w[0] == 1.0));
                assert_eq!(k.domain(), (0.0, (n - d) as f64));

                // Quasi-uniform: d + 1 at the ends, 1 between, spacing
                // 1.0 from 0.0.
                let k = Knots::quasi_uniform(d, n).unwrap();
                let r = runs(k.expanded());
                assert_eq!(r.iter().map(|x| x.1).sum::<usize>(), n + d + 1);
                assert_eq!(r.len(), n - d + 1, "quasi-uniform d={d} n={n}");
                for (i, &(value, mult)) in r.iter().enumerate() {
                    assert_eq!(value, i as f64);
                    let ends = i == 0 || i + 1 == r.len();
                    assert_eq!(mult, if ends { d + 1 } else { 1 });
                }

                // Bézier: d + 1 at the ends, d between, spacing 1.0 from
                // 0.0 — only when the control points make whole pieces.
                let pieces = extra + 1;
                let n = pieces * d + 1;
                let k = Knots::bezier(d, n).unwrap();
                let r = runs(k.expanded());
                assert_eq!(r.iter().map(|x| x.1).sum::<usize>(), n + d + 1);
                assert_eq!(r.len(), pieces + 1, "bezier d={d} n={n}");
                for (i, &(value, mult)) in r.iter().enumerate() {
                    assert_eq!(value, i as f64);
                    let ends = i == 0 || i + 1 == r.len();
                    assert_eq!(mult, if ends { d + 1 } else { d });
                }
                if d > 1 {
                    let err = Knots::bezier(d, n + 1).unwrap_err();
                    assert_eq!(err, "its Bezier knots do not fit its control points");
                }
            }
        }
        // Where the knots coincide the kinds are the same vector.
        assert_eq!(Knots::bezier(3, 4), Knots::quasi_uniform(3, 4));
        assert_eq!(
            Knots::quasi_uniform(3, 4),
            Knots::from_multiplicities(3, 4, &[4, 4], &[0.0, 1.0])
        );
        assert_ne!(Knots::bezier(3, 7), Knots::quasi_uniform(3, 7));
        // The size rules hold for the defaults too.
        for make in [Knots::uniform, Knots::quasi_uniform, Knots::bezier] {
            assert!(make(0, 4).unwrap_err().contains("degree 0"));
            assert!(make(3, 3).unwrap_err().contains("too few"));
        }
    }

    #[test]
    fn transposed_surface_flips_the_normal() {
        for s in [patch(), cone(15.0, 20.0)] {
            let t = s.transposed();
            let (lo, hi) = s.domain();
            assert_eq!(t.domain(), (lo.yx(), hi.yx()));
            for i in 1..5 {
                for j in 1..5 {
                    let uv = lo + (hi - lo) * DVec2::new(f64::from(i) / 5.3, f64::from(j) / 5.7);
                    let (a, b) = (s.d2(uv), t.d2(uv.yx()));
                    assert_close(a.p, b.p, 1e-12, "the same point");
                    assert_close(a.su, b.sv, 1e-9, "Su becomes Sv");
                    assert_close(a.sv, b.su, 1e-9, "Sv becomes Su");
                    assert_close(a.suu, b.svv, 1e-8, "Suu becomes Svv");
                    assert_close(a.suv, b.suv, 1e-8, "Suv stays");
                    let (n, m) = (a.su.cross(a.sv), b.su.cross(b.sv));
                    assert!(n.length() > 1e-6, "a real normal at {uv}");
                    assert_close(m.normalize(), -n.normalize(), 1e-12, "normal");
                }
            }
            // Closure and poles change places with the directions.
            assert_eq!(t.closed(), (s.closed().1, s.closed().0));
            let (p, q) = (s.poles(), t.poles());
            assert_eq!(q, [p[2], p[3], p[0], p[1]]);
            // Twice transposed is the surface again.
            let back = t.transposed();
            assert_eq!(
                back.eval(lo + (hi - lo) * 0.3),
                s.eval(lo + (hi - lo) * 0.3)
            );
        }
        let c = cone(15.0, 20.0).transposed();
        assert_eq!(c.closed(), (false, true));
        assert_eq!(c.poles()[1], Some(DVec3::new(0.0, 0.0, 20.0)));
    }

    #[test]
    fn degree_and_weight_limits_are_reported() {
        // Degree 15 is read; 16 and 0 are named.
        let k = Knots::bezier(MAX_DEGREE, MAX_DEGREE + 1).unwrap();
        let p: Vec<DVec3> = (0..=MAX_DEGREE)
            .map(|i| DVec3::new(i as f64, (i * i) as f64, 0.0))
            .collect();
        let c = NurbsCurve::new(k.clone(), p.clone(), None).unwrap();
        let b = k.basis_d2(k.span(0.3), 0.3);
        assert!((b[0].iter().sum::<f64>() - 1.0).abs() <= 1e-12);
        // Bézier control points on a line give that line.
        assert!((c.eval(0.3).x - 0.3 * MAX_DEGREE as f64).abs() <= 1e-12);
        let over = Knots::from_multiplicities(16, 17, &[17, 17], &[0.0, 1.0]).unwrap_err();
        assert_eq!(over, "its degree 16 is outside 1 to 15");
        let zero = Knots::from_multiplicities(0, 2, &[1, 1], &[0.0, 1.0]).unwrap_err();
        assert_eq!(zero, "its degree 0 is outside 1 to 15");

        // Weights: greater than zero, finite, one per control point.
        let k = || Knots::quasi_uniform(2, 3).unwrap();
        let p = || vec![DVec3::ZERO, DVec3::X, DVec3::Y];
        let curve = |w: Vec<f64>| NurbsCurve::new(k(), p(), Some(w)).unwrap_err();
        for w in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let err = curve(vec![1.0, w, 1.0]);
            assert_eq!(
                err, "one of its weights is not a finite number greater than zero",
                "{w}"
            );
        }
        assert_eq!(
            curve(vec![1.0, 1.0]),
            "it has 2 weights for 3 control points"
        );
        assert!(NurbsCurve::new(k(), p(), Some(vec![1.0, 1e-9, 1.0])).is_ok());

        // Control points: the number the knots need, all finite.
        let few = NurbsCurve::new(k(), vec![DVec3::ZERO, DVec3::X], None).unwrap_err();
        assert_eq!(few, "it has 2 control points where its knots need 3");
        let nan = NurbsCurve::new(k(), vec![DVec3::ZERO, DVec3::NAN, DVec3::Y], None).unwrap_err();
        assert!(nan.contains("not a finite position"), "{nan}");

        // The same for a surface, which also names its grid.
        let line = || Knots::quasi_uniform(1, 2).unwrap();
        let grid: Vec<DVec3> = (0..6).map(|i| DVec3::new(i as f64, 0.0, 0.0)).collect();
        let short = NurbsSurface::new(k(), line(), grid[..5].to_vec(), None).unwrap_err();
        assert_eq!(
            short,
            "it has 5 control points where its knots need a grid of 3 by 2"
        );
        let weights = Some(vec![1.0, 1.0, 0.0, 1.0, 1.0, 1.0]);
        let bad = NurbsSurface::new(k(), line(), grid.clone(), weights).unwrap_err();
        assert_eq!(
            bad,
            "one of its weights is not a finite number greater than zero"
        );
        let few = NurbsSurface::new(k(), line(), grid.clone(), Some(vec![1.0; 5])).unwrap_err();
        assert_eq!(few, "it has 5 weights for 6 control points");
        assert!(NurbsSurface::new(k(), line(), grid, Some(vec![2.0; 6])).is_ok());
    }
}
