//! The bake: world triangles in, [`NavMeshData`] out. Pure (no ECS), so the
//! editor runs it on a worker thread and tests run it directly.
//!
//! It is Recast's pipeline (Mikko Mononen's library, which Unity's NavMesh
//! is built on):
//! 1. **Voxelize** every triangle into a heightfield: per column of
//!    `cell_size` x `cell_size`, the solid spans its triangles cover, in
//!    `cell_height` steps. A span's top gets its triangle's area (Walkable,
//!    or a modifier's) when it is no steeper than `max_slope`; Not Walkable
//!    tops still block.
//! 2. **Filter**: a non-walkable top just above a walkable one (a curb, a
//!    stair edge) within `step_height` becomes walkable; tops at a drop
//!    higher than the step (ledges) and tops with less than `agent_height`
//!    of free space above them stop being walkable.
//! 3. **Compact** the walkable tops into cells with their four neighbours
//!    (reachable when the height difference is within the step and the
//!    opening between them fits the agent). Several cells can share a column:
//!    a bridge above the ground.
//! 4. **Modifier volumes** that are Not Walkable take their cells out; then
//!    **erode** by `agent_radius` (a chamfer distance transform from the
//!    walkable area's border), so the mesh is where the agent's center may
//!    go; then the other volumes paint their areas.
//! 5. **Islands** smaller than `min_region_area` go.
//! 6. **Polygons** (`polymesh`): the cells are split into monotone regions
//!    (one area each, never with holes), each region's outline is traced and
//!    simplified (max edge error, max edge length), cut into triangles and
//!    the triangles merged into convex polygons of up to 6 corners, across
//!    regions too; shared edges become portals.
//! 7. **Detail heights** (`detail`): where a polygon's corners don't give
//!    the ground's height (a hill, the fold between a ramp and the floor), it
//!    gets triangles through height samples.
//! 8. **Generate Links** (`links`): drops off ledges and jumps over gaps the
//!    agent can make, as off-mesh links (area Jump).

use std::time::Instant;

use bevy::math::{Affine3A, Vec3};

use super::{AREA_NOT_WALKABLE, AREA_WALKABLE, NAVMESH_VERSION, NavMeshBuildSettings, NavMeshData};

/// Neighbour directions: -x, +z, +x, -z (Recast's order).
pub(super) const DX: [i32; 4] = [-1, 0, 1, 0];
pub(super) const DZ: [i32; 4] = [0, 1, 0, -1];
/// "No ceiling": the free space above the highest span of a column.
const OPEN_SKY: i32 = 0xffff;
/// At most this many columns (a 4000 x 4000 grid); a bigger scene needs a bigger cell size.
const MAX_COLUMNS: usize = 16_000_000;

/// A box of space that gives the mesh inside it an area (a
/// `NavMeshModifierVolume`).
#[derive(Clone, Copy, Debug)]
pub struct NavAreaVolume {
    /// World space to the box's space (its center at the origin).
    pub to_local: Affine3A,
    /// Half its size, in its space.
    pub half_size: Vec3,
    pub area: u8,
}

impl NavAreaVolume {
    pub fn contains(&self, p: Vec3) -> bool {
        let l = self.to_local.transform_point3(p);
        l.x.abs() <= self.half_size.x && l.y.abs() <= self.half_size.y && l.z.abs() <= self.half_size.z
    }
}

/// The geometry to bake: world-space triangles.
#[derive(Clone, Debug, Default)]
pub struct NavMeshInput {
    pub triangles: Vec<[Vec3; 3]>,
    /// Per triangle: its area ([`AREA_WALKABLE`], [`AREA_NOT_WALKABLE`]: it
    /// still blocks, or a modifier's). Walkable areas still need a gentle slope.
    pub areas: Vec<u8>,
    /// Modifier volumes (applied in order: a later one wins where they overlap).
    pub volumes: Vec<NavAreaVolume>,
}

impl NavMeshInput {
    /// A triangle that is walkable when its slope allows, or never.
    pub fn push(&mut self, tri: [Vec3; 3], walkable: bool) {
        self.push_area(tri, if walkable { AREA_WALKABLE } else { AREA_NOT_WALKABLE });
    }

    /// A triangle of an area.
    pub fn push_area(&mut self, tri: [Vec3; 3], area: u8) {
        self.triangles.push(tri);
        self.areas.push(area);
    }

    /// Two triangles of a quad, corners in order (counter-clockwise seen from
    /// the side that faces out).
    pub fn add_quad(&mut self, corners: [Vec3; 4], walkable: bool) {
        self.push([corners[0], corners[1], corners[2]], walkable);
        self.push([corners[0], corners[2], corners[3]], walkable);
    }

    /// The 12 triangles of a box from `min` to `max` (tests, tools).
    pub fn add_box(&mut self, min: Vec3, max: Vec3, walkable: bool) {
        let c = |x: bool, y: bool, z: bool| {
            Vec3::new(if x { max.x } else { min.x }, if y { max.y } else { min.y }, if z { max.z } else { min.z })
        };
        let faces = [
            // top (+y), bottom, +x, -x, +z, -z
            [c(false, true, false), c(false, true, true), c(true, true, true), c(true, true, false)],
            [c(false, false, false), c(true, false, false), c(true, false, true), c(false, false, true)],
            [c(true, false, false), c(true, true, false), c(true, true, true), c(true, false, true)],
            [c(false, false, false), c(false, false, true), c(false, true, true), c(false, true, false)],
            [c(false, false, true), c(true, false, true), c(true, true, true), c(false, true, true)],
            [c(false, false, false), c(false, true, false), c(true, true, false), c(true, false, false)],
        ];
        for f in faces {
            self.add_quad(f, walkable);
        }
    }

    /// An axis-aligned modifier volume from `min` to `max` (tests, tools).
    pub fn add_volume(&mut self, min: Vec3, max: Vec3, area: u8) {
        let center = (min + max) * 0.5;
        self.volumes.push(NavAreaVolume { to_local: Affine3A::from_translation(-center), half_size: (max - min).abs() * 0.5, area });
    }
}

/// What a bake made.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BakeStats {
    pub triangles: usize,
    pub polygons: usize,
    pub vertices: usize,
    pub regions: usize,
    /// Walkable cells after erosion and region filtering.
    pub cells: usize,
    /// Off-mesh links Generate Links made.
    pub links: usize,
    /// Grid size in columns.
    pub grid_width: usize,
    pub grid_depth: usize,
    pub milliseconds: f32,
}

/// Bake `input` with `settings`.
pub fn bake(input: &NavMeshInput, settings: &NavMeshBuildSettings) -> Result<(NavMeshData, BakeStats), String> {
    let started = Instant::now();
    settings.validate()?;
    if input.triangles.is_empty() {
        return Err("nothing to bake: no meshes or colliders were found".into());
    }
    let cs = settings.cell_size;
    let ch = settings.cell_height;
    // A tiny epsilon keeps 0.5 / 0.1667 at 3 cells, not 4.
    let walk_height = ((settings.agent_height / ch) - 1e-3).ceil().max(1.0) as i32;
    let walk_climb = ((settings.step_height / ch) + 1e-3).floor().max(0.0) as i32;
    let walk_radius = ((settings.agent_radius / cs) - 1e-3).ceil().max(0.0) as i32;
    let slope_cos = settings.max_slope.to_radians().cos();

    // Bounds of everything.
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    for t in &input.triangles {
        for v in t {
            if !v.is_finite() {
                return Err("a mesh has a vertex that is not a number".into());
            }
            bmin = bmin.min(*v);
            bmax = bmax.max(*v);
        }
    }
    let width = (((bmax.x - bmin.x) / cs).ceil() as usize).max(1);
    let depth = (((bmax.z - bmin.z) / cs).ceil() as usize).max(1);
    if width.saturating_mul(depth) > MAX_COLUMNS {
        return Err(format!(
            "the bake area is {width} x {depth} cells ({:.0} x {:.0} m at cell size {cs}); raise the cell size or bake only the children",
            bmax.x - bmin.x,
            bmax.z - bmin.z
        ));
    }

    // 1. Voxelize.
    let mut hf = Heightfield::new(width, depth, bmin, bmax.y - bmin.y, cs, ch);
    for (i, tri) in input.triangles.iter().enumerate() {
        let normal = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
        let len = normal.length();
        if len <= 1e-12 {
            continue;
        }
        // Meshes wind their front faces counter-clockwise (Bevy's convention), so
        // the normal points out of the surface: a floor's points up, a box's
        // underside down (never stood on).
        let area = input.areas.get(i).copied().unwrap_or(AREA_WALKABLE);
        let flat_enough = normal.y > 0.0 && normal.y / len >= slope_cos - 1e-6;
        let area = (area != AREA_NOT_WALKABLE && flat_enough).then_some(area);
        hf.rasterize(tri, area, 1, walk_climb);
    }

    // 2. Filters.
    hf.filter_low_hanging_obstacles(walk_climb);
    hf.filter_ledges(walk_height, walk_climb);
    hf.filter_low_height(walk_height);

    // 3. Compact.
    let mut chf = Compact::build(&hf, walk_height, walk_climb);

    // 4. Not Walkable volumes, erode, then the other volumes' areas.
    chf.apply_volumes(&input.volumes, true);
    chf.erode(walk_radius);
    chf.apply_volumes(&input.volumes, false);

    // 5. Islands.
    let min_cells = (settings.min_region_area / (cs * cs)).ceil() as usize;
    let islands = chf.regions(min_cells);
    let cells = islands.iter().filter(|r| r.is_some()).count();

    // 6. Polygons, 7. their detail heights.
    let mut data = NavMeshData { version: NAVMESH_VERSION, settings: *settings, ..Default::default() };
    super::polymesh::build(&chf, &islands, settings, &mut data);
    if data.polygons.is_empty() {
        return Err(format!(
            "nothing is walkable: {} triangles were baked, but no area is flat enough, big enough ({} square meters) and wide enough for the agent's radius {}",
            input.triangles.len(),
            settings.min_region_area,
            settings.agent_radius
        ));
    }
    super::detail::build(&chf, settings, &mut data);
    drop(chf);

    // 8. Generate Links.
    if settings.generate_links {
        data.off_mesh_links = super::links::generate(&hf, &data, settings);
    }
    drop(hf);

    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for v in &data.vertices {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    data.bounds_min = lo;
    data.bounds_max = hi;
    let stats = BakeStats {
        triangles: input.triangles.len(),
        polygons: data.polygons.len(),
        vertices: data.vertices.len(),
        regions: data.region_count(),
        cells,
        links: data.off_mesh_links.len(),
        grid_width: width,
        grid_depth: depth,
        milliseconds: started.elapsed().as_secs_f32() * 1000.0,
    };
    Ok((data, stats))
}

// ---------------------------------------------------------------------------
// Heightfield
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Span {
    /// Bottom and top in cell-height steps above the bounds' bottom.
    smin: i32,
    smax: i32,
    /// The real height of the surface on top (world y).
    top: f32,
    /// The top's area; None: not walkable (it still blocks).
    area: Option<u8>,
    next: Option<u32>,
}

impl Span {
    fn walkable(&self) -> bool {
        self.area.is_some()
    }
}

pub(super) struct Heightfield {
    width: usize,
    depth: usize,
    bmin: Vec3,
    /// Bounds height (world units).
    height: f32,
    cs: f32,
    ch: f32,
    /// Each column's lowest span.
    columns: Vec<Option<u32>>,
    pool: Vec<Span>,
}

struct ColumnIter<'a> {
    pool: &'a [Span],
    cur: Option<u32>,
}

impl Iterator for ColumnIter<'_> {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        let c = self.cur?;
        self.cur = self.pool[c as usize].next;
        Some(c)
    }
}

impl Heightfield {
    fn new(width: usize, depth: usize, bmin: Vec3, height: f32, cs: f32, ch: f32) -> Self {
        Self { width, depth, bmin, height, cs, ch, columns: vec![None; width * depth], pool: Vec::new() }
    }

    fn column(&self, c: usize) -> ColumnIter<'_> {
        ColumnIter { pool: &self.pool, cur: self.columns[c] }
    }

    /// The free space above span `i`: up to the next span's bottom.
    fn ceiling(&self, i: u32) -> i32 {
        self.pool[i as usize].next.map_or(OPEN_SKY, |n| self.pool[n as usize].smin)
    }

    /// Something solid in the column under the world point (x, z) between
    /// heights `lo` and `hi` (generated links check their way is clear).
    /// Outside the bounds nothing is.
    pub(super) fn solid_between(&self, x: f32, z: f32, lo: f32, hi: f32) -> bool {
        let cx = ((x - self.bmin.x) / self.cs).floor();
        let cz = ((z - self.bmin.z) / self.cs).floor();
        if cx < 0.0 || cz < 0.0 || cx >= self.width as f32 || cz >= self.depth as f32 {
            return false;
        }
        let c = cx as usize + cz as usize * self.width;
        self.column(c).any(|i| {
            let s = self.pool[i as usize];
            let bottom = self.bmin.y + s.smin as f32 * self.ch;
            // The top is the surface's real height (the span's top step can be above it).
            let top = s.top.min(self.bmin.y + s.smax as f32 * self.ch);
            bottom < hi && top > lo
        })
    }

    /// Add a span to column `c`, merging it with the spans it overlaps. The
    /// merged top is the higher one's (with its area); tops within `merge`
    /// steps of each other take the higher area id (Recast's rule: walkable
    /// when either is). A non-walkable top at most `climb` above a walkable
    /// one it swallows (a step's or curb's side over the floor) stays
    /// walkable, as Recast's low-hanging-obstacle filter does for separate
    /// spans; otherwise a step whose side lies on a cell boundary would cut
    /// the floor off from it.
    #[allow(clippy::too_many_arguments)]
    fn add_span(&mut self, c: usize, smin: i32, smax: i32, top: f32, area: Option<u8>, merge: i32, climb: i32) {
        let mut new = Span { smin, smax, top, area, next: None };
        let mut prev: Option<u32> = None;
        let mut cur = self.columns[c];
        while let Some(ci) = cur {
            let s = self.pool[ci as usize];
            if s.smin > new.smax {
                break;
            }
            if s.smax < new.smin {
                prev = Some(ci);
                cur = s.next;
                continue;
            }
            // Overlap: merge `s` into `new` and unlink it.
            new.smin = new.smin.min(s.smin);
            if (s.smax - new.smax).abs() <= merge {
                new.area = new.area.max(s.area);
                new.top = new.top.max(s.top);
                new.smax = new.smax.max(s.smax);
            } else if s.smax > new.smax {
                new.area = s.area.or(new.area.filter(|_| s.smax - new.smax <= climb));
                new.top = s.top;
                new.smax = s.smax;
            } else {
                new.area = new.area.or(s.area.filter(|_| new.smax - s.smax <= climb));
            }
            match prev {
                Some(p) => self.pool[p as usize].next = s.next,
                None => self.columns[c] = s.next,
            }
            cur = s.next;
        }
        new.next = cur;
        let idx = self.pool.len() as u32;
        self.pool.push(new);
        match prev {
            Some(p) => self.pool[p as usize].next = Some(idx),
            None => self.columns[c] = Some(idx),
        }
    }

    /// Voxelize one triangle: clip it to each row, then each cell, and add
    /// the height range each piece covers (Recast's rasterizeTri).
    fn rasterize(&mut self, tri: &[Vec3; 3], area: Option<u8>, merge: i32, climb: i32) {
        let (cs, ch, bmin) = (self.cs, self.ch, self.bmin);
        let tmin = tri[0].min(tri[1]).min(tri[2]);
        let tmax = tri[0].max(tri[1]).max(tri[2]);
        let cell = |v: f32, base: f32, n: usize| (((v - base) / cs).floor() as i64).clamp(0, n as i64 - 1) as usize;
        let z0 = cell(tmin.z, bmin.z, self.depth);
        let z1 = cell(tmax.z, bmin.z, self.depth);
        let mut rest: Vec<Vec3> = tri.to_vec();
        for z in z0..=z1 {
            if rest.len() < 3 {
                break;
            }
            let line = bmin.z + (z + 1) as f32 * cs;
            let (row, remain) = divide_poly(&rest, line, 2);
            rest = remain;
            if row.len() < 3 {
                continue;
            }
            let (mut minx, mut maxx) = (row[0].x, row[0].x);
            for p in &row {
                minx = minx.min(p.x);
                maxx = maxx.max(p.x);
            }
            let x0 = cell(minx, bmin.x, self.width);
            let x1 = cell(maxx, bmin.x, self.width);
            let mut r = row;
            for x in x0..=x1 {
                if r.len() < 3 {
                    break;
                }
                let line = bmin.x + (x + 1) as f32 * cs;
                let (piece, remain) = divide_poly(&r, line, 0);
                r = remain;
                if piece.len() < 3 {
                    continue;
                }
                let (mut ymin, mut ymax) = (piece[0].y, piece[0].y);
                for p in &piece {
                    ymin = ymin.min(p.y);
                    ymax = ymax.max(p.y);
                }
                let (lo, hi) = (ymin - bmin.y, ymax - bmin.y);
                if hi < 0.0 || lo > self.height {
                    continue;
                }
                let smin = (lo.max(0.0) / ch).floor() as i32;
                let smax = ((hi.min(self.height) / ch).ceil() as i32).max(smin + 1);
                self.add_span(x + z * self.width, smin, smax, ymax, area, merge, climb);
            }
        }
    }

    /// Recast's rcFilterLowHangingWalkableObstacles: a non-walkable top right
    /// above a walkable one, at most a step higher, can be stepped onto.
    fn filter_low_hanging_obstacles(&mut self, climb: i32) {
        for c in 0..self.columns.len() {
            let mut prev: Option<(Option<u8>, i32)> = None;
            let mut cur = self.columns[c];
            while let Some(i) = cur {
                let s = self.pool[i as usize];
                // (The span below's area as it was before this pass, as Recast does.)
                let below = prev;
                prev = Some((s.area, s.smax));
                if let Some((Some(below_area), below_top)) = below
                    && !s.walkable()
                    && s.smax - below_top <= climb
                {
                    self.pool[i as usize].area = Some(below_area);
                }
                cur = s.next;
            }
        }
    }

    /// Recast's rcFilterLedgeSpans: a top next to a drop deeper than a step
    /// (or at the edge of everything), or whose reachable neighbours differ
    /// by more than a step (too steep), is not walkable.
    fn filter_ledges(&mut self, height: i32, climb: i32) {
        let mut ledges: Vec<u32> = Vec::new();
        for z in 0..self.depth {
            for x in 0..self.width {
                for i in self.column(x + z * self.width) {
                    let s = self.pool[i as usize];
                    if !s.walkable() {
                        continue;
                    }
                    let bot = s.smax;
                    let top = self.ceiling(i);
                    let mut minh = OPEN_SKY;
                    let (mut asmin, mut asmax) = (s.smax, s.smax);
                    for dir in 0..4 {
                        let nx = x as i32 + DX[dir];
                        let nz = z as i32 + DZ[dir];
                        if nx < 0 || nz < 0 || nx >= self.width as i32 || nz >= self.depth as i32 {
                            minh = minh.min(-climb - bot);
                            continue;
                        }
                        let nc = nx as usize + nz as usize * self.width;
                        // The space below the neighbour column's first span.
                        let nbot = -climb;
                        let ntop = self.columns[nc].map_or(OPEN_SKY, |f| self.pool[f as usize].smin);
                        if top.min(ntop) - bot.max(nbot) > height {
                            minh = minh.min(nbot - bot);
                        }
                        for ni in self.column(nc) {
                            let nbot = self.pool[ni as usize].smax;
                            let ntop = self.ceiling(ni);
                            if top.min(ntop) - bot.max(nbot) > height {
                                minh = minh.min(nbot - bot);
                                if (nbot - bot).abs() <= climb {
                                    asmin = asmin.min(nbot);
                                    asmax = asmax.max(nbot);
                                }
                            }
                        }
                    }
                    if minh < -climb || asmax - asmin > climb {
                        ledges.push(i);
                    }
                }
            }
        }
        for i in ledges {
            self.pool[i as usize].area = None;
        }
    }

    /// Recast's rcFilterWalkableLowHeightSpans: not enough room above.
    fn filter_low_height(&mut self, height: i32) {
        for c in 0..self.columns.len() {
            let mut cur = self.columns[c];
            while let Some(i) = cur {
                let s = self.pool[i as usize];
                if s.walkable() && self.ceiling(i) - s.smax < height {
                    self.pool[i as usize].area = None;
                }
                cur = s.next;
            }
        }
    }
}

/// Split a convex polygon by the plane `p[axis] = line`: (the part with
/// `p[axis] <= line`, the part with `p[axis] >= line`). Points on the line
/// go to both (Recast's dividePoly).
fn divide_poly(poly: &[Vec3], line: f32, axis: usize) -> (Vec<Vec3>, Vec<Vec3>) {
    let n = poly.len();
    let d: Vec<f32> = poly.iter().map(|p| line - p[axis]).collect();
    let mut below = Vec::with_capacity(n + 2);
    let mut above = Vec::with_capacity(n + 2);
    let mut j = n - 1;
    for i in 0..n {
        let ina = d[j] >= 0.0;
        let inb = d[i] >= 0.0;
        if ina != inb {
            let s = d[j] / (d[j] - d[i]);
            let p = poly[j] + (poly[i] - poly[j]) * s;
            below.push(p);
            above.push(p);
            if d[i] > 0.0 {
                below.push(poly[i]);
            } else if d[i] < 0.0 {
                above.push(poly[i]);
            }
        } else if d[i] > 0.0 {
            below.push(poly[i]);
        } else if d[i] < 0.0 {
            above.push(poly[i]);
        } else {
            below.push(poly[i]);
            above.push(poly[i]);
        }
        j = i;
    }
    (below, above)
}

// ---------------------------------------------------------------------------
// Compact heightfield: the walkable tops and their neighbours
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub(super) struct Cell {
    /// Floor in cell-height steps, and the free space above it.
    pub(super) y: i32,
    pub(super) h: i32,
    /// World height of the floor surface.
    pub(super) top: f32,
    /// Its area (an index into the project's areas).
    pub(super) area: u8,
    /// The neighbour cell in each direction (-x, +z, +x, -z) it connects to.
    pub(super) con: [Option<u32>; 4],
}

pub(super) struct Compact {
    pub(super) width: usize,
    pub(super) depth: usize,
    pub(super) bmin: Vec3,
    pub(super) cs: f32,
    /// Each column's first cell and count.
    columns: Vec<(u32, u32)>,
    pub(super) cells: Vec<Cell>,
    /// Still walkable (volumes, erosion and small islands turn cells off).
    pub(super) walkable: Vec<bool>,
}

impl Compact {
    fn build(hf: &Heightfield, height: i32, climb: i32) -> Self {
        let mut columns = Vec::with_capacity(hf.columns.len());
        let mut cells = Vec::new();
        for c in 0..hf.columns.len() {
            let start = cells.len() as u32;
            for i in hf.column(c) {
                let s = hf.pool[i as usize];
                if let Some(area) = s.area {
                    let ceiling = hf.ceiling(i);
                    cells.push(Cell { y: s.smax, h: (ceiling - s.smax).clamp(0, OPEN_SKY), top: s.top, area, con: [None; 4] });
                }
            }
            columns.push((start, cells.len() as u32 - start));
        }
        let mut chf = Self {
            width: hf.width,
            depth: hf.depth,
            bmin: hf.bmin,
            cs: hf.cs,
            walkable: vec![true; cells.len()],
            columns,
            cells,
        };
        // Neighbours: reachable within a step, with room for the agent between them.
        for z in 0..chf.depth {
            for x in 0..chf.width {
                let (start, count) = chf.columns[x + z * chf.width];
                for i in start..start + count {
                    let s = chf.cells[i as usize];
                    let mut con = [None; 4];
                    for (dir, slot) in con.iter_mut().enumerate() {
                        let nx = x as i32 + DX[dir];
                        let nz = z as i32 + DZ[dir];
                        if nx < 0 || nz < 0 || nx >= chf.width as i32 || nz >= chf.depth as i32 {
                            continue;
                        }
                        let (ns, nn) = chf.columns[nx as usize + nz as usize * chf.width];
                        for k in ns..ns + nn {
                            let n = chf.cells[k as usize];
                            let bot = s.y.max(n.y);
                            let top = (s.y + s.h).min(n.y + n.h);
                            if top - bot >= height && (n.y - s.y).abs() <= climb {
                                *slot = Some(k);
                                break;
                            }
                        }
                    }
                    chf.cells[i as usize].con = con;
                }
            }
        }
        chf
    }

    /// The walkable neighbour of `i` in `dir`.
    pub(super) fn link(&self, i: u32, dir: usize) -> Option<u32> {
        self.cells[i as usize].con[dir].filter(|k| self.walkable[*k as usize])
    }

    pub(super) fn column_cells(&self, x: usize, z: usize) -> std::ops::Range<u32> {
        let (start, count) = self.columns[x + z * self.width];
        start..start + count
    }

    /// The world point at the middle of cell `i` (in column `x`, `z`), on its surface.
    fn cell_center(&self, x: usize, z: usize, i: u32) -> Vec3 {
        Vec3::new(
            self.bmin.x + (x as f32 + 0.5) * self.cs,
            self.cells[i as usize].top,
            self.bmin.z + (z as f32 + 0.5) * self.cs,
        )
    }

    /// Modifier volumes: the Not Walkable ones (`not_walkable` true: before
    /// the erosion, so agents keep their radius from the hole) take cells
    /// out; the others (after it) give the cells inside them their area.
    fn apply_volumes(&mut self, volumes: &[NavAreaVolume], not_walkable: bool) {
        let chosen: Vec<&NavAreaVolume> = volumes.iter().filter(|v| (v.area == AREA_NOT_WALKABLE) == not_walkable).collect();
        if chosen.is_empty() {
            return;
        }
        for z in 0..self.depth {
            for x in 0..self.width {
                for i in self.column_cells(x, z) {
                    if !self.walkable[i as usize] {
                        continue;
                    }
                    let p = self.cell_center(x, z, i);
                    for v in &chosen {
                        if v.contains(p) {
                            if not_walkable {
                                self.walkable[i as usize] = false;
                            } else {
                                self.cells[i as usize].area = v.area;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Recast's rcErodeWalkableArea: the chamfer distance (2 per straight
    /// step, 3 per diagonal) to the walkable area's border; cells closer
    /// than the radius are turned off.
    fn erode(&mut self, radius: i32) {
        if radius <= 0 {
            return;
        }
        let n = self.cells.len();
        let far = u32::MAX / 4;
        let mut dist = vec![far; n];
        for i in 0..n {
            let open = (0..4).filter(|d| self.link(i as u32, *d).is_some()).count();
            if !self.walkable[i] || open < 4 {
                dist[i] = 0;
            }
        }
        let relax = |dist: &mut Vec<u32>, i: usize, from: u32, cost: u32| {
            let d = dist[from as usize].saturating_add(cost);
            if d < dist[i] {
                dist[i] = d;
            }
        };
        // Forward pass: from -x, -z and their diagonals.
        for z in 0..self.depth {
            for x in 0..self.width {
                for i in self.column_cells(x, z) {
                    let c = self.cells[i as usize];
                    if let Some(a) = c.con[0] {
                        relax(&mut dist, i as usize, a, 2);
                        if let Some(aa) = self.cells[a as usize].con[3] {
                            relax(&mut dist, i as usize, aa, 3);
                        }
                    }
                    if let Some(a) = c.con[3] {
                        relax(&mut dist, i as usize, a, 2);
                        if let Some(aa) = self.cells[a as usize].con[2] {
                            relax(&mut dist, i as usize, aa, 3);
                        }
                    }
                }
            }
        }
        // Backward pass: from +x, +z and their diagonals.
        for z in (0..self.depth).rev() {
            for x in (0..self.width).rev() {
                for i in self.column_cells(x, z) {
                    let c = self.cells[i as usize];
                    if let Some(a) = c.con[2] {
                        relax(&mut dist, i as usize, a, 2);
                        if let Some(aa) = self.cells[a as usize].con[1] {
                            relax(&mut dist, i as usize, aa, 3);
                        }
                    }
                    if let Some(a) = c.con[1] {
                        relax(&mut dist, i as usize, a, 2);
                        if let Some(aa) = self.cells[a as usize].con[0] {
                            relax(&mut dist, i as usize, aa, 3);
                        }
                    }
                }
            }
        }
        let threshold = (radius as u32) * 2;
        for i in 0..n {
            if dist[i] < threshold {
                self.walkable[i] = false;
            }
        }
    }

    /// Connected islands of walkable cells (a region id per cell); islands
    /// of fewer than `min_cells` cells are turned off.
    fn regions(&mut self, min_cells: usize) -> Vec<Option<u32>> {
        let n = self.cells.len();
        let mut region: Vec<Option<u32>> = vec![None; n];
        let mut next_id = 0u32;
        let mut stack: Vec<u32> = Vec::new();
        let mut members: Vec<u32> = Vec::new();
        for seed in 0..n as u32 {
            if !self.walkable[seed as usize] || region[seed as usize].is_some() {
                continue;
            }
            members.clear();
            stack.push(seed);
            region[seed as usize] = Some(next_id);
            while let Some(i) = stack.pop() {
                members.push(i);
                for dir in 0..4 {
                    if let Some(k) = self.link(i, dir)
                        && region[k as usize].is_none()
                    {
                        region[k as usize] = Some(next_id);
                        stack.push(k);
                    }
                }
            }
            if members.len() < min_cells {
                for &i in &members {
                    self.walkable[i as usize] = false;
                    region[i as usize] = None;
                }
            } else {
                next_id += 1;
            }
        }
        region
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dividing_a_triangle_keeps_both_parts() {
        let tri = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 2.0)];
        let (a, b) = divide_poly(&tri, 1.0, 0);
        assert!(a.iter().all(|p| p.x <= 1.0 + 1e-6) && a.len() == 4, "{a:?}");
        assert!(b.iter().all(|p| p.x >= 1.0 - 1e-6) && b.len() == 3, "{b:?}");
    }

    #[test]
    fn overlapping_spans_merge_and_the_higher_top_decides() {
        let walk = Some(AREA_WALKABLE);
        let mut hf = Heightfield::new(1, 1, Vec3::ZERO, 10.0, 1.0, 0.1);
        hf.add_span(0, 0, 1, 0.1, walk, 1, 4);
        // A wall over the floor: its (unwalkable) top wins.
        hf.add_span(0, 0, 20, 2.0, None, 1, 4);
        let spans: Vec<Span> = hf.column(0).map(|i| hf.pool[i as usize]).collect();
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].smin, spans[0].smax, spans[0].walkable()), (0, 20, false));
        // The wall's top face, walkable, at the same height: walkable.
        hf.add_span(0, 19, 20, 2.0, walk, 1, 4);
        assert!(hf.pool[hf.columns[0].unwrap() as usize].walkable());
        // A separate span above.
        hf.add_span(0, 40, 41, 4.1, walk, 1, 4);
        assert_eq!(hf.column(0).count(), 2);
        // A step's side (3 steps high) over a floor stays walkable either way round.
        let mut step = Heightfield::new(2, 1, Vec3::ZERO, 10.0, 1.0, 0.1);
        step.add_span(0, 0, 1, 0.1, walk, 1, 4);
        step.add_span(0, 0, 4, 0.4, None, 1, 4);
        step.add_span(1, 0, 4, 0.4, None, 1, 4);
        step.add_span(1, 0, 1, 0.1, walk, 1, 4);
        for c in 0..2 {
            let s = step.pool[step.columns[c].unwrap() as usize];
            assert!(s.walkable() && s.smax == 4, "column {c}: {s:?}");
        }
        // Two walkable tops at the same height: the higher area id wins (Recast's rule).
        let mut areas = Heightfield::new(1, 1, Vec3::ZERO, 10.0, 1.0, 0.1);
        areas.add_span(0, 0, 1, 0.1, Some(5), 1, 4);
        areas.add_span(0, 0, 1, 0.1, walk, 1, 4);
        assert_eq!(areas.pool[areas.columns[0].unwrap() as usize].area, Some(5));
    }

    #[test]
    fn solid_spans_are_found_between_heights() {
        let mut hf = Heightfield::new(2, 1, Vec3::ZERO, 10.0, 1.0, 0.1);
        // A wall in column 0 from 0 to 3.
        hf.add_span(0, 0, 30, 3.0, None, 1, 4);
        assert!(hf.solid_between(0.5, 0.5, 1.0, 2.0));
        assert!(!hf.solid_between(0.5, 0.5, 3.5, 5.0), "above it");
        assert!(!hf.solid_between(1.5, 0.5, 1.0, 2.0), "the next column is empty");
        assert!(!hf.solid_between(-3.0, 0.5, 1.0, 2.0), "outside the grid");
    }

    #[test]
    fn volumes_contain_points_in_their_box() {
        let mut input = NavMeshInput::default();
        input.add_volume(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0), 4);
        let v = input.volumes[0];
        assert!(v.contains(Vec3::new(0.5, 1.0, -0.5)));
        assert!(!v.contains(Vec3::new(1.5, 1.0, 0.0)));
        assert!(!v.contains(Vec3::new(0.0, 2.5, 0.0)));
    }
}
