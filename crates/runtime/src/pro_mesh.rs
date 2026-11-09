//! Editable polygon meshes stored in the scene, like Unity's ProBuilder.
//!
//! A [`ProMesh`] holds positions and polygons (faces of any vertex count,
//! counter-clockwise seen from outside, concave allowed, no holes). It is
//! scene data (saved in `.scn.ron`, undoable like any component); the render
//! mesh is derived from it by [`sync_pro_meshes`] whenever it changes (Bevy's
//! change detection is the event: nothing is rebuilt while it stays the
//! same). A [`ProShape`] on the same object is the shape it was made from
//! (cube, stairs, arch...) with its parameters: changing them rebuilds the
//! ProMesh ([`sync_pro_shapes`]); editing the mesh's elements removes it
//! (the shape is then baked, as in ProBuilder).
//!
//! **Materials.** Each face names a material slot; `ProMesh::materials[slot]`
//! is a material file (`*.material.ron`, see [`crate::material_asset`]). An
//! empty or missing slot uses the object's own material (its `MaterialSpec`
//! or `SharedMaterial`), drawn by the object's `Mesh3d`; faces of other
//! slots are drawn by hidden child objects ([`ProMeshPart`], editor-only, not
//! saved) with the file's shared material.
//!
//! The editing operations (extrude, inset, subdivide, bevel, bridge, loop
//! cut, ...) are pure functions in [`ops`] (the selection helpers of
//! [`select`] and the newer tools of [`modeling`] are re-exported there);
//! the shape generators (and the Poly Shape prism) are in [`shapes`]; face
//! UVs (automatic projection settings, manual UVs) are in [`uv`].
//!
//! **Per-face extras.** A face's `uv` settings (ProBuilder's Auto UV: scale,
//! offset, rotation, world space, fill) shape its automatic UVs while it has
//! no manual `uvs`; its optional per-corner `colors` are vertex colours (the
//! render mesh gets a colour attribute only when some face has them, and
//! Bevy's standard material multiplies its base colour by it).

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::components::{EditorOnly, MaterialSpec, UsesCustomMaterial};
use crate::material_asset::{MaterialAsset, SharedMaterial, SharedMaterialCache};

pub mod modeling;
pub mod ops;
pub mod select;
pub mod shapes;
pub mod uv;

pub use shapes::ProShape;
pub use uv::{AutoUv, UvFill};

/// An editable polygon mesh stored in the scene (Unity's ProBuilderMesh).
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[reflect(Component, Default)]
#[require(Transform, Visibility)]
pub struct ProMesh {
    /// Vertex positions in the object's local space.
    pub positions: Vec<Vec3>,
    /// Polygons by position index, counter-clockwise seen from outside (may be concave, no holes).
    pub faces: Vec<ProFace>,
    /// Material files by slot (relative to assets/); slot 0 empty = the object's default material.
    pub materials: Vec<String>,
}

#[derive(Reflect, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[reflect(Default)]
#[serde(default)]
pub struct ProFace {
    pub indices: Vec<u32>,
    /// Material slot (index into `ProMesh::materials`).
    pub material: u32,
    /// Faces sharing a non-zero group share normals at shared positions; 0 = flat (hard edges).
    pub smoothing_group: u32,
    /// Per-corner UVs, same length as `indices` (manual UVs); empty =
    /// automatic: projected onto the face's plane as `uv` says.
    pub uvs: Vec<Vec2>,
    /// The automatic UV projection's settings (used while `uvs` is empty).
    pub uv: AutoUv,
    /// Per-corner vertex colours (linear), same length as `indices`; empty = white.
    pub colors: Vec<LinearRgba>,
}

impl ProFace {
    /// A flat face with the default material and automatic UVs.
    pub fn new(indices: Vec<u32>) -> Self {
        ProFace { indices, ..default() }
    }

    /// The face's directed edges `(a, b)`, in winding order.
    pub fn edges(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let n = self.indices.len();
        (0..n).map(move |i| (self.indices[i], self.indices[(i + 1) % n]))
    }

    /// Explicit UVs for every corner (else the face is box-projected).
    pub fn has_uvs(&self) -> bool {
        !self.uvs.is_empty() && self.uvs.len() == self.indices.len()
    }

    /// A vertex colour for every corner (else the face is white).
    pub fn has_colors(&self) -> bool {
        !self.colors.is_empty() && self.colors.len() == self.indices.len()
    }

    /// A face like this one (material, smoothing group, UV settings) on
    /// other corners, with automatic UVs and no colours.
    pub fn like(&self, indices: Vec<u32>) -> Self {
        ProFace { indices, material: self.material, smoothing_group: self.smoothing_group, uvs: Vec::new(), uv: self.uv, colors: Vec::new() }
    }
}

/// A polygon's normal by Newell's method, not normalized: its length is
/// twice the polygon's area (works for concave polygons).
pub fn polygon_normal(points: &[Vec3]) -> Vec3 {
    let n = points.len();
    let mut out = Vec3::ZERO;
    for i in 0..n {
        let a = points[i];
        let b = points[(i + 1) % n];
        out.x += (a.y - b.y) * (a.z + b.z);
        out.y += (a.z - b.z) * (a.x + b.x);
        out.z += (a.x - b.x) * (a.y + b.y);
    }
    out
}

/// Ear clipping of a planar polygon (any winding, may be concave, no holes)
/// seen along `normal`. Returns triangles as corner indices, counter-clockwise
/// around `normal`. Collinear corners are skipped (no zero-area triangles);
/// a self-intersecting polygon falls back to a fan.
pub fn triangulate(points: &[Vec3], normal: Vec3) -> Vec<[usize; 3]> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    let normal = normal.try_normalize().unwrap_or_else(|| polygon_normal(points).try_normalize().unwrap_or(Vec3::Z));
    let u = normal.any_orthonormal_vector();
    let v = normal.cross(u);
    let pts: Vec<Vec2> = points.iter().map(|p| Vec2::new(p.dot(u), p.dot(v))).collect();
    let (lo, hi) = pts.iter().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    let extent = (hi - lo).max_element().max(1e-12);
    let eps = extent * extent * 1e-9;
    let area2: f32 = (0..n).map(|i| pts[i].perp_dot(pts[(i + 1) % n])).sum();
    // Corners are walked so that the polygon turns left.
    let sign = if area2 < 0.0 { -1.0 } else { 1.0 };
    let turn = |a: usize, b: usize, c: usize| sign * (pts[b] - pts[a]).perp_dot(pts[c] - pts[b]);
    let inside = |p: Vec2, a: Vec2, b: Vec2, c: Vec2| {
        sign * (b - a).perp_dot(p - a) >= -eps && sign * (c - b).perp_dot(p - b) >= -eps && sign * (a - c).perp_dot(p - c) >= -eps
    };
    let mut ring: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    let mut start = 0;
    while ring.len() > 3 {
        let m = ring.len();
        let mut ear = None;
        for k in 0..m {
            let j = (start + k) % m;
            let (a, b, c) = (ring[(j + m - 1) % m], ring[j], ring[(j + 1) % m]);
            if turn(a, b, c) <= eps {
                continue;
            }
            let (pa, pb, pc) = (pts[a], pts[b], pts[c]);
            let blocked = ring.iter().any(|&o| {
                o != a
                    && o != b
                    && o != c
                    && pts[o] != pa
                    && pts[o] != pb
                    && pts[o] != pc
                    && inside(pts[o], pa, pb, pc)
            });
            if !blocked {
                ear = Some(j);
                break;
            }
        }
        match ear {
            Some(j) => {
                let (a, b, c) = (ring[(j + m - 1) % m], ring[j], ring[(j + 1) % m]);
                out.push(if sign > 0.0 { [a, b, c] } else { [c, b, a] });
                ring.remove(j);
                start = j % ring.len();
            }
            None => {
                // A corner on a straight line adds no area: drop it.
                if let Some(j) = (0..m).find(|&j| turn(ring[(j + m - 1) % m], ring[j], ring[(j + 1) % m]).abs() <= eps) {
                    ring.remove(j);
                    start = 0;
                    continue;
                }
                // Self-intersecting: a fan of what is left.
                for k in 1..ring.len() - 1 {
                    let (a, b, c) = (ring[0], ring[k], ring[k + 1]);
                    out.push(if sign > 0.0 { [a, b, c] } else { [c, b, a] });
                }
                return out;
            }
        }
    }
    let (a, b, c) = (ring[0], ring[1], ring[2]);
    if turn(a, b, c).abs() > eps {
        out.push(if sign > 0.0 { [a, b, c] } else { [c, b, a] });
    }
    out
}

/// Box-projected UVs: the face is projected along its main axis, 1 unit = 1
/// UV, oriented so a texture reads upright from outside. (The render mesh
/// uses [`uv::auto_face_uvs`], which projects onto the face's own plane
/// with these axes: the same UVs for faces that face an axis.)
pub fn auto_uv(p: Vec3, face_normal: Vec3) -> Vec2 {
    let a = face_normal.abs();
    if a.x >= a.y && a.x >= a.z {
        Vec2::new(-face_normal.x.signum() * p.z, -p.y)
    } else if a.y >= a.z {
        Vec2::new(p.x, face_normal.y.signum() * p.z)
    } else {
        Vec2::new(face_normal.z.signum() * p.x, -p.y)
    }
}

impl ProMesh {
    /// The face exists and all its corners name positions.
    pub fn face_is_valid(&self, face: usize) -> bool {
        self.faces
            .get(face)
            .is_some_and(|f| f.indices.len() >= 3 && f.indices.iter().all(|&i| (i as usize) < self.positions.len()))
    }

    /// The corner positions of a face.
    pub fn face_points(&self, face: usize) -> Vec<Vec3> {
        self.faces.get(face).map_or_else(Vec::new, |f| {
            f.indices.iter().filter_map(|&i| self.positions.get(i as usize).copied()).collect()
        })
    }

    /// The face's unit normal (zero for a degenerate face).
    pub fn face_normal(&self, face: usize) -> Vec3 {
        polygon_normal(&self.face_points(face)).normalize_or_zero()
    }

    /// The average of the face's corners.
    pub fn face_center(&self, face: usize) -> Vec3 {
        let pts = self.face_points(face);
        if pts.is_empty() {
            return Vec3::ZERO;
        }
        pts.iter().sum::<Vec3>() / pts.len() as f32
    }

    pub fn face_area(&self, face: usize) -> f32 {
        polygon_normal(&self.face_points(face)).length() * 0.5
    }

    /// The face as triangles of position indices (counter-clockwise from outside).
    pub fn face_triangles(&self, face: usize) -> Vec<[u32; 3]> {
        if !self.face_is_valid(face) {
            return Vec::new();
        }
        let f = &self.faces[face];
        let pts = self.face_points(face);
        triangulate(&pts, polygon_normal(&pts))
            .into_iter()
            .map(|[a, b, c]| [f.indices[a], f.indices[b], f.indices[c]])
            .collect()
    }

    /// Every face as triangles of position indices (colliders use these with `positions`).
    pub fn triangle_indices(&self) -> Vec<[u32; 3]> {
        (0..self.faces.len()).flat_map(|f| self.face_triangles(f)).collect()
    }

    /// Local-space triangles (colliders, CSG tests).
    pub fn triangles(&self) -> Vec<[Vec3; 3]> {
        self.triangle_indices()
            .into_iter()
            .map(|[a, b, c]| [self.positions[a as usize], self.positions[b as usize], self.positions[c as usize]])
            .collect()
    }

    /// The unique undirected edges `[low, high]`, sorted.
    pub fn edges(&self) -> Vec<[u32; 2]> {
        let mut out: Vec<[u32; 2]> = self.faces.iter().flat_map(|f| f.edges().map(|(a, b)| ops::edge_key(a, b))).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Every edge is shared by exactly two faces that run it in opposite
    /// directions (a watertight, consistently wound surface).
    pub fn is_closed(&self) -> bool {
        if self.faces.is_empty() {
            return false;
        }
        let mut count: HashMap<(u32, u32), u32> = HashMap::new();
        for f in &self.faces {
            for e in f.edges() {
                *count.entry(e).or_default() += 1;
            }
        }
        count.iter().all(|(&(a, b), &n)| n == 1 && count.get(&(b, a)) == Some(&1))
    }

    /// The enclosed volume; positive when the faces point outwards (for closed meshes).
    pub fn signed_volume(&self) -> f32 {
        self.triangles().iter().map(|[a, b, c]| a.dot(b.cross(*c))).sum::<f32>() / 6.0
    }

    /// Checks the data an editor or an LLM wrote: indices in range, at least
    /// three corners per face, UVs one per corner (or none).
    pub fn validate(&self) -> Result<(), String> {
        if let Some((i, p)) = self.positions.iter().enumerate().find(|(_, p)| !p.is_finite()) {
            return Err(format!("position {i} is not finite: {p}"));
        }
        for (i, f) in self.faces.iter().enumerate() {
            if f.indices.len() < 3 {
                return Err(format!("face {i} has {} corners (3 or more needed)", f.indices.len()));
            }
            if let Some(&bad) = f.indices.iter().find(|&&v| v as usize >= self.positions.len()) {
                return Err(format!("face {i} uses position {bad}, but there are only {}", self.positions.len()));
            }
            if !f.uvs.is_empty() && f.uvs.len() != f.indices.len() {
                return Err(format!("face {i} has {} UVs for {} corners (give one per corner or none)", f.uvs.len(), f.indices.len()));
            }
            if !f.colors.is_empty() && f.colors.len() != f.indices.len() {
                return Err(format!("face {i} has {} colours for {} corners (give one per corner or none)", f.colors.len(), f.indices.len()));
            }
        }
        Ok(())
    }

    /// Smallest and largest corner of the positions.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        if self.positions.is_empty() {
            return None;
        }
        Some(self.positions.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(*p), hi.max(*p))))
    }

    /// Drop positions no face uses; returns old index -> new index.
    pub fn remove_unused_positions(&mut self) -> Vec<Option<u32>> {
        let mut used = vec![false; self.positions.len()];
        for f in &self.faces {
            for &i in &f.indices {
                if let Some(u) = used.get_mut(i as usize) {
                    *u = true;
                }
            }
        }
        let mut remap = vec![None; self.positions.len()];
        let mut kept = Vec::with_capacity(self.positions.len());
        for (i, p) in self.positions.iter().enumerate() {
            if used[i] {
                remap[i] = Some(kept.len() as u32);
                kept.push(*p);
            }
        }
        self.positions = kept;
        for f in &mut self.faces {
            for i in &mut f.indices {
                if let Some(Some(n)) = remap.get(*i as usize) {
                    *i = *n;
                }
            }
        }
        remap
    }

    /// The material file of a slot; `None` = the object's own material.
    pub fn slot_material(&self, slot: u32) -> Option<&str> {
        self.materials.get(slot as usize).map(|s| s.trim()).filter(|s| !s.is_empty())
    }

    /// Each face's corner normals: the face normal, or (smoothing group > 0)
    /// the area-weighted average of the group's faces at that position.
    pub fn corner_normals(&self) -> Vec<Vec<Vec3>> {
        let face_n: Vec<Vec3> = (0..self.faces.len()).map(|f| polygon_normal(&self.face_points(f))).collect();
        let mut smooth: HashMap<(u32, u32), Vec3> = HashMap::new();
        for (f, face) in self.faces.iter().enumerate() {
            if face.smoothing_group == 0 {
                continue;
            }
            for &i in &face.indices {
                *smooth.entry((face.smoothing_group, i)).or_default() += face_n[f];
            }
        }
        self.faces
            .iter()
            .enumerate()
            .map(|(f, face)| {
                let flat = face_n[f].normalize_or(Vec3::Y);
                face.indices
                    .iter()
                    .map(|&i| {
                        if face.smoothing_group == 0 {
                            flat
                        } else {
                            smooth.get(&(face.smoothing_group, i)).map_or(flat, |n| n.normalize_or(flat))
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// A render mesh of some faces (each face's corners are its own
    /// vertices: flat faces, seams and UVs need no splitting). World-space
    /// automatic UVs are projected as if the object stood at the origin;
    /// [`Self::build_mesh_at`] gives them the object's place.
    pub fn build_mesh(&self, faces: &[usize], normals: &[Vec<Vec3>]) -> Mesh {
        self.build_mesh_at(faces, normals, &Mat4::IDENTITY)
    }

    /// [`Self::build_mesh`] for an object placed by `to_world` (what
    /// world-space automatic UVs project). A colour attribute is added when
    /// one of the faces has vertex colours (white for the others).
    pub fn build_mesh_at(&self, faces: &[usize], normals: &[Vec<Vec3>], to_world: &Mat4) -> Mesh {
        let mut pos: Vec<[f32; 3]> = Vec::new();
        let mut nor: Vec<[f32; 3]> = Vec::new();
        let mut tex: Vec<[f32; 2]> = Vec::new();
        let mut col: Vec<[f32; 4]> = Vec::new();
        let mut ind: Vec<u32> = Vec::new();
        let colored = faces.iter().any(|&f| self.faces.get(f).is_some_and(ProFace::has_colors));
        for &f in faces {
            if !self.face_is_valid(f) {
                continue;
            }
            let face = &self.faces[f];
            let pts = self.face_points(f);
            let n = polygon_normal(&pts);
            let flat = n.normalize_or(Vec3::Y);
            let base = pos.len() as u32;
            let uvs = if face.has_uvs() { face.uvs.clone() } else { uv::auto_face_uvs(&pts, &face.uv, to_world) };
            for (k, p) in pts.iter().enumerate() {
                pos.push(p.to_array());
                nor.push(normals.get(f).and_then(|c| c.get(k)).copied().unwrap_or(flat).to_array());
                tex.push(uvs.get(k).copied().unwrap_or_default().to_array());
                if colored {
                    let c = if face.has_colors() { face.colors[k] } else { LinearRgba::WHITE };
                    col.push(c.to_f32_array());
                }
            }
            for [a, b, c] in triangulate(&pts, n) {
                ind.extend([base + a as u32, base + b as u32, base + c as u32]);
            }
        }
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nor)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, tex)
            .with_inserted_indices(Indices::U32(ind));
        if colored {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
        }
        mesh
    }

    /// The whole mesh, triangulated (ear clipping), with normals and UVs.
    /// (No tangents: Bevy's tangent generation is an optional feature.)
    pub fn to_mesh(&self) -> Mesh {
        let all: Vec<usize> = (0..self.faces.len()).collect();
        self.build_mesh(&all, &self.corner_normals())
    }

    /// Some face projects its automatic UVs in world space (its render mesh
    /// follows the object's transform).
    pub fn has_world_space_uvs(&self) -> bool {
        self.faces.iter().any(|f| f.uv.world_space && !f.has_uvs())
    }

    /// Some face has vertex colours.
    pub fn has_colors(&self) -> bool {
        self.faces.iter().any(ProFace::has_colors)
    }

    /// Faces grouped by what draws them: `None` = the object's own material
    /// (always first when present), else a material file.
    pub fn render_groups(&self) -> Vec<(Option<String>, Vec<usize>)> {
        let mut groups: Vec<(Option<String>, Vec<usize>)> = Vec::new();
        for (f, face) in self.faces.iter().enumerate() {
            let key = self.slot_material(face.material).map(str::to_string);
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, list)) => list.push(f),
                None => groups.push((key, vec![f])),
            }
        }
        groups.sort_by_key(|(k, _)| k.is_some());
        groups
    }

    /// A ProMesh from a triangle mesh (Unity's ProBuilderize): positions are
    /// welded, coplanar neighbouring triangles become one polygon when the
    /// result is a simple polygon (no holes), smooth normals become smoothing
    /// groups and the mesh's UVs are kept. None if the mesh has no triangles.
    pub fn from_mesh(mesh: &Mesh) -> Option<ProMesh> {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return None;
        }
        let Ok(Some(VertexAttributeValues::Float32x3(positions))) = mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION) else {
            return None;
        };
        let positions: Vec<Vec3> = positions.iter().map(|p| Vec3::from(*p)).collect();
        let indices: Vec<u32> = match mesh.try_indices_option() {
            Ok(Some(Indices::U16(i))) => i.iter().map(|v| *v as u32).collect(),
            Ok(Some(Indices::U32(i))) => i.clone(),
            Ok(None) => (0..positions.len() as u32).collect(),
            Err(_) => return None,
        };
        let uvs: Option<Vec<Vec2>> = match mesh.try_attribute_option(Mesh::ATTRIBUTE_UV_0) {
            Ok(Some(VertexAttributeValues::Float32x2(u))) => Some(u.iter().map(|v| Vec2::from(*v)).collect()),
            _ => None,
        };
        let normals: Option<Vec<Vec3>> = match mesh.try_attribute_option(Mesh::ATTRIBUTE_NORMAL) {
            Ok(Some(VertexAttributeValues::Float32x3(n))) => Some(n.iter().map(|v| Vec3::from(*v)).collect()),
            _ => None,
        };
        let tris: Vec<[u32; 3]> = indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .filter(|t| t.iter().all(|&i| (i as usize) < positions.len()))
            .collect();
        let pm = Self::from_triangles(&positions, &tris, uvs.as_deref(), normals.as_deref());
        (!pm.faces.is_empty()).then_some(pm)
    }

    /// [`Self::from_mesh`] on raw data: `tris` index `positions` (and the
    /// optional per-vertex `uvs` / `normals`).
    pub fn from_triangles(positions: &[Vec3], tris: &[[u32; 3]], uvs: Option<&[Vec2]>, normals: Option<&[Vec3]>) -> ProMesh {
        let uvs = uvs.filter(|u| u.len() == positions.len());
        let normals = normals.filter(|n| n.len() == positions.len());
        // Weld equal positions (a cube's 24 vertices are 8 corners).
        let (lo, hi) = positions.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        let size = (hi - lo).max_element().max(1e-6);
        let quantum = size * 1e-5;
        let mut welded_of: Vec<u32> = Vec::with_capacity(positions.len());
        let mut by_key: HashMap<[i64; 3], u32> = HashMap::new();
        let mut welded: Vec<Vec3> = Vec::new();
        for p in positions {
            let k = (*p / quantum).round();
            let key = [k.x as i64, k.y as i64, k.z as i64];
            let id = *by_key.entry(key).or_insert_with(|| {
                welded.push(*p);
                welded.len() as u32 - 1
            });
            welded_of.push(id);
        }
        // Triangles on welded corners (original corners kept for UVs / normals).
        struct Tri {
            w: [u32; 3],
            o: [u32; 3],
            n: Vec3,
        }
        let mut list: Vec<Tri> = Vec::new();
        for t in tris {
            let w = [welded_of[t[0] as usize], welded_of[t[1] as usize], welded_of[t[2] as usize]];
            if w[0] == w[1] || w[1] == w[2] || w[0] == w[2] {
                continue;
            }
            let (a, b, c) = (welded[w[0] as usize], welded[w[1] as usize], welded[w[2] as usize]);
            let n = (b - a).cross(c - a);
            if n.length_squared() <= (quantum * quantum) * 1e-6 {
                continue;
            }
            list.push(Tri { w, o: *t, n: n.normalize() });
        }
        let mut edge_tri: HashMap<(u32, u32), usize> = HashMap::new();
        for (i, t) in list.iter().enumerate() {
            for k in 0..3 {
                edge_tri.entry((t.w[k], t.w[(k + 1) % 3])).or_insert(i);
            }
        }
        // Coplanar neighbours -> regions.
        let mut parent: Vec<usize> = (0..list.len()).collect();
        fn find(parent: &mut [usize], mut x: usize) -> usize {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        }
        let plane_eps = quantum * 10.0;
        for (i, t) in list.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (t.w[k], t.w[(k + 1) % 3]);
                let Some(&j) = edge_tri.get(&(b, a)) else { continue };
                let u = &list[j];
                let p0 = welded[t.w[0] as usize];
                let coplanar = t.n.dot(u.n) > 1.0 - 1e-5 && u.w.iter().all(|&v| t.n.dot(welded[v as usize] - p0).abs() < plane_eps);
                if coplanar {
                    let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                    if ri != rj {
                        parent[ri] = rj;
                    }
                }
            }
        }
        let mut regions: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut order: Vec<usize> = Vec::new();
        for i in 0..list.len() {
            let r = find(&mut parent, i);
            let entry = regions.entry(r).or_default();
            if entry.is_empty() {
                order.push(r);
            }
            entry.push(i);
        }
        // Each region: one polygon when its border is one simple loop, else its triangles.
        let mut faces: Vec<(Vec<u32>, Vec<u32>)> = Vec::new(); // (welded corners, original corners)
        for r in order {
            let tris_in = &regions[&r];
            let corner_of = |w: u32| -> u32 {
                for &ti in tris_in {
                    let t = &list[ti];
                    if let Some(k) = t.w.iter().position(|&x| x == w) {
                        return t.o[k];
                    }
                }
                0
            };
            let mut polygon = None;
            if tris_in.len() > 1 {
                let mut inside: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
                for &ti in tris_in {
                    let w = list[ti].w;
                    for k in 0..3 {
                        inside.insert((w[k], w[(k + 1) % 3]));
                    }
                }
                let mut next: HashMap<u32, u32> = HashMap::new();
                let mut simple = true;
                for &(a, b) in &inside {
                    if !inside.contains(&(b, a)) && next.insert(a, b).is_some() {
                        simple = false;
                    }
                }
                if simple && !next.is_empty() {
                    let start = *next.keys().min().unwrap();
                    let mut loop_ = vec![start];
                    let mut cur = start;
                    while let Some(&n) = next.get(&cur) {
                        if n == start {
                            break;
                        }
                        if loop_.len() > next.len() {
                            break;
                        }
                        loop_.push(n);
                        cur = n;
                    }
                    if loop_.len() == next.len() && next.get(&cur) == Some(&start) && loop_.len() >= 3 {
                        polygon = Some(loop_);
                    }
                }
            }
            match polygon {
                Some(loop_) => {
                    let o = loop_.iter().map(|&w| corner_of(w)).collect();
                    faces.push((loop_, o));
                }
                None => {
                    for &ti in tris_in {
                        faces.push((list[ti].w.to_vec(), list[ti].o.to_vec()));
                    }
                }
            }
        }
        // Smoothing: neighbouring faces whose original normals agree on the
        // shared edge were smooth in the source mesh.
        let mut group_parent: Vec<usize> = (0..faces.len()).collect();
        if let Some(normals) = normals {
            let mut owner: HashMap<(u32, u32), (usize, usize)> = HashMap::new(); // directed edge -> (face, corner)
            for (f, (w, _)) in faces.iter().enumerate() {
                for k in 0..w.len() {
                    owner.insert((w[k], w[(k + 1) % w.len()]), (f, k));
                }
            }
            for (f, (w, o)) in faces.iter().enumerate() {
                for k in 0..w.len() {
                    let (a, b) = (w[k], w[(k + 1) % w.len()]);
                    let Some(&(g, gk)) = owner.get(&(b, a)) else { continue };
                    if g == f {
                        continue;
                    }
                    let (gw, go) = (&faces[g].0, &faces[g].1);
                    // Face f has a at k, b at k+1; face g has b at gk, a at gk+1.
                    let fa = normals[o[k] as usize];
                    let fb = normals[o[(k + 1) % w.len()] as usize];
                    let gb = normals[go[gk] as usize];
                    let ga = normals[go[(gk + 1) % gw.len()] as usize];
                    if fa.dot(ga) > 0.999 && fb.dot(gb) > 0.999 {
                        let (rf, rg) = (find(&mut group_parent, f), find(&mut group_parent, g));
                        if rf != rg {
                            group_parent[rf] = rg;
                        }
                    }
                }
            }
        }
        let mut sizes: HashMap<usize, usize> = HashMap::new();
        for f in 0..faces.len() {
            *sizes.entry(find(&mut group_parent, f)).or_default() += 1;
        }
        let mut group_ids: HashMap<usize, u32> = HashMap::new();
        let mut out = ProMesh { positions: welded, faces: Vec::new(), materials: Vec::new() };
        for (f, (w, o)) in faces.iter().enumerate() {
            let root = find(&mut group_parent, f);
            let group = if sizes[&root] > 1 {
                let next = group_ids.len() as u32 + 1;
                *group_ids.entry(root).or_insert(next)
            } else {
                0
            };
            let face_uvs = uvs.map(|u| o.iter().map(|&i| u[i as usize]).collect()).unwrap_or_default();
            out.faces.push(ProFace { indices: w.clone(), material: 0, smoothing_group: group, uvs: face_uvs, ..default() });
        }
        out.drop_lone_collinear_corners();
        out.remove_unused_positions();
        out
    }

    /// Remove corners that sit on a straight edge and that no other face
    /// uses (left over where coplanar triangles were merged).
    fn drop_lone_collinear_corners(&mut self) {
        let mut uses = vec![0u32; self.positions.len()];
        for f in &self.faces {
            for &i in &f.indices {
                uses[i as usize] += 1;
            }
        }
        for f in &mut self.faces {
            loop {
                let n = f.indices.len();
                if n <= 3 {
                    break;
                }
                let found = (0..n).find(|&k| {
                    let (a, b, c) = (f.indices[(k + n - 1) % n], f.indices[k], f.indices[(k + 1) % n]);
                    if uses[b as usize] != 1 {
                        return false;
                    }
                    let (pa, pb, pc) = (self.positions[a as usize], self.positions[b as usize], self.positions[c as usize]);
                    let (ab, bc) = (pb - pa, pc - pb);
                    ab.cross(bc).length() <= 1e-5 * ab.length() * bc.length() && ab.dot(bc) > 0.0
                });
                let Some(k) = found else { break };
                f.indices.remove(k);
                if f.uvs.len() == n {
                    f.uvs.remove(k);
                }
                if f.colors.len() == n {
                    f.colors.remove(k);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Runtime: ProShape -> ProMesh -> Mesh3d (+ material parts)
// ---------------------------------------------------------------------------

/// A hidden child that draws the faces of one material slot with that
/// slot's material file (runtime only: editor-only, never saved).
#[derive(Component, Clone, Copy, Debug)]
pub struct ProMeshPart;

/// What [`sync_pro_meshes`] made for an object: its own mesh (the faces with
/// the object's material) and one part per material file.
#[derive(Component, Clone, Debug, Default)]
pub struct ProMeshRender {
    pub mesh: Option<Handle<Mesh>>,
    /// (material file, part entity, its mesh)
    pub parts: Vec<(String, Entity, Handle<Mesh>)>,
}

/// Put `mesh` into the asset `old` (its handle and `Mesh3d` stay, Bevy
/// updates the bounds from the asset change), or add it.
fn put_mesh(meshes: &mut Assets<Mesh>, old: Option<&Handle<Mesh>>, mesh: Mesh) -> Handle<Mesh> {
    if let Some(h) = old
        && let Some(mut m) = meshes.get_mut(h)
    {
        *m = mesh;
        return h.clone();
    }
    meshes.add(mesh)
}

/// A changed [`ProShape`] rebuilds the object's [`ProMesh`] (keeping its material slots).
pub fn sync_pro_shapes(mut commands: Commands, mut changed: Query<(Entity, &ProShape, Option<&mut ProMesh>), Changed<ProShape>>) {
    for (entity, shape, existing) in &mut changed {
        let mut new = shape.to_pro_mesh();
        match existing {
            Some(mut pm) => {
                new.materials = pm.materials.clone();
                if *pm != new {
                    *pm = new;
                }
            }
            None => {
                commands.entity(entity).insert(new);
            }
        }
    }
}

/// A changed [`ProMesh`] rebuilds its render meshes: the object's `Mesh3d`
/// (faces using its own material) and a [`ProMeshPart`] child per material
/// file. A mesh with world-space automatic UVs is also rebuilt when its
/// object's world transform changed (the transform change is the event; the
/// others skip it).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn sync_pro_meshes(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    asset_server: Res<AssetServer>,
    mut cache: ResMut<SharedMaterialCache>,
    mut standard: ResMut<Assets<StandardMaterial>>,
    files: Res<Assets<MaterialAsset>>,
    changed: Query<
        (
            Entity,
            Ref<ProMesh>,
            Option<&GlobalTransform>,
            Option<&ProMeshRender>,
            Has<MaterialSpec>,
            Has<UsesCustomMaterial>,
            Has<SharedMaterial>,
        ),
        Or<(Changed<ProMesh>, Changed<GlobalTransform>)>,
    >,
    mut removed: RemovedComponents<ProMesh>,
    leftovers: Query<(&ProMeshRender, Option<&Mesh3d>), Without<ProMesh>>,
    parts: Query<(), With<ProMeshPart>>,
) {
    for (entity, pm, gt, render, has_material, custom, shared) in &changed {
        // Only moved: its mesh depends on where it is only with world-space UVs.
        if !pm.is_changed() && !pm.has_world_space_uvs() {
            continue;
        }
        let to_world = gt.map_or(Mat4::IDENTITY, GlobalTransform::to_matrix);
        let normals = pm.corner_normals();
        let mut old_parts: Vec<(String, Entity, Handle<Mesh>)> =
            render.map(|r| r.parts.clone()).unwrap_or_default().into_iter().filter(|(_, e, _)| parts.contains(*e)).collect();
        let mut new_render = ProMeshRender::default();
        for (key, faces) in pm.render_groups() {
            let mesh = pm.build_mesh_at(&faces, &normals, &to_world);
            match key {
                None => {
                    let handle = put_mesh(&mut meshes, render.and_then(|r| r.mesh.as_ref()), mesh);
                    commands.entity(entity).insert(Mesh3d(handle.clone()));
                    new_render.mesh = Some(handle);
                }
                Some(path) => {
                    let material = cache.material_for(&path, &asset_server, &mut standard, &files);
                    let reuse = old_parts.iter().position(|(p, _, _)| *p == path).map(|i| old_parts.remove(i));
                    let (part, handle) = match reuse {
                        Some((_, part, old)) => {
                            let handle = put_mesh(&mut meshes, Some(&old), mesh);
                            commands.entity(part).insert((Mesh3d(handle.clone()), MeshMaterial3d(material)));
                            (part, handle)
                        }
                        None => {
                            let handle = meshes.add(mesh);
                            let part = commands
                                .spawn((
                                    Name::new(format!("ProMesh part ({path})")),
                                    EditorOnly,
                                    ProMeshPart,
                                    Transform::default(),
                                    Visibility::default(),
                                    Mesh3d(handle.clone()),
                                    MeshMaterial3d(material),
                                    ChildOf(entity),
                                ))
                                .id();
                            (part, handle)
                        }
                    };
                    new_render.parts.push((path, part, handle));
                }
            }
        }
        let mut ec = commands.entity(entity);
        if new_render.mesh.is_none() {
            // No face uses the object's own material any more.
            ec.remove::<Mesh3d>();
        }
        if !(has_material || custom || shared) {
            ec.insert(MaterialSpec::default());
        }
        ec.insert(new_render);
        for (_, part, _) in old_parts {
            if let Ok(mut pc) = commands.get_entity(part) {
                pc.despawn();
            }
        }
    }
    for entity in removed.read() {
        let Ok((render, mesh3d)) = leftovers.get(entity) else { continue };
        let Ok(mut ec) = commands.get_entity(entity) else { continue };
        // Only our own mesh (an undone ProBuilderize brings a primitive's back).
        if render.mesh.is_some() && mesh3d.map(|m| &m.0) == render.mesh.as_ref() {
            ec.remove::<Mesh3d>();
        }
        ec.remove::<ProMeshRender>();
        for (_, part, _) in &render.parts {
            if parts.contains(*part)
                && let Ok(mut pc) = commands.get_entity(*part)
            {
                pc.despawn();
            }
        }
    }
}

/// Registers the components and the sync systems (called by `RuntimePlugin`).
pub fn build(app: &mut App) {
    use crate::scene::SceneAppExt;
    app.register_hidden_scene_component::<ProMesh>("Rendering")
        .register_scene_component::<ProShape>("Rendering")
        .register_type::<ProFace>()
        .register_type::<AutoUv>()
        .register_type::<UvFill>()
        .add_systems(
            PostUpdate,
            (sync_pro_shapes, sync_pro_meshes)
                .chain()
                .in_set(crate::RuntimeSystems::Sync)
                .after(crate::sync::sync_mesh_assets)
                .before(crate::sync::sync_materials),
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> ProMesh {
        ProMesh {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y],
            faces: vec![ProFace::new(vec![0, 1, 2, 3])],
            materials: vec![],
        }
    }

    #[test]
    fn a_concave_polygon_triangulates_to_its_area() {
        // An L shape (area 3) in the XZ plane, counter-clockwise seen from +Y.
        let pts: Vec<Vec3> = [(0.0, 0.0), (0.0, 2.0), (2.0, 2.0), (2.0, 1.0), (1.0, 1.0), (1.0, 0.0)]
            .iter()
            .map(|&(x, z)| Vec3::new(x, 0.0, z))
            .collect();
        let n = polygon_normal(&pts);
        assert!(n.y > 0.0, "counter-clockwise from above: {n}");
        let tris = triangulate(&pts, n);
        assert_eq!(tris.len(), 4);
        let area: f32 = tris.iter().map(|t| (pts[t[1]] - pts[t[0]]).cross(pts[t[2]] - pts[t[0]]).length() * 0.5).sum();
        assert!((area - 3.0).abs() < 1e-4, "{area}");
        for t in &tris {
            let tn = (pts[t[1]] - pts[t[0]]).cross(pts[t[2]] - pts[t[0]]);
            assert!(tn.y > 0.0, "every triangle keeps the winding");
        }
        // Clockwise input: same area, triangles still wound like the polygon.
        let rev: Vec<Vec3> = pts.iter().rev().copied().collect();
        let tris = triangulate(&rev, polygon_normal(&rev));
        assert_eq!(tris.len(), 4);
        for t in &tris {
            assert!((rev[t[1]] - rev[t[0]]).cross(rev[t[2]] - rev[t[0]]).y < 0.0);
        }
    }

    #[test]
    fn collinear_corners_make_no_slivers() {
        let pts = vec![Vec3::ZERO, Vec3::new(0.5, 0.0, 0.0), Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y];
        let tris = triangulate(&pts, Vec3::Z);
        assert_eq!(tris.len(), 3);
        for t in &tris {
            assert!((pts[t[1]] - pts[t[0]]).cross(pts[t[2]] - pts[t[0]]).z > 1e-6);
        }
    }

    #[test]
    fn a_square_renders_two_triangles_with_normals_and_uvs() {
        let m = square().to_mesh();
        assert_eq!(m.indices().unwrap().len(), 6);
        let Some(VertexAttributeValues::Float32x3(n)) = m.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!() };
        assert!(n.iter().all(|n| (Vec3::from(*n) - Vec3::Z).length() < 1e-5));
        let Some(VertexAttributeValues::Float32x2(uv)) = m.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
        assert_eq!(uv.len(), 4);
        assert_eq!(square().triangles().len(), 2);
    }

    #[test]
    fn smoothing_groups_share_normals() {
        // Two faces folded at 90 degrees along the X axis.
        let mut m = ProMesh {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 0.0, -1.0), Vec3::new(0.0, 0.0, -1.0), Vec3::new(1.0, -1.0, 0.0), Vec3::new(0.0, -1.0, 0.0)],
            faces: vec![ProFace::new(vec![0, 1, 2, 3]), ProFace::new(vec![5, 4, 1, 0])],
            materials: vec![],
        };
        let flat = m.corner_normals();
        assert!((flat[0][0] - Vec3::Y).length() < 1e-5 && (flat[1][3] - Vec3::Z).length() < 1e-5);
        m.faces[0].smoothing_group = 1;
        m.faces[1].smoothing_group = 1;
        let smooth = m.corner_normals();
        let shared = (Vec3::Y + Vec3::Z).normalize();
        assert!((smooth[0][0] - shared).length() < 1e-5, "{:?}", smooth[0][0]);
        assert!((smooth[0][3] - Vec3::Y).length() < 1e-5, "unshared corners stay flat");
    }

    #[test]
    fn a_bevy_cuboid_becomes_six_quads() {
        let mesh: Mesh = Cuboid::new(2.0, 1.0, 1.0).into();
        let pm = ProMesh::from_mesh(&mesh).unwrap();
        assert_eq!(pm.positions.len(), 8);
        assert_eq!(pm.faces.len(), 6);
        assert!(pm.faces.iter().all(|f| f.indices.len() == 4 && f.smoothing_group == 0 && f.has_uvs()));
        assert!(pm.is_closed());
        assert!((pm.signed_volume() - 2.0).abs() < 1e-4);
    }

    #[test]
    fn a_bevy_sphere_keeps_its_smooth_normals() {
        let mesh: Mesh = Sphere::new(1.0).mesh().uv(16, 8);
        let pm = ProMesh::from_mesh(&mesh).unwrap();
        assert!(pm.faces.iter().all(|f| f.smoothing_group == pm.faces[0].smoothing_group && f.smoothing_group > 0));
        assert!(pm.signed_volume() > 3.0, "{}", pm.signed_volume());
        // A subdivided plane merges into one quad (its inner vertices go).
        let plane: Mesh = Plane3d::default().mesh().size(4.0, 4.0).subdivisions(7).into();
        let pm = ProMesh::from_mesh(&plane).unwrap();
        assert_eq!((pm.positions.len(), pm.faces.len()), (4, 1));
        assert!(pm.face_normal(0).y > 0.99);
    }

    #[test]
    fn material_slots_group_faces() {
        let mut m = square();
        m.faces.push(ProFace { indices: vec![3, 2, 1, 0], material: 1, ..default() });
        m.faces.push(ProFace { indices: vec![0, 1, 2], material: 2, ..default() });
        m.materials = vec![String::new(), "materials/gold.material.ron".into()];
        let groups = m.render_groups();
        assert_eq!(groups.len(), 2, "slot 2 has no file: it uses the object's material");
        assert_eq!(groups[0], (None, vec![0, 2]));
        assert_eq!(groups[1], (Some("materials/gold.material.ron".into()), vec![1]));
    }

    #[test]
    fn validate_reports_bad_data() {
        let mut m = square();
        assert!(m.validate().is_ok());
        m.faces[0].indices.push(9);
        assert!(m.validate().unwrap_err().contains("position 9"));
        m.faces[0].indices = vec![0, 1];
        assert!(m.validate().is_err());
    }

    #[test]
    fn scene_text_round_trips() {
        let m = square();
        let text = ron::to_string(&m).unwrap();
        assert_eq!(ron::from_str::<ProMesh>(&text).unwrap(), m);
    }
}
