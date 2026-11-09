//! The bake's polygons, Recast's way (rcBuildRegionsMonotone, rcBuildContours,
//! rcBuildPolyMesh):
//!
//! 1. **Regions**: the walkable cells are swept row by row into monotone
//!    regions of one area each. A row's run of cells joins the region below
//!    it when it touches only that region and is the only run that does, so
//!    a region is one run per row: it never has holes.
//! 2. **Contours**: each region's outline is walked along its cells' edges
//!    and simplified: corners where the neighbour changes stay, wall and
//!    area edges get points back until no cell edge is more than
//!    [`MAX_EDGE_ERROR`] cells from the line, and wall edges longer than
//!    [`MAX_EDGE_LENGTH`] are split. Edges between regions are straight
//!    lines between the same two corners on both sides, so they match.
//! 3. **Polygons**: each outline is cut into triangles (ear clipping) and
//!    triangles are merged into convex polygons of up to [`MAX_POLY_VERTS`]
//!    corners (longest shared edge first). Unlike Recast this also merges
//!    across regions of the same area, so open ground ends up as a few big
//!    polygons whatever the sweep did. Corners left on a straight line by a
//!    merge go when no other polygon uses them.
//! 4. **Portals**: edges two polygons share.

use std::collections::HashMap;

use bevy::math::Vec3;

use super::bake::{Compact, DX, DZ};
use super::{NavLink, NavMeshBuildSettings, NavMeshData, NavPoly};

/// Polygons have at most this many corners (Recast's and Unity's default).
pub(super) const MAX_POLY_VERTS: usize = 6;
/// How far (in cells) a simplified outline may stray from the cells' edges
/// (Recast's edgeMaxError default, 1.3 voxels).
pub(super) const MAX_EDGE_ERROR: f32 = 1.3;
/// Wall edges longer than this (meters) are split (Recast's edgeMaxLen default).
pub(super) const MAX_EDGE_LENGTH: f32 = 12.0;

/// A corner of an outline: grid corner coordinates and the surface height there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Corner {
    x: i32,
    z: i32,
    y: f32,
}

/// One region's simplified outline.
struct Contour {
    corners: Vec<Corner>,
    area: u8,
    island: u32,
}

/// A point of a region's outline before simplification.
#[derive(Clone, Copy, Debug)]
struct RawPoint {
    x: i32,
    z: i32,
    y: f32,
    /// The region across the cell edge that starts here (None: a wall, a
    /// drop or the eroded border).
    neighbour: Option<u32>,
    /// The cell across has another area.
    area_border: bool,
}

/// Build the polygons of the walkable cells (`islands`: each kept cell's
/// island) into `out`: vertices, polygons with their area and island, portals.
pub(super) fn build(chf: &Compact, islands: &[Option<u32>], settings: &NavMeshBuildSettings, out: &mut NavMeshData) {
    let regions = partition(chf, islands);
    let contours = contours(chf, islands, &regions);
    let mut mesh = PolyBuilder::new(settings.cell_height * 2.0 + 1e-4);
    for c in &contours {
        mesh.add_contour(c);
    }
    mesh.merge();
    mesh.write(chf, out);
}

fn usable(chf: &Compact, islands: &[Option<u32>], i: u32) -> bool {
    chf.walkable[i as usize] && islands[i as usize].is_some()
}

// ---------------------------------------------------------------------------
// 1. Monotone regions
// ---------------------------------------------------------------------------

/// What a row's run touches in the row before it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Below {
    Nothing,
    One(u32),
    /// Several regions: it starts a region of its own.
    Several,
}

struct Sweep {
    below: Below,
    /// Its cells that touch the region below.
    touches: u32,
    id: u32,
}

/// Recast's rcBuildRegionsMonotone: a region id per kept cell.
fn partition(chf: &Compact, islands: &[Option<u32>]) -> Vec<Option<u32>> {
    let n = chf.cells.len();
    let mut region: Vec<Option<u32>> = vec![None; n];
    // The run each cell of the current row is in (only read for this row's cells).
    let mut sweep_of: Vec<usize> = vec![0; n];
    let mut sweeps: Vec<Sweep> = Vec::new();
    // Per region of the row before: how many of this row's cells touch it.
    let mut touched: HashMap<u32, u32> = HashMap::new();
    let mut row: Vec<u32> = Vec::new();
    let mut next_id = 0u32;
    for z in 0..chf.depth {
        sweeps.clear();
        touched.clear();
        row.clear();
        for x in 0..chf.width {
            for i in chf.column_cells(x, z) {
                if !usable(chf, islands, i) {
                    continue;
                }
                let area = chf.cells[i as usize].area;
                let joins = |k: &u32| usable(chf, islands, *k) && chf.cells[*k as usize].area == area;
                // The cell before it in the row (already in a run), or a new run.
                let s = match chf.link(i, 0).filter(joins) {
                    Some(k) => sweep_of[k as usize],
                    None => {
                        sweeps.push(Sweep { below: Below::Nothing, touches: 0, id: 0 });
                        sweeps.len() - 1
                    }
                };
                // The cell below it (the row before has its regions).
                if let Some(k) = chf.link(i, 3).filter(joins)
                    && let Some(r) = region[k as usize]
                {
                    let sw = &mut sweeps[s];
                    match sw.below {
                        Below::Nothing => {
                            sw.below = Below::One(r);
                            sw.touches += 1;
                            *touched.entry(r).or_default() += 1;
                        }
                        Below::One(b) if b == r => {
                            sw.touches += 1;
                            *touched.entry(r).or_default() += 1;
                        }
                        _ => sw.below = Below::Several,
                    }
                }
                sweep_of[i as usize] = s;
                row.push(i);
            }
        }
        for sw in sweeps.iter_mut() {
            sw.id = match sw.below {
                // The only run touching that region, touching only it: it goes on.
                Below::One(r) if touched.get(&r) == Some(&sw.touches) => r,
                _ => {
                    next_id += 1;
                    next_id - 1
                }
            };
        }
        for &i in &row {
            region[i as usize] = Some(sweeps[sweep_of[i as usize]].id);
        }
    }
    region
}

// ---------------------------------------------------------------------------
// 2. Contours
// ---------------------------------------------------------------------------

/// Every region's outline (Recast's rcBuildContours).
fn contours(chf: &Compact, islands: &[Option<u32>], regions: &[Option<u32>]) -> Vec<Contour> {
    let n = chf.cells.len();
    // Per cell: the directions in which its region ends.
    let mut flags = vec![0u8; n];
    for (i, flag) in flags.iter_mut().enumerate() {
        let Some(r) = regions[i] else { continue };
        let mut same = 0u8;
        for dir in 0..4 {
            if chf.link(i as u32, dir).is_some_and(|k| regions[k as usize] == Some(r)) {
                same |= 1 << dir;
            }
        }
        let open = same ^ 0xf;
        // A lone cell is no outline worth tracing.
        *flag = if open == 0xf { 0 } else { open };
    }
    let max_len = (MAX_EDGE_LENGTH / chf.cs).max(1.0);
    let mut out = Vec::new();
    for z in 0..chf.depth {
        for x in 0..chf.width {
            for i in chf.column_cells(x, z) {
                if flags[i as usize] == 0 {
                    continue;
                }
                let (Some(island), area) = (islands[i as usize], chf.cells[i as usize].area) else { continue };
                let raw = walk_contour(chf, regions, x, z, i, &mut flags);
                if raw.len() < 3 {
                    continue;
                }
                let kept = simplify(&raw, MAX_EDGE_ERROR, max_len);
                let mut corners: Vec<Corner> = kept.iter().map(|&k| Corner { x: raw[k].x, z: raw[k].z, y: raw[k].y }).collect();
                remove_degenerate(&mut corners);
                if corners.len() < 3 {
                    continue;
                }
                // Counter-clockwise seen from above (the polygons' order).
                if signed_area2(&corners) > 0 {
                    corners.reverse();
                }
                out.push(Contour { corners, area, island });
            }
        }
    }
    out
}

/// Twice the outline's signed area (x·z' − x'·z summed): negative is the
/// polygons' winding.
fn signed_area2(c: &[Corner]) -> i64 {
    let n = c.len();
    (0..n)
        .map(|i| {
            let (a, b) = (c[i], c[(i + 1) % n]);
            a.x as i64 * b.z as i64 - b.x as i64 * a.z as i64
        })
        .sum()
}

/// The surface height at the corner between cell `i`, its neighbour in `dir`
/// and the next direction: the highest of the cells around it.
fn corner_height(chf: &Compact, i: u32, dir: usize) -> f32 {
    let dirp = (dir + 1) & 3;
    let cell = |k: u32| chf.cells[k as usize];
    let mut h = cell(i).top;
    if let Some(a) = cell(i).con[dir] {
        h = h.max(cell(a).top);
        if let Some(b) = cell(a).con[dirp] {
            h = h.max(cell(b).top);
        }
    }
    if let Some(c) = cell(i).con[dirp] {
        h = h.max(cell(c).top);
        if let Some(d) = cell(c).con[dir] {
            h = h.max(cell(d).top);
        }
    }
    h
}

/// Walk the outline from cell `i` (at `x`, `z`) round its region, keeping
/// the region on the right, and take its edges out of `flags` (Recast's
/// walkContour).
fn walk_contour(chf: &Compact, regions: &[Option<u32>], mut x: usize, mut z: usize, mut i: u32, flags: &mut [u8]) -> Vec<RawPoint> {
    let mut dir = 0usize;
    while flags[i as usize] & (1 << dir) == 0 {
        dir += 1;
    }
    let (start_dir, start_i) = (dir, i);
    let area = chf.cells[i as usize].area;
    let mut points = Vec::new();
    // Recast's limit: an outline can't be longer than this.
    for _ in 0..40_000 {
        if flags[i as usize] & (1 << dir) != 0 {
            // An edge of the region: its first corner.
            let y = corner_height(chf, i, dir);
            let (mut px, mut pz) = (x as i32, z as i32);
            match dir {
                0 => pz += 1,
                1 => {
                    px += 1;
                    pz += 1;
                }
                2 => px += 1,
                _ => {}
            }
            let across = chf.cells[i as usize].con[dir];
            let neighbour = across.and_then(|k| regions[k as usize]);
            let area_border = across.is_some_and(|k| regions[k as usize].is_some() && chf.cells[k as usize].area != area);
            points.push(RawPoint { x: px, z: pz, y, neighbour, area_border });
            flags[i as usize] &= !(1 << dir);
            dir = (dir + 1) & 3;
        } else {
            // The same region goes on: step over and turn back.
            let Some(k) = chf.link(i, dir) else { break };
            x = (x as i32 + DX[dir]) as usize;
            z = (z as i32 + DZ[dir]) as usize;
            i = k;
            dir = (dir + 3) & 3;
        }
        if i == start_i && dir == start_dir {
            break;
        }
    }
    points
}

/// Squared distance from (x, z) to the segment (ax, az)–(bx, bz).
fn dist_pt_seg2(x: f32, z: f32, ax: f32, az: f32, bx: f32, bz: f32) -> f32 {
    let (pqx, pqz) = (bx - ax, bz - az);
    let (dx, dz) = (x - ax, z - az);
    let d = pqx * pqx + pqz * pqz;
    let t = if d > 0.0 { ((pqx * dx + pqz * dz) / d).clamp(0.0, 1.0) } else { 0.0 };
    let (ex, ez) = (ax + t * pqx - x, az + t * pqz - z);
    ex * ex + ez * ez
}

/// Recast's simplifyContour: the indices of the raw points kept.
fn simplify(pts: &[RawPoint], max_error: f32, max_len: f32) -> Vec<usize> {
    let pn = pts.len();
    let mut kept: Vec<usize> = Vec::new();
    if pts.iter().any(|p| p.neighbour.is_some()) {
        // Where the region (or area) across changes.
        for i in 0..pn {
            let ii = (i + 1) % pn;
            if pts[i].neighbour != pts[ii].neighbour || pts[i].area_border != pts[ii].area_border {
                kept.push(i);
            }
        }
    }
    if kept.is_empty() {
        // Walls all round: start from the lower-left and upper-right points.
        let (mut ll, mut ur) = (0, 0);
        for (i, p) in pts.iter().enumerate() {
            if p.x < pts[ll].x || (p.x == pts[ll].x && p.z < pts[ll].z) {
                ll = i;
            }
            if p.x > pts[ur].x || (p.x == pts[ur].x && p.z > pts[ur].z) {
                ur = i;
            }
        }
        kept.push(ll);
        if ur != ll {
            kept.push(ur);
        }
    }
    // Points back until every raw point of a wall or area edge is close to its line.
    let mut i = 0;
    while i < kept.len() {
        let ii = (i + 1) % kept.len();
        let (ai, bi) = (kept[i], kept[ii]);
        let (a, b) = (pts[ai], pts[bi]);
        // Always walk the segment the same way (lowest x, z first), so the two
        // regions on either side of an area edge pick the same points.
        let (cinc, mut ci, endi, (ax, az, bx, bz)) = if b.x > a.x || (b.x == a.x && b.z > a.z) {
            (1, (ai + 1) % pn, bi, (a.x, a.z, b.x, b.z))
        } else {
            (pn - 1, (bi + pn - 1) % pn, ai, (b.x, b.z, a.x, a.z))
        };
        let mut worst: Option<(f32, usize)> = None;
        if pts[ci].neighbour.is_none() || pts[ci].area_border {
            while ci != endi {
                let d = dist_pt_seg2(pts[ci].x as f32, pts[ci].z as f32, ax as f32, az as f32, bx as f32, bz as f32);
                if worst.is_none_or(|w| d > w.0) {
                    worst = Some((d, ci));
                }
                ci = (ci + cinc) % pn;
            }
        }
        match worst {
            Some((d, k)) if d > max_error * max_error => kept.insert(i + 1, k),
            _ => i += 1,
        }
    }
    // Split wall edges that are too long.
    let mut i = 0;
    while i < kept.len() {
        let ii = (i + 1) % kept.len();
        let (ai, bi) = (kept[i], kept[ii]);
        let (a, b) = (pts[ai], pts[bi]);
        let mut split: Option<usize> = None;
        if pts[(ai + 1) % pn].neighbour.is_none() {
            let (dx, dz) = ((b.x - a.x) as f32, (b.z - a.z) as f32);
            if dx * dx + dz * dz > max_len * max_len {
                let n = if bi < ai { bi + pn - ai } else { bi - ai };
                if n > 1 {
                    split = Some(if b.x > a.x || (b.x == a.x && b.z > a.z) { (ai + n / 2) % pn } else { (ai + n.div_ceil(2)) % pn });
                }
            }
        }
        match split {
            Some(k) => kept.insert(i + 1, k),
            None => i += 1,
        }
    }
    kept
}

/// Drop corners that repeat the next one (seen from above).
fn remove_degenerate(c: &mut Vec<Corner>) {
    let mut i = 0;
    while i < c.len() && c.len() > 1 {
        let ni = (i + 1) % c.len();
        if c[i].x == c[ni].x && c[i].z == c[ni].z {
            c.remove(ni);
            if ni < i {
                i -= 1;
            }
        } else {
            i += 1;
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Triangles (Recast's triangulate)
// ---------------------------------------------------------------------------

type P2 = (i32, i32);

fn area2i(a: P2, b: P2, c: P2) -> i64 {
    (b.0 - a.0) as i64 * (c.1 - a.1) as i64 - (c.0 - a.0) as i64 * (b.1 - a.1) as i64
}

fn left(a: P2, b: P2, c: P2) -> bool {
    area2i(a, b, c) < 0
}

fn left_on(a: P2, b: P2, c: P2) -> bool {
    area2i(a, b, c) <= 0
}

fn collinear(a: P2, b: P2, c: P2) -> bool {
    area2i(a, b, c) == 0
}

/// The segments a–b and c–d cross properly (not at an end).
fn intersect_prop(a: P2, b: P2, c: P2, d: P2) -> bool {
    if collinear(a, b, c) || collinear(a, b, d) || collinear(c, d, a) || collinear(c, d, b) {
        return false;
    }
    (left(a, b, c) ^ left(a, b, d)) && (left(c, d, a) ^ left(c, d, b))
}

/// c is on the segment a–b.
fn between(a: P2, b: P2, c: P2) -> bool {
    if !collinear(a, b, c) {
        return false;
    }
    if a.0 != b.0 { (a.0 <= c.0 && c.0 <= b.0) || (a.0 >= c.0 && c.0 >= b.0) } else { (a.1 <= c.1 && c.1 <= b.1) || (a.1 >= c.1 && c.1 >= b.1) }
}

fn intersect(a: P2, b: P2, c: P2, d: P2) -> bool {
    intersect_prop(a, b, c, d) || between(a, b, c) || between(a, b, d) || between(c, d, a) || between(c, d, b)
}

/// The line from corner i to corner j crosses no edge of the outline.
fn diagonalie(i: usize, j: usize, idx: &[usize], v: &[P2], loose: bool) -> bool {
    let n = idx.len();
    let (d0, d1) = (v[idx[i]], v[idx[j]]);
    for k in 0..n {
        let k1 = (k + 1) % n;
        if k == i || k1 == i || k == j || k1 == j {
            continue;
        }
        let (p0, p1) = (v[idx[k]], v[idx[k1]]);
        if d0 == p0 || d1 == p0 || d0 == p1 || d1 == p1 {
            continue;
        }
        let crosses = if loose { intersect_prop(d0, d1, p0, p1) } else { intersect(d0, d1, p0, p1) };
        if crosses {
            return false;
        }
    }
    true
}

/// The line from corner i to corner j leaves i into the outline's inside.
fn in_cone(i: usize, j: usize, idx: &[usize], v: &[P2], loose: bool) -> bool {
    let n = idx.len();
    let (pi, pj) = (v[idx[i]], v[idx[j]]);
    let (pi1, pin1) = (v[idx[(i + 1) % n]], v[idx[(i + n - 1) % n]]);
    if left_on(pin1, pi, pi1) {
        // A convex corner.
        if loose { left_on(pi, pj, pin1) && left_on(pj, pi, pi1) } else { left(pi, pj, pin1) && left(pj, pi, pi1) }
    } else {
        // A reflex corner.
        !(left_on(pi, pj, pi1) && left_on(pj, pi, pin1))
    }
}

fn diagonal(i: usize, j: usize, idx: &[usize], v: &[P2], loose: bool) -> bool {
    in_cone(i, j, idx, v, loose) && diagonalie(i, j, idx, v, loose)
}

/// Ear clipping, shortest diagonal first (Recast's triangulate): triangles
/// as indices into `v` (counter-clockwise like the outline). A tangled
/// outline gives up early with the triangles made so far.
pub(super) fn triangulate(v: &[P2]) -> Vec<[usize; 3]> {
    let n = v.len();
    let mut tris = Vec::new();
    if n < 3 {
        return tris;
    }
    let mut idx: Vec<usize> = (0..n).collect();
    // ear[k]: corner idx[k] can be cut off (the line past it is a diagonal).
    let mut ear = vec![false; n];
    for i in 0..n {
        let i1 = (i + 1) % n;
        ear[i1] = diagonal(i, (i1 + 1) % n, &idx, v, false);
    }
    while idx.len() > 3 {
        let n = idx.len();
        let len2 = |i: usize, k: usize| {
            let (a, b) = (v[idx[i]], v[idx[k]]);
            let (dx, dz) = ((b.0 - a.0) as i64, (b.1 - a.1) as i64);
            dx * dx + dz * dz
        };
        let mut best: Option<(i64, usize)> = None;
        for i in 0..n {
            let i1 = (i + 1) % n;
            if ear[i1] {
                let len = len2(i, (i1 + 1) % n);
                if best.is_none_or(|b| len < b.0) {
                    best = Some((len, i));
                }
            }
        }
        if best.is_none() {
            // Overlapping segments: try again with a looser test.
            for i in 0..n {
                let i1 = (i + 1) % n;
                let i2 = (i1 + 1) % n;
                if diagonal(i, i2, &idx, v, true) {
                    let len = len2(i, i2);
                    if best.is_none_or(|b| len < b.0) {
                        best = Some((len, i));
                    }
                }
            }
        }
        let Some((_, i)) = best else { return tris };
        let i1 = (i + 1) % n;
        let i2 = (i1 + 1) % n;
        tris.push([idx[i], idx[i1], idx[i2]]);
        idx.remove(i1);
        ear.remove(i1);
        let n = idx.len();
        let i1 = if i1 >= n { 0 } else { i1 };
        let i = (i1 + n - 1) % n;
        ear[i] = diagonal((i + n - 1) % n, i1, &idx, v, false);
        ear[i1] = diagonal(i, (i1 + 1) % n, &idx, v, false);
    }
    tris.push([idx[0], idx[1], idx[2]]);
    tris
}

// ---------------------------------------------------------------------------
// 3b. Polygons
// ---------------------------------------------------------------------------

struct Poly {
    verts: Vec<u32>,
    area: u8,
    island: u32,
    alive: bool,
}

struct PolyBuilder {
    /// Grid corner (x, z) and surface height.
    verts: Vec<(i32, i32, f32)>,
    lookup: HashMap<(i32, i32), Vec<u32>>,
    /// Corners at the same grid point closer than this in height are one vertex.
    y_tolerance: f32,
    polys: Vec<Poly>,
}

impl PolyBuilder {
    fn new(y_tolerance: f32) -> Self {
        Self { verts: Vec::new(), lookup: HashMap::new(), y_tolerance, polys: Vec::new() }
    }

    fn add_vertex(&mut self, c: Corner) -> u32 {
        let list = self.lookup.entry((c.x, c.z)).or_default();
        if let Some(&k) = list.iter().find(|&&k| (self.verts[k as usize].2 - c.y).abs() <= self.y_tolerance) {
            return k;
        }
        let k = self.verts.len() as u32;
        self.verts.push((c.x, c.z, c.y));
        list.push(k);
        k
    }

    fn add_contour(&mut self, c: &Contour) {
        let ids: Vec<u32> = c.corners.iter().map(|&k| self.add_vertex(k)).collect();
        let pts: Vec<P2> = c.corners.iter().map(|k| (k.x, k.z)).collect();
        for t in triangulate(&pts) {
            let (a, b, d) = (ids[t[0]], ids[t[1]], ids[t[2]]);
            if a != b && a != d && b != d {
                self.polys.push(Poly { verts: vec![a, b, d], area: c.area, island: c.island, alive: true });
            }
        }
    }

    fn p2(&self, v: u32) -> P2 {
        let (x, z, _) = self.verts[v as usize];
        (x, z)
    }

    /// Polygons `a` and `b` merged (a's corners from the shared edge's end
    /// round to its start, then b's), when they share an edge and the result
    /// is convex with at most [`MAX_POLY_VERTS`] corners once corners left
    /// on a straight line (and used by no other polygon) are dropped.
    /// With the shared edge's squared length (longer merges first).
    fn merged(&self, a: usize, b: usize, uses: &[u32]) -> Option<(i64, Vec<u32>)> {
        let (pa, pb) = (&self.polys[a].verts, &self.polys[b].verts);
        let (na, nb) = (pa.len(), pb.len());
        let mut shared = None;
        'find: for i in 0..na {
            let (a0, a1) = (pa[i], pa[(i + 1) % na]);
            for j in 0..nb {
                if pb[j] == a1 && pb[(j + 1) % nb] == a0 {
                    shared = Some((i, j));
                    break 'find;
                }
            }
        }
        let (ea, eb) = shared?;
        let mut m: Vec<u32> = Vec::with_capacity(na + nb - 2);
        m.extend((0..na - 1).map(|i| pa[(ea + 1 + i) % na]));
        m.extend((0..nb - 1).map(|i| pb[(eb + 1 + i) % nb]));
        let corner = |m: &[u32], k: usize| {
            let n = m.len();
            area2i(self.p2(m[(k + n - 1) % n]), self.p2(m[k]), self.p2(m[(k + 1) % n]))
        };
        if (0..m.len()).any(|k| corner(&m, k) > 0) {
            return None;
        }
        // Corners on a straight line that only these two polygons use.
        loop {
            let n = m.len();
            let drop = (0..n).find(|&k| {
                let v = m[k];
                let own = pa.contains(&v) as u32 + pb.contains(&v) as u32;
                corner(&m, k) == 0 && uses[v as usize] == own
            });
            match drop {
                Some(k) if n > 3 => {
                    m.remove(k);
                }
                _ => break,
            }
        }
        if m.len() > MAX_POLY_VERTS || m.len() < 3 {
            return None;
        }
        let (e0, e1) = (self.p2(pa[ea]), self.p2(pa[(ea + 1) % na]));
        let (dx, dz) = ((e1.0 - e0.0) as i64, (e1.1 - e0.1) as i64);
        Some((dx * dx + dz * dz, m))
    }

    /// Merge neighbouring polygons of the same area, in rounds: each round
    /// takes the possible merges longest shared edge first, each polygon in
    /// at most one.
    fn merge(&mut self) {
        loop {
            let mut uses = vec![0u32; self.verts.len()];
            let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
            for (pi, p) in self.polys.iter().enumerate().filter(|(_, p)| p.alive) {
                let n = p.verts.len();
                for k in 0..n {
                    uses[p.verts[k] as usize] += 1;
                    let (a, b) = (p.verts[k], p.verts[(k + 1) % n]);
                    edges.entry((a.min(b), a.max(b))).or_default().push(pi);
                }
            }
            let mut candidates: Vec<(i64, usize, usize)> = Vec::new();
            for list in edges.values() {
                if let &[a, b] = list.as_slice()
                    && a != b
                    && self.polys[a].area == self.polys[b].area
                    && let Some((value, _)) = self.merged(a, b, &uses)
                {
                    candidates.push((value, a.min(b), a.max(b)));
                }
            }
            if candidates.is_empty() {
                break;
            }
            candidates.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
            let mut touched = vec![false; self.polys.len()];
            let mut merged_any = false;
            for (_, a, b) in candidates {
                if touched[a] || touched[b] {
                    continue;
                }
                let Some((_, verts)) = self.merged(a, b, &uses) else { continue };
                for v in self.polys[a].verts.iter().chain(self.polys[b].verts.iter()) {
                    uses[*v as usize] -= 1;
                }
                for v in &verts {
                    uses[*v as usize] += 1;
                }
                self.polys[a].verts = verts;
                self.polys[b].alive = false;
                touched[a] = true;
                touched[b] = true;
                merged_any = true;
            }
            if !merged_any {
                break;
            }
        }
    }

    /// The polygons, their used vertices in world space and the portals.
    fn write(&self, chf: &Compact, out: &mut NavMeshData) {
        let mut remap: Vec<Option<u32>> = vec![None; self.verts.len()];
        for p in self.polys.iter().filter(|p| p.alive) {
            for &v in &p.verts {
                if remap[v as usize].is_none() {
                    let (x, z, y) = self.verts[v as usize];
                    remap[v as usize] = Some(out.vertices.len() as u32);
                    out.vertices.push(Vec3::new(chf.bmin.x + x as f32 * chf.cs, y, chf.bmin.z + z as f32 * chf.cs));
                }
            }
        }
        let first = out.polygons.len();
        for p in self.polys.iter().filter(|p| p.alive) {
            out.polygons.push(NavPoly {
                vertices: p.verts.iter().filter_map(|v| remap[*v as usize]).collect(),
                links: Vec::new(),
                region: p.island,
                area: p.area,
                detail: Vec::new(),
            });
        }
        // Portals: the edges two polygons share.
        let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (pi, p) in out.polygons.iter().enumerate().skip(first) {
            let n = p.vertices.len();
            for k in 0..n {
                let (a, b) = (p.vertices[k], p.vertices[(k + 1) % n]);
                edges.entry((a.min(b), a.max(b))).or_default().push(pi);
            }
        }
        let mut keys: Vec<(u32, u32)> = edges.keys().copied().collect();
        keys.sort_unstable();
        for key in keys {
            let list = &edges[&key];
            if list.len() < 2 || list[0] == list[1] {
                continue;
            }
            let (p, q) = (list[0], list[1]);
            let (a, b) = (out.vertices[key.0 as usize], out.vertices[key.1 as usize]);
            out.polygons[p].links.push(NavLink { to: q as u32, a, b });
            out.polygons[q].links.push(NavLink { to: p as u32, a, b });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_is_two_triangles_and_an_l_four() {
        let square = [(0, 0), (0, 4), (4, 4), (4, 0)];
        assert_eq!(triangulate(&square).len(), 2);
        // An L (counter-clockwise seen from above, like the outlines).
        let l = [(0, 0), (0, 4), (2, 4), (2, 2), (4, 2), (4, 0)];
        let tris = triangulate(&l);
        assert_eq!(tris.len(), 4);
        // Every triangle keeps the winding and lies inside the L.
        for t in &tris {
            let (a, b, c) = (l[t[0]], l[t[1]], l[t[2]]);
            assert!(area2i(a, b, c) < 0, "{t:?}");
            let cx = (a.0 + b.0 + c.0) as f32 / 3.0;
            let cz = (a.1 + b.1 + c.1) as f32 / 3.0;
            assert!(!(cx > 2.0 && cz > 2.0), "a triangle in the L's notch: {t:?}");
        }
    }

    #[test]
    fn simplifying_a_wall_keeps_its_corners_only() {
        // A 6 x 3 rectangle of cell edges, walls all round.
        let mut pts = Vec::new();
        let mut push = |x: i32, z: i32| pts.push(RawPoint { x, z, y: 0.0, neighbour: None, area_border: false });
        for z in 0..3 {
            push(0, z);
        }
        for x in 0..6 {
            push(x, 3);
        }
        for z in (1..=3).rev() {
            push(6, z);
        }
        for x in (1..=6).rev() {
            push(x, 0);
        }
        let kept = simplify(&pts, MAX_EDGE_ERROR, 100.0);
        let mut corners: Vec<(i32, i32)> = kept.iter().map(|&k| (pts[k].x, pts[k].z)).collect();
        corners.sort_unstable();
        assert_eq!(corners, vec![(0, 0), (0, 3), (6, 0), (6, 3)]);
        // A long wall is split.
        assert!(simplify(&pts, MAX_EDGE_ERROR, 4.0).len() > 4);
    }
}
