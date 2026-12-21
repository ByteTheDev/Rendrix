//! Pixel regions: the exact set of pixel centres a Canvas 2D shape covers, as spans per row.
//!
//! Both raster backends paint from the same region, so a path covers the same pixels whether the
//! CPU loop or the GPU fragment stage fills it. Coverage is a hard pixel-centre test.

use crate::canvas::{LineCap, LineJoin};

/// Device-space polygons; the flag marks explicitly closed subpaths (stroking needs it).
pub(crate) type Polys = Vec<(Vec<[f32; 2]>, bool)>;

/// Miter limit, matching the Canvas2D default.
const MITER_LIMIT: f32 = 10.0;

/// Bounds plus, for anything that is not a plain rectangle, sorted disjoint spans per row.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Region {
    /// `[x0, y0, x1, y1)` in pixels.
    pub bounds: [i32; 4],
    /// Span start index per row plus one end marker. Empty for a solid rectangle.
    pub rows: Vec<u32>,
    pub spans: Vec<[i32; 2]>,
}

/// First pixel whose centre is at or right of `x`.
pub(crate) fn first(x: f32) -> i32 {
    (x - 0.5).ceil() as i32
}

/// One past the last pixel whose centre is at or left of `x` (closed interval end).
pub(crate) fn after(x: f32) -> i32 {
    ((x - 0.5).floor() as i32).saturating_add(1)
}

impl Region {
    /// Intersect each scanline with the same transformed unit disc or ring as the GPU.
    pub fn ellipse(c: [f32; 2], u: [f32; 2], v: [f32; 2], inner: f32, limit: [i32; 4]) -> Region {
        let height = u[1].hypot(v[1]);
        let det = u[0] * v[1] - u[1] * v[0];
        if height == 0.0 || det == 0.0 {
            return Region::default();
        }
        // Project the x axis onto the scanline normal and tangent in unit-disc space.
        let shift = (u[0] * u[1] + v[0] * v[1]) / height;
        let width = det.abs() / height;
        let mut iv = Vec::new();
        for y in first(c[1] - height).max(limit[1])..after(c[1] + height).min(limit[3]) {
            let t = (y as f32 + 0.5 - c[1]) / height;
            let x = c[0] + shift * t;
            let dx = width * (1.0 - t * t).max(0.0).sqrt();
            let a = first(x - dx).max(limit[0]);
            let b = after(x + dx).min(limit[2]);
            if t * t < inner {
                // Only the open interior of the hole is excluded.
                let hole = width * (inner - t * t).sqrt();
                iv.push((y, a, b.min(after(x - hole))));
                iv.push((y, a.max(first(x + hole)), b));
            } else {
                iv.push((y, a, b));
            }
        }
        Region::from_intervals(iv)
    }

    pub fn rect(b: [i32; 4]) -> Region {
        if b[0] >= b[2] || b[1] >= b[3] {
            return Region::default();
        }
        Region { bounds: b, rows: Vec::new(), spans: vec![[b[0], b[2]]] }
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    pub fn is_rect(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn row(&self, y: i32) -> &[[i32; 2]] {
        if self.spans.is_empty() || y < self.bounds[1] || y >= self.bounds[3] {
            return &[];
        }
        if self.rows.is_empty() {
            return &self.spans;
        }
        let r = (y - self.bounds[1]) as usize;
        &self.spans[self.rows[r] as usize..self.rows[r + 1] as usize]
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.row(y).iter().any(|s| x >= s[0] && x < s[1])
    }

    /// Build from unordered `(row, x0, x1)` intervals; overlapping and touching ones merge.
    fn from_intervals(mut iv: Vec<(i32, i32, i32)>) -> Region {
        iv.retain(|s| s.1 < s.2);
        let Some(&(_, _, _)) = iv.first() else { return Region::default() };
        iv.sort_unstable();
        let (y0, y1) = (iv[0].0, iv[iv.len() - 1].0 + 1);
        let mut rows: Vec<u32> = Vec::with_capacity((y1 - y0 + 1) as usize);
        let mut spans: Vec<[i32; 2]> = Vec::with_capacity(iv.len());
        let (mut x0, mut x1) = (i32::MAX, i32::MIN);
        let mut next = 0;
        for y in y0..y1 {
            let start = spans.len();
            rows.push(start as u32);
            while next < iv.len() && iv[next].0 == y {
                let (_, a, b) = iv[next];
                next += 1;
                (x0, x1) = (x0.min(a), x1.max(b));
                if spans.len() > start && a <= spans[spans.len() - 1][1] {
                    let s = spans.last_mut().unwrap();
                    s[1] = s[1].max(b);
                } else {
                    spans.push([a, b]);
                }
            }
        }
        rows.push(spans.len() as u32);
        Region { bounds: [x0, y0, x1, y1], rows, spans }
    }

    pub fn intersect(&self, o: &Region) -> Region {
        let b = [self.bounds[0].max(o.bounds[0]), self.bounds[1].max(o.bounds[1]), self.bounds[2].min(o.bounds[2]), self.bounds[3].min(o.bounds[3])];
        if self.is_empty() || o.is_empty() || b[0] >= b[2] || b[1] >= b[3] {
            return Region::default();
        }
        if self.is_rect() && o.is_rect() {
            return Region::rect(b);
        }
        let mut iv = Vec::new();
        for y in b[1]..b[3] {
            for s in self.row(y) {
                for t in o.row(y) {
                    iv.push((y, s[0].max(t[0]), s[1].min(t[1])));
                }
            }
        }
        Region::from_intervals(iv)
    }

    /// Interior of `polys` inside `limit`. Open subpaths close implicitly.
    pub fn fill(polys: &Polys, evenodd: bool, limit: [i32; 4]) -> Region {
        if let [(p, _)] = polys.as_slice() {
            if let Some([x0, y0, x1, y1]) = axis_rect(p) {
                return Region::rect([first(x0).max(limit[0]), first(y0).max(limit[1]), first(x1).min(limit[2]), first(y1).min(limit[3])]);
            }
        }
        // Edge crossings at each row's centre line, as (row, x, winding).
        let mut cross: Vec<(i32, f32, i32)> = Vec::new();
        for (pts, _) in polys {
            for i in 0..pts.len() {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                let (lo, hi) = (a[1].min(b[1]), a[1].max(b[1]));
                if !(lo < hi) || !a[0].is_finite() || !b[0].is_finite() {
                    continue;
                }
                let dir = if b[1] > a[1] { 1 } else { -1 };
                for y in first(lo).max(limit[1])..first(hi).min(limit[3]) {
                    let py = y as f32 + 0.5;
                    cross.push((y, a[0] + (py - a[1]) / (b[1] - a[1]) * (b[0] - a[0]), dir));
                }
            }
        }
        cross.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut iv = Vec::with_capacity(cross.len() / 2);
        let mut i = 0;
        while i < cross.len() {
            let y = cross[i].0;
            let (mut w, mut n) = (0, 0);
            while i < cross.len() && cross[i].0 == y {
                w += cross[i].2;
                n += 1;
                let inside = if evenodd { n % 2 == 1 } else { w != 0 };
                if inside && i + 1 < cross.len() && cross[i + 1].0 == y {
                    iv.push((y, first(cross[i].1).max(limit[0]), first(cross[i + 1].1).min(limit[2])));
                }
                i += 1;
            }
        }
        Region::from_intervals(iv)
    }

    /// Union of every segment's reach (`half` either side) plus square caps and miter corners.
    pub fn stroke(polys: &Polys, half: f32, cap: LineCap, join: LineJoin, limit: [i32; 4]) -> Region {
        let mut iv: Vec<(i32, i32, i32)> = Vec::new();
        let mut put = |y: i32, lo: f32, hi: f32| iv.push((y, first(lo).max(limit[0]), after(hi).min(limit[2])));
        let rows = |lo: f32, hi: f32| first(lo).max(limit[1])..after(hi).min(limit[3]);
        for (pts, closed) in polys {
            let n = pts.len();
            if n < 2 {
                // A lone point strokes nothing, except a round cap's dot.
                if n == 1 && cap == LineCap::Round {
                    let c = pts[0];
                    for y in rows(c[1] - half, c[1] + half) {
                        if let Some((lo, hi)) = disc_row(c, half, y as f32 + 0.5) {
                            put(y, lo, hi);
                        }
                    }
                }
                continue;
            }
            let segs = if *closed { n } else { n - 1 };
            for i in 0..segs {
                let (mut a, mut b) = (pts[i % n], pts[(i + 1) % n]);
                let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt().max(1e-9);
                let d = [(b[0] - a[0]) / len * half, (b[1] - a[1]) / len * half];
                if !closed && cap == LineCap::Square {
                    if i == 0 {
                        a = [a[0] - d[0], a[1] - d[1]];
                    }
                    if i == segs - 1 {
                        b = [b[0] + d[0], b[1] + d[1]];
                    }
                }
                let quad = [[a[0] - d[1], a[1] + d[0]], [b[0] - d[1], b[1] + d[0]], [b[0] + d[1], b[1] - d[0]], [a[0] + d[1], a[1] - d[0]]];
                for y in rows(a[1].min(b[1]) - half, a[1].max(b[1]) + half) {
                    let py = y as f32 + 0.5;
                    // The three parts form one convex shape, so their hull on a row is its span.
                    let parts = [disc_row(a, half, py), disc_row(b, half, py), convex_row(&quad, py)];
                    let hull = parts.into_iter().flatten().reduce(|p, q| (p.0.min(q.0), p.1.max(q.1)));
                    if let Some((lo, hi)) = hull {
                        put(y, lo, hi);
                    }
                }
            }
            if join != LineJoin::Miter {
                continue; // round joins and bevels lie inside the segments' own reach
            }
            let verts = if *closed { 0..n } else { 1..n - 1 };
            for i in verts {
                for t in miter(pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n], half).into_iter().flatten() {
                    let (lo, hi) = (t[0][1].min(t[1][1]).min(t[2][1]), t[0][1].max(t[1][1]).max(t[2][1]));
                    for y in rows(lo, hi) {
                        if let Some((lo, hi)) = convex_row(&t, y as f32 + 0.5) {
                            put(y, lo, hi);
                        }
                    }
                }
            }
        }
        Region::from_intervals(iv)
    }
}

/// `[x0, y0, x1, y1]` when `p` is an axis-aligned rectangle in either winding.
pub(crate) fn axis_rect(p: &[[f32; 2]]) -> Option<[f32; 4]> {
    let [a, b, c, d] = *<&[[f32; 2]; 4]>::try_from(p).ok()?;
    let ok = (a[1] == b[1] && b[0] == c[0] && c[1] == d[1] && d[0] == a[0]) || (a[0] == b[0] && b[1] == c[1] && c[0] == d[0] && d[1] == a[1]);
    ok.then(|| [a[0].min(c[0]), a[1].min(c[1]), a[0].max(c[0]), a[1].max(c[1])])
}

fn disc_row(c: [f32; 2], r: f32, y: f32) -> Option<(f32, f32)> {
    let d = y - c[1];
    let s = r * r - d * d;
    (s >= 0.0).then(|| (c[0] - s.sqrt(), c[0] + s.sqrt()))
}

/// Closed x interval of a convex polygon on the line `y`.
fn convex_row(p: &[[f32; 2]], y: f32) -> Option<(f32, f32)> {
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        if y < a[1].min(b[1]) || y > a[1].max(b[1]) {
            continue;
        }
        if a[1] == b[1] {
            lo = lo.min(a[0]).min(b[0]);
            hi = hi.max(a[0]).max(b[0]);
        } else {
            let x = a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            lo = lo.min(x);
            hi = hi.max(x);
        }
    }
    (lo <= hi).then_some((lo, hi))
}

/// The two triangles that extend a corner to its miter tip, unless the limit rejects it.
fn miter(prev: [f32; 2], v: [f32; 2], next: [f32; 2], half: f32) -> [Option<[[f32; 2]; 3]>; 2] {
    let off = |a: [f32; 2], b: [f32; 2]| {
        let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt().max(1e-9);
        [-(b[1] - a[1]) / len * half, (b[0] - a[0]) / len * half]
    };
    let (o1, o2) = (off(prev, v), off(v, next));
    // The outside of the bend is where the two offset points sit further apart.
    let apart = |s: f32| ((v[0] + s * o1[0]) - (v[0] + s * o2[0])).powi(2) + ((v[1] + s * o1[1]) - (v[1] + s * o2[1])).powi(2);
    let e1 = [v[0] - prev[0], v[1] - prev[1]];
    let e2 = [next[0] - v[0], next[1] - v[1]];
    let denom = e1[0] * e2[1] - e1[1] * e2[0];
    if denom.abs() <= 1e-9 || apart(1.0) <= 1e-9 {
        return [None, None];
    }
    // The outer side is opposite the turn.
    let s = if denom > 0.0 { -1.0 } else { 1.0 };
    let (q1, q2) = ([v[0] + s * o1[0], v[1] + s * o1[1]], [v[0] + s * o2[0], v[1] + s * o2[1]]);
    // Offset line 1 is q1 + t*e1, offset line 2 is q2 + u*e2.
    let t = ((q2[0] - q1[0]) * e2[1] - (q2[1] - q1[1]) * e2[0]) / denom;
    let m = [q1[0] + e1[0] * t, q1[1] + e1[1] * t];
    let reach = ((m[0] - v[0]).powi(2) + (m[1] - v[1]).powi(2)).sqrt() / half.max(1e-9);
    if !(reach <= MITER_LIMIT) {
        return [None, None];
    }
    [Some([v, q1, m]), Some([v, m, q2])]
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: [i32; 4] = [0, 0, 64, 64];

    fn ring(n: usize, r: f32) -> Vec<[f32; 2]> {
        (0..n).map(|i| (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos()).map(|(s, c)| [32.3 + c * r, 31.7 + s * r]).collect()
    }

    /// Reference: ray casting to the right from the pixel centre.
    fn winding(polys: &Polys, x: f32, y: f32) -> (i32, u32) {
        let (mut w, mut n) = (0, 0);
        for (p, _) in polys {
            for i in 0..p.len() {
                let (a, b) = (p[i], p[(i + 1) % p.len()]);
                if (a[1] <= y) != (b[1] <= y) && a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) > x {
                    w += if b[1] > a[1] { 1 } else { -1 };
                    n += 1;
                }
            }
        }
        (w, n)
    }

    #[test]
    fn fill_matches_ray_casting_for_both_rules() {
        let star: Vec<[f32; 2]> = (0..5).map(|i| ring(5, 27.0)[i * 2 % 5]).collect();
        let polys: Polys = vec![(star, true), (ring(40, 12.0), true), (ring(3, 20.0), false)];
        for evenodd in [false, true] {
            let r = Region::fill(&polys, evenodd, LIMIT);
            for y in 0..64 {
                for x in 0..64 {
                    let (w, n) = winding(&polys, x as f32 + 0.5, y as f32 + 0.5);
                    let want = if evenodd { n % 2 == 1 } else { w != 0 };
                    assert_eq!(r.contains(x, y), want, "({x},{y}) evenodd={evenodd}");
                }
            }
        }
    }

    #[test]
    fn stroke_covers_exactly_the_points_within_half_a_width() {
        let polys: Polys = vec![(ring(24, 20.0), true)];
        let r = Region::stroke(&polys, 3.0, LineCap::Butt, LineJoin::Round, LIMIT);
        let p = &polys[0].0;
        for y in 0..64 {
            for x in 0..64 {
                let c = [x as f32 + 0.5, y as f32 + 0.5];
                let d = (0..p.len())
                    .map(|i| {
                        let (a, b) = (p[i], p[(i + 1) % p.len()]);
                        let ab = [b[0] - a[0], b[1] - a[1]];
                        let t = (((c[0] - a[0]) * ab[0] + (c[1] - a[1]) * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1])).clamp(0.0, 1.0);
                        ((c[0] - a[0] - ab[0] * t).powi(2) + (c[1] - a[1] - ab[1] * t).powi(2)).sqrt()
                    })
                    .fold(f32::MAX, f32::min);
                if (d - 3.0).abs() > 1e-3 {
                    assert_eq!(r.contains(x, y), d < 3.0, "({x},{y}) d={d}");
                }
            }
        }
    }

    #[test]
    fn miter_fills_the_outer_corner_only_when_asked() {
        let polys: Polys = vec![(vec![[10.0, 40.0], [10.0, 10.0], [40.0, 10.0]], false)];
        let at = |j| Region::stroke(&polys, 4.0, LineCap::Butt, j, LIMIT).contains(6, 6);
        assert!(at(LineJoin::Miter));
        assert!(!at(LineJoin::Round));
        assert!(!at(LineJoin::Bevel));
    }

    #[test]
    fn intersection_is_pointwise() {
        let a = Region::fill(&vec![(ring(30, 20.0), true)], false, LIMIT);
        let b = Region::rect([20, 20, 40, 50]);
        let c = a.intersect(&b);
        for y in 0..64 {
            for x in 0..64 {
                assert_eq!(c.contains(x, y), a.contains(x, y) && b.contains(x, y));
            }
        }
        assert!(a.intersect(&Region::default()).is_empty());
    }
}
