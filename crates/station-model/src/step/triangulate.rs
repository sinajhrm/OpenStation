//! Polygon-with-holes triangulation by ear clipping.
//!
//! Holes are first joined to the outer ring by bridge edges (D. Eberly,
//! "Triangulation by Ear Clipping": the hole's rightmost vertex is joined
//! to a mutually visible outer vertex found by a ray cast to +x), then the
//! single ring is clipped ear by ear. O(n·r) for n vertices and r reflex
//! vertices — fine for CAD faces of a few thousand boundary points.
//!
//! Points are referred to by index into one shared point list, so a
//! caller can map every output triangle back to its own vertices. The
//! output is counter-clockwise. Degenerate input never panics: when no
//! ear can be found (self-touching rings, collinear runs), the most convex
//! vertex is clipped anyway and [`Triangulation::forced`] counts it.

use glam::DVec2;

/// The result of [`triangulate`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Triangulation {
    /// Counter-clockwise triangles as point indices.
    pub triangles: Vec<[usize; 3]>,
    /// Ears clipped without passing the ear test (0 for clean input).
    pub forced: usize,
    /// Holes that could not be joined to the outer ring (lying outside
    /// it); they are left out.
    pub dropped_holes: usize,
}

// ASSUMPTION (STEP splines): OpenStation's number, not a value from a
// standard.
/// The sine of the turn below which a ring vertex counts as straight
/// through: rounding, not a corner.
const STRAIGHT: f64 = 1e-9;

fn cross(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    (b - a).perp_dot(c - a)
}

/// Twice the signed area (positive = counter-clockwise).
fn ring_area(points: &[DVec2], ring: &[usize]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let a = points.get(ring[i]).copied().unwrap_or_default();
            let b = points.get(ring[(i + 1) % n]).copied().unwrap_or_default();
            a.perp_dot(b)
        })
        .sum()
}

/// Drop consecutive vertices at the same position (and a closing repeat).
fn dedup(points: &[DVec2], ring: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(ring.len());
    for &i in ring {
        if points.get(i).is_none() {
            continue;
        }
        if out.last().is_some_and(|&j| points[j] == points[i]) {
            continue;
        }
        out.push(i);
    }
    while out.len() > 1 && out.first().map(|&i| points[i]) == out.last().map(|&j| points[j]) {
        out.pop();
    }
    out
}

fn point_in_triangle(p: DVec2, a: DVec2, b: DVec2, c: DVec2) -> bool {
    cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
}

/// Join `hole` (clockwise) into `ring` (counter-clockwise). `false` when
/// no outer edge lies to the right of the hole.
fn bridge(points: &[DVec2], ring: &mut Vec<usize>, hole: &[usize]) -> bool {
    let Some((m_pos, &m)) = hole
        .iter()
        .enumerate()
        .max_by(|&(_, &a), &(_, &b)| points[a].x.total_cmp(&points[b].x))
    else {
        return false;
    };
    let mp = points[m];
    // Closest crossing of the ray mp + t·(1, 0), t ≥ 0, with a ring edge.
    let n = ring.len();
    let mut best: Option<(f64, usize)> = None; // (x of the crossing, edge start)
    for i in 0..n {
        let (a, b) = (points[ring[i]], points[ring[(i + 1) % n]]);
        if (a.y > mp.y) == (b.y > mp.y) && a.y != mp.y && b.y != mp.y {
            continue;
        }
        let x = if a.y == b.y {
            if a.y != mp.y {
                continue;
            }
            a.x.min(b.x)
        } else {
            a.x + (mp.y - a.y) * (b.x - a.x) / (b.y - a.y)
        };
        if x >= mp.x && best.is_none_or(|(bx, _)| x < bx) {
            best = Some((x, i));
        }
    }
    let Some((ix, edge)) = best else {
        return false;
    };
    let i_pt = DVec2::new(ix, mp.y);
    let (ea, eb) = (edge, (edge + 1) % n);
    // The edge end farther along +x is the first candidate.
    let mut target = if points[ring[ea]].x >= points[ring[eb]].x {
        ea
    } else {
        eb
    };
    let p_pt = points[ring[target]];
    if p_pt != i_pt {
        // A reflex ring vertex inside triangle (M, I, P) would block the
        // bridge; the one closest in angle to the ray is visible instead.
        let (t0, t1, t2) = if cross(mp, i_pt, p_pt) >= 0.0 {
            (mp, i_pt, p_pt)
        } else {
            (mp, p_pt, i_pt)
        };
        let mut best_r: Option<(f64, f64, usize)> = None; // (angle key, dist, pos)
        for k in 0..n {
            let r = points[ring[k]];
            if k == target || r == mp {
                continue;
            }
            let prev = points[ring[(k + n - 1) % n]];
            let next = points[ring[(k + 1) % n]];
            if cross(prev, r, next) > 0.0 || !point_in_triangle(r, t0, t1, t2) {
                continue;
            }
            let d = r - mp;
            let len = d.length();
            if len == 0.0 {
                continue;
            }
            // Smaller |angle| to +x ⇔ larger cos.
            let key = -(d.x / len);
            if best_r.is_none_or(|(bk, bd, _)| key < bk || (key == bk && len < bd)) {
                best_r = Some((key, len, k));
            }
        }
        if let Some((_, _, k)) = best_r {
            target = k;
        }
    }
    let mut spliced = Vec::with_capacity(ring.len() + hole.len() + 2);
    spliced.extend_from_slice(&ring[..=target]);
    spliced.extend(hole[m_pos..].iter().chain(&hole[..m_pos]).copied());
    spliced.push(m);
    spliced.push(ring[target]);
    spliced.extend_from_slice(&ring[target + 1..]);
    *ring = spliced;
    true
}

/// Clip ears off one simple counter-clockwise ring.
fn clip(points: &[DVec2], ring: &[usize], out: &mut Triangulation) {
    let n = ring.len();
    if n < 3 {
        return;
    }
    let pos = |k: usize| points[ring[k]];
    let mut prev: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut next: Vec<usize> = (0..n).map(|i| (i + 1) % n).collect();
    let mut alive = n;
    let mut cur = 0;
    let mut misses = 0;
    while alive > 3 {
        let (a, b, c) = (prev[cur], cur, next[cur]);
        let (pa, pb, pc) = (pos(a), pos(b), pos(c));
        let turn = cross(pa, pb, pc);
        // A spike (the ring doubling back on itself, as a bridge can) adds
        // no area: drop it. A straight-through collinear vertex is kept —
        // it is a real boundary sample a neighbouring face shares.
        let spike = pa == pb || pb == pc || (turn == 0.0 && (pb - pa).dot(pc - pb) < 0.0);
        // A corner is one that turns by more than rounding. A sample that
        // is straight through but for rounding — on a line of constant
        // parameter of a spline surface, where a search placed it — is no
        // ear: cut off, it would leave a sliver and a chord past it.
        let mut ear = turn > STRAIGHT * (pb - pa).length() * (pc - pb).length();
        if ear {
            let mut k = next[c];
            while k != a {
                let pk = pos(k);
                if pk != pa
                    && pk != pb
                    && pk != pc
                    && cross(pos(prev[k]), pk, pos(next[k])) <= 0.0
                    && point_in_triangle(pk, pa, pb, pc)
                {
                    ear = false;
                    break;
                }
                k = next[k];
            }
        }
        let (a, c) = if ear || spike {
            if ear && !spike {
                out.triangles.push([ring[a], ring[b], ring[c]]);
            }
            (a, c)
        } else if misses > alive {
            // No ear in a whole lap: clip the most convex vertex.
            let mut best = cur;
            let mut best_c = f64::NEG_INFINITY;
            let mut k = cur;
            for _ in 0..alive {
                let cv = cross(pos(prev[k]), pos(k), pos(next[k]));
                if cv > best_c {
                    best_c = cv;
                    best = k;
                }
                k = next[k];
            }
            let (a, b, c) = (prev[best], best, next[best]);
            if best_c > 0.0 {
                out.triangles.push([ring[a], ring[b], ring[c]]);
            }
            if best_c != 0.0 {
                out.forced += 1;
            }
            (a, c)
        } else {
            cur = c;
            misses += 1;
            continue;
        };
        next[a] = c;
        prev[c] = a;
        alive -= 1;
        cur = c;
        misses = 0;
    }
    let (a, b, c) = (prev[cur], cur, next[cur]);
    if cross(pos(a), pos(b), pos(c)) > 0.0 {
        out.triangles.push([ring[a], ring[b], ring[c]]);
    }
}

/// Triangulate the region inside `outer` and outside every hole. Ring
/// orientation does not matter; indices refer to `points` (out-of-range
/// indices are ignored).
#[must_use]
pub fn triangulate(points: &[DVec2], outer: &[usize], holes: &[Vec<usize>]) -> Triangulation {
    let mut out = Triangulation::default();
    let mut ring = dedup(points, outer);
    if ring.len() < 3 {
        return out;
    }
    if ring_area(points, &ring) < 0.0 {
        ring.reverse();
    }
    let mut hs: Vec<Vec<usize>> = holes
        .iter()
        .map(|h| dedup(points, h))
        .filter(|h| h.len() >= 3)
        .map(|mut h| {
            if ring_area(points, &h) > 0.0 {
                h.reverse();
            }
            h
        })
        .collect();
    // Rightmost hole first, so a ray to +x never meets an unjoined hole.
    let max_x = |h: &Vec<usize>| {
        h.iter()
            .map(|&i| points[i].x)
            .fold(f64::NEG_INFINITY, f64::max)
    };
    hs.sort_by(|a, b| max_x(b).total_cmp(&max_x(a)));
    for h in &hs {
        if !bridge(points, &mut ring, h) {
            out.dropped_holes += 1;
        }
    }
    clip(points, &ring, &mut out);
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn area(points: &[DVec2], t: &Triangulation) -> f64 {
        t.triangles
            .iter()
            .map(|&[a, b, c]| cross(points[a], points[b], points[c]) * 0.5)
            .sum()
    }

    fn circle(points: &mut Vec<DVec2>, c: DVec2, r: f64, n: usize) -> Vec<usize> {
        (0..n)
            .map(|k| {
                let a = std::f64::consts::TAU * k as f64 / n as f64;
                points.push(c + r * DVec2::new(a.cos(), a.sin()));
                points.len() - 1
            })
            .collect()
    }

    #[test]
    fn square_in_either_orientation() {
        let pts = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(2.0, 0.0),
            DVec2::new(2.0, 1.0),
            DVec2::new(0.0, 1.0),
        ];
        for ring in [vec![0, 1, 2, 3], vec![3, 2, 1, 0]] {
            let t = triangulate(&pts, &ring, &[]);
            assert_eq!(t.triangles.len(), 2);
            assert_eq!(t.forced, 0);
            assert!((area(&pts, &t) - 2.0).abs() < 1e-12);
            for &[a, b, c] in &t.triangles {
                assert!(cross(pts[a], pts[b], pts[c]) > 0.0);
            }
        }
    }

    #[test]
    fn concave_polygon_area_is_exact() {
        // An L shape: 3×3 minus a 2×2 corner = 5.
        let pts: Vec<DVec2> = [(0., 0.), (3., 0.), (3., 1.), (1., 1.), (1., 3.), (0., 3.)]
            .iter()
            .map(|&(x, y)| DVec2::new(x, y))
            .collect();
        let t = triangulate(&pts, &[0, 1, 2, 3, 4, 5], &[]);
        assert_eq!(t.triangles.len(), 4);
        assert_eq!(t.forced, 0);
        assert!((area(&pts, &t) - 5.0).abs() < 1e-12);
    }

    #[test]
    fn plate_with_four_round_holes() {
        let mut pts = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(300.0, 0.0),
            DVec2::new(300.0, 200.0),
            DVec2::new(0.0, 200.0),
        ];
        let outer = vec![0, 1, 2, 3];
        let centres = [(60.0, 50.0), (240.0, 50.0), (240.0, 150.0), (60.0, 150.0)];
        let holes: Vec<Vec<usize>> = centres
            .iter()
            .map(|&(x, y)| circle(&mut pts, DVec2::new(x, y), 15.0, 36))
            .collect();
        let t = triangulate(&pts, &outer, &holes);
        assert_eq!(t.forced, 0);
        assert_eq!(t.dropped_holes, 0);
        // n vertices with h holes: n + 2h − 2 triangles.
        assert_eq!(t.triangles.len(), pts.len() + 2 * 4 - 2);
        let hole_area = 4.0 * 36.0 / 2.0 * 15.0 * 15.0 * (std::f64::consts::TAU / 36.0).sin();
        assert!((area(&pts, &t) - (60000.0 - hole_area)).abs() < 1e-6);
        // Every hole vertex is used: the holes are really cut out.
        for h in &holes {
            for i in h {
                assert!(t.triangles.iter().any(|tri| tri.contains(i)));
            }
        }
    }

    #[test]
    fn holes_aligned_on_the_ray_and_many_holes() {
        // Holes in one row: each ray to +x passes the next hole's vertex.
        let mut pts = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(1000.0, 0.0),
            DVec2::new(1000.0, 100.0),
            DVec2::new(0.0, 100.0),
        ];
        let holes: Vec<Vec<usize>> = (0..20)
            .map(|k| circle(&mut pts, DVec2::new(25.0 + 50.0 * k as f64, 50.0), 10.0, 24))
            .collect();
        let t = triangulate(&pts, &[0, 1, 2, 3], &holes);
        assert_eq!(t.forced, 0);
        let hole_area = 20.0 * 12.0 * 100.0 * (std::f64::consts::TAU / 24.0).sin();
        assert!((area(&pts, &t) - (100000.0 - hole_area)).abs() < 1e-6);
    }

    #[test]
    fn samples_straight_but_for_rounding_are_not_cut_off_as_slivers() {
        // A 1 × 1 square with 40 samples along its lower and upper sides.
        // On the lower side every other sample sits a rounding error
        // above the line, as a search for its parameters leaves it — so
        // each is a "corner" that turns the right way by nothing at all.
        let n = 40_u32;
        let x = |k: u32| f64::from(k) / f64::from(n);
        let wobble = |k: u32| if k % 2 == 1 { 4.0e-17 } else { 0.0 };
        let mut pts: Vec<DVec2> = (0..=n).map(|k| DVec2::new(x(k), wobble(k))).collect();
        pts.extend((0..=n).rev().map(|k| DVec2::new(x(k), 1.0)));
        let ring: Vec<usize> = (0..pts.len()).collect();
        for ring in [ring.clone(), ring.iter().rev().copied().collect()] {
            let t = triangulate(&pts, &ring, &[]);
            assert_eq!(t.forced, 0);
            assert_eq!(t.triangles.len(), pts.len() - 2);
            assert!((area(&pts, &t) - 1.0).abs() < 1e-12);
            // No triangle has all three corners on one side: each spans
            // the square, so none is a sliver along a side.
            for tri in &t.triangles {
                let low = tri.iter().filter(|&&i| pts[i].y < 0.5).count();
                assert!(low == 1 || low == 2, "a sliver along a side: {tri:?}");
            }
        }
    }

    #[test]
    fn degenerate_input_never_panics() {
        let pts = vec![DVec2::ZERO, DVec2::X, DVec2::new(2.0, 0.0), DVec2::ZERO];
        let t = triangulate(&pts, &[0, 1, 2, 3], &[]);
        assert!(t.triangles.is_empty());
        assert!(triangulate(&pts, &[0, 1], &[]).triangles.is_empty());
        assert!(triangulate(&pts, &[0, 1, 99], &[]).triangles.is_empty());
        // A hole outside the outer ring is dropped, not bridged.
        let mut p = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(1.0, 0.0),
            DVec2::new(1.0, 1.0),
            DVec2::new(0.0, 1.0),
        ];
        let far = circle(&mut p, DVec2::new(5.0, 0.5), 0.1, 8);
        let t = triangulate(&p, &[0, 1, 2, 3], &[far]);
        assert_eq!(t.dropped_holes, 1);
        assert!((area(&p, &t) - 1.0).abs() < 1e-12);
    }
}
