//! Queries on a baked mesh: the nearest point on it, paths (A* over the
//! polygons and the off-mesh links, with area costs, then the funnel
//! algorithm for the straightest line through their portals), raycasts
//! along it and moves that stay on it.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, VecDeque};

use bevy::math::{Vec2, Vec3};

use super::{AREA_JUMP, AREA_NOT_WALKABLE, MAX_AREAS, NavMeshData, OffMeshLink};

/// A point on the mesh and the polygon it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavPoint {
    pub poly: u32,
    pub point: Vec3,
}

/// What [`NavMeshData::raycast`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavRayHit {
    /// The mesh's edge is in the way: the ray stops at `point`.
    pub blocked: bool,
    /// Where it stopped (the end when not blocked), on the mesh.
    pub point: Vec3,
    /// The edge's normal (flat, pointing back at the ray); zero when not blocked.
    pub normal: Vec3,
    /// How far it went (seen from above).
    pub distance: f32,
}

/// Which areas a path may cross and what a meter of each costs (Unity's
/// NavMeshQueryFilter: area costs and an area mask).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavFilter {
    /// Cost per meter of each area (at least 1 from the project's settings).
    pub costs: [f32; MAX_AREAS],
    /// Bits of the areas never crossed (Not Walkable's always).
    pub excluded: u32,
}

impl Default for NavFilter {
    fn default() -> Self {
        let mut costs = [1.0; MAX_AREAS];
        costs[AREA_JUMP as usize] = 2.0;
        Self { costs, excluded: 1 << AREA_NOT_WALKABLE }
    }
}

impl NavFilter {
    pub fn cost(&self, area: u8) -> f32 {
        self.costs.get(area as usize).copied().unwrap_or(1.0)
    }

    pub fn allows(&self, area: u8) -> bool {
        (area as usize) < MAX_AREAS && self.excluded & (1 << area) == 0
    }

    /// The same, also never crossing the areas whose bits are in `mask`.
    pub fn excluding(&self, mask: u32) -> Self {
        Self { excluded: self.excluded | mask, ..*self }
    }
}

/// An off-mesh link a path crosses: from `points[index]` to `points[index + 1]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavPathLink {
    pub index: usize,
    /// The link (its `start` / `end` are where this path crosses it).
    pub link: OffMeshLink,
}

/// A path: its corners from start to end, and the off-mesh links between them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavPath {
    pub points: Vec<Vec3>,
    pub links: Vec<NavPathLink>,
}

impl NavPath {
    pub fn length(&self) -> f32 {
        self.points.windows(2).map(|w| w[0].distance(w[1])).sum()
    }

    /// The link that starts at corner `corner`, if one does.
    pub fn link_at(&self, corner: usize) -> Option<&NavPathLink> {
        self.links.iter().find(|l| l.index == corner)
    }
}

/// How a path leaves one polygon of its corridor for the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NavStep {
    /// Through the portal `links[k]` of the polygon.
    Portal(usize),
    /// Over an off-mesh link (an index into the baked links, then the extra
    /// ones), from its end back to its start when `reversed`.
    Link { link: usize, reversed: bool },
}

/// The polygons a path crosses and, for each but the last, how it leaves it.
#[derive(Clone, Debug, PartialEq)]
pub struct NavCorridor {
    pub polys: Vec<u32>,
    pub steps: Vec<NavStep>,
}

fn xz(v: Vec3) -> Vec2 {
    Vec2::new(v.x, v.z)
}

/// Twice the signed area of `a`, `b`, `c` seen from above (y up): negative
/// when `c` is to the left of the way from `a` to `b`, positive to the right.
pub(crate) fn area2(a: Vec3, b: Vec3, c: Vec3) -> f32 {
    (b.x - a.x) * (c.z - a.z) - (b.z - a.z) * (c.x - a.x)
}

/// `p` is inside the convex polygon `pts` seen from above (edges included).
pub(crate) fn contains_xz(pts: &[Vec3], p: Vec3) -> bool {
    let n = pts.len();
    if n < 3 {
        return false;
    }
    let (mut pos, mut neg) = (false, false);
    for i in 0..n {
        let a = area2(pts[i], pts[(i + 1) % n], p);
        if a > 1e-5 {
            pos = true;
        } else if a < -1e-5 {
            neg = true;
        }
    }
    !(pos && neg)
}

/// The height of triangle `a b c` above (x, z), when (x, z) is inside it.
pub(crate) fn tri_height(a: Vec3, b: Vec3, c: Vec3, x: f32, z: f32) -> Option<f32> {
    let v0 = Vec2::new(c.x - a.x, c.z - a.z);
    let v1 = Vec2::new(b.x - a.x, b.z - a.z);
    let v2 = Vec2::new(x - a.x, z - a.z);
    let (d00, d01, d02, d11, d12) = (v0.dot(v0), v0.dot(v1), v0.dot(v2), v1.dot(v1), v1.dot(v2));
    let denom = d00 * d11 - d01 * d01;
    if denom.abs() < 1e-12 {
        return None;
    }
    let u = (d11 * d02 - d01 * d12) / denom;
    let v = (d00 * d12 - d01 * d02) / denom;
    let eps = 1e-3;
    (u >= -eps && v >= -eps && u + v <= 1.0 + eps).then(|| a.y + (c.y - a.y) * u + (b.y - a.y) * v)
}

/// The height over (x, z) of the polygon `pts` from its corners (a fan of
/// triangles from the first).
pub(crate) fn fan_height(pts: &[Vec3], x: f32, z: f32) -> f32 {
    for i in 1..pts.len().saturating_sub(1) {
        if let Some(y) = tri_height(pts[0], pts[i], pts[i + 1], x, z) {
            return y;
        }
    }
    pts.iter().map(|p| p.y).sum::<f32>() / pts.len().max(1) as f32
}

/// The point of segment `a b` nearest to `p` seen from above (its height
/// interpolated along the segment).
pub(crate) fn closest_on_segment(a: Vec3, b: Vec3, p: Vec3) -> Vec3 {
    let ab = xz(b) - xz(a);
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 { ((xz(p) - xz(a)).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    a.lerp(b, t)
}

/// An A* queue entry (lowest estimate first).
#[derive(PartialEq)]
struct Open {
    f: f32,
    poly: usize,
}

impl Eq for Open {}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.total_cmp(&self.f).then_with(|| other.poly.cmp(&self.poly))
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl NavMeshData {
    /// Polygon `poly`'s corners.
    pub fn points(&self, poly: usize) -> Vec<Vec3> {
        self.polygons[poly].vertices.iter().map(|&i| self.vertices[i as usize]).collect()
    }

    pub fn poly_center(&self, poly: usize) -> Vec3 {
        let vs = &self.polygons[poly].vertices;
        let sum: Vec3 = vs.iter().map(|&i| self.vertices[i as usize]).sum();
        sum / vs.len().max(1) as f32
    }

    pub(crate) fn poly_bounds(&self, poly: usize) -> (Vec3, Vec3) {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for &i in &self.polygons[poly].vertices {
            let v = self.vertices[i as usize];
            lo = lo.min(v);
            hi = hi.max(v);
        }
        for t in &self.polygons[poly].detail {
            for &k in t {
                if let Some(v) = self.detail_vertices.get(k as usize) {
                    lo.y = lo.y.min(v.y);
                    hi.y = hi.y.max(v.y);
                }
            }
        }
        (lo, hi)
    }

    /// Polygon `poly`'s area seen from above.
    pub(crate) fn poly_area_xz(&self, poly: usize) -> f32 {
        let pts = self.points(poly);
        let n = pts.len();
        let mut a = 0.0;
        for i in 0..n {
            let j = (i + 1) % n;
            a += pts[i].x * pts[j].z - pts[j].x * pts[i].z;
        }
        (a * 0.5).abs()
    }

    /// The ground's height in polygon `poly` over (x, z): its detail
    /// triangles, else its corners.
    pub fn poly_height(&self, poly: usize, x: f32, z: f32) -> f32 {
        let p = &self.polygons[poly];
        for t in &p.detail {
            let v = |k: u32| self.detail_vertices.get(k as usize).copied();
            if let (Some(a), Some(b), Some(c)) = (v(t[0]), v(t[1]), v(t[2]))
                && let Some(y) = tri_height(a, b, c, x, z)
            {
                return y;
            }
        }
        fan_height(&self.points(poly), x, z)
    }

    /// The point of polygon `poly` nearest to `p` seen from above, on its surface.
    pub(crate) fn closest_on_poly(&self, poly: usize, p: Vec3) -> Vec3 {
        let pts = self.points(poly);
        if contains_xz(&pts, p) {
            return Vec3::new(p.x, self.poly_height(poly, p.x, p.z), p.z);
        }
        let n = pts.len();
        let mut best = (f32::INFINITY, pts[0]);
        for i in 0..n {
            let q = closest_on_segment(pts[i], pts[(i + 1) % n], p);
            let d = xz(q).distance_squared(xz(p));
            if d < best.0 {
                best = (d, q);
            }
        }
        let q = best.1;
        Vec3::new(q.x, self.poly_height(poly, q.x, q.z), q.z)
    }

    /// The search box (half size) queries use to find the mesh near a point:
    /// a few agent radii across, an agent height up and down.
    pub fn query_extent(&self) -> Vec3 {
        let r = (self.settings.agent_radius * 4.0).max(2.0);
        Vec3::new(r, self.settings.agent_height.max(2.0), r)
    }

    /// The point on the mesh nearest to `p`, among the polygons inside the
    /// box of half size `extent` around it (Unity's NavMesh.SamplePosition).
    pub fn nearest_point(&self, p: Vec3, extent: Vec3) -> Option<NavPoint> {
        self.nearest_point_where(p, extent, |_| true)
    }

    /// [`Self::nearest_point`] among the polygons `keep` says yes to.
    pub fn nearest_point_where(&self, p: Vec3, extent: Vec3, keep: impl Fn(&super::NavPoly) -> bool) -> Option<NavPoint> {
        let (lo, hi) = (p - extent.abs(), p + extent.abs());
        let mut best: Option<(f32, NavPoint)> = None;
        for poly in 0..self.polygons.len() {
            if !keep(&self.polygons[poly]) {
                continue;
            }
            let (bmin, bmax) = self.poly_bounds(poly);
            if bmax.x < lo.x || bmin.x > hi.x || bmax.y < lo.y || bmin.y > hi.y || bmax.z < lo.z || bmin.z > hi.z {
                continue;
            }
            let q = self.closest_on_poly(poly, p);
            let d = q.distance_squared(p);
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, NavPoint { poly: poly as u32, point: q }));
            }
        }
        best.map(|b| b.1)
    }

    /// `p` is on the mesh: inside a polygon seen from above, at most half
    /// an agent height (or a step) above or below it.
    pub fn is_on_mesh(&self, p: Vec3) -> bool {
        let tolerance = (self.settings.agent_height * 0.5).max(self.settings.step_height);
        (0..self.polygons.len()).any(|poly| {
            let (bmin, bmax) = self.poly_bounds(poly);
            if p.x < bmin.x - 1e-4 || p.x > bmax.x + 1e-4 || p.z < bmin.z - 1e-4 || p.z > bmax.z + 1e-4 {
                return false;
            }
            contains_xz(&self.points(poly), p) && (self.poly_height(poly, p.x, p.z) - p.y).abs() <= tolerance
        })
    }

    /// The mesh's height under `p` in polygon `poly`.
    pub fn height_at(&self, poly: usize, p: Vec3) -> f32 {
        self.poly_height(poly, p.x, p.z)
    }

    /// A path from `from` to `to`: its corners, both ends included (snapped
    /// onto the mesh). None when either end is far from the mesh or `to`
    /// can't be reached from `from`. The bake's off-mesh links count.
    pub fn find_path(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        self.find_path_with(from, to, &[], &NavFilter::default()).map(|p| p.points)
    }

    /// A path over this mesh, its off-mesh links and the `extra` ones (the
    /// scene's NavMeshLinks), with `filter`'s area costs and excluded areas.
    pub fn find_path_with(&self, from: Vec3, to: Vec3, extra: &[OffMeshLink], filter: &NavFilter) -> Option<NavPath> {
        let ext = self.query_extent();
        let allowed = |p: &super::NavPoly| filter.allows(p.area);
        let start = self.nearest_point_where(from, ext, allowed)?;
        let end = self.nearest_point_where(to, ext, allowed)?;
        let corridor = self.corridor_with(start, end, extra, filter)?;
        Some(self.straight_path_with(&corridor, start.point, end.point, extra))
    }

    /// The `i`th off-mesh link: the bake's first, then `extra`.
    fn off_link<'a>(&'a self, extra: &'a [OffMeshLink], i: usize) -> Option<&'a OffMeshLink> {
        let baked = self.off_mesh_links.len();
        if i < baked { self.off_mesh_links.get(i) } else { extra.get(i - baked) }
    }

    /// The polygons from `start` to `end` without off-mesh links or costs
    /// (A*: the cost runs through the portals' midpoints).
    pub fn corridor(&self, start: NavPoint, end: NavPoint) -> Option<NavCorridor> {
        self.corridor_with(start, end, &[], &NavFilter::default())
    }

    /// The polygons from `start` to `end` (A*: the cost runs through the
    /// portals' midpoints and the links' ends, each piece times the area's
    /// cost; the estimate is the straight distance left, as every cost is at
    /// least 1).
    pub fn corridor_with(&self, start: NavPoint, end: NavPoint, extra: &[OffMeshLink], filter: &NavFilter) -> Option<NavCorridor> {
        let n = self.polygons.len();
        let (s, goal) = (start.poly as usize, end.poly as usize);
        if s >= n || goal >= n {
            return None;
        }
        // The off-mesh links leaving each polygon (link index, crossed backwards).
        let mut leaving: HashMap<usize, Vec<(usize, bool)>> = HashMap::new();
        for i in 0..self.off_mesh_links.len() + extra.len() {
            let Some(l) = self.off_link(extra, i) else { continue };
            let (a, b) = (l.start_poly as usize, l.end_poly as usize);
            if a >= n || b >= n || a == b || !filter.allows(l.area) || l.start.distance_squared(l.end) < 1e-6 {
                continue;
            }
            leaving.entry(a).or_default().push((i, false));
            if l.bidirectional {
                leaving.entry(b).or_default().push((i, true));
            }
        }
        let mut g = vec![f32::INFINITY; n];
        let mut entry = vec![Vec3::ZERO; n];
        let mut parent: Vec<Option<(u32, NavStep)>> = vec![None; n];
        let mut closed = vec![false; n];
        let mut open = BinaryHeap::new();
        g[s] = 0.0;
        entry[s] = start.point;
        open.push(Open { f: start.point.distance(end.point), poly: s });
        while let Some(Open { poly, .. }) = open.pop() {
            if closed[poly] {
                continue;
            }
            closed[poly] = true;
            if poly == goal {
                let mut polys = vec![goal as u32];
                let mut steps = Vec::new();
                let mut cur = goal;
                while let Some((p, step)) = parent[cur] {
                    polys.push(p);
                    steps.push(step);
                    cur = p as usize;
                }
                polys.reverse();
                steps.reverse();
                return Some(NavCorridor { polys, steps });
            }
            let here_cost = filter.cost(self.polygons[poly].area);
            let mut relax = |nb: usize, at: Vec3, extra_cost: f32, step: NavStep, open: &mut BinaryHeap<Open>| {
                if closed[nb] || !filter.allows(self.polygons[nb].area) {
                    return;
                }
                let mut cost = g[poly] + entry[poly].distance(at) * here_cost + extra_cost;
                let estimate = if nb == goal {
                    cost += at.distance(end.point) * filter.cost(self.polygons[nb].area);
                    0.0
                } else {
                    at.distance(end.point)
                };
                if cost < g[nb] {
                    g[nb] = cost;
                    entry[nb] = at;
                    parent[nb] = Some((poly as u32, step));
                    open.push(Open { f: cost + estimate, poly: nb });
                }
            };
            for (li, link) in self.polygons[poly].links.iter().enumerate() {
                let nb = link.to as usize;
                if nb >= n {
                    continue;
                }
                relax(nb, (link.a + link.b) * 0.5, 0.0, NavStep::Portal(li), &mut open);
            }
            if let Some(out) = leaving.get(&poly) {
                for &(i, reversed) in out {
                    let Some(l) = self.off_link(extra, i) else { continue };
                    let (from, to, nb) = if reversed { (l.end, l.start, l.start_poly) } else { (l.start, l.end, l.end_poly) };
                    // Walk to the link's start, cross it, carry on from its end.
                    let crossing = l.cost(filter);
                    let before = g[poly] + entry[poly].distance(from) * here_cost + crossing;
                    let nb = nb as usize;
                    if closed[nb] || !filter.allows(self.polygons[nb].area) {
                        continue;
                    }
                    let mut cost = before;
                    let estimate = if nb == goal {
                        cost += to.distance(end.point) * filter.cost(self.polygons[nb].area);
                        0.0
                    } else {
                        to.distance(end.point)
                    };
                    if cost < g[nb] {
                        g[nb] = cost;
                        entry[nb] = to;
                        parent[nb] = Some((poly as u32, NavStep::Link { link: i, reversed }));
                        open.push(Open { f: cost + estimate, poly: nb });
                    }
                }
            }
        }
        None
    }

    /// The straightest path through a corridor without off-mesh links (the
    /// funnel / string-pulling algorithm): `from`, the portal corners it
    /// bends around, `to`.
    pub fn straight_path(&self, corridor: &NavCorridor, from: Vec3, to: Vec3) -> Vec<Vec3> {
        self.straight_path_with(corridor, from, to, &[]).points
    }

    /// Where a path crosses link `l` from `from` (its start side) to `to`:
    /// the middle, or for a wide link the place along its width nearest to
    /// `toward` (where the path comes from), when both ends stay on their polygons.
    fn crossing(&self, from: Vec3, to: Vec3, from_poly: usize, to_poly: usize, width: f32, toward: Vec3) -> (Vec3, Vec3) {
        if width <= 0.0 {
            return (from, to);
        }
        let side = Vec2::new(-(to.z - from.z), to.x - from.x).normalize_or_zero();
        let s = (xz(toward) - xz(from)).dot(side).clamp(-width * 0.5, width * 0.5);
        let offset = Vec3::new(side.x * s, 0.0, side.y * s);
        let (a, b) = (from + offset, to + offset);
        let fits = |p: Vec3, poly: usize| poly < self.polygons.len() && contains_xz(&self.points(poly), p);
        if fits(a, from_poly) && fits(b, to_poly) {
            (Vec3::new(a.x, self.poly_height(from_poly, a.x, a.z), a.z), Vec3::new(b.x, self.poly_height(to_poly, b.x, b.z), b.z))
        } else {
            (from, to)
        }
    }

    /// The straightest path through a corridor, its off-mesh links included:
    /// the funnel runs from `from` to the first link's start, then from its
    /// end to the next link's start, ... to `to`.
    pub fn straight_path_with(&self, corridor: &NavCorridor, from: Vec3, to: Vec3, extra: &[OffMeshLink]) -> NavPath {
        let mut path = NavPath::default();
        let mut lefts = vec![from];
        let mut rights = vec![from];
        let mut seg_start = from;
        for (i, step) in corridor.steps.iter().enumerate() {
            let poly = corridor.polys[i] as usize;
            match *step {
                NavStep::Portal(li) => {
                    let link = self.polygons[poly].links[li];
                    let center = self.poly_center(poly);
                    let mid = (link.a + link.b) * 0.5;
                    // Seen from inside the polygon looking through the portal.
                    if area2(center, mid, link.a) < 0.0 {
                        lefts.push(link.a);
                        rights.push(link.b);
                    } else {
                        lefts.push(link.b);
                        rights.push(link.a);
                    }
                }
                NavStep::Link { link, reversed } => {
                    let Some(l) = self.off_link(extra, link).copied() else { continue };
                    let (a, b, pa, pb) =
                        if reversed { (l.end, l.start, l.end_poly, l.start_poly) } else { (l.start, l.end, l.start_poly, l.end_poly) };
                    let (a, b) = self.crossing(a, b, pa as usize, pb as usize, l.width, seg_start);
                    lefts.push(a);
                    rights.push(a);
                    append(&mut path.points, funnel(&lefts, &rights));
                    let index = path.points.len() - 1;
                    path.points.push(b);
                    path.links.push(NavPathLink { index, link: OffMeshLink { start: a, end: b, ..l } });
                    lefts = vec![b];
                    rights = vec![b];
                    seg_start = b;
                }
            }
        }
        lefts.push(to);
        rights.push(to);
        append(&mut path.points, funnel(&lefts, &rights));
        path
    }

    /// Walk the mesh from `from` toward `to` (seen from above) until an edge
    /// without a neighbour is in the way (Unity's NavMesh.Raycast). None
    /// when `from` isn't near the mesh.
    pub fn raycast(&self, from: Vec3, to: Vec3) -> Option<NavRayHit> {
        let start = self.nearest_point(from, self.query_extent())?;
        let s = start.point;
        let d = xz(to) - xz(s);
        let total = d.length();
        let mut poly = start.poly as usize;
        let mut prev: Option<usize> = None;
        let mut t_cur = 0.0f32;
        for _ in 0..=self.polygons.len() {
            let pts = self.points(poly);
            let center = xz(self.poly_center(poly));
            let n = pts.len();
            let mut t_exit = f32::INFINITY;
            let mut exit_normal = Vec2::ZERO;
            for i in 0..n {
                let (a, b) = (xz(pts[i]), xz(pts[(i + 1) % n]));
                let edge = b - a;
                let mut normal = Vec2::new(edge.y, -edge.x);
                if normal.dot(center - a) > 0.0 {
                    normal = -normal;
                }
                let denom = normal.dot(d);
                if denom <= 1e-9 {
                    continue;
                }
                let t = normal.dot(a - xz(s)) / denom;
                if t < t_exit {
                    t_exit = t;
                    exit_normal = normal;
                }
            }
            if t_exit >= 1.0 || total <= 1e-6 {
                let end = Vec3::new(to.x, self.poly_height(poly, to.x, to.z), to.z);
                return Some(NavRayHit { blocked: false, point: end, normal: Vec3::ZERO, distance: total });
            }
            let t = t_exit.max(t_cur);
            let x = xz(s) + d * t;
            let at = Vec3::new(x.x, 0.0, x.y);
            // Through a portal that contains the exit point, if any.
            let next = self.polygons[poly].links.iter().find(|l| {
                Some(l.to as usize) != prev && xz(closest_on_segment(l.a, l.b, at)).distance_squared(x) < 1e-6
            });
            match next {
                Some(l) => {
                    prev = Some(poly);
                    poly = l.to as usize;
                    t_cur = t;
                }
                None => {
                    let point = Vec3::new(x.x, self.poly_height(poly, x.x, x.y), x.y);
                    let normal = (-exit_normal).normalize_or_zero();
                    return Some(NavRayHit { blocked: true, point, normal: Vec3::new(normal.x, 0.0, normal.y), distance: total * t });
                }
            }
        }
        None
    }

    /// Move from `start` toward `target` staying on the mesh: the reachable
    /// point nearest to the target among the polygons around (sliding along
    /// walls; Detour's moveAlongSurface). Agents use it every frame.
    pub fn move_along(&self, start: NavPoint, target: Vec3) -> NavPoint {
        const MAX_VISITED: usize = 48;
        let radius = xz(target).distance(xz(start.point)) + self.settings.cell_size * 2.0 + 0.05;
        let mut visited: Vec<u32> = vec![start.poly];
        let mut queue: VecDeque<u32> = VecDeque::from([start.poly]);
        let mut best = (f32::INFINITY, start);
        while let Some(poly) = queue.pop_front() {
            let Some(p) = self.polygons.get(poly as usize) else { continue };
            let q = self.closest_on_poly(poly as usize, target);
            // Seen from above first; between stacked floors, the one at the start's height.
            let dy = (q.y - start.point.y) * 0.1;
            let cost = xz(q).distance_squared(xz(target)) + dy * dy;
            if cost < best.0 {
                best = (cost, NavPoint { poly, point: q });
            }
            for link in &p.links {
                if visited.len() >= MAX_VISITED || visited.contains(&link.to) {
                    continue;
                }
                let near = closest_on_segment(link.a, link.b, start.point);
                if xz(near).distance(xz(start.point)) <= radius {
                    visited.push(link.to);
                    queue.push_back(link.to);
                }
            }
        }
        best.1
    }

    /// Where `p` is on the mesh near polygon `hint` (its neighbourhood first,
    /// then the whole mesh): for agents that keep track of their polygon.
    pub fn locate(&self, hint: Option<u32>, p: Vec3) -> Option<NavPoint> {
        if let Some(h) = hint.filter(|h| (*h as usize) < self.polygons.len()) {
            let here = self.move_along(NavPoint { poly: h, point: Vec3::new(p.x, self.height_at(h as usize, p), p.z) }, p);
            if xz(here.point).distance_squared(xz(p)) < 1e-6 {
                return Some(here);
            }
        }
        self.nearest_point(p, self.query_extent())
    }
}

/// Add a funnel's corners to a path (its first one when the path doesn't
/// already end there).
fn append(path: &mut Vec<Vec3>, corners: Vec<Vec3>) {
    for p in corners {
        if path.last().is_none_or(|l| l.distance_squared(p) > 1e-8) {
            path.push(p);
        }
    }
}

/// The funnel algorithm (Mikko Mononen's "simple stupid funnel"): portals
/// as (left, right) pairs seen walking along the corridor, the first and
/// last being the start and end points.
pub(crate) fn funnel(lefts: &[Vec3], rights: &[Vec3]) -> Vec<Vec3> {
    let n = lefts.len();
    let mut path = vec![lefts[0]];
    if n < 2 {
        return path;
    }
    let same = |a: Vec3, b: Vec3| xz(a).distance_squared(xz(b)) < 1e-8;
    let push = |path: &mut Vec<Vec3>, p: Vec3| {
        if path.last().is_none_or(|l| l.distance_squared(p) > 1e-8) {
            path.push(p);
        }
    };
    let mut apex = lefts[0];
    let (mut left, mut right) = (lefts[0], rights[0]);
    let (mut left_i, mut right_i) = (0usize, 0usize);
    let mut i = 1;
    while i < n {
        let (l, r) = (lefts[i], rights[i]);
        // The right side narrows the funnel.
        if area2(apex, right, r) <= 0.0 {
            if same(apex, right) || area2(apex, left, r) > 0.0 {
                right = r;
                right_i = i;
            } else {
                // It crossed the left side: the left corner is a bend.
                push(&mut path, left);
                apex = left;
                let apex_i = left_i;
                (left, right) = (apex, apex);
                (left_i, right_i) = (apex_i, apex_i);
                i = apex_i + 1;
                continue;
            }
        }
        // The left side narrows the funnel.
        if area2(apex, left, l) >= 0.0 {
            if same(apex, left) || area2(apex, right, l) < 0.0 {
                left = l;
                left_i = i;
            } else {
                push(&mut path, right);
                apex = right;
                let apex_i = right_i;
                (left, right) = (apex, apex);
                (left_i, right_i) = (apex_i, apex_i);
                i = apex_i + 1;
                continue;
            }
        }
        i += 1;
    }
    push(&mut path, lefts[n - 1]);
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_funnel_bends_around_the_inner_corner_only() {
        let p = |x: f32, z: f32| Vec3::new(x, 0.0, z);
        // Walking +x through a portal at x = 1 from z = -1 (left) to z = 1 (right).
        let start = p(0.0, 0.0);
        let straight = funnel(&[start, p(1.0, -1.0), p(2.0, 0.5)], &[start, p(1.0, 1.0), p(2.0, 0.5)]);
        assert_eq!(straight, vec![start, p(2.0, 0.5)]);
        // The end is far to the right (+z): the path bends around the portal's right end.
        let bent = funnel(&[start, p(1.0, -1.0), p(2.0, 3.0)], &[start, p(1.0, 1.0), p(2.0, 3.0)]);
        assert_eq!(bent, vec![start, p(1.0, 1.0), p(2.0, 3.0)]);
    }

    #[test]
    fn filters_cost_and_exclude_areas() {
        let f = NavFilter::default();
        assert_eq!(f.cost(AREA_JUMP), 2.0);
        assert!(f.allows(0) && !f.allows(AREA_NOT_WALKABLE));
        let g = f.excluding(1 << 4);
        assert!(!g.allows(4) && g.allows(3));
        assert!(!f.allows(40), "no such area");
    }
}
