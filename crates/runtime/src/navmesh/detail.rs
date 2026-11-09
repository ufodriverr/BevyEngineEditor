//! Detail heights (a simpler rcBuildPolyMeshDetail): a polygon's corners
//! give its height everywhere only when the ground under it is flat (or one
//! slope). Where it isn't (a hill under a big polygon, the fold where a ramp
//! meets the floor), the polygon gets triangles through height samples:
//! samples along its edges (taken in the same order from both sides, so
//! neighbours agree) and inside it, added where the triangles so far are
//! more than a cell height off, as a Delaunay triangulation.

use bevy::math::{DVec2, Vec3};

use super::bake::Compact;
use super::query::{fan_height, tri_height};
use super::{NavMeshBuildSettings, NavMeshData};

/// At most this many inside samples per polygon (a big polygon over rolling
/// ground needs many).
const MAX_INSIDE_POINTS: usize = 128;
/// At most this many samples per edge.
const MAX_EDGE_POINTS: usize = 8;

/// Give every polygon of `data` that needs them its detail triangles.
pub(super) fn build(chf: &Compact, settings: &NavMeshBuildSettings, data: &mut NavMeshData) {
    let s = Sampler {
        chf,
        spacing: (settings.cell_size * 6.0).max(0.25),
        max_error: settings.cell_height.max(0.02),
        tolerance: settings.agent_height.max(settings.step_height * 2.0),
    };
    for pi in 0..data.polygons.len() {
        let corners = data.points(pi);
        if let Some((points, tris)) = s.poly_detail(&corners) {
            let base = data.detail_vertices.len() as u32;
            data.detail_vertices.extend(points);
            data.polygons[pi].detail = tris.iter().map(|t| [base + t[0] as u32, base + t[1] as u32, base + t[2] as u32]).collect();
        }
    }
}

struct Sampler<'a> {
    chf: &'a Compact,
    /// Distance between samples.
    spacing: f32,
    /// Heights closer than this to the triangles need no sample.
    max_error: f32,
    /// A sample takes the surface nearest the polygon's own height, within this.
    tolerance: f32,
}

impl Sampler<'_> {
    /// The surface height under (x, z) nearest to `near`.
    fn height(&self, x: f32, z: f32, near: f32) -> Option<f32> {
        let chf = self.chf;
        let cx = (((x - chf.bmin.x) / chf.cs).floor() as i64).clamp(0, chf.width as i64 - 1) as usize;
        let cz = (((z - chf.bmin.z) / chf.cs).floor() as i64).clamp(0, chf.depth as i64 - 1) as usize;
        chf.column_cells(cx, cz)
            .map(|i| chf.cells[i as usize].top)
            .filter(|t| (t - near).abs() <= self.tolerance)
            .min_by(|a, b| (a - near).abs().total_cmp(&(b - near).abs()))
    }

    /// Samples along the edge a→b that its straight line misses by more than
    /// the error (without the ends), in order from a.
    fn edge_points(&self, a: Vec3, b: Vec3) -> Vec<Vec3> {
        // The same order from both polygons that share the edge.
        let swap = (b.x, b.z) < (a.x, a.z);
        let (p, q) = if swap { (b, a) } else { (a, b) };
        let len = ((q.x - p.x).powi(2) + (q.z - p.z).powi(2)).sqrt();
        let segs = ((len / self.spacing).floor() as usize).min(32);
        if segs < 2 {
            return Vec::new();
        }
        let samples: Vec<Option<Vec3>> = (0..=segs)
            .map(|k| {
                let at = p.lerp(q, k as f32 / segs as f32);
                if k == 0 || k == segs {
                    Some(at)
                } else {
                    self.height(at.x, at.z, at.y).map(|h| Vec3::new(at.x, h, at.z))
                }
            })
            .collect();
        let y = |k: usize| samples[k].map_or(0.0, |s| s.y);
        let mut kept = vec![0, segs];
        while kept.len() - 2 < MAX_EDGE_POINTS {
            let mut worst: Option<(f32, usize, usize)> = None;
            for w in 0..kept.len() - 1 {
                let (i0, i1) = (kept[w], kept[w + 1]);
                for k in i0 + 1..i1 {
                    let Some(s) = samples[k] else { continue };
                    let t = (k - i0) as f32 / (i1 - i0) as f32;
                    let err = (s.y - (y(i0) + (y(i1) - y(i0)) * t)).abs();
                    if err > self.max_error && worst.is_none_or(|w| err > w.0) {
                        worst = Some((err, w + 1, k));
                    }
                }
            }
            match worst {
                Some((_, at, k)) => kept.insert(at, k),
                None => break,
            }
        }
        let mut out: Vec<Vec3> = kept[1..kept.len() - 1].iter().filter_map(|k| samples[*k]).collect();
        if swap {
            out.reverse();
        }
        out
    }

    /// The polygon's detail (points, triangles over them), or None when its
    /// corners already give its heights.
    fn poly_detail(&self, corners: &[Vec3]) -> Option<(Vec<Vec3>, Vec<[usize; 3]>)> {
        let n = corners.len();
        let mut hull: Vec<Vec3> = Vec::new();
        for i in 0..n {
            hull.push(corners[i]);
            hull.extend(self.edge_points(corners[i], corners[(i + 1) % n]));
        }
        // Samples inside, kept a little away from the edges.
        let (mut lo, mut hi) = (corners[0], corners[0]);
        for c in corners {
            lo = lo.min(*c);
            hi = hi.max(*c);
        }
        let margin = self.spacing * 0.3;
        let inside = |x: f32, z: f32| {
            (0..n).all(|i| {
                let (a, b) = (corners[i], corners[(i + 1) % n]);
                let len = ((b.x - a.x).powi(2) + (b.z - a.z).powi(2)).sqrt().max(1e-6);
                // Counter-clockwise seen from above: inside is where this is negative.
                let area2 = (b.x - a.x) * (z - a.z) - (b.z - a.z) * (x - a.x);
                -area2 / len >= margin
            })
        };
        let mut samples: Vec<Vec3> = Vec::new();
        let mut z = lo.z + self.spacing * 0.5;
        while z < hi.z {
            let mut x = lo.x + self.spacing * 0.5;
            while x < hi.x {
                if inside(x, z)
                    && let Some(h) = self.height(x, z, fan_height(corners, x, z))
                {
                    samples.push(Vec3::new(x, h, z));
                }
                x += self.spacing;
            }
            z += self.spacing;
        }
        if hull.len() == n && samples.iter().all(|s| (fan_height(corners, s.x, s.z) - s.y).abs() <= self.max_error) {
            return None;
        }
        let mut points = hull;
        let mut tris = delaunay(&points);
        for _ in 0..MAX_INSIDE_POINTS {
            let mut worst: Option<(f32, usize)> = None;
            for (k, s) in samples.iter().enumerate() {
                let err = height_in(&points, &tris, s.x, s.z).map_or(f32::INFINITY, |h| (h - s.y).abs());
                if err > self.max_error && worst.is_none_or(|w| err > w.0) {
                    worst = Some((err, k));
                }
            }
            let Some((_, k)) = worst else { break };
            let s = samples.swap_remove(k);
            if points.iter().any(|p| (p.x - s.x).abs() < 1e-4 && (p.z - s.z).abs() < 1e-4) {
                continue;
            }
            points.push(s);
            tris = delaunay(&points);
        }
        (!tris.is_empty()).then_some((points, tris))
    }
}

/// The height of the triangulation `tris` over `points` at (x, z).
fn height_in(points: &[Vec3], tris: &[[usize; 3]], x: f32, z: f32) -> Option<f32> {
    tris.iter().find_map(|t| tri_height(points[t[0]], points[t[1]], points[t[2]], x, z))
}

/// A circumcircle: center and squared radius.
struct Circle {
    tri: [usize; 3],
    center: DVec2,
    r2: f64,
}

fn circle(tri: [usize; 3], p: &[DVec2]) -> Option<Circle> {
    let (a, b, c) = (p[tri[0]], p[tri[1]], p[tri[2]]);
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    if d.abs() < 1e-10 {
        return None;
    }
    let (la, lb, lc) = (a.length_squared(), b.length_squared(), c.length_squared());
    let center = DVec2::new(
        (la * (b.y - c.y) + lb * (c.y - a.y) + lc * (a.y - b.y)) / d,
        (la * (c.x - b.x) + lb * (a.x - c.x) + lc * (b.x - a.x)) / d,
    );
    Some(Circle { tri, center, r2: (a - center).length_squared() })
}

/// Bowyer–Watson Delaunay triangulation of `points` seen from above.
pub(super) fn delaunay(points: &[Vec3]) -> Vec<[usize; 3]> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let mid = points.iter().fold(DVec2::ZERO, |s, p| s + DVec2::new(p.x as f64, p.z as f64)) / n as f64;
    let mut p: Vec<DVec2> = points.iter().map(|q| DVec2::new(q.x as f64, q.z as f64) - mid).collect();
    let r = p.iter().map(|q| q.length()).fold(1e-3, f64::max);
    let big = r * 1000.0;
    // A triangle round everything (taken out at the end).
    p.extend([DVec2::new(-big, -big), DVec2::new(big, -big), DVec2::new(0.0, big)]);
    let mut tris: Vec<Circle> = circle([n, n + 1, n + 2], &p).into_iter().collect();
    for i in 0..n {
        let q = p[i];
        let mut bad: Vec<[usize; 3]> = Vec::new();
        tris.retain(|t| {
            let inside = (q - t.center).length_squared() < t.r2;
            if inside {
                bad.push(t.tri);
            }
            !inside
        });
        // The hole's outline: edges of exactly one bad triangle.
        let mut edges: Vec<(usize, usize)> = Vec::new();
        for t in &bad {
            for e in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                match edges.iter().position(|f| (f.0 == e.1 && f.1 == e.0) || *f == e) {
                    Some(k) => {
                        edges.swap_remove(k);
                    }
                    None => edges.push(e),
                }
            }
        }
        for (a, b) in edges {
            if let Some(c) = circle([a, b, i], &p) {
                tris.push(c);
            }
        }
    }
    tris.into_iter().map(|t| t.tri).filter(|t| t.iter().all(|k| *k < n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delaunay_covers_a_square_with_a_middle_point() {
        let pts = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 2.0), Vec3::new(2.0, 0.0, 2.0), Vec3::new(2.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0)];
        let tris = delaunay(&pts);
        assert_eq!(tris.len(), 4, "{tris:?}");
        // The middle point's height is found inside.
        assert!((height_in(&pts, &tris, 1.0, 1.0).unwrap() - 1.0).abs() < 1e-4);
        assert!((height_in(&pts, &tris, 0.5, 1.0).unwrap() - 0.5).abs() < 1e-4);
    }
}
