//! Boolean operations on editable meshes ([`ProMesh`]): Union, Subtract and
//! Intersect, like ProBuilder's Boolean tool. Pure geometry, no ECS: the
//! editor's Mesh Boolean window and `editor.mesh_boolean` call [`boolean`].
//!
//! The algorithm is csg.js's (Evan Wallace): each solid becomes a BSP tree of
//! its polygons, the polygons of one solid are clipped by the other's tree
//! (split by its planes, the pieces inside it dropped), trees are inverted to
//! turn "inside" into "outside", and what is left of both makes the result.
//!
//! 1. Both meshes go into `a`'s local space (`b` through `a⁻¹ · b`), in f64.
//!    The BSP needs convex polygons: concave faces are cut into triangles
//!    (ear clipping), non-planar ones too. Every polygon keeps its material
//!    slot (b's slots are added to the result's list), smoothing group and
//!    UVs (interpolated where a polygon is cut; empty UVs stay automatic).
//! 2. csg.js's clip / invert steps, with tolerances relative to the meshes'
//!    size ([`REL_EPS`]). The trees are arrays walked with explicit stacks,
//!    so big meshes don't overflow the call stack.
//! 3. Clean-up, so the result stays editable and not a triangle soup: weld
//!    coincident vertices; put every vertex that lies on another face's edge
//!    into that edge (no T-junctions: every edge is shared by exactly two
//!    faces); drop zero-area pieces and zero-thickness wall pairs; merge
//!    neighbouring fragments on one plane with the same material, smoothing
//!    group and UV mapping back into larger polygons (they may be concave,
//!    never with holes); drop vertices left in the middle of a straight edge.
//!
//! Inputs must be closed: every edge shared by two faces, wound the same way
//! (vertices that lie on an edge count as splitting it). An open mesh (a
//! Plane, a model with holes) has no inside, so the operation means nothing:
//! [`CsgError::NotClosed`]. Faces with no area are ignored. An empty mesh is
//! empty space (a Union gives the other mesh, a Subtract by it gives `a`).

use std::collections::{HashMap, HashSet};
use std::fmt;

use bevy::math::{Affine3A, DVec2, DVec3};

use crate::pro_mesh::{ProFace, ProMesh};

/// Tolerances (for "on a plane", "the same point", "on an edge") are this
/// fraction of the two meshes' size (their bounding box's diagonal): 0.01 mm
/// on a 1 m object.
const REL_EPS: f64 = 1e-5;
/// Two neighbouring fragments are on one plane when the cosine of the angle
/// between their normals is above this (an angle under about 0.003 degrees).
const SAME_NORMAL_COS: f64 = 1.0 - 1e-9;
/// UVs closer than this are the same (merging fragments needs the same
/// mapping on both sides of their shared edge).
const UV_EPS: f64 = 1e-5;

/// What [`boolean`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CsgOp {
    /// Everything inside either mesh.
    Union,
    /// What is inside `a` but not inside `b` (`b` cuts `a`).
    Subtract,
    /// Only what is inside both.
    Intersect,
}

impl CsgOp {
    pub const ALL: [CsgOp; 3] = [CsgOp::Union, CsgOp::Subtract, CsgOp::Intersect];

    /// "Union", "Subtract", "Intersect".
    pub fn label(self) -> &'static str {
        match self {
            CsgOp::Union => "Union",
            CsgOp::Subtract => "Subtract",
            CsgOp::Intersect => "Intersect",
        }
    }

    /// From a name, any case: union / subtract / intersect (also difference,
    /// intersection).
    pub fn parse(name: &str) -> Option<CsgOp> {
        match name.trim().to_ascii_lowercase().as_str() {
            "union" => Some(CsgOp::Union),
            "subtract" | "difference" => Some(CsgOp::Subtract),
            "intersect" | "intersection" => Some(CsgOp::Intersect),
            _ => None,
        }
    }
}

/// Which input an error is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operand {
    A,
    B,
}

impl fmt::Display for Operand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Operand::A => write!(f, "the first mesh (A)"),
            Operand::B => write!(f, "the second mesh (B)"),
        }
    }
}

/// Why [`boolean`] made nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum CsgError {
    /// A face names a vertex the mesh doesn't have.
    BadIndex { operand: Operand, face: usize, index: u32 },
    /// A position or the transform is NaN or infinite, or the transform
    /// squashes the mesh flat (a scale of 0).
    NotFinite { operand: Operand },
    /// The mesh has holes (edges with a face on one side only) or faces
    /// turned the other way than their neighbours: it encloses no volume,
    /// so it has no inside to add, cut or keep.
    NotClosed { operand: Operand, open_edges: usize },
    /// Nothing is left (an Intersect of meshes that don't overlap, a
    /// Subtract that removes everything).
    EmptyResult,
}

impl fmt::Display for CsgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CsgError::BadIndex { operand, face, index } => {
                write!(f, "{operand} is broken: face {face} uses vertex {index}, which doesn't exist")
            }
            CsgError::NotFinite { operand } => {
                write!(f, "{operand} has an invalid position or transform (NaN, infinite or a scale of 0)")
            }
            CsgError::NotClosed { operand, open_edges } => write!(
                f,
                "{operand} is not a closed mesh ({open_edges} edges have a face on one side only, or faces point \
                 different ways), so it has no inside: Boolean operations need solid, watertight meshes"
            ),
            CsgError::EmptyResult => write!(f, "nothing is left: the result is empty (do the meshes overlap?)"),
        }
    }
}

impl std::error::Error for CsgError {}

/// `a` `op` `b`: a new mesh in `a`'s local space. `a_to_world` / `b_to_world`
/// place the meshes in the world (their objects' global transforms); only
/// their relation matters. Faces keep their material: `a`'s slots stay as
/// they are, `b`'s slots are added to the result's `materials` (a file `a`
/// already uses keeps its slot; `b`'s empty slot 0 means the result
/// object's default material, like `a`'s). Smoothing groups and UVs are kept
/// (UVs interpolated where a face is cut, empty ones stay automatic).
pub fn boolean(
    a: &ProMesh,
    a_to_world: Affine3A,
    b: &ProMesh,
    b_to_world: Affine3A,
    op: CsgOp,
) -> Result<ProMesh, CsgError> {
    let a_world = a_to_world.as_daffine3();
    let b_world = b_to_world.as_daffine3();
    let det_a = a_world.matrix3.determinant();
    if !a_world.is_finite() || !det_a.is_finite() || det_a == 0.0 {
        return Err(CsgError::NotFinite { operand: Operand::A });
    }
    let b_to_a = a_world.inverse() * b_world;
    let det_b = b_to_a.matrix3.determinant();
    if !b_to_a.is_finite() || !det_b.is_finite() || det_b == 0.0 {
        return Err(CsgError::NotFinite { operand: Operand::B });
    }
    check_indices(a, Operand::A)?;
    check_indices(b, Operand::B)?;
    let a_pos: Vec<DVec3> = a.positions.iter().map(|p| p.as_dvec3()).collect();
    let b_pos: Vec<DVec3> = b.positions.iter().map(|p| b_to_a.transform_point3(p.as_dvec3())).collect();
    if a_pos.iter().any(|p| !p.is_finite()) {
        return Err(CsgError::NotFinite { operand: Operand::A });
    }
    if b_pos.iter().any(|p| !p.is_finite()) {
        return Err(CsgError::NotFinite { operand: Operand::B });
    }
    let eps = REL_EPS * extent(&a_pos, &b_pos);
    for (pos, mesh, operand) in [(&a_pos, a, Operand::A), (&b_pos, b, Operand::B)] {
        let open_edges = open_edge_count(pos, mesh, eps);
        if open_edges > 0 {
            return Err(CsgError::NotClosed { operand, open_edges });
        }
    }

    // Material slots: a's as they are, b's added (by file).
    let mut materials = a.materials.clone();
    if materials.is_empty() {
        materials.push(String::new());
    }
    let mut b_slots: HashMap<u32, u32> = HashMap::new();
    for face in &b.faces {
        if !b_slots.contains_key(&face.material) {
            let name = b.materials.get(face.material as usize).cloned().unwrap_or_default();
            let slot = match materials.iter().position(|m| *m == name) {
                Some(i) => i as u32,
                None => {
                    materials.push(name);
                    (materials.len() - 1) as u32
                }
            };
            b_slots.insert(face.material, slot);
        }
    }

    let a_polys = polygons(&a_pos, a, &|m| m, false, eps);
    // A mirrored b (negative scale) is wound the other way round in a's space.
    let b_polys = polygons(&b_pos, b, &|m| b_slots.get(&m).copied().unwrap_or(0), det_b < 0.0, eps);
    let polys = match op {
        CsgOp::Union if a_polys.is_empty() => b_polys,
        CsgOp::Union if b_polys.is_empty() => a_polys,
        CsgOp::Subtract if a_polys.is_empty() => Vec::new(),
        CsgOp::Subtract if b_polys.is_empty() => a_polys,
        CsgOp::Intersect if a_polys.is_empty() || b_polys.is_empty() => Vec::new(),
        _ => csg(a_polys, b_polys, op, eps),
    };
    let mesh = finish(polys, materials, eps);
    if mesh.faces.is_empty() {
        return Err(CsgError::EmptyResult);
    }
    Ok(mesh)
}

fn check_indices(mesh: &ProMesh, operand: Operand) -> Result<(), CsgError> {
    for (face, f) in mesh.faces.iter().enumerate() {
        if let Some(&index) = f.indices.iter().find(|&&i| i as usize >= mesh.positions.len()) {
            return Err(CsgError::BadIndex { operand, face, index });
        }
    }
    Ok(())
}

/// The diagonal of both meshes' bounding box (1 when there is nothing).
fn extent(a: &[DVec3], b: &[DVec3]) -> f64 {
    let mut points = a.iter().chain(b);
    let Some(&first) = points.next() else { return 1.0 };
    let (min, max) = points.fold((first, first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    let size = (max - min).length();
    if size > 0.0 { size } else { 1.0 }
}

// ---------------------------------------------------------------------------
// Polygons and planes
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Plane {
    normal: DVec3,
    /// `normal · p` for the points `p` on the plane.
    w: f64,
}

impl Plane {
    /// The plane of a polygon (the normal from the sum of its fan's cross
    /// products, so every corner counts), or None when it has (almost) no
    /// area.
    fn of(points: &[DVec3], eps: f64) -> Option<Plane> {
        if points.len() < 3 {
            return None;
        }
        let o = points[0];
        let mut n = DVec3::ZERO;
        for pair in points[1..].windows(2) {
            n += (pair[0] - o).cross(pair[1] - o);
        }
        let len = n.length();
        // (Twice the area; NaN counts as none.)
        if len.is_nan() || len <= eps * eps {
            return None;
        }
        let normal = n / len;
        let centroid = points.iter().copied().sum::<DVec3>() / points.len() as f64;
        Some(Plane { normal, w: normal.dot(centroid) })
    }

    fn distance(&self, p: DVec3) -> f64 {
        self.normal.dot(p) - self.w
    }

    fn flip(&mut self) {
        self.normal = -self.normal;
        self.w = -self.w;
    }

    fn same(&self, other: &Plane, eps: f64) -> bool {
        self.normal.dot(other.normal) > SAME_NORMAL_COS && (self.w - other.w).abs() <= eps
    }
}

/// What a face carries besides its shape. (Vertex colours are not carried
/// through a boolean.)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FaceInfo {
    /// Slot in the result's `materials`.
    material: u32,
    smoothing_group: u32,
    /// The automatic UV settings (faces with different ones don't merge).
    auto_uv: crate::pro_mesh::AutoUv,
}

/// A convex polygon in the BSP stage.
#[derive(Clone, Debug)]
struct Poly {
    verts: Vec<DVec3>,
    /// Per corner; None = automatic UVs.
    uvs: Option<Vec<DVec2>>,
    /// The plane of the input face it comes from (fragments keep it, so the
    /// pieces of one face stay exactly on one plane).
    plane: Plane,
    info: FaceInfo,
}

impl Poly {
    fn flip(&mut self) {
        self.verts.reverse();
        if let Some(uvs) = &mut self.uvs {
            uvs.reverse();
        }
        self.plane.flip();
    }
}

/// A mesh's faces as convex polygons in `pos`'s space.
fn polygons(pos: &[DVec3], mesh: &ProMesh, material: &dyn Fn(u32) -> u32, flip: bool, eps: f64) -> Vec<Poly> {
    let mut out = Vec::new();
    for face in &mesh.faces {
        let info = FaceInfo { material: material(face.material), smoothing_group: face.smoothing_group, auto_uv: face.uv };
        let has_uvs = !face.uvs.is_empty() && face.uvs.len() == face.indices.len();
        let mut verts: Vec<DVec3> = Vec::with_capacity(face.indices.len());
        let mut uvs: Vec<DVec2> = Vec::new();
        for (k, &i) in face.indices.iter().enumerate() {
            let p = pos[i as usize];
            // Repeated corners (the same point twice in a row) carry nothing.
            if verts.last().is_some_and(|q: &DVec3| q.distance(p) <= eps) {
                continue;
            }
            verts.push(p);
            if has_uvs {
                uvs.push(face.uvs[k].as_dvec2());
            }
        }
        while verts.len() > 1 && verts[0].distance(verts[verts.len() - 1]) <= eps {
            verts.pop();
            if has_uvs {
                uvs.pop();
            }
        }
        if flip {
            verts.reverse();
            uvs.reverse();
        }
        let uvs = has_uvs.then_some(uvs);
        let Some(plane) = Plane::of(&verts, eps) else { continue };
        let planar = verts.iter().all(|v| plane.distance(*v).abs() <= eps);
        if planar && is_convex(&verts, plane.normal, eps) {
            out.push(Poly { verts, uvs, plane, info });
            continue;
        }
        // The BSP splits convex polygons only: cut it into triangles (a
        // concave face by ear clipping, a warped one as a fan).
        let triangles = if planar { ear_clip(&verts, plane.normal) } else { fan(verts.len()) };
        for [i, j, k] in triangles {
            let tv = vec![verts[i], verts[j], verts[k]];
            let tuv = uvs.as_ref().map(|u| vec![u[i], u[j], u[k]]);
            let tplane = if planar { Some(plane) } else { Plane::of(&tv, eps) };
            if let Some(tplane) = tplane {
                out.push(Poly { verts: tv, uvs: tuv, plane: tplane, info });
            }
        }
    }
    out
}

fn fan(n: usize) -> Vec<[usize; 3]> {
    (1..n.saturating_sub(1)).map(|i| [0, i, i + 1]).collect()
}

/// Every corner turns the same way around `normal` (straight corners allowed).
fn is_convex(verts: &[DVec3], normal: DVec3, eps: f64) -> bool {
    let n = verts.len();
    (0..n).all(|i| {
        let (a, b, c) = (verts[i], verts[(i + 1) % n], verts[(i + 2) % n]);
        let (e1, e2) = (b - a, c - b);
        e1.cross(e2).dot(normal) >= -eps * (e1.length() + e2.length())
    })
}

/// Triangles of a simple polygon (concave allowed) that winds
/// counter-clockwise around `normal`, as corner numbers.
fn ear_clip(verts: &[DVec3], normal: DVec3) -> Vec<[usize; 3]> {
    let size = verts.iter().map(|v| v.distance(verts[0])).fold(0.0, f64::max);
    // Twice a triangle's area, below which it counts as none.
    let tiny = 1e-12 * size * size;
    let area = |a: usize, b: usize, c: usize| (verts[b] - verts[a]).cross(verts[c] - verts[a]).dot(normal);
    let mut rest: Vec<usize> = (0..verts.len()).collect();
    let mut triangles = Vec::new();
    while rest.len() > 3 {
        let m = rest.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (rest[(i + m - 1) % m], rest[i], rest[(i + 1) % m]);
            if area(a, b, c) <= tiny {
                return false; // reflex or straight corner
            }
            // No other corner inside the triangle or on its edges.
            !rest.iter().any(|&p| {
                p != a
                    && p != b
                    && p != c
                    && area(a, b, p) >= -tiny
                    && area(b, c, p) >= -tiny
                    && area(c, a, p) >= -tiny
            })
        });
        match ear {
            Some(i) => {
                triangles.push([rest[(i + m - 1) % m], rest[i], rest[(i + 1) % m]]);
                rest.remove(i);
            }
            None => {
                // A straight corner (or a fold back): a triangle with no
                // area, dropping it changes nothing.
                let flat = (0..m).find(|&i| area(rest[(i + m - 1) % m], rest[i], rest[(i + 1) % m]).abs() <= tiny);
                match flat {
                    Some(i) => {
                        rest.remove(i);
                    }
                    None => {
                        // The outline crosses itself: a fan is the best there is.
                        triangles.extend(fan(rest.len()).into_iter().map(|[i, j, k]| [rest[i], rest[j], rest[k]]));
                        return triangles;
                    }
                }
            }
        }
    }
    if rest.len() == 3 && area(rest[0], rest[1], rest[2]) > tiny {
        triangles.push([rest[0], rest[1], rest[2]]);
    }
    triangles
}

// ---------------------------------------------------------------------------
// BSP (csg.js)
// ---------------------------------------------------------------------------

const COPLANAR: u8 = 0;
const FRONT: u8 = 1;
const BACK: u8 = 2;
const SPANNING: u8 = 3;

/// Where a polygon is relative to a plane.
enum Split {
    /// On the plane, facing its way.
    CoplanarFront(Poly),
    /// On the plane, facing the other way.
    CoplanarBack(Poly),
    Front(Poly),
    Back(Poly),
    /// Cut in two (a side may be None when its piece has no corners left).
    Spanning(Option<Poly>, Option<Poly>),
}

fn split(plane: &Plane, poly: Poly, eps: f64) -> Split {
    let d: Vec<f64> = poly.verts.iter().map(|v| plane.distance(*v)).collect();
    let types: Vec<u8> = d.iter().map(|&t| if t < -eps { BACK } else if t > eps { FRONT } else { COPLANAR }).collect();
    match types.iter().fold(COPLANAR, |acc, t| acc | t) {
        COPLANAR => {
            if plane.normal.dot(poly.plane.normal) > 0.0 {
                Split::CoplanarFront(poly)
            } else {
                Split::CoplanarBack(poly)
            }
        }
        FRONT => Split::Front(poly),
        BACK => Split::Back(poly),
        _ => {
            let n = poly.verts.len();
            let (mut fv, mut bv) = (Vec::with_capacity(n + 1), Vec::with_capacity(n + 1));
            let (mut fu, mut bu) = (Vec::new(), Vec::new());
            for i in 0..n {
                let j = (i + 1) % n;
                let (ti, tj) = (types[i], types[j]);
                let vi = poly.verts[i];
                let ui = poly.uvs.as_ref().map(|u| u[i]);
                if ti != BACK {
                    fv.push(vi);
                    fu.extend(ui);
                }
                if ti != FRONT {
                    bv.push(vi);
                    bu.extend(ui);
                }
                if (ti | tj) == SPANNING {
                    let t = d[i] / (d[i] - d[j]);
                    let v = vi.lerp(poly.verts[j], t);
                    fv.push(v);
                    bv.push(v);
                    if let Some(u) = &poly.uvs {
                        let uv = u[i].lerp(u[j], t);
                        fu.push(uv);
                        bu.push(uv);
                    }
                }
            }
            let has_uvs = poly.uvs.is_some();
            let piece = |verts: Vec<DVec3>, uvs: Vec<DVec2>| {
                (verts.len() >= 3).then(|| Poly { verts, uvs: has_uvs.then_some(uvs), plane: poly.plane, info: poly.info })
            };
            Split::Spanning(piece(fv, fu), piece(bv, bu))
        }
    }
}

#[derive(Default)]
struct Node {
    /// None only for the root of an empty tree.
    plane: Option<Plane>,
    front: Option<usize>,
    back: Option<usize>,
    /// The polygons on this node's plane.
    polys: Vec<Poly>,
}

/// csg.js's `CSG.Node` tree, its nodes in one array (index 0 is the root).
struct Bsp {
    nodes: Vec<Node>,
    eps: f64,
}

impl Bsp {
    fn new(polys: Vec<Poly>, eps: f64) -> Bsp {
        let mut bsp = Bsp { nodes: vec![Node::default()], eps };
        bsp.build(polys);
        bsp
    }

    /// Add polygons to the tree (csg.js `build`).
    fn build(&mut self, polys: Vec<Poly>) {
        let mut stack = vec![(0usize, polys)];
        while let Some((ni, polys)) = stack.pop() {
            let Some(first) = polys.first() else { continue };
            let plane = *self.nodes[ni].plane.get_or_insert(first.plane);
            let (mut front, mut back) = (Vec::new(), Vec::new());
            for p in polys {
                match split(&plane, p, self.eps) {
                    Split::CoplanarFront(p) | Split::CoplanarBack(p) => self.nodes[ni].polys.push(p),
                    Split::Front(p) => front.push(p),
                    Split::Back(p) => back.push(p),
                    Split::Spanning(f, b) => {
                        front.extend(f);
                        back.extend(b);
                    }
                }
            }
            if !front.is_empty() {
                let child = self.child(ni, true);
                stack.push((child, front));
            }
            if !back.is_empty() {
                let child = self.child(ni, false);
                stack.push((child, back));
            }
        }
    }

    fn child(&mut self, ni: usize, front: bool) -> usize {
        let existing = if front { self.nodes[ni].front } else { self.nodes[ni].back };
        if let Some(c) = existing {
            return c;
        }
        let c = self.nodes.len();
        self.nodes.push(Node::default());
        if front {
            self.nodes[ni].front = Some(c);
        } else {
            self.nodes[ni].back = Some(c);
        }
        c
    }

    /// Solid becomes empty space and the other way round.
    fn invert(&mut self) {
        for node in &mut self.nodes {
            for p in &mut node.polys {
                p.flip();
            }
            if let Some(plane) = &mut node.plane {
                plane.flip();
            }
            std::mem::swap(&mut node.front, &mut node.back);
        }
    }

    /// The parts of `polys` outside this tree's solid.
    fn clip_polygons(&self, polys: Vec<Poly>) -> Vec<Poly> {
        let mut out = Vec::new();
        let mut stack = vec![(0usize, polys)];
        while let Some((ni, polys)) = stack.pop() {
            let node = &self.nodes[ni];
            let Some(plane) = node.plane else {
                out.extend(polys);
                continue;
            };
            let (mut front, mut back) = (Vec::new(), Vec::new());
            for p in polys {
                match split(&plane, p, self.eps) {
                    Split::CoplanarFront(p) | Split::Front(p) => front.push(p),
                    Split::CoplanarBack(p) | Split::Back(p) => back.push(p),
                    Split::Spanning(f, b) => {
                        front.extend(f);
                        back.extend(b);
                    }
                }
            }
            match node.front {
                Some(f) if !front.is_empty() => stack.push((f, front)),
                Some(_) => {}
                None => out.extend(front),
            }
            // Behind a leaf is inside the solid: those pieces go.
            if let Some(b) = node.back
                && !back.is_empty()
            {
                stack.push((b, back));
            }
        }
        out
    }

    /// Remove the parts of this tree's polygons inside `other`'s solid.
    fn clip_to(&mut self, other: &Bsp) {
        for node in &mut self.nodes {
            let polys = std::mem::take(&mut node.polys);
            node.polys = other.clip_polygons(polys);
        }
    }

    fn into_polygons(self) -> Vec<Poly> {
        self.nodes.into_iter().flat_map(|n| n.polys).collect()
    }
}

/// csg.js's `union` / `subtract` / `intersect`.
fn csg(a: Vec<Poly>, b: Vec<Poly>, op: CsgOp, eps: f64) -> Vec<Poly> {
    let mut a = Bsp::new(a, eps);
    let mut b = Bsp::new(b, eps);
    match op {
        CsgOp::Union => {
            a.clip_to(&b);
            b.clip_to(&a);
            b.invert();
            b.clip_to(&a);
            b.invert();
            a.build(b.into_polygons());
        }
        CsgOp::Subtract => {
            a.invert();
            a.clip_to(&b);
            b.clip_to(&a);
            b.invert();
            b.clip_to(&a);
            b.invert();
            a.build(b.into_polygons());
            a.invert();
        }
        CsgOp::Intersect => {
            a.invert();
            b.clip_to(&a);
            b.invert();
            a.clip_to(&b);
            b.clip_to(&a);
            a.build(b.into_polygons());
            a.invert();
        }
    }
    a.into_polygons()
}

// ---------------------------------------------------------------------------
// Clean-up: an indexed, closed, editable mesh
// ---------------------------------------------------------------------------

/// A polygon of the result, by vertex number.
#[derive(Clone, Debug)]
struct Face {
    idx: Vec<u32>,
    uvs: Option<Vec<DVec2>>,
    plane: Plane,
    info: FaceInfo,
}

impl Face {
    fn remove_corner(&mut self, k: usize) {
        self.idx.remove(k);
        if let Some(uvs) = &mut self.uvs {
            uvs.remove(k);
        }
    }

    /// Drop repeated corners and spikes (an edge out to a corner and
    /// straight back). Returns whether a polygon is left.
    fn clean(&mut self) -> bool {
        loop {
            let n = self.idx.len();
            if n < 3 {
                return false;
            }
            if let Some(k) = (0..n).find(|&k| self.idx[k] == self.idx[(k + 1) % n]) {
                self.remove_corner((k + 1) % n);
                continue;
            }
            if let Some(k) = (0..n).find(|&k| self.idx[(k + n - 1) % n] == self.idx[(k + 1) % n]) {
                // p, k, p: drop k and the second p.
                let next = (k + 1) % n;
                let (first, second) = if next > k { (next, k) } else { (k, next) };
                self.remove_corner(first);
                self.remove_corner(second);
                continue;
            }
            return true;
        }
    }
}

/// Joins points closer than `eps` (a hash grid of `eps` cells).
struct Welder {
    eps: f64,
    grid: HashMap<(i64, i64, i64), Vec<u32>>,
    points: Vec<DVec3>,
}

impl Welder {
    fn new(eps: f64) -> Welder {
        Welder { eps, grid: HashMap::new(), points: Vec::new() }
    }

    fn cell(&self, p: DVec3) -> (i64, i64, i64) {
        let c = p / self.eps;
        (c.x.floor() as i64, c.y.floor() as i64, c.z.floor() as i64)
    }

    fn add(&mut self, p: DVec3) -> u32 {
        let (x, y, z) = self.cell(p);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = self.grid.get(&(x + dx, y + dy, z + dz)) {
                        for &i in list {
                            if self.points[i as usize].distance_squared(p) <= self.eps * self.eps {
                                return i;
                            }
                        }
                    }
                }
            }
        }
        let i = self.points.len() as u32;
        self.points.push(p);
        self.grid.entry((x, y, z)).or_default().push(i);
        i
    }
}

/// Edges with a face on one side only (or two faces running the same way),
/// after welding and splitting edges at the vertices on them.
fn open_edge_count(pos: &[DVec3], mesh: &ProMesh, eps: f64) -> usize {
    let mut welder = Welder::new(eps);
    let mut faces: Vec<Face> = mesh
        .faces
        .iter()
        .map(|f| Face {
            idx: f.indices.iter().map(|&i| welder.add(pos[i as usize])).collect(),
            uvs: None,
            plane: Plane::default(),
            info: FaceInfo::default(),
        })
        .collect();
    tidy(&welder.points, &mut faces, eps);
    // Each edge once each way: +1 one way, -1 the other, 0 when closed.
    let mut balance: HashMap<(u32, u32), i32> = HashMap::new();
    for f in &faces {
        let n = f.idx.len();
        for k in 0..n {
            let (u, v) = (f.idx[k], f.idx[(k + 1) % n]);
            *balance.entry((u.min(v), u.max(v))).or_default() += if u < v { 1 } else { -1 };
        }
    }
    balance.values().filter(|&&b| b != 0).count()
}

/// Weld, split edges at the vertices on them, clean, merge, and make the
/// result mesh.
fn finish(polys: Vec<Poly>, materials: Vec<String>, eps: f64) -> ProMesh {
    let mut welder = Welder::new(eps);
    let mut faces: Vec<Face> = polys
        .into_iter()
        .map(|p| Face {
            idx: p.verts.iter().map(|v| welder.add(*v)).collect(),
            uvs: p.uvs,
            plane: p.plane,
            info: p.info,
        })
        .collect();
    let points = welder.points;
    tidy(&points, &mut faces, eps);
    remove_opposite_pairs(&mut faces);
    merge_coplanar(&mut faces, eps);
    remove_straight_corners(&points, &mut faces, eps);
    faces.retain_mut(|f| f.clean());
    to_pro_mesh(&points, faces, materials)
}

/// Clean the faces, split their edges at vertices lying on them (T-junctions)
/// and clean again (a sliver whose corner lies on its own edge folds flat
/// and goes).
fn tidy(points: &[DVec3], faces: &mut Vec<Face>, eps: f64) {
    faces.retain_mut(|f| f.clean());
    split_edges_at_vertices(points, faces, eps);
    faces.retain_mut(|f| f.clean());
}

fn split_edges_at_vertices(points: &[DVec3], faces: &mut [Face], eps: f64) {
    // Vertices by x, so an edge looks only at those in its x range.
    let mut order: Vec<u32> = (0..points.len() as u32).collect();
    order.sort_by(|a, b| points[*a as usize].x.total_cmp(&points[*b as usize].x));
    let xs: Vec<f64> = order.iter().map(|&i| points[i as usize].x).collect();
    for f in faces.iter_mut() {
        let n = f.idx.len();
        let mut idx = Vec::with_capacity(n);
        let mut uvs = f.uvs.as_ref().map(|_| Vec::with_capacity(n));
        for k in 0..n {
            let (a, b) = (f.idx[k], f.idx[(k + 1) % n]);
            idx.push(a);
            if let (Some(out), Some(src)) = (&mut uvs, &f.uvs) {
                out.push(src[k]);
            }
            let (pa, pb) = (points[a as usize], points[b as usize]);
            let d = pb - pa;
            let len2 = d.length_squared();
            if len2 <= eps * eps {
                continue;
            }
            let (lo, hi) = (pa.x.min(pb.x) - eps, pa.x.max(pb.x) + eps);
            let start = xs.partition_point(|&x| x < lo);
            let mut hits: Vec<(f64, u32)> = Vec::new();
            for &v in &order[start..] {
                let pv = points[v as usize];
                if pv.x > hi {
                    break;
                }
                if v == a || v == b {
                    continue;
                }
                let t = (pv - pa).dot(d) / len2;
                if t <= 0.0 || t >= 1.0 || pv.distance_squared(pa + d * t) > eps * eps {
                    continue;
                }
                hits.push((t, v));
            }
            hits.sort_by(|x, y| x.0.total_cmp(&y.0));
            hits.dedup_by_key(|h| h.1);
            for (t, v) in hits {
                idx.push(v);
                if let (Some(out), Some(src)) = (&mut uvs, &f.uvs) {
                    out.push(src[k].lerp(src[(k + 1) % n], t));
                }
            }
        }
        f.idx = idx;
        f.uvs = uvs;
    }
}

/// Two faces on the same corners facing opposite ways are a wall with no
/// thickness (what is left where two solids only touch): both go.
fn remove_opposite_pairs(faces: &mut Vec<Face>) {
    fn canonical(mut idx: Vec<u32>) -> Vec<u32> {
        let start = idx.iter().enumerate().min_by_key(|(_, v)| **v).map_or(0, |(i, _)| i);
        idx.rotate_left(start);
        idx
    }
    let mut by_corners: HashMap<Vec<u32>, Vec<usize>> = HashMap::new();
    for (i, f) in faces.iter().enumerate() {
        by_corners.entry(canonical(f.idx.clone())).or_default().push(i);
    }
    let mut dead = vec![false; faces.len()];
    for i in 0..faces.len() {
        if dead[i] {
            continue;
        }
        let reversed = canonical(faces[i].idx.iter().rev().copied().collect());
        let partner = by_corners.get(&reversed).and_then(|list| list.iter().copied().find(|&j| j != i && !dead[j]));
        if let Some(j) = partner {
            dead[i] = true;
            dead[j] = true;
        }
    }
    let mut i = 0;
    faces.retain(|_| {
        let keep = !dead[i];
        i += 1;
        keep
    });
}

/// Same plane, material, smoothing group and UV mapping.
fn mergeable(f: &Face, g: &Face, eps: f64) -> bool {
    if f.info != g.info || !f.plane.same(&g.plane, eps) {
        return false;
    }
    match (&f.uvs, &g.uvs) {
        (None, None) => true,
        (Some(fu), Some(gu)) => f.idx.iter().zip(fu).all(|(v, uv)| {
            g.idx.iter().position(|w| w == v).is_none_or(|k| uv.distance(gu[k]) <= UV_EPS)
        }),
        _ => false,
    }
}

/// `f` and `g` joined across `f`'s edge `k` (which `g` has the other way
/// round), or None when that would not be one simple polygon (it would
/// touch itself or enclose a hole).
fn joined(f: &Face, k: usize, g: &Face) -> Option<Face> {
    let (n, m) = (f.idx.len(), g.idx.len());
    let (u, v) = (f.idx[k], f.idx[(k + 1) % n]);
    let j = (0..m).find(|&j| g.idx[j] == v && g.idx[(j + 1) % m] == u)?;
    let mut out = Face {
        idx: Vec::with_capacity(n + m - 2),
        uvs: f.uvs.as_ref().map(|_| Vec::with_capacity(n + m - 2)),
        plane: f.plane,
        info: f.info,
    };
    // f from v round to u, then g after u up to before v.
    for t in 0..n {
        let s = (k + 1 + t) % n;
        out.idx.push(f.idx[s]);
        if let (Some(o), Some(src)) = (&mut out.uvs, &f.uvs) {
            o.push(src[s]);
        }
    }
    for t in 0..m - 2 {
        let s = (j + 2 + t) % m;
        out.idx.push(g.idx[s]);
        if let (Some(o), Some(src)) = (&mut out.uvs, &g.uvs) {
            o.push(src[s]);
        }
    }
    // More shared edges in a row come out as spikes; clean takes them away.
    if !out.clean() {
        return None;
    }
    let mut seen = HashSet::new();
    out.idx.iter().all(|i| seen.insert(*i)).then_some(out)
}

/// Merge neighbouring faces that are on one plane with the same material,
/// smoothing group and UVs (the fragments the BSP cut) into bigger polygons.
fn merge_coplanar(faces: &mut Vec<Face>, eps: f64) {
    loop {
        let mut edges: HashMap<(u32, u32), usize> = HashMap::new();
        for (fi, f) in faces.iter().enumerate() {
            let n = f.idx.len();
            for k in 0..n {
                edges.insert((f.idx[k], f.idx[(k + 1) % n]), fi);
            }
        }
        // Faces merged in this pass wait for the next (the edge map is
        // about them as they were).
        let mut touched = vec![false; faces.len()];
        let mut dead = vec![false; faces.len()];
        let mut merged_any = false;
        for fi in 0..faces.len() {
            if touched[fi] || dead[fi] {
                continue;
            }
            let n = faces[fi].idx.len();
            for k in 0..n {
                let (u, v) = (faces[fi].idx[k], faces[fi].idx[(k + 1) % n]);
                let Some(&gi) = edges.get(&(v, u)) else { continue };
                if gi == fi || touched[gi] || dead[gi] || !mergeable(&faces[fi], &faces[gi], eps) {
                    continue;
                }
                if let Some(m) = joined(&faces[fi], k, &faces[gi]) {
                    faces[fi] = m;
                    dead[gi] = true;
                    touched[fi] = true;
                    touched[gi] = true;
                    merged_any = true;
                    break;
                }
            }
        }
        let mut i = 0;
        faces.retain(|_| {
            let keep = !dead[i];
            i += 1;
            keep
        });
        if !merged_any {
            return;
        }
    }
}

/// Drop corners in the middle of a straight edge (left where fragments were
/// merged): a vertex used by exactly two faces, one on each side of the same
/// straight line, with UVs that follow the line.
fn remove_straight_corners(points: &[DVec3], faces: &mut [Face], eps: f64) {
    let between = |p: DVec3, v: DVec3, n: DVec3| {
        let d = n - p;
        let len2 = d.length_squared();
        if len2 <= eps * eps {
            return None;
        }
        let t = (v - p).dot(d) / len2;
        (t > 0.0 && t < 1.0 && v.distance_squared(p + d * t) <= eps * eps).then_some(t)
    };
    let uv_follows = |f: &Face, k: usize, t: f64| {
        let n = f.idx.len();
        f.uvs.as_ref().is_none_or(|u| u[k].distance(u[(k + n - 1) % n].lerp(u[(k + 1) % n], t)) <= UV_EPS)
    };
    loop {
        let mut uses: Vec<Vec<usize>> = vec![Vec::new(); points.len()];
        for (fi, f) in faces.iter().enumerate() {
            for &v in &f.idx {
                uses[v as usize].push(fi);
            }
        }
        let mut removed = false;
        for (v, users) in uses.iter().enumerate() {
            let &[fi, gi] = users.as_slice() else { continue };
            if fi == gi || faces[fi].idx.len() <= 3 || faces[gi].idx.len() <= 3 {
                continue;
            }
            let v = v as u32;
            let (Some(kf), Some(kg)) = (faces[fi].idx.iter().position(|&x| x == v), faces[gi].idx.iter().position(|&x| x == v))
            else {
                continue;
            };
            let (nf, ng) = (faces[fi].idx.len(), faces[gi].idx.len());
            let (fp, fnx) = (faces[fi].idx[(kf + nf - 1) % nf], faces[fi].idx[(kf + 1) % nf]);
            let (gp, gnx) = (faces[gi].idx[(kg + ng - 1) % ng], faces[gi].idx[(kg + 1) % ng]);
            if fp != gnx || fnx != gp {
                continue;
            }
            let Some(t) = between(points[fp as usize], points[v as usize], points[fnx as usize]) else { continue };
            if !uv_follows(&faces[fi], kf, t) || !uv_follows(&faces[gi], kg, 1.0 - t) {
                continue;
            }
            faces[fi].remove_corner(kf);
            faces[gi].remove_corner(kg);
            removed = true;
        }
        if !removed {
            return;
        }
    }
}

fn to_pro_mesh(points: &[DVec3], faces: Vec<Face>, materials: Vec<String>) -> ProMesh {
    let mut remap: Vec<Option<u32>> = vec![None; points.len()];
    let mut positions = Vec::new();
    let mut out = Vec::with_capacity(faces.len());
    for f in faces {
        let mut indices = Vec::with_capacity(f.idx.len());
        for &i in &f.idx {
            let new = match remap[i as usize] {
                Some(n) => n,
                None => {
                    positions.push(points[i as usize].as_vec3());
                    let n = (positions.len() - 1) as u32;
                    remap[i as usize] = Some(n);
                    n
                }
            };
            indices.push(new);
        }
        out.push(ProFace {
            indices,
            material: f.info.material,
            smoothing_group: f.info.smoothing_group,
            uvs: f.uvs.map(|u| u.iter().map(|uv| uv.as_vec2()).collect()).unwrap_or_default(),
            uv: f.info.auto_uv,
            colors: Vec::new(),
        });
    }
    ProMesh { positions, faces: out, materials }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::{Quat, Vec2, Vec3};

    /// A box ProMesh: 8 corners, 6 quads wound counter-clockwise from outside.
    fn cuboid(center: Vec3, size: Vec3, material: u32, materials: &[&str]) -> ProMesh {
        let positions: Vec<Vec3> = (0..8)
            .map(|i| center + (Vec3::new((i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32) - 0.5) * size)
            .collect();
        let quads: [[u32; 4]; 6] = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
        ProMesh {
            positions,
            faces: quads
                .iter()
                .map(|q| ProFace { indices: q.to_vec(), material, smoothing_group: 0, uvs: Vec::new(), ..Default::default() })
                .collect(),
            materials: materials.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// A unit cube from `min` to `min + 1`.
    fn unit(min: Vec3) -> ProMesh {
        cuboid(min + 0.5, Vec3::ONE, 0, &[""])
    }

    /// Each face's UVs: its corners projected on the face's plane (box mapping).
    fn with_box_uvs(mut mesh: ProMesh) -> ProMesh {
        for f in &mut mesh.faces {
            let p: Vec<Vec3> = f.indices.iter().map(|&i| mesh.positions[i as usize]).collect();
            let n = (p[1] - p[0]).cross(p[2] - p[1]).abs();
            f.uvs = p.iter().map(|q| box_uv(*q, n)).collect();
        }
        mesh
    }

    fn box_uv(p: Vec3, abs_normal: Vec3) -> Vec2 {
        if abs_normal.x >= abs_normal.y && abs_normal.x >= abs_normal.z {
            Vec2::new(p.z, p.y)
        } else if abs_normal.y >= abs_normal.z {
            Vec2::new(p.x, p.z)
        } else {
            Vec2::new(p.x, p.y)
        }
    }

    fn volume(m: &ProMesh) -> f64 {
        let sum: f64 = m
            .faces
            .iter()
            .map(|f| {
                let p: Vec<DVec3> = f.indices.iter().map(|&i| m.positions[i as usize].as_dvec3()).collect();
                (1..p.len() - 1).map(|i| p[0].dot(p[i].cross(p[i + 1]))).sum::<f64>()
            })
            .sum();
        sum / 6.0
    }

    /// Every edge is shared by exactly two faces, running opposite ways, and
    /// no two vertices are at one place.
    fn assert_closed(m: &ProMesh) {
        let mut edges: HashMap<(u32, u32), usize> = HashMap::new();
        for f in &m.faces {
            let n = f.indices.len();
            assert!(n >= 3, "a face with {n} corners");
            for k in 0..n {
                *edges.entry((f.indices[k], f.indices[(k + 1) % n])).or_default() += 1;
            }
        }
        for (&(u, v), &count) in &edges {
            assert_eq!(count, 1, "edge {u}-{v} is used {count} times the same way");
            assert_eq!(edges.get(&(v, u)), Some(&1), "edge {u}-{v} has no face on its other side");
        }
        for (i, p) in m.positions.iter().enumerate() {
            for q in &m.positions[i + 1..] {
                assert!(p.distance(*q) > 1e-4, "two vertices at {p}");
            }
        }
    }

    fn bounds(m: &ProMesh) -> (Vec3, Vec3) {
        m.positions.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(*p), hi.max(*p)))
    }

    fn run(a: &ProMesh, b: &ProMesh, op: CsgOp) -> ProMesh {
        boolean(a, Affine3A::IDENTITY, b, Affine3A::IDENTITY, op).expect("a result")
    }

    fn assert_volume(m: &ProMesh, expected: f64) {
        let v = volume(m);
        assert!((v - expected).abs() < 1e-4, "volume {v}, expected {expected}");
    }

    #[test]
    fn union_of_overlapping_cubes() {
        let r = run(&unit(Vec3::ZERO), &unit(Vec3::splat(0.5)), CsgOp::Union);
        assert_closed(&r);
        assert_volume(&r, 2.0 - 0.125);
        // 3 whole and 3 L-shaped faces of each cube.
        assert_eq!(r.faces.len(), 12, "{:?}", r.faces);
    }

    #[test]
    fn subtract_makes_a_notch() {
        // B takes a quarter column out of A's +X +Y edge, through its whole depth.
        let b = cuboid(Vec3::new(1.0, 1.0, 0.5), Vec3::new(1.0, 1.0, 2.0), 0, &[""]);
        let r = run(&unit(Vec3::ZERO), &b, CsgOp::Subtract);
        assert_closed(&r);
        assert_volume(&r, 0.75);
        // -X, -Y, the rest of +X and +Y, two L-shaped ends, two walls of the notch.
        assert_eq!(r.faces.len(), 8);
        let (lo, hi) = bounds(&r);
        assert!(lo.abs_diff_eq(Vec3::ZERO, 1e-5) && hi.abs_diff_eq(Vec3::ONE, 1e-5), "{lo} {hi}");
    }

    #[test]
    fn intersect_gives_the_overlap_box() {
        let r = run(&unit(Vec3::ZERO), &unit(Vec3::splat(0.5)), CsgOp::Intersect);
        assert_closed(&r);
        assert_volume(&r, 0.125);
        assert_eq!(r.faces.len(), 6);
        assert_eq!(r.positions.len(), 8);
        let (lo, hi) = bounds(&r);
        assert!(lo.abs_diff_eq(Vec3::splat(0.5), 1e-5) && hi.abs_diff_eq(Vec3::ONE, 1e-5), "{lo} {hi}");
    }

    #[test]
    fn disjoint_meshes() {
        let a = unit(Vec3::ZERO);
        // Union keeps both parts as they are.
        let r = run(&a, &unit(Vec3::new(3.0, 0.0, 0.0)), CsgOp::Union);
        assert_closed(&r);
        assert_volume(&r, 2.0);
        assert_eq!(r.faces.len(), 12);
        // Subtracting something elsewhere leaves a as it was, even though
        // b's first plane (its -X face, x = 0.5) cuts a's faces on the way
        // (the fragments merge back, the corners they left go).
        let far = unit(Vec3::new(0.5, 3.0, 0.5));
        let r = run(&a, &far, CsgOp::Subtract);
        assert_closed(&r);
        assert_volume(&r, 1.0);
        assert_eq!(r.faces.len(), 6);
        assert_eq!(r.positions.len(), 8);
        for p in &r.positions {
            assert!(a.positions.iter().any(|q| q.distance(*p) < 1e-6), "{p} is not one of a's corners");
        }
        // Nothing in common.
        assert_eq!(boolean(&a, Affine3A::IDENTITY, &far, Affine3A::IDENTITY, CsgOp::Intersect), Err(CsgError::EmptyResult));
    }

    #[test]
    fn coplanar_faces_make_no_slivers() {
        let a = unit(Vec3::ZERO);
        // Side by side, touching along x = 1: one 2 x 1 x 1 box.
        let touching = unit(Vec3::new(1.0, 0.0, 0.0));
        let r = run(&a, &touching, CsgOp::Union);
        assert_closed(&r);
        assert_volume(&r, 2.0);
        assert_eq!(r.faces.len(), 6);
        assert_eq!(r.positions.len(), 8);
        let r = run(&a, &touching, CsgOp::Subtract);
        assert_closed(&r);
        assert_volume(&r, 1.0);
        assert_eq!(r.faces.len(), 6);
        match boolean(&a, Affine3A::IDENTITY, &touching, Affine3A::IDENTITY, CsgOp::Intersect) {
            Err(CsgError::EmptyResult) => {}
            Ok(m) => assert!(volume(&m).abs() < 1e-6, "touching boxes intersect in nothing"),
            Err(e) => panic!("{e}"),
        }
        // Overlapping by half, with four faces on shared planes.
        let flush = unit(Vec3::new(0.5, 0.0, 0.0));
        for (op, vol) in [(CsgOp::Union, 1.5), (CsgOp::Subtract, 0.5), (CsgOp::Intersect, 0.5)] {
            let r = run(&a, &flush, op);
            assert_closed(&r);
            assert_volume(&r, vol);
            assert_eq!(r.faces.len(), 6, "{op:?}");
            assert_eq!(r.positions.len(), 8, "{op:?}");
        }
    }

    #[test]
    fn materials_from_both_inputs_survive() {
        let a = unit(Vec3::ZERO);
        let b = cuboid(Vec3::splat(1.0), Vec3::ONE, 0, &["materials/blue.material.ron"]);
        let r = run(&a, &b, CsgOp::Union);
        assert_eq!(r.materials, vec![String::new(), "materials/blue.material.ron".to_string()]);
        assert_eq!(r.faces.iter().filter(|f| f.material == 0).count(), 6);
        assert_eq!(r.faces.iter().filter(|f| f.material == 1).count(), 6);
        // A file a already uses keeps its slot.
        let a = cuboid(Vec3::splat(0.5), Vec3::ONE, 1, &["", "materials/blue.material.ron"]);
        let r = run(&a, &b, CsgOp::Subtract);
        assert_eq!(r.materials, a.materials);
        assert!(r.faces.iter().all(|f| f.material == 1));
        assert_volume(&r, 0.875);
    }

    #[test]
    fn uvs_follow_cut_faces() {
        let a = with_box_uvs(unit(Vec3::ZERO));
        let b = cuboid(Vec3::new(1.0, 1.0, 0.5), Vec3::new(1.0, 1.0, 2.0), 0, &[""]);
        let r = run(&a, &b, CsgOp::Subtract);
        assert_eq!(r.faces.len(), 8, "a's cut faces merge back with their UVs");
        let mapped: Vec<&ProFace> = r.faces.iter().filter(|f| !f.uvs.is_empty()).collect();
        assert_eq!(mapped.len(), 6, "a's faces keep their UVs, b's stay automatic");
        for f in mapped {
            assert_eq!(f.uvs.len(), f.indices.len());
            let p: Vec<Vec3> = f.indices.iter().map(|&i| r.positions[i as usize]).collect();
            let n = p.iter().enumerate().fold(Vec3::ZERO, |acc, (i, q)| acc + q.cross(p[(i + 1) % p.len()])).abs();
            for (q, uv) in p.iter().zip(&f.uvs) {
                assert!(uv.abs_diff_eq(box_uv(*q, n), 1e-5), "uv {uv} at {q}");
            }
        }
    }

    #[test]
    fn concave_faces_are_handled() {
        // The notch's L-shaped ends are concave; filling the notch again
        // gives the whole cube back.
        let b = cuboid(Vec3::new(1.0, 1.0, 0.5), Vec3::new(1.0, 1.0, 2.0), 0, &[""]);
        let notch = run(&unit(Vec3::ZERO), &b, CsgOp::Subtract);
        assert!(notch.faces.iter().any(|f| f.indices.len() == 6), "an L-shaped face");
        let filler = cuboid(Vec3::new(0.75, 0.75, 0.5), Vec3::new(0.5, 0.5, 1.0), 0, &[""]);
        let r = run(&notch, &filler, CsgOp::Union);
        assert_closed(&r);
        assert_volume(&r, 1.0);
        assert_eq!(r.faces.len(), 6);
        assert_eq!(r.positions.len(), 8);
    }

    #[test]
    fn transforms_are_honoured() {
        // a moved and tilted; b the same cube turned 45 degrees about a's Y.
        let a_to_world = Affine3A::from_rotation_translation(Quat::from_rotation_x(0.5), Vec3::new(5.0, 2.0, -3.0));
        let b_to_world = a_to_world * Affine3A::from_quat(Quat::from_rotation_y(std::f32::consts::FRAC_PI_4));
        let cube = cuboid(Vec3::ZERO, Vec3::ONE, 0, &[""]);
        let octagon = 2.0 * (2f64.sqrt() - 1.0); // a unit square ∩ itself turned 45 degrees
        for (op, vol, faces) in [(CsgOp::Intersect, octagon, 10), (CsgOp::Subtract, 1.0 - octagon, 20), (CsgOp::Union, 2.0 - octagon, 18)] {
            let r = boolean(&cube, a_to_world, &cube, b_to_world, op).expect("a result");
            assert_closed(&r);
            assert_volume(&r, vol);
            assert_eq!(r.faces.len(), faces, "{op:?}");
            // In a's own space: centred on its origin, as tall as the cube.
            let (lo, hi) = bounds(&r);
            assert!(lo.y > -0.5 - 1e-4 && hi.y < 0.5 + 1e-4 && lo.x > -0.71 && hi.x < 0.71, "{op:?}: {lo} {hi}");
        }
        // A mirrored b (negative scale, its faces wound the other way in a's
        // space) is still a solid: x -> 1.5 - x puts it at [0.5, 1.5] on
        // every axis, half a cube's step from a.
        let mirrored = Affine3A::from_scale_rotation_translation(Vec3::new(-1.0, 1.0, 1.0), Quat::IDENTITY, Vec3::new(1.5, 0.5, 0.5));
        let r = boolean(&unit(Vec3::ZERO), Affine3A::IDENTITY, &unit(Vec3::ZERO), mirrored, CsgOp::Union).expect("a result");
        assert_closed(&r);
        assert_volume(&r, 2.0 - 0.125);
        assert_eq!(r.faces.len(), 12);
    }

    #[test]
    fn open_meshes_are_refused() {
        let mut open = unit(Vec3::ZERO);
        open.faces.pop();
        let err = boolean(&open, Affine3A::IDENTITY, &unit(Vec3::splat(0.5)), Affine3A::IDENTITY, CsgOp::Union);
        assert_eq!(err, Err(CsgError::NotClosed { operand: Operand::A, open_edges: 4 }));
        let mut bad = unit(Vec3::ZERO);
        bad.faces[0].indices[0] = 99;
        let err = boolean(&unit(Vec3::ZERO), Affine3A::IDENTITY, &bad, Affine3A::IDENTITY, CsgOp::Union);
        assert_eq!(err, Err(CsgError::BadIndex { operand: Operand::B, face: 0, index: 99 }));
    }

    #[test]
    fn a_split_triangle_mesh_counts_as_closed() {
        // The same cube as triangles, with its corners duplicated per face
        // (as meshes from the GPU side come): still closed after welding.
        let quads = unit(Vec3::ZERO);
        let mut tris = ProMesh { positions: Vec::new(), faces: Vec::new(), materials: vec![String::new()] };
        for f in &quads.faces {
            let base = tris.positions.len() as u32;
            tris.positions.extend(f.indices.iter().map(|&i| quads.positions[i as usize]));
            for [i, j, k] in [[0, 1, 2], [0, 2, 3]] {
                tris.faces.push(ProFace { indices: vec![base + i, base + j, base + k], material: 0, smoothing_group: 0, uvs: Vec::new(), ..Default::default() });
            }
        }
        let r = run(&tris, &unit(Vec3::splat(0.5)), CsgOp::Subtract);
        assert_closed(&r);
        assert_volume(&r, 0.875);
        // The two triangles of each square merge back into one face.
        assert_eq!(r.faces.len(), 9);
    }
}
