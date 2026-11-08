//! The terrain's mesh, in square chunks of [`CHUNK_QUADS`] cells per side, so
//! an edit rebuilds only the chunks it touched (and the camera culls the rest).
//!
//! Chunk `(cx, cz)` holds the grid points `cx * CHUNK_QUADS ..= (cx + 1) * CHUNK_QUADS`
//! along x (the last chunk fewer), so neighbouring chunks share their border
//! points. Normals come from the heights around each point, across chunk
//! borders, so the seams don't show; a changed height therefore also changes
//! its neighbours' normals ([`chunks_touching`] grows the rectangle by one).

use std::ops::RangeInclusive;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::brush::cell_size;
use super::data::{TerrainData, TexelRect};

/// Cells per chunk side (33 x 33 points per chunk).
pub const CHUNK_QUADS: u32 = 32;

/// Chunks per side for a grid of `resolution` points per side.
pub fn chunks_per_side(resolution: u32) -> u32 {
    resolution.saturating_sub(1).div_ceil(CHUNK_QUADS).max(1)
}

/// The grid points (first, last) of chunk `c` along one axis.
pub fn chunk_points(c: u32, resolution: u32) -> (u32, u32) {
    let last = resolution.saturating_sub(1);
    ((c * CHUNK_QUADS).min(last), ((c + 1) * CHUNK_QUADS).min(last))
}

/// The chunks (along one axis) that hold any of the points `a..=b`.
pub fn chunk_range(a: u32, b: u32, resolution: u32) -> RangeInclusive<u32> {
    let n = chunks_per_side(resolution);
    // A point on a border belongs to the chunks on both sides.
    let first = if a == 0 { 0 } else { (a - 1) / CHUNK_QUADS };
    let last = (b / CHUNK_QUADS).min(n - 1);
    first.min(n - 1)..=last
}

/// The chunks (x range, z range) whose mesh changes when the heights in
/// `rect` change: its points and their neighbours (the normals).
pub fn chunks_touching(rect: TexelRect, resolution: u32) -> (RangeInclusive<u32>, RangeInclusive<u32>) {
    let r = rect.expanded(1, resolution);
    (chunk_range(r.x0, r.x1, resolution), chunk_range(r.z0, r.z1, resolution))
}

/// The surface normal at a grid point, in the terrain's own space.
pub fn point_normal(data: &TerrainData, x: u32, z: u32, size: Vec2, max_height: f32) -> Vec3 {
    let last = data.resolution() - 1;
    let cell = cell_size(size, data.resolution());
    let (xl, xr) = (x.saturating_sub(1), (x + 1).min(last));
    let (zl, zr) = (z.saturating_sub(1), (z + 1).min(last));
    let dhdx = (data.height(xr, z) - data.height(xl, z)) * max_height / ((xr - xl).max(1) as f32 * cell.x);
    let dhdz = (data.height(x, zr) - data.height(x, zl)) * max_height / ((zr - zl).max(1) as f32 * cell.y);
    Vec3::new(-dhdx, 1.0, -dhdz).normalize()
}

/// The mesh of chunk `(cx, cz)`, in the terrain's own space: positions,
/// normals and UVs (0..1 across the whole terrain, which the splat material
/// uses to find the splat map and the layers' tiling).
pub fn chunk_mesh(data: &TerrainData, size: Vec2, max_height: f32, cx: u32, cz: u32) -> Mesh {
    let res = data.resolution();
    let cell = cell_size(size, res);
    let last = (res - 1) as f32;
    let (x0, x1) = chunk_points(cx, res);
    let (z0, z1) = chunk_points(cz, res);
    let (w, l) = (x1 - x0 + 1, z1 - z0 + 1);
    let count = (w * l) as usize;
    let mut positions = Vec::with_capacity(count);
    let mut normals = Vec::with_capacity(count);
    let mut uvs = Vec::with_capacity(count);
    for z in z0..=z1 {
        for x in x0..=x1 {
            positions.push([x as f32 * cell.x, data.height(x, z) * max_height, z as f32 * cell.y]);
            normals.push(point_normal(data, x, z, size, max_height).to_array());
            uvs.push([x as f32 / last, z as f32 / last]);
        }
    }
    let mut indices: Vec<u32> = Vec::with_capacity(((w - 1) * (l - 1) * 6) as usize);
    for j in 0..l.saturating_sub(1) {
        for i in 0..w.saturating_sub(1) {
            let a = j * w + i;
            let (b, c, d) = (a + 1, a + w, a + w + 1);
            // Counter-clockwise seen from above (+Y faces up).
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    let indices = if count <= u16::MAX as usize {
        Indices::U16(indices.into_iter().map(|i| i as u16).collect())
    } else {
        Indices::U32(indices)
    };
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_layout() {
        assert_eq!(chunks_per_side(33), 1);
        assert_eq!(chunks_per_side(257), 8);
        assert_eq!(chunks_per_side(513), 16);
        assert_eq!(chunk_points(0, 257), (0, 32));
        assert_eq!(chunk_points(7, 257), (224, 256));
        assert_eq!(chunks_per_side(40), 2);
        assert_eq!(chunk_points(1, 40), (32, 39));
    }

    #[test]
    fn chunk_index_ranges_for_a_brush() {
        // Inside one chunk; one point of margin for the normals stays inside.
        let r = TexelRect { x0: 40, z0: 40, x1: 50, z1: 50 };
        assert_eq!(chunks_touching(r, 257), (1..=1, 1..=1));
        // Touching a border point: both chunks that share it.
        let r = TexelRect { x0: 60, z0: 10, x1: 63, z1: 12 };
        assert_eq!(chunks_touching(r, 257), (1..=2, 0..=0));
        let r = TexelRect { x0: 33, z0: 33, x1: 33, z1: 33 };
        assert_eq!(chunks_touching(r, 257), (0..=1, 0..=1));
        // The whole grid: every chunk.
        assert_eq!(chunks_touching(TexelRect::full(257), 257), (0..=7, 0..=7));
        // The far edge.
        assert_eq!(chunk_range(256, 256, 257), 7..=7);
        assert_eq!(chunk_range(0, 0, 257), 0..=0);
        assert_eq!(chunk_range(32, 32, 257), 0..=1);
    }

    #[test]
    fn a_chunk_mesh_follows_the_heights() {
        let mut d = TerrainData::flat(65, 0.5);
        d.set_height(40, 10, 1.0);
        let m = chunk_mesh(&d, Vec2::new(64.0, 128.0), 10.0, 1, 0);
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(p)) = m.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        assert_eq!(p.len(), 33 * 33);
        assert_eq!(p[0], [32.0, 5.0, 0.0]);
        // Point (40, 10): 8 along x, 10 along z in this chunk; z cells are 2 m.
        assert_eq!(p[10 * 33 + 8], [40.0, 10.0, 20.0]);
        assert_eq!(m.indices().map(|i| i.len()), Some(32 * 32 * 6));
        // Flat ground faces up; a slope tilts away from the high side.
        assert_eq!(point_normal(&d, 5, 5, Vec2::new(64.0, 128.0), 10.0), Vec3::Y);
        let n = point_normal(&d, 39, 10, Vec2::new(64.0, 128.0), 10.0);
        assert!(n.x < 0.0 && n.y > 0.0, "{n}");
    }
}
