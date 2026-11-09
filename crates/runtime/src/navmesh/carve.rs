//! Carving (Unity's NavMeshObstacle Carve): cut the obstacles' outlines,
//! grown by the agent radius, out of the polygons they overlap. Only those
//! polygons change: each is split into the convex pieces outside the
//! outline (one cut per outline edge), the pieces keep the polygon's area,
//! island and detail heights, and portals are found again between the
//! pieces and their neighbours by shared edge pieces. The baked mesh itself
//! is never re-baked; carving always starts from it, so a hole closes when
//! its obstacle goes.

use bevy::math::{Vec2, Vec3};
use bevy::prelude::{GlobalTransform, Transform};

use super::query::{area2, contains_xz};
use super::{NavLink, NavMeshData, NavMeshObstacle, NavObstacleShape, NavPoly};

/// An obstacle seen from above: a convex outline (counter-clockwise like
/// the polygons) and the heights it spans.
#[derive(Clone, Debug, PartialEq)]
pub struct NavObstacleOutline {
    pub points: Vec<Vec2>,
    pub min_y: f32,
    pub max_y: f32,
}

/// Twice the signed area of the outline (negative: counter-clockwise seen from above).
fn signed_area2(p: &[Vec2]) -> f32 {
    let n = p.len();
    (0..n).map(|i| p[i].x * p[(i + 1) % n].y - p[(i + 1) % n].x * p[i].y).sum()
}

/// The convex hull of `pts` (Andrew's monotone chain), counter-clockwise seen from above.
fn hull(mut pts: Vec<Vec2>) -> Vec<Vec2> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-10);
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: Vec2, a: Vec2, b: Vec2| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut lower: Vec<Vec2> = Vec::new();
    for p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], *p) <= 0.0 {
            lower.pop();
        }
        lower.push(*p);
    }
    let mut upper: Vec<Vec2> = Vec::new();
    for p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], *p) <= 0.0 {
            upper.pop();
        }
        upper.push(*p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    if signed_area2(&lower) > 0.0 {
        lower.reverse();
    }
    lower
}

impl NavObstacleOutline {
    /// The obstacle's shape where its object is (a box's 8 corners, or a
    /// capsule as an upright octagonal prism round it).
    pub fn of(obstacle: &NavMeshObstacle, global: &GlobalTransform) -> Self {
        let t: Transform = global.compute_transform();
        let affine = global.affine();
        let corners: Vec<bevy::math::Vec3> = match obstacle.shape {
            NavObstacleShape::Box => {
                let h = obstacle.size.abs() * 0.5;
                let mut v = Vec::with_capacity(8);
                for sx in [-1.0, 1.0] {
                    for sy in [-1.0, 1.0] {
                        for sz in [-1.0, 1.0] {
                            v.push(affine.transform_point3(obstacle.center + Vec3::new(h.x * sx, h.y * sy, h.z * sz)));
                        }
                    }
                }
                v
            }
            NavObstacleShape::Capsule => {
                // Upright in the world, its size from the object's scale.
                let scale = t.scale.abs();
                let radius = obstacle.radius.abs() * scale.x.max(scale.z);
                let half = (obstacle.height.abs() * scale.y * 0.5).max(radius);
                let c = affine.transform_point3(obstacle.center);
                // An octagon round the circle (its edges touch it).
                let r = radius / (std::f32::consts::PI / 8.0).cos();
                let mut v = Vec::with_capacity(16);
                for k in 0..8 {
                    let a = std::f32::consts::TAU * k as f32 / 8.0 + std::f32::consts::PI / 8.0;
                    for y in [-half, half] {
                        v.push(c + Vec3::new(a.cos() * r, y, a.sin() * r));
                    }
                }
                v
            }
        };
        let min_y = corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let max_y = corners.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
        Self { points: hull(corners.iter().map(|p| Vec2::new(p.x, p.z)).collect()), min_y, max_y }
    }

    /// The outline pushed out by `by` all round (each edge moved out, the
    /// corners where the moved edges meet).
    pub fn grown(&self, by: f32) -> Self {
        let n = self.points.len();
        if n < 3 || by <= 0.0 {
            return self.clone();
        }
        // Outward normals (the outline is counter-clockwise seen from above: x right, z down).
        let normal = |i: usize| {
            let (a, b) = (self.points[i], self.points[(i + 1) % n]);
            let e = (b - a).normalize_or_zero();
            Vec2::new(-e.y, e.x)
        };
        let center = self.points.iter().copied().sum::<Vec2>() / n as f32;
        let out_sign = if normal(0).dot(self.points[0] - center) >= 0.0 { 1.0 } else { -1.0 };
        let mut points = Vec::with_capacity(n);
        for i in 0..n {
            let (n0, n1) = (normal((i + n - 1) % n) * out_sign, normal(i) * out_sign);
            let bis = (n0 + n1).normalize_or_zero();
            let cos = bis.dot(n1).max(0.2);
            points.push(self.points[i] + bis * (by / cos));
        }
        Self { points, min_y: self.min_y, max_y: self.max_y }
    }

    /// `p` is inside (seen from above).
    pub fn contains(&self, p: Vec2) -> bool {
        let pts: Vec<Vec3> = self.points.iter().map(|q| Vec3::new(q.x, 0.0, q.y)).collect();
        contains_xz(&pts, Vec3::new(p.x, 0.0, p.y))
    }

    /// The point of its outline nearest to `p`, and whether `p` is inside.
    pub fn closest_edge_point(&self, p: Vec2) -> (Vec2, bool) {
        let n = self.points.len();
        let mut best = (f32::INFINITY, p);
        for i in 0..n {
            let (a, b) = (self.points[i], self.points[(i + 1) % n]);
            let ab = b - a;
            let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
            let q = a + ab * t;
            let d = q.distance_squared(p);
            if d < best.0 {
                best = (d, q);
            }
        }
        (best.1, n >= 3 && self.contains(p))
    }
}

/// Split the convex polygon `poly` by the line through `a`, `b` (seen from
/// above): (the part left of a→b, i.e. negative [`area2`], the part right).
fn split(poly: &[Vec3], a: Vec2, b: Vec2) -> (Vec<Vec3>, Vec<Vec3>) {
    let (a3, b3) = (Vec3::new(a.x, 0.0, a.y), Vec3::new(b.x, 0.0, b.y));
    let side = |p: Vec3| area2(a3, b3, p);
    let n = poly.len();
    let (mut neg, mut pos) = (Vec::new(), Vec::new());
    for i in 0..n {
        let (p, q) = (poly[i], poly[(i + 1) % n]);
        let (sp, sq) = (side(p), side(q));
        if sp <= 0.0 {
            neg.push(p);
        }
        if sp >= 0.0 {
            pos.push(p);
        }
        if (sp < 0.0 && sq > 0.0) || (sp > 0.0 && sq < 0.0) {
            let x = p.lerp(q, sp / (sp - sq));
            neg.push(x);
            pos.push(x);
        }
    }
    (neg, pos)
}

fn area_xz(p: &[Vec3]) -> f32 {
    let n = p.len();
    (0..n).map(|i| p[i].x * p[(i + 1) % n].z - p[(i + 1) % n].x * p[i].z).sum::<f32>().abs() * 0.5
}

/// `poly` minus the convex `outline`: the convex pieces outside it, or None
/// when they don't overlap.
fn subtract(poly: &[Vec3], outline: &[Vec2]) -> Option<Vec<Vec<Vec3>>> {
    let m = outline.len();
    if m < 3 {
        return None;
    }
    let total = area_xz(poly);
    let mut rest: Vec<Vec3> = poly.to_vec();
    let mut pieces: Vec<Vec<Vec3>> = Vec::new();
    for i in 0..m {
        let (a, b) = (outline[i], outline[(i + 1) % m]);
        // The outline is counter-clockwise: its inside is left of each edge.
        let (inside, outside) = split(&rest, a, b);
        if outside.len() >= 3 && area_xz(&outside) > 1e-5 {
            pieces.push(outside);
        }
        rest = inside;
        if rest.len() < 3 || area_xz(&rest) <= 1e-5 {
            // Nothing of the polygon is inside the outline.
            return None;
        }
    }
    if pieces.len() == 1 && (area_xz(&pieces[0]) - total).abs() <= 1e-4 {
        return None;
    }
    Some(pieces)
}

/// Edge `e` of X and edge `f` of Y overlap along one line (seen from above,
/// at about the same height): the shared piece.
fn shared_piece(e: (Vec3, Vec3), f: (Vec3, Vec3), climb: f32) -> Option<(Vec3, Vec3)> {
    let (a, b) = e;
    let ab = Vec2::new(b.x - a.x, b.z - a.z);
    let len2 = ab.length_squared();
    if len2 < 1e-8 {
        return None;
    }
    let len = len2.sqrt();
    let off = |p: Vec3| (ab.x * (p.z - a.z) - ab.y * (p.x - a.x)).abs() / len;
    if off(f.0) > 1e-3 || off(f.1) > 1e-3 {
        return None;
    }
    let t = |p: Vec3| (Vec2::new(p.x - a.x, p.z - a.z)).dot(ab) / len2;
    let (t0, t1) = (t(f.0), t(f.1));
    let (lo, hi) = (t0.min(t1).max(0.0), t0.max(t1).min(1.0));
    if (hi - lo) * len < 1e-3 {
        return None;
    }
    let (p, q) = (a.lerp(b, lo), a.lerp(b, hi));
    // The same heights from Y's edge: stacked floors share no portal.
    let fy = |pt: Vec3| {
        let fd = Vec2::new(f.1.x - f.0.x, f.1.z - f.0.z);
        let s = if fd.length_squared() > 0.0 { (Vec2::new(pt.x - f.0.x, pt.z - f.0.z)).dot(fd) / fd.length_squared() } else { 0.0 };
        f.0.y + (f.1.y - f.0.y) * s.clamp(0.0, 1.0)
    };
    ((fy(p) - p.y).abs() <= climb && (fy(q) - q.y).abs() <= climb).then_some((p, q))
}

fn edges(pts: &[Vec3]) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
    let n = pts.len();
    (0..n).map(move |i| (pts[i], pts[(i + 1) % n]))
}

/// `base` with the `outlines` (already grown by the agent radius) cut out
/// of the polygons they overlap at their height.
pub fn carve(base: &NavMeshData, outlines: &[NavObstacleOutline]) -> NavMeshData {
    let climb = base.settings.step_height + 0.05;
    let reach = base.settings.agent_height;
    // Per polygon: its pieces when an outline cut it.
    let mut cut: Vec<Option<Vec<Vec<Vec3>>>> = vec![None; base.polygons.len()];
    for (pi, slot) in cut.iter_mut().enumerate() {
        let (lo, hi) = base.poly_bounds(pi);
        let mut pieces: Option<Vec<Vec<Vec3>>> = None;
        for o in outlines {
            // Outlines that stand on (or just above) the polygon, over its area.
            if o.max_y < lo.y - climb || o.min_y > hi.y + reach {
                continue;
            }
            let (omin, omax) = o.points.iter().fold((Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)), |(a, b), p| (a.min(*p), b.max(*p)));
            if omax.x < lo.x || omin.x > hi.x || omax.y < lo.z || omin.y > hi.z {
                continue;
            }
            let current = pieces.clone().unwrap_or_else(|| vec![base.points(pi)]);
            let mut next: Vec<Vec<Vec3>> = Vec::new();
            let mut changed = false;
            for piece in current {
                match subtract(&piece, &o.points) {
                    Some(parts) => {
                        changed = true;
                        next.extend(parts);
                    }
                    None => {
                        // Untouched, unless the outline covers it whole.
                        let middle = piece.iter().copied().sum::<Vec3>() / piece.len() as f32;
                        if o.contains(Vec2::new(middle.x, middle.z)) && piece.iter().all(|p| o.contains(Vec2::new(p.x, p.z))) {
                            changed = true;
                        } else {
                            next.push(piece);
                        }
                    }
                }
            }
            if changed {
                pieces = Some(next);
            }
        }
        *slot = pieces;
    }
    if cut.iter().all(|c| c.is_none()) {
        return base.clone();
    }

    let mut out = NavMeshData {
        version: base.version,
        settings: base.settings,
        bounds_min: base.bounds_min,
        bounds_max: base.bounds_max,
        vertices: base.vertices.clone(),
        polygons: Vec::new(),
        detail_vertices: base.detail_vertices.clone(),
        off_mesh_links: Vec::new(),
    };
    // New indices: an untouched polygon keeps one, a cut one becomes its pieces.
    let mut new_of: Vec<Vec<u32>> = vec![Vec::new(); base.polygons.len()];
    // The vertex at `p` (new cut corners are shared between pieces).
    fn vertex_of(p: Vec3, out: &mut NavMeshData) -> u32 {
        let found = out.vertices.iter().rposition(|v| v.distance_squared(p) < 1e-8);
        found.map(|k| k as u32).unwrap_or_else(|| {
            out.vertices.push(p);
            out.vertices.len() as u32 - 1
        })
    }
    for (pi, poly) in base.polygons.iter().enumerate() {
        match &cut[pi] {
            None => {
                new_of[pi].push(out.polygons.len() as u32);
                out.polygons.push(NavPoly { links: Vec::new(), ..poly.clone() });
            }
            Some(pieces) => {
                for piece in pieces {
                    let vertices: Vec<u32> = piece
                        .iter()
                        .map(|p| {
                            let y = base.poly_height(pi, p.x, p.z);
                            vertex_of(Vec3::new(p.x, y, p.z), &mut out)
                        })
                        .collect();
                    new_of[pi].push(out.polygons.len() as u32);
                    out.polygons.push(NavPoly { vertices, links: Vec::new(), ..poly.clone() });
                }
            }
        }
    }
    // Portals: untouched pairs keep theirs; anything next to a cut polygon is found again.
    for (pi, poly) in base.polygons.iter().enumerate() {
        if cut[pi].is_none() {
            let me = new_of[pi][0] as usize;
            for l in &poly.links {
                if cut.get(l.to as usize).is_some_and(|c| c.is_none()) {
                    out.polygons[me].links.push(NavLink { to: new_of[l.to as usize][0], ..*l });
                }
            }
        }
    }
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    for (pi, poly) in base.polygons.iter().enumerate() {
        if cut[pi].is_none() {
            continue;
        }
        let mine = &new_of[pi];
        for (i, &a) in mine.iter().enumerate() {
            for &b in &mine[i + 1..] {
                pairs.push((a, b));
            }
            for l in &poly.links {
                for &b in &new_of[l.to as usize] {
                    // A pair of two cut polygons is seen from both: once is enough.
                    if cut[l.to as usize].is_none() || (l.to as usize) > pi {
                        pairs.push((a, b));
                    }
                }
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    for (x, y) in pairs {
        let (px, py) = (out.points(x as usize), out.points(y as usize));
        for e in edges(&px) {
            for f in edges(&py) {
                if let Some((a, b)) = shared_piece(e, f, climb) {
                    out.polygons[x as usize].links.push(NavLink { to: y, a, b });
                    out.polygons[y as usize].links.push(NavLink { to: x, a, b });
                }
            }
        }
    }
    // The bake's links: their ends onto the pieces (gone when an obstacle covers one).
    for l in &base.off_mesh_links {
        let find = |p: Vec3, old: u32| {
            new_of.get(old as usize)?.iter().copied().find(|&k| contains_xz(&out.points(k as usize), p))
        };
        if let (Some(a), Some(b)) = (find(l.start, l.start_poly), find(l.end, l.end_poly)) {
            out.off_mesh_links.push(super::OffMeshLink { start_poly: a, end_poly: b, ..*l });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_convex_polygon_minus_a_square_is_convex_pieces_round_it() {
        let v = |x: f32, z: f32| Vec3::new(x, 0.0, z);
        // A 10 x 10 square, counter-clockwise seen from above.
        let poly = [v(0.0, 0.0), v(0.0, 10.0), v(10.0, 10.0), v(10.0, 0.0)];
        let hole = hull(vec![Vec2::new(4.0, 4.0), Vec2::new(6.0, 4.0), Vec2::new(6.0, 6.0), Vec2::new(4.0, 6.0)]);
        let pieces = subtract(&poly, &hole).expect("they overlap");
        assert_eq!(pieces.len(), 4);
        let area: f32 = pieces.iter().map(|p| area_xz(p)).sum();
        assert!((area - 96.0).abs() < 1e-3, "{area}");
        // Apart: nothing to cut.
        let far = hull(vec![Vec2::new(20.0, 20.0), Vec2::new(22.0, 20.0), Vec2::new(22.0, 22.0)]);
        assert!(subtract(&poly, &far).is_none());
    }

    #[test]
    fn grown_outlines_are_bigger_all_round() {
        let o = NavObstacleOutline {
            points: hull(vec![Vec2::new(-1.0, -1.0), Vec2::new(1.0, -1.0), Vec2::new(1.0, 1.0), Vec2::new(-1.0, 1.0)]),
            min_y: 0.0,
            max_y: 1.0,
        };
        let g = o.grown(0.5);
        assert!(g.contains(Vec2::new(1.4, 0.0)) && g.contains(Vec2::new(0.0, -1.4)));
        assert!(!g.contains(Vec2::new(1.6, 0.0)));
        let (q, inside) = g.closest_edge_point(Vec2::new(3.0, 0.0));
        assert!(!inside && (q.x - 1.5).abs() < 1e-4, "{q}");
    }
}
