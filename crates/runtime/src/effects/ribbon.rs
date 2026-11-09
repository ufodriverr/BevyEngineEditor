//! Ribbon meshes: a strip of quads along a list of points, each point with
//! its own width and colour. [`LineRenderer`](super::LineRenderer) and
//! [`TrailRenderer`](super::TrailRenderer) build their meshes with
//! [`build_ribbon`] into buffers they keep, so a rebuild does not allocate
//! once the buffers have grown to the line's size.

use bevy::prelude::*;

use super::LineTextureMode;

/// One point of a ribbon (world space).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RibbonPoint {
    pub position: Vec3,
    /// Full width at this point (world units).
    pub width: f32,
    /// Linear colour; components above 1 glow with bloom.
    pub color: LinearRgba,
}

/// Which way the ribbon's flat side faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RibbonFacing {
    /// Towards a camera at this world position (Unity's Alignment: View).
    Camera(Vec3),
    /// Along this fixed world direction (Unity's Alignment: Transform Z).
    Normal(Vec3),
}

/// The vertex data of a ribbon: two vertices per point (one each side of the
/// line), two triangles per segment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RibbonBuffers {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

impl RibbonBuffers {
    /// Empty the buffers, keeping their memory.
    pub fn clear(&mut self) {
        self.positions.clear();
        self.normals.clear();
        self.uvs.clear();
        self.colors.clear();
        self.indices.clear();
    }

    /// Nothing to draw (fewer than two points).
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Fill `out` with the ribbon through `points` (fewer than two points: an
/// empty ribbon). `looped` joins the last point back to the first (three
/// points or more). Texture U runs along the line: 0..1 over its length
/// (`Stretch`) or one unit per world unit (`Tile`); V is 0 on one edge and 1
/// on the other.
pub fn build_ribbon(points: &[RibbonPoint], looped: bool, facing: RibbonFacing, texture: LineTextureMode, out: &mut RibbonBuffers) {
    out.clear();
    append_ribbon(points, looped, facing, texture, out);
}

/// Like [`build_ribbon`], adding the ribbon after what `out` already holds
/// (many ribbons in one mesh: a particle system's trails).
pub fn append_ribbon(points: &[RibbonPoint], looped: bool, facing: RibbonFacing, texture: LineTextureMode, out: &mut RibbonBuffers) {
    let n = points.len();
    if n < 2 {
        return;
    }
    let first = out.positions.len() as u32;
    let closing = looped && n >= 3;
    // A loop repeats the first point at the end, with its own U.
    let columns = if closing { n + 1 } else { n };
    let at = |k: usize| &points[k % n];
    let total: f32 = (1..columns).map(|k| at(k).position.distance(at(k - 1).position)).sum();

    out.positions.reserve(columns * 2);
    out.normals.reserve(columns * 2);
    out.uvs.reserve(columns * 2);
    out.colors.reserve(columns * 2);
    out.indices.reserve((columns - 1) * 6);

    let mut distance = 0.0f32;
    let mut last_tangent = Vec3::X;
    for k in 0..columns {
        let p = at(k);
        if k > 0 {
            distance += p.position.distance(at(k - 1).position);
        }
        let prev = match k {
            0 if closing => at(n - 1).position,
            0 => p.position,
            _ => at(k - 1).position,
        };
        let next = if k + 1 < columns {
            at(k + 1).position
        } else if closing {
            at(1).position
        } else {
            p.position
        };
        // The direction through the point (the mean of its two segments);
        // two points in the same place keep the direction before them.
        let tangent = (next - prev).normalize_or_zero();
        let tangent = if tangent == Vec3::ZERO { last_tangent } else { tangent };
        last_tangent = tangent;
        let normal = match facing {
            RibbonFacing::Camera(eye) => (eye - p.position).normalize_or(Vec3::Z),
            RibbonFacing::Normal(dir) => dir.normalize_or(Vec3::Z),
        };
        let side = tangent.cross(normal).normalize_or_zero();
        // Looking straight down the line: any side will do.
        let side = if side == Vec3::ZERO { tangent.any_orthonormal_vector() } else { side };
        let half = side * (p.width.max(0.0) * 0.5);
        out.positions.push((p.position - half).to_array());
        out.positions.push((p.position + half).to_array());
        let normal = normal.to_array();
        out.normals.push(normal);
        out.normals.push(normal);
        let u = match texture {
            LineTextureMode::Stretch if total > 0.0 => distance / total,
            LineTextureMode::Stretch => 0.0,
            LineTextureMode::Tile => distance,
        };
        out.uvs.push([u, 1.0]);
        out.uvs.push([u, 0.0]);
        let c = p.color.to_f32_array();
        out.colors.push(c);
        out.colors.push(c);
    }
    for k in 0..(columns - 1) as u32 {
        let b = first + k * 2;
        out.indices.extend_from_slice(&[b, b + 1, b + 2, b + 1, b + 3, b + 2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f32, width: f32) -> RibbonPoint {
        RibbonPoint { position: Vec3::new(x, 0.0, 0.0), width, color: LinearRgba::rgb(x, 0.0, 1.0) }
    }

    fn close(a: [f32; 3], b: Vec3) -> bool {
        Vec3::from_array(a).distance(b) < 1e-5
    }

    #[test]
    fn a_straight_ribbon_has_two_vertices_per_point_with_their_widths() {
        let pts = [point(0.0, 0.2), point(1.0, 0.4), point(3.0, 0.6)];
        let mut out = RibbonBuffers::default();
        // Facing +Z: the sides are along -Y / +Y (X x Z = -Y).
        build_ribbon(&pts, false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut out);
        assert_eq!(out.positions.len(), 6);
        assert_eq!(out.indices.len(), 12, "two triangles per segment");
        assert!(close(out.positions[0], Vec3::new(0.0, 0.1, 0.0)), "{:?}", out.positions[0]);
        assert!(close(out.positions[1], Vec3::new(0.0, -0.1, 0.0)), "{:?}", out.positions[1]);
        assert!(close(out.positions[2], Vec3::new(1.0, 0.2, 0.0)));
        assert!(close(out.positions[5], Vec3::new(3.0, -0.3, 0.0)));
        assert!(out.normals.iter().all(|n| close(*n, Vec3::Z)));
        // Colours per point, on both of its vertices.
        assert_eq!(out.colors[2], [1.0, 0.0, 1.0, 1.0]);
        assert_eq!(out.colors[3], out.colors[2]);
        // Indices stay inside the vertex list.
        assert!(out.indices.iter().all(|i| (*i as usize) < out.positions.len()));
    }

    #[test]
    fn texture_u_stretches_over_the_length_or_tiles_per_unit() {
        let pts = [point(0.0, 1.0), point(1.0, 1.0), point(3.0, 1.0)];
        let mut out = RibbonBuffers::default();
        build_ribbon(&pts, false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut out);
        let u: Vec<f32> = out.uvs.iter().step_by(2).map(|uv| uv[0]).collect();
        assert!((u[0] - 0.0).abs() < 1e-6 && (u[1] - 1.0 / 3.0).abs() < 1e-6 && (u[2] - 1.0).abs() < 1e-6, "{u:?}");
        assert_eq!(out.uvs[0][1], 1.0);
        assert_eq!(out.uvs[1][1], 0.0);
        build_ribbon(&pts, false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Tile, &mut out);
        let u: Vec<f32> = out.uvs.iter().step_by(2).map(|uv| uv[0]).collect();
        assert_eq!(u, vec![0.0, 1.0, 3.0]);
    }

    #[test]
    fn a_camera_facing_ribbon_turns_its_flat_side_to_the_eye() {
        let pts = [point(0.0, 1.0), point(2.0, 1.0)];
        let mut out = RibbonBuffers::default();
        // Eye above the line: the ribbon lies flat in XZ (X x Y = Z).
        build_ribbon(&pts, false, RibbonFacing::Camera(Vec3::new(1.0, 10.0, 0.0)), LineTextureMode::Stretch, &mut out);
        for (i, p) in out.positions.iter().enumerate() {
            assert!(p[1].abs() < 1e-6, "vertex {i} {p:?} is off the XZ plane");
            assert!((p[2].abs() - 0.5).abs() < 1e-5, "vertex {i} {p:?} is half the width aside");
        }
        // Eye on the side (+Z): the ribbon stands up (X x Z = -Y).
        build_ribbon(&pts, false, RibbonFacing::Camera(Vec3::new(1.0, 0.0, 10.0)), LineTextureMode::Stretch, &mut out);
        assert!(out.positions.iter().all(|p| p[2].abs() < 1e-6 && (p[1].abs() - 0.5).abs() < 1e-5));
    }

    #[test]
    fn a_loop_closes_back_to_the_first_point() {
        let pts = [
            RibbonPoint { position: Vec3::ZERO, width: 0.1, color: LinearRgba::WHITE },
            RibbonPoint { position: Vec3::X, width: 0.1, color: LinearRgba::WHITE },
            RibbonPoint { position: Vec3::new(0.0, 0.0, 1.0), width: 0.1, color: LinearRgba::WHITE },
        ];
        let mut out = RibbonBuffers::default();
        build_ribbon(&pts, true, RibbonFacing::Normal(Vec3::Y), LineTextureMode::Stretch, &mut out);
        assert_eq!(out.positions.len(), 8, "the first point again at the end");
        assert_eq!(out.indices.len(), 18, "three segments");
        assert_eq!(out.positions[6], out.positions[0]);
        assert_eq!(out.positions[7], out.positions[1]);
        assert!((out.uvs[6][0] - 1.0).abs() < 1e-6, "the seam has its own U");
        // Two points never loop (there is nothing to close).
        build_ribbon(&pts[..2], true, RibbonFacing::Normal(Vec3::Y), LineTextureMode::Stretch, &mut out);
        assert_eq!(out.positions.len(), 4);
    }

    #[test]
    fn appended_ribbons_index_their_own_vertices() {
        let mut out = RibbonBuffers::default();
        let pts = [point(0.0, 1.0), point(1.0, 1.0)];
        append_ribbon(&pts, false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut out);
        append_ribbon(&pts, false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut out);
        assert_eq!(out.positions.len(), 8);
        assert_eq!(&out.indices[6..], &[4, 5, 6, 5, 7, 6], "the second ribbon starts at vertex 4");
        append_ribbon(&pts[..1], false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut out);
        assert_eq!(out.positions.len(), 8, "one point adds nothing");
    }

    #[test]
    fn degenerate_input_makes_no_nan_and_no_triangles() {
        let mut out = RibbonBuffers::default();
        build_ribbon(&[point(0.0, 1.0)], false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut out);
        assert!(out.is_empty() && out.positions.is_empty());
        // Two points in the same place, and a camera right on the line.
        let pts = [point(1.0, 1.0), point(1.0, 1.0), point(2.0, 1.0)];
        build_ribbon(&pts, false, RibbonFacing::Camera(Vec3::new(5.0, 0.0, 0.0)), LineTextureMode::Stretch, &mut out);
        assert!(out.positions.iter().flatten().all(|v| v.is_finite()));
        assert!(out.uvs.iter().flatten().all(|v| v.is_finite()));
        // Rebuilding keeps the memory.
        let cap = out.positions.capacity();
        build_ribbon(&pts, false, RibbonFacing::Normal(Vec3::Z), LineTextureMode::Stretch, &mut out);
        assert_eq!(out.positions.capacity(), cap);
    }
}
