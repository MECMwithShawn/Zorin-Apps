//! Vector shapes of drawings (floating and inline DrawingML shapes, lines, groups).
//!
//! The display list holds them flattened to polylines in device pixels ([`ShapePrim`]).
//! The egui back end fills them with triangles from a trapezoid decomposition (any
//! polygon, holes and self-intersections included, non-zero or even-odd), with egui's own
//! anti-aliased fill for convex outlines and a feathered fringe on the others; outlines
//! are tessellated by egui. The CPU back end rasterises the same polylines with vello_cpu.

use aw_layout::{PathSeg, StrokeCap, StrokeJoin};
use eframe::egui::epaint::{PathShape, PathStroke, Tessellator, Vertex};
use eframe::egui::{Color32, Mesh, Pos2, Rect, Shape, pos2};

/// Flattening tolerance in device pixels.
const TOLERANCE: f32 = 0.2;
/// Most points one shape is flattened into (absurd paths are cut short).
const MAX_POINTS: usize = 200_000;
/// Most edges whose pairwise crossings are looked for when filling (beyond this, fills
/// of self-intersecting outlines may be approximate).
const MAX_CROSSING_EDGES: usize = 1500;
/// Most dashes one outline is split into before it is drawn solid.
const MAX_DASHES: usize = 50_000;
/// Most (band, edge) visits one fill may take: an absurd outline (tens of thousands of
/// edges each crossing most bands) is left unfilled instead of stalling the frame. Real
/// outlines, even very detailed ones, stay far below this.
const MAX_FILL_WORK: usize = 25_000_000;

/// One flattened subpath.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Contour {
    pub points: Vec<[f32; 2]>,
    pub closed: bool,
}

/// The outline of a [`ShapePrim`], in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StrokePrim {
    pub width: f32,
    pub color: Color32,
    /// Dash/gap lengths (device px); empty = solid.
    pub dash: Vec<f32>,
    pub cap: StrokeCap,
    pub join: StrokeJoin,
}

/// A filled and/or stroked shape in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShapePrim {
    pub contours: Vec<Contour>,
    /// Premultiplied fill colour.
    pub fill: Option<Color32>,
    pub even_odd: bool,
    pub stroke: Option<StrokePrim>,
}

impl ShapePrim {
    /// Bounding box of the points, widened by the stroke (device px).
    pub(crate) fn bounds(&self) -> Rect {
        let mut r = Rect::NOTHING;
        for c in &self.contours {
            for p in &c.points {
                r.extend_with(pos2(p[0], p[1]));
            }
        }
        let pad = self.stroke.as_ref().map_or(0.0, |s| s.width / 2.0 + 1.0);
        r.expand(pad)
    }
}

/// Flatten layout path segments (points) into device-pixel contours at `scale`.
pub(crate) fn flatten(segs: &[PathSeg], scale: f32) -> Vec<Contour> {
    let mut out: Vec<Contour> = Vec::new();
    let mut cur: Vec<[f32; 2]> = Vec::new();
    let mut total = 0usize;
    let mut start = [0.0f32; 2];
    let finish = |cur: &mut Vec<[f32; 2]>, closed: bool, out: &mut Vec<Contour>| {
        if cur.len() >= 2 {
            out.push(Contour {
                points: std::mem::take(cur),
                closed,
            });
        } else {
            cur.clear();
        }
    };
    let s = |x: f32, y: f32| [x * scale, y * scale];
    for seg in segs {
        if total > MAX_POINTS {
            break;
        }
        match *seg {
            PathSeg::MoveTo(x, y) => {
                finish(&mut cur, false, &mut out);
                start = s(x, y);
                cur.push(start);
            }
            PathSeg::LineTo(x, y) => {
                if cur.is_empty() {
                    cur.push(start);
                }
                cur.push(s(x, y));
            }
            PathSeg::QuadTo(a, b, x, y) => {
                let p0 = *cur.last().unwrap_or(&start);
                if cur.is_empty() {
                    cur.push(p0);
                }
                let (p1, p2) = (s(a, b), s(x, y));
                let dd = len([p0[0] - 2.0 * p1[0] + p2[0], p0[1] - 2.0 * p1[1] + p2[1]]);
                let n = steps(dd * 0.25);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    cur.push([
                        u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0],
                        u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1],
                    ]);
                }
            }
            PathSeg::CubicTo(a, b, c, d, x, y) => {
                let p0 = *cur.last().unwrap_or(&start);
                if cur.is_empty() {
                    cur.push(p0);
                }
                let (p1, p2, p3) = (s(a, b), s(c, d), s(x, y));
                let d1 = len([p0[0] - 2.0 * p1[0] + p2[0], p0[1] - 2.0 * p1[1] + p2[1]]);
                let d2 = len([p1[0] - 2.0 * p2[0] + p3[0], p1[1] - 2.0 * p2[1] + p3[1]]);
                let n = steps(d1.max(d2) * 0.75);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    cur.push([
                        b0 * p0[0] + b1 * p1[0] + b2 * p2[0] + b3 * p3[0],
                        b0 * p0[1] + b1 * p1[1] + b2 * p2[1] + b3 * p3[1],
                    ]);
                }
            }
            PathSeg::Close => {
                let first = cur.first().copied();
                finish(&mut cur, true, &mut out);
                if let Some(f) = first {
                    start = f;
                }
            }
        }
        total = out.iter().map(|c| c.points.len()).sum::<usize>() + cur.len();
    }
    finish(&mut cur, false, &mut out);
    // Drop contours with unusable coordinates.
    out.retain(|c| {
        c.points
            .iter()
            .all(|p| p[0].is_finite() && p[1].is_finite() && p[0].abs() < 1e7 && p[1].abs() < 1e7)
    });
    out
}

fn len(v: [f32; 2]) -> f32 {
    v[0].hypot(v[1])
}

/// Subdivisions for a curve whose second difference is `dd` (device px).
fn steps(dd: f32) -> usize {
    if !dd.is_finite() {
        return 1;
    }
    ((dd / TOLERANCE).sqrt().ceil() as usize).clamp(1, 256)
}

// ---------------------------------------------------------------------------
// Fills (GPU path)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Edge {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    dir: i32,
}

impl Edge {
    fn x_at(&self, y: f32) -> f32 {
        let t = (y - self.y0) / (self.y1 - self.y0);
        self.x0 + (self.x1 - self.x0) * t
    }
}

/// Triangles (three points each, device px) covering the interior of `contours` under
/// the fill rule. Every contour is treated as closed. Empty when the fill would take more
/// than [`MAX_FILL_WORK`].
pub(crate) fn fill_triangles(contours: &[Contour], even_odd: bool) -> Vec<[f32; 2]> {
    fill_triangles_within(contours, even_odd, MAX_FILL_WORK)
}

fn fill_triangles_within(contours: &[Contour], even_odd: bool, budget: usize) -> Vec<[f32; 2]> {
    let mut edges: Vec<Edge> = Vec::new();
    for c in contours {
        let n = c.points.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = c.points[i];
            let b = c.points[(i + 1) % n];
            if (a[1] - b[1]).abs() < 1e-6 {
                continue;
            }
            let (dir, (p, q)) = if a[1] < b[1] {
                (1, (a, b))
            } else {
                (-1, (b, a))
            };
            edges.push(Edge {
                x0: p[0],
                y0: p[1],
                x1: q[0],
                y1: q[1],
                dir,
            });
        }
    }
    if edges.is_empty() {
        return Vec::new();
    }
    let mut ys: Vec<f32> = Vec::with_capacity(edges.len() * 2);
    for e in &edges {
        ys.push(e.y0);
        ys.push(e.y1);
    }
    // Crossings split bands so edges keep their order inside each band.
    if edges.len() <= MAX_CROSSING_EDGES {
        for i in 0..edges.len() {
            for j in i + 1..edges.len() {
                if let Some(y) = crossing(&edges[i], &edges[j]) {
                    ys.push(y);
                }
            }
        }
    }
    ys.sort_by(f32::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
    edges.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    let mut tris = Vec::new();
    let mut active: Vec<(f32, f32, f32, i32)> = Vec::new();
    let mut first = 0usize;
    let mut live: Vec<usize> = Vec::new();
    let mut work = 0usize;
    for w in ys.windows(2) {
        let (ya, yb) = (w[0], w[1]);
        if yb - ya < 1e-4 {
            continue;
        }
        let ym = (ya + yb) / 2.0;
        while first < edges.len() && edges[first].y0 <= ym {
            live.push(first);
            first += 1;
        }
        work = work.saturating_add(live.len());
        if work > budget {
            return Vec::new();
        }
        live.retain(|&i| edges[i].y1 > ym);
        active.clear();
        for &i in &live {
            let e = &edges[i];
            active.push((e.x_at(ym), e.x_at(ya), e.x_at(yb), e.dir));
        }
        active.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut wind = 0i32;
        for k in 0..active.len() {
            let before = inside(wind, even_odd);
            wind += active[k].3;
            let after = inside(wind, even_odd);
            if !before && after {
                // Span starts at k; find where it ends.
                let mut w2 = wind;
                for m in k + 1..active.len() {
                    w2 += active[m].3;
                    if !inside(w2, even_odd) {
                        let (l, r) = (active[k], active[m]);
                        tris.extend_from_slice(&[
                            [l.1, ya],
                            [r.1, ya],
                            [r.2, yb],
                            [l.1, ya],
                            [r.2, yb],
                            [l.2, yb],
                        ]);
                        break;
                    }
                }
            }
        }
    }
    tris
}

fn inside(wind: i32, even_odd: bool) -> bool {
    if even_odd { wind % 2 != 0 } else { wind != 0 }
}

/// The y where two edges cross strictly inside both of their y ranges.
fn crossing(a: &Edge, b: &Edge) -> Option<f32> {
    let lo = a.y0.max(b.y0);
    let hi = a.y1.min(b.y1);
    if hi - lo < 1e-4 {
        return None;
    }
    let da = a.x_at(lo) - b.x_at(lo);
    let db = a.x_at(hi) - b.x_at(hi);
    if da * db >= 0.0 {
        return None;
    }
    let t = da / (da - db);
    let y = lo + (hi - lo) * t;
    (y > lo + 1e-4 && y < hi - 1e-4).then_some(y)
}

/// One closed contour that is convex (egui fills those with anti-aliased edges).
fn convex(contours: &[Contour]) -> Option<&[[f32; 2]]> {
    let [c] = contours else {
        return None;
    };
    let p = &c.points;
    let n = p.len();
    if n < 3 {
        return None;
    }
    let mut sign = 0.0f32;
    for i in 0..n {
        let a = p[i];
        let b = p[(i + 1) % n];
        let c = p[(i + 2) % n];
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross.abs() < 1e-4 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return None;
        }
    }
    (sign != 0.0).then_some(p.as_slice())
}

/// Split `points` into dashes of `pattern` (device px).
fn dashes(points: &[[f32; 2]], closed: bool, pattern: &[f32]) -> Vec<Vec<[f32; 2]>> {
    let period: f32 = pattern.iter().sum();
    let mut pts = points.to_vec();
    if closed && let Some(f) = points.first() {
        pts.push(*f);
    }
    let total: f32 = pts
        .windows(2)
        .map(|w| len([w[1][0] - w[0][0], w[1][1] - w[0][1]]))
        .sum();
    // NaN periods fall through to a solid line too.
    if period.is_nan() || period <= 0.1 || total / period * pattern.len() as f32 > MAX_DASHES as f32
    {
        return vec![pts];
    }
    let mut out = Vec::new();
    let mut idx = 0usize;
    let mut left = pattern[0];
    let mut on = true;
    let mut cur: Vec<[f32; 2]> = vec![pts[0]];
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let seg = len([b[0] - a[0], b[1] - a[1]]);
        let mut t = 0.0f32;
        while seg - t > left {
            t += left;
            let k = t / seg;
            let p = [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k];
            if on {
                cur.push(p);
                out.push(std::mem::take(&mut cur));
            } else {
                cur = vec![p];
            }
            on = !on;
            idx = (idx + 1) % pattern.len();
            left = pattern[idx];
        }
        left -= seg - t;
        if on {
            cur.push(b);
        }
    }
    if on && cur.len() >= 2 {
        out.push(cur);
    }
    out
}

/// Extend an open polyline's ends by `e` (square/round caps).
fn extend_ends(pts: &mut [[f32; 2]], e: f32) {
    let n = pts.len();
    if n < 2 || e <= 0.0 {
        return;
    }
    let mut push = |i: usize, j: usize| {
        let d = [pts[i][0] - pts[j][0], pts[i][1] - pts[j][1]];
        let l = len(d);
        if l > 1e-6 {
            pts[i] = [pts[i][0] + d[0] / l * e, pts[i][1] + d[1] / l * e];
        }
    };
    push(0, 1);
    push(n - 1, n - 2);
}

/// Append the shape's meshes (logical points: device px times `inv`) to `mesh`, with
/// vertex UVs at `uv` (the atlas's white texel).
pub(crate) fn tessellate(
    s: &ShapePrim,
    tess: &mut Tessellator,
    inv: f32,
    uv: Pos2,
    mesh: &mut Mesh,
) {
    let to = |p: &[f32; 2]| pos2(p[0] * inv, p[1] * inv);
    let add = |tmp: Mesh, mesh: &mut Mesh| {
        let mut tmp = tmp;
        for v in &mut tmp.vertices {
            v.uv = uv;
        }
        mesh.append(tmp);
    };
    if let Some(fill) = s.fill {
        if let Some(points) = convex(&s.contours) {
            let mut tmp = Mesh::default();
            tess.tessellate_path(
                &PathShape::convex_polygon(points.iter().map(to).collect(), fill, PathStroke::NONE),
                &mut tmp,
            );
            add(tmp, mesh);
        } else {
            let tris = fill_triangles(&s.contours, s.even_odd);
            let base = mesh.vertices.len() as u32;
            for (i, p) in tris.iter().enumerate() {
                mesh.vertices.push(Vertex {
                    pos: to(p),
                    uv,
                    color: fill,
                });
                mesh.indices.push(base + i as u32);
            }
            // Feathered edges for opaque fills (a translucent fringe would double up).
            if fill.a() == 255 {
                for c in s.contours.iter().filter(|c| c.points.len() >= 3) {
                    let mut tmp = Mesh::default();
                    tess.tessellate_path(
                        &PathShape::closed_line(
                            c.points.iter().map(to).collect(),
                            PathStroke::new(0.5 * inv, fill),
                        ),
                        &mut tmp,
                    );
                    add(tmp, mesh);
                }
            }
        }
    }
    if let Some(st) = &s.stroke {
        let width = st.width.max(1.0) * inv;
        for c in &s.contours {
            let pieces = if st.dash.is_empty() {
                vec![c.points.clone()]
            } else {
                dashes(&c.points, c.closed, &st.dash)
            };
            let whole = st.dash.is_empty();
            for mut piece in pieces {
                if piece.len() < 2 {
                    continue;
                }
                let closed = whole && c.closed;
                if !closed && st.cap != StrokeCap::Butt {
                    extend_ends(&mut piece, st.width / 2.0);
                }
                let pts: Vec<Pos2> = piece.iter().map(to).collect();
                let shape = if closed {
                    PathShape::closed_line(pts, PathStroke::new(width, st.color))
                } else {
                    PathShape::line(pts, PathStroke::new(width, st.color))
                };
                let mut tmp = Mesh::default();
                tess.tessellate_path(&shape, &mut tmp);
                add(tmp, mesh);
            }
        }
    }
}

/// Clip picture shapes (textured quads and rectangles from the image cache) to `clip`
/// (logical points): cropped pictures of drawings.
pub(crate) fn clip_shapes(shapes: &mut Vec<Shape>, clip: Rect) {
    shapes.retain_mut(|s| match s {
        Shape::Rect(r) => {
            r.rect = r.rect.intersect(clip);
            r.rect.is_positive()
        }
        Shape::Mesh(m) => {
            let mesh = std::sync::Arc::make_mut(m);
            clip_quad_mesh(mesh, clip)
        }
        // Placeholder icons are drawn whole.
        _ => true,
    });
}

/// Clip an axis-aligned textured rectangle mesh (any number of vertices spanning one
/// rectangle) to `clip`, remapping UVs linearly. `false` when nothing is left.
fn clip_quad_mesh(m: &mut Mesh, clip: Rect) -> bool {
    let mut pos = Rect::NOTHING;
    let mut uv = Rect::NOTHING;
    for v in &m.vertices {
        pos.extend_with(v.pos);
        uv.extend_with(v.uv);
    }
    if !pos.is_positive() {
        return false;
    }
    let vis = pos.intersect(clip);
    if !vis.is_positive() {
        return false;
    }
    let map = |p: Pos2| -> Pos2 {
        let tx = (p.x - pos.min.x) / pos.width();
        let ty = (p.y - pos.min.y) / pos.height();
        pos2(
            uv.min.x + (uv.max.x - uv.min.x) * tx,
            uv.min.y + (uv.max.y - uv.min.y) * ty,
        )
    };
    for v in &mut m.vertices {
        let p = pos2(
            v.pos.x.clamp(vis.min.x, vis.max.x),
            v.pos.y.clamp(vis.min.y, vis.max.y),
        );
        v.uv = map(p);
        v.pos = p;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(tris: &[[f32; 2]]) -> f32 {
        tris.chunks(3)
            .map(|t| {
                ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1])
                    - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]))
                    .abs()
                    / 2.0
            })
            .sum()
    }

    fn square(x: f32, y: f32, s: f32, ccw: bool) -> Contour {
        let mut points = vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]];
        if ccw {
            points.reverse();
        }
        Contour {
            points,
            closed: true,
        }
    }

    #[test]
    fn fills_follow_the_fill_rule() {
        // Square with a same-direction square inside: non-zero fills the hole, even-odd
        // leaves it empty.
        let c = vec![square(0.0, 0.0, 10.0, false), square(2.0, 2.0, 4.0, false)];
        assert!((area(&fill_triangles(&c, false)) - 100.0).abs() < 1e-3);
        assert!((area(&fill_triangles(&c, true)) - 84.0).abs() < 1e-3);
        // An opposite-direction inner square is a hole under both rules.
        let c = vec![square(0.0, 0.0, 10.0, false), square(2.0, 2.0, 4.0, true)];
        assert!((area(&fill_triangles(&c, false)) - 84.0).abs() < 1e-3);
    }

    #[test]
    fn self_intersecting_bow_tie() {
        // (0,0) -> (10,10) -> (10,0) -> (0,10): two triangles of area 25 each.
        let c = vec![Contour {
            points: vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]],
            closed: true,
        }];
        assert!((area(&fill_triangles(&c, false)) - 50.0).abs() < 1e-2);
        assert!((area(&fill_triangles(&c, true)) - 50.0).abs() < 1e-2);
    }

    #[test]
    fn flattening_curves_and_bad_input() {
        let c = flatten(
            &[
                PathSeg::MoveTo(0.0, 0.0),
                PathSeg::CubicTo(0.0, 10.0, 10.0, 10.0, 10.0, 0.0),
                PathSeg::Close,
                PathSeg::LineTo(5.0, 5.0),
            ],
            2.0,
        );
        assert_eq!(c.len(), 2);
        assert!(c[0].closed && c[0].points.len() > 8);
        assert_eq!(c[1].points, vec![[0.0, 0.0], [10.0, 10.0]]);
        assert!(
            flatten(
                &[PathSeg::MoveTo(f32::NAN, 0.0), PathSeg::LineTo(1.0, 1.0)],
                1.0
            )
            .is_empty()
        );
        assert!(fill_triangles(&[], false).is_empty());
    }

    #[test]
    fn absurd_fills_give_up_instead_of_stalling() {
        // A star whose 6000 edges each span almost the whole height: every band holds
        // thousands of edges. Over budget, nothing is filled (and nothing panics).
        let n = 6000;
        let points: Vec<[f32; 2]> = (0..n)
            .map(|i| {
                let t = i as f32 * 0.05;
                if i % 2 == 0 {
                    [0.0, t]
                } else {
                    [1000.0, 1000.0 - t]
                }
            })
            .collect();
        let star = vec![Contour {
            points,
            closed: true,
        }];
        let t = std::time::Instant::now();
        assert!(fill_triangles_within(&star, false, 1_000_000).is_empty());
        assert!(t.elapsed().as_secs_f64() < 5.0, "{:?}", t.elapsed());
        // A detailed but ordinary outline (a 100 000-point circle) is filled in full.
        let r = 400.0f32;
        let circle = vec![Contour {
            points: (0..100_000)
                .map(|i| {
                    let a = i as f32 / 100_000.0 * std::f32::consts::TAU;
                    [500.0 + r * a.cos(), 500.0 + r * a.sin()]
                })
                .collect(),
            closed: true,
        }];
        let want = std::f32::consts::PI * r * r;
        let got = area(&fill_triangles(&circle, false));
        assert!((got - want).abs() / want < 1e-3, "{got} vs {want}");
    }

    #[test]
    fn dashes_split_polylines() {
        let d = dashes(&[[0.0, 0.0], [10.0, 0.0]], false, &[2.0, 1.0]);
        assert_eq!(d.len(), 4, "{d:?}");
        assert_eq!(d[0], vec![[0.0, 0.0], [2.0, 0.0]]);
        assert_eq!(d[3], vec![[9.0, 0.0], [10.0, 0.0]]);
    }

    #[test]
    fn convexity() {
        assert!(convex(&[square(0.0, 0.0, 1.0, false)]).is_some());
        let arrow = Contour {
            points: vec![[0.0, 0.0], [5.0, 2.0], [10.0, 0.0], [5.0, 10.0]],
            closed: true,
        };
        assert!(convex(&[arrow]).is_none());
    }

    #[test]
    fn clipping_a_textured_quad_remaps_uvs() {
        let mut mesh = Mesh::default();
        mesh.add_rect_with_uv(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        let mut shapes = vec![Shape::mesh(mesh)];
        clip_shapes(
            &mut shapes,
            Rect::from_min_max(pos2(50.0, 0.0), pos2(100.0, 25.0)),
        );
        let Shape::Mesh(m) = &shapes[0] else {
            panic!("mesh");
        };
        let uv_min_x = m.vertices.iter().map(|v| v.uv.x).fold(f32::MAX, f32::min);
        let uv_max_y = m.vertices.iter().map(|v| v.uv.y).fold(f32::MIN, f32::max);
        assert!((uv_min_x - 0.5).abs() < 1e-6 && (uv_max_y - 0.5).abs() < 1e-6);
        let mut gone = vec![Shape::rect_filled(
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            0.0,
            Color32::RED,
        )];
        clip_shapes(
            &mut gone,
            Rect::from_min_max(pos2(5.0, 5.0), pos2(6.0, 6.0)),
        );
        assert!(gone.is_empty());
    }
}
