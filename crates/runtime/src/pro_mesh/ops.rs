//! Mesh editing operations on a [`ProMesh`] (ProBuilder's element tools):
//! pure functions on the data, used by the editor's Scene-view tool, its
//! remote API and games alike. Faces are given by index, edges as position
//! index pairs (either order), vertices by position index. Each function
//! returns the elements that are selected afterwards (the new faces of an
//! extrude, the new edges of a connect, ...).
//!
//! The newer tools (bevel, bridge, insert edge loop, fill hole, merge,
//! triangulate, mirror, extrude methods, vertex colours) live in
//! [`super::modeling`] and the selection helpers (loop, ring, grow, shrink,
//! holes, similar faces) in [`super::select`]; both are re-exported here.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;

use super::{ProFace, ProMesh, polygon_normal};

pub use super::modeling::*;
pub use super::select::*;

/// An undirected edge as `[low, high]`.
pub fn edge_key(a: u32, b: u32) -> [u32; 2] {
    if a <= b { [a, b] } else { [b, a] }
}

/// Existing faces among `faces`, sorted, no duplicates.
pub fn valid_faces(m: &ProMesh, faces: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = faces.iter().copied().filter(|&f| m.face_is_valid(f)).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The positions the faces use, sorted.
pub fn vertices_of_faces(m: &ProMesh, faces: &[usize]) -> Vec<u32> {
    let mut out: Vec<u32> = faces.iter().filter_map(|&f| m.faces.get(f)).flat_map(|f| f.indices.iter().copied()).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The positions the edges join, sorted.
pub fn vertices_of_edges(edges: &[[u32; 2]]) -> Vec<u32> {
    let mut out: Vec<u32> = edges.iter().flat_map(|e| e.iter().copied()).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Move positions by `f` (the editor's gizmo, `promesh_edit move`).
pub fn transform_vertices(m: &mut ProMesh, vertices: &[u32], f: impl Fn(Vec3) -> Vec3) {
    let set: HashSet<u32> = vertices.iter().copied().collect();
    for v in set {
        if let Some(p) = m.positions.get_mut(v as usize) {
            *p = f(*p);
        }
    }
}

/// Drop repeated neighbouring corners and faces left with fewer than three.
pub fn cleanup_faces(m: &mut ProMesh) {
    for f in &mut m.faces {
        let had_uvs = f.has_uvs();
        let had_colors = f.has_colors();
        let mut k = 0;
        while f.indices.len() > 1 && k < f.indices.len() {
            let next = (k + 1) % f.indices.len();
            if f.indices[k] == f.indices[next] {
                f.indices.remove(next);
                if had_uvs {
                    f.uvs.remove(next);
                }
                if had_colors {
                    f.colors.remove(next);
                }
            } else {
                k += 1;
            }
        }
        if !had_uvs {
            f.uvs.clear();
        }
        if !had_colors {
            f.colors.clear();
        }
    }
    m.faces.retain(|f| f.indices.len() >= 3);
}

/// ProBuilder's Extrude Faces: the faces move `distance` along their
/// (averaged) normals and walls join them to where they were. Neighbouring
/// selected faces move together. Returns the moved faces (same indices).
pub fn extrude_faces(m: &mut ProMesh, faces: &[usize], distance: f32) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    if sel.is_empty() {
        return sel;
    }
    let directed: HashSet<(u32, u32)> = sel.iter().flat_map(|&f| m.faces[f].edges().collect::<Vec<_>>()).collect();
    let mut normal_at: HashMap<u32, Vec3> = HashMap::new();
    for &f in &sel {
        let n = m.face_normal(f);
        for &v in &m.faces[f].indices {
            *normal_at.entry(v).or_default() += n;
        }
    }
    let mut new_of: HashMap<u32, u32> = HashMap::new();
    for v in vertices_of_faces(m, &sel) {
        let p = m.positions[v as usize] + normal_at[&v].normalize_or_zero() * distance;
        m.positions.push(p);
        new_of.insert(v, m.positions.len() as u32 - 1);
    }
    let mut walls = Vec::new();
    for &f in &sel {
        let face = &m.faces[f];
        let n = face.indices.len();
        for k in 0..n {
            let (a, b) = (face.indices[k], face.indices[(k + 1) % n]);
            if !directed.contains(&(b, a)) {
                let mut wall = face.like(vec![a, b, new_of[&b], new_of[&a]]);
                wall.smoothing_group = 0;
                if face.has_colors() {
                    let (ca, cb) = (face.colors[k], face.colors[(k + 1) % n]);
                    wall.colors = vec![ca, cb, cb, ca];
                }
                walls.push(wall);
            }
        }
    }
    for &f in &sel {
        for i in &mut m.faces[f].indices {
            *i = new_of[&*i];
        }
    }
    m.faces.extend(walls);
    sel
}

/// ProBuilder's Extrude Edges on open (border) edges: a new face hangs
/// off each, `distance` out in the plane of its face. Edges inside the
/// surface (shared by two faces) are skipped. Returns the new outer edges.
pub fn extrude_edges(m: &mut ProMesh, edges: &[[u32; 2]], distance: f32) -> Vec<[u32; 2]> {
    let mut owner: HashMap<(u32, u32), usize> = HashMap::new();
    for (f, face) in m.faces.iter().enumerate() {
        if m.face_is_valid(f) {
            for e in face.edges() {
                owner.insert(e, f);
            }
        }
    }
    let mut border: Vec<(u32, u32, usize)> = Vec::new();
    let mut seen = HashSet::new();
    for e in edges {
        let key = edge_key(e[0], e[1]);
        if !seen.insert(key) {
            continue;
        }
        let (a, b) = (key[0], key[1]);
        match (owner.get(&(a, b)), owner.get(&(b, a))) {
            (Some(&f), None) => border.push((a, b, f)),
            (None, Some(&f)) => border.push((b, a, f)),
            _ => {}
        }
    }
    let mut dir: HashMap<u32, Vec3> = HashMap::new();
    for &(a, b, f) in &border {
        let out = (m.positions[b as usize] - m.positions[a as usize]).cross(m.face_normal(f)).normalize_or_zero();
        *dir.entry(a).or_default() += out;
        *dir.entry(b).or_default() += out;
    }
    let mut new_of: HashMap<u32, u32> = HashMap::new();
    let mut verts: Vec<u32> = dir.keys().copied().collect();
    verts.sort_unstable();
    for v in verts {
        let p = m.positions[v as usize] + dir[&v].normalize_or_zero() * distance;
        m.positions.push(p);
        new_of.insert(v, m.positions.len() as u32 - 1);
    }
    let mut out = Vec::new();
    for (a, b, f) in border {
        let material = m.faces[f].material;
        m.faces.push(ProFace { indices: vec![b, a, new_of[&a], new_of[&b]], material, ..default() });
        out.push(edge_key(new_of[&a], new_of[&b]));
    }
    out
}

/// Inset each face: a smaller copy `amount` inside its border, joined to
/// the border by a ring of quads. Returns the inner faces (same indices).
pub fn inset_faces(m: &mut ProMesh, faces: &[usize], amount: f32) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    let mut ring = Vec::new();
    for &f in &sel {
        let pts = m.face_points(f);
        let n = polygon_normal(&pts).normalize_or_zero();
        let c = pts.iter().sum::<Vec3>() / pts.len() as f32;
        let k = pts.len();
        let mut inner = Vec::with_capacity(k);
        for i in 0..k {
            let (prev, cur, next) = (pts[(i + k - 1) % k], pts[i], pts[(i + 1) % k]);
            let n1 = n.cross((cur - prev).normalize_or_zero());
            let n2 = n.cross((next - cur).normalize_or_zero());
            let miter = (n1 + n2).normalize_or_zero();
            let p = if miter == Vec3::ZERO {
                cur + (c - cur).normalize_or_zero() * amount
            } else {
                // Each side moves `amount` in; sharp corners are capped.
                let len = (amount / miter.dot(n1).max(0.25)).min((c - cur).length() * 0.95);
                cur + miter * len
            };
            m.positions.push(p);
            inner.push(m.positions.len() as u32 - 1);
        }
        let face = &m.faces[f];
        let outer = face.indices.clone();
        for i in 0..k {
            let j = (i + 1) % k;
            let mut quad = face.like(vec![outer[i], outer[j], inner[j], inner[i]]);
            if face.has_colors() {
                quad.colors = vec![face.colors[i], face.colors[j], face.colors[j], face.colors[i]];
            }
            ring.push(quad);
        }
        m.faces[f].indices = inner;
    }
    m.faces.extend(ring);
    sel
}

/// Remove faces (and the positions only they used).
pub fn delete_faces(m: &mut ProMesh, faces: &[usize]) {
    let sel: HashSet<usize> = valid_faces(m, faces).into_iter().collect();
    let mut i = 0;
    m.faces.retain(|_| {
        let keep = !sel.contains(&i);
        i += 1;
        keep
    });
    m.remove_unused_positions();
}

/// Reverse the faces' winding (their normals point the other way).
pub fn flip_faces(m: &mut ProMesh, faces: &[usize]) {
    for f in valid_faces(m, faces) {
        let face = &mut m.faces[f];
        face.indices.reverse();
        face.uvs.reverse();
        face.colors.reverse();
    }
}

/// ProBuilder's Collapse Vertices: the vertices become one, at their
/// center. Faces that lose all area go. Returns the remaining vertex.
pub fn collapse_vertices(m: &mut ProMesh, vertices: &[u32]) -> Option<u32> {
    let mut sel: Vec<u32> = vertices.iter().copied().filter(|&v| (v as usize) < m.positions.len()).collect();
    sel.sort_unstable();
    sel.dedup();
    if sel.len() < 2 {
        return sel.first().copied();
    }
    let keep = sel[0];
    let center = sel.iter().map(|&v| m.positions[v as usize]).sum::<Vec3>() / sel.len() as f32;
    m.positions[keep as usize] = center;
    let set: HashSet<u32> = sel.into_iter().collect();
    for f in &mut m.faces {
        for i in &mut f.indices {
            if set.contains(i) {
                *i = keep;
            }
        }
    }
    cleanup_faces(m);
    let remap = m.remove_unused_positions();
    remap.get(keep as usize).copied().flatten()
}

/// ProBuilder's Weld Vertices: vertices closer than `distance` become one
/// (at their average). `vertices` empty = all. Returns how many went.
pub fn weld_vertices(m: &mut ProMesh, vertices: &[u32], distance: f32) -> usize {
    let cell = distance.max(1e-6);
    let candidates: Vec<u32> = if vertices.is_empty() {
        (0..m.positions.len() as u32).collect()
    } else {
        let mut v: Vec<u32> = vertices.iter().copied().filter(|&v| (v as usize) < m.positions.len()).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let key = |p: Vec3| {
        let k = (p / cell).floor();
        (k.x as i64, k.y as i64, k.z as i64)
    };
    let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
    for &v in &candidates {
        grid.entry(key(m.positions[v as usize])).or_default().push(v);
    }
    let mut parent: HashMap<u32, u32> = candidates.iter().map(|&v| (v, v)).collect();
    fn root(parent: &mut HashMap<u32, u32>, mut x: u32) -> u32 {
        while parent[&x] != x {
            let up = parent[&parent[&x]];
            parent.insert(x, up);
            x = up;
        }
        x
    }
    for &v in &candidates {
        let p = m.positions[v as usize];
        let (kx, ky, kz) = key(p);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(list) = grid.get(&(kx + dx, ky + dy, kz + dz)) else { continue };
                    for &o in list {
                        if o > v && m.positions[o as usize].distance(p) <= distance {
                            let (a, b) = (root(&mut parent, v), root(&mut parent, o));
                            if a != b {
                                parent.insert(a.max(b), a.min(b));
                            }
                        }
                    }
                }
            }
        }
    }
    let mut clusters: HashMap<u32, Vec<u32>> = HashMap::new();
    for &v in &candidates {
        let r = root(&mut parent, v);
        clusters.entry(r).or_default().push(v);
    }
    let mut target: HashMap<u32, u32> = HashMap::new();
    for (r, members) in &clusters {
        if members.len() < 2 {
            continue;
        }
        let avg = members.iter().map(|&v| m.positions[v as usize]).sum::<Vec3>() / members.len() as f32;
        m.positions[*r as usize] = avg;
        for &v in members {
            target.insert(v, *r);
        }
    }
    if target.is_empty() {
        return 0;
    }
    for f in &mut m.faces {
        for i in &mut f.indices {
            if let Some(t) = target.get(i) {
                *i = *t;
            }
        }
    }
    cleanup_faces(m);
    let before = m.positions.len();
    m.remove_unused_positions();
    before - m.positions.len()
}

/// One corner of a face being rebuilt: its position index, its UV and
/// colour when the face has them, and whether it was inserted on an edge.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Corner {
    pub v: u32,
    pub uv: Option<Vec2>,
    pub color: Option<LinearRgba>,
    pub inserted: bool,
}

impl Corner {
    /// Corner `k` of a face.
    pub(crate) fn of(face: &ProFace, k: usize) -> Corner {
        Corner {
            v: face.indices[k],
            uv: face.has_uvs().then(|| face.uvs[k]),
            color: face.has_colors().then(|| face.colors[k]),
            inserted: false,
        }
    }

    /// A new corner `v` at `t` from `a` to `b` (UV and colour interpolated).
    pub(crate) fn between(a: &Corner, b: &Corner, v: u32, t: f32) -> Corner {
        Corner {
            v,
            uv: a.uv.zip(b.uv).map(|(x, y)| x.lerp(y, t)),
            color: a.color.zip(b.color).map(|(x, y)| LinearRgba::from_vec4(x.to_vec4().lerp(y.to_vec4(), t))),
            inserted: true,
        }
    }

    /// A new corner `v` at the average of `corners` (a face's new center).
    pub(crate) fn center(corners: &[Corner], v: u32) -> Corner {
        let n = corners.len().max(1) as f32;
        let uvs: Option<Vec<Vec2>> = corners.iter().map(|c| c.uv).collect();
        let colors: Option<Vec<LinearRgba>> = corners.iter().map(|c| c.color).collect();
        Corner {
            v,
            uv: uvs.map(|u| u.iter().sum::<Vec2>() / n),
            color: colors.map(|c| LinearRgba::from_vec4(c.iter().map(|x| x.to_vec4()).sum::<Vec4>() / n)),
            inserted: false,
        }
    }
}

/// The corners of a face (UVs and colours when it has them).
pub(crate) fn corners(face: &ProFace) -> Vec<Corner> {
    (0..face.indices.len()).map(|k| Corner::of(face, k)).collect()
}

/// The corners of a face with the midpoints of `split` edges inserted.
fn ring_with_mids(face: &ProFace, mids: &HashMap<[u32; 2], u32>) -> Vec<Corner> {
    let n = face.indices.len();
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let j = (i + 1) % n;
        let (a, b) = (Corner::of(face, i), Corner::of(face, j));
        out.push(a);
        if let Some(&mid) = mids.get(&edge_key(a.v, b.v)) {
            out.push(Corner::between(&a, &b, mid, 0.5));
        }
    }
    out
}

/// A face on `ring`'s corners, like `like` (material, smoothing group, UV
/// settings); UVs and colours when every corner has one.
pub(crate) fn face_from(ring: &[Corner], like: &ProFace) -> ProFace {
    let uvs: Option<Vec<Vec2>> = ring.iter().map(|c| c.uv).collect();
    let colors: Option<Vec<LinearRgba>> = ring.iter().map(|c| c.color).collect();
    let mut face = like.like(ring.iter().map(|c| c.v).collect());
    face.uvs = uvs.unwrap_or_default();
    face.colors = colors.unwrap_or_default();
    face
}

/// A midpoint per edge, made once and shared by the faces on both sides.
fn make_mids(m: &mut ProMesh, keys: impl IntoIterator<Item = [u32; 2]>) -> HashMap<[u32; 2], u32> {
    let mut mids = HashMap::new();
    let mut keys: Vec<[u32; 2]> = keys.into_iter().collect();
    keys.sort_unstable();
    keys.dedup();
    for k in keys {
        let p = (m.positions[k[0] as usize] + m.positions[k[1] as usize]) * 0.5;
        m.positions.push(p);
        mids.insert(k, m.positions.len() as u32 - 1);
    }
    mids
}

/// ProBuilder's Subdivide Faces: each face becomes one quad per corner
/// around a new center vertex; edge midpoints are shared with the
/// neighbours (which get the midpoint as a corner too, so nothing cracks).
/// Returns the new faces.
pub fn subdivide_faces(m: &mut ProMesh, faces: &[usize]) -> Vec<usize> {
    let sel: HashSet<usize> = valid_faces(m, faces).into_iter().collect();
    if sel.is_empty() {
        return Vec::new();
    }
    let keys: Vec<[u32; 2]> = sel.iter().flat_map(|&f| m.faces[f].edges().map(|(a, b)| edge_key(a, b)).collect::<Vec<_>>()).collect();
    let mids = make_mids(m, keys);
    let old = std::mem::take(&mut m.faces);
    let mut created = Vec::new();
    for (f, face) in old.into_iter().enumerate() {
        let ring = ring_with_mids(&face, &mids);
        if !sel.contains(&f) {
            m.faces.push(face_from(&ring, &face));
            continue;
        }
        let n = face.indices.len();
        let center = face.indices.iter().map(|&i| m.positions[i as usize]).sum::<Vec3>() / n as f32;
        m.positions.push(center);
        let c = m.positions.len() as u32 - 1;
        let mid = Corner::center(&corners(&face), c);
        // ring = corner 0, mid 0-1, corner 1, mid 1-2, ...
        let len = ring.len();
        for i in 0..len {
            if ring[i].inserted {
                continue;
            }
            let next_mid = ring[(i + 1) % len];
            let prev_mid = ring[(i + len - 1) % len];
            let quad = [ring[i], next_mid, mid, prev_mid];
            created.push(m.faces.len());
            m.faces.push(face_from(&quad, &face));
        }
    }
    created
}

/// ProBuilder's Connect Edges: on each face with two or more selected
/// edges, new edges join the midpoints of those edges (two: the face is
/// cut in two; more: they meet at a new center vertex). Faces that share a
/// cut edge get its midpoint as a corner. Returns the new edges.
pub fn connect_edges(m: &mut ProMesh, edges: &[[u32; 2]]) -> Vec<[u32; 2]> {
    let selected: HashSet<[u32; 2]> = edges.iter().map(|e| edge_key(e[0], e[1])).collect();
    let mut split: HashSet<[u32; 2]> = HashSet::new();
    let mut cut_faces = HashSet::new();
    for (f, face) in m.faces.iter().enumerate() {
        let mine: Vec<[u32; 2]> = face.edges().map(|(a, b)| edge_key(a, b)).filter(|k| selected.contains(k)).collect();
        if mine.len() >= 2 && m.face_is_valid(f) {
            split.extend(mine);
            cut_faces.insert(f);
        }
    }
    if cut_faces.is_empty() {
        return Vec::new();
    }
    let mids = make_mids(m, split);
    let old = std::mem::take(&mut m.faces);
    let mut new_edges = Vec::new();
    for (f, face) in old.into_iter().enumerate() {
        let ring = ring_with_mids(&face, &mids);
        if !cut_faces.contains(&f) {
            m.faces.push(face_from(&ring, &face));
            continue;
        }
        let at: Vec<usize> = (0..ring.len()).filter(|&i| ring[i].inserted).collect();
        let len = ring.len();
        // The ring from mid `a` to mid `b` (inclusive), walking forwards.
        let span = |a: usize, b: usize| -> Vec<Corner> {
            let mut out = Vec::new();
            let mut i = a;
            loop {
                out.push(ring[i]);
                if i == b {
                    break;
                }
                i = (i + 1) % len;
            }
            out
        };
        if at.len() == 2 {
            m.faces.push(face_from(&span(at[0], at[1]), &face));
            m.faces.push(face_from(&span(at[1], at[0]), &face));
            new_edges.push(edge_key(ring[at[0]].v, ring[at[1]].v));
        } else {
            let n = face.indices.len();
            let center = face.indices.iter().map(|&i| m.positions[i as usize]).sum::<Vec3>() / n as f32;
            m.positions.push(center);
            let c = m.positions.len() as u32 - 1;
            let mid = Corner::center(&corners(&face), c);
            for k in 0..at.len() {
                let mut poly = span(at[k], at[(k + 1) % at.len()]);
                poly.push(mid);
                m.faces.push(face_from(&poly, &face));
                new_edges.push(edge_key(ring[at[k]].v, c));
            }
        }
    }
    new_edges
}

/// Take faces out into a mesh of their own (Detach Faces); the rest stays.
/// Both keep the material slots.
pub fn detach_faces(m: &mut ProMesh, faces: &[usize]) -> ProMesh {
    let sel: HashSet<usize> = valid_faces(m, faces).into_iter().collect();
    let mut taken = ProMesh { positions: m.positions.clone(), faces: Vec::new(), materials: m.materials.clone() };
    let old = std::mem::take(&mut m.faces);
    for (f, face) in old.into_iter().enumerate() {
        if sel.contains(&f) {
            taken.faces.push(face);
        } else {
            m.faces.push(face);
        }
    }
    taken.remove_unused_positions();
    m.remove_unused_positions();
    taken
}

/// Give faces a material slot (growing the slot list with empty slots as needed).
pub fn set_material(m: &mut ProMesh, faces: &[usize], slot: u32) {
    for f in valid_faces(m, faces) {
        m.faces[f].material = slot;
    }
    if m.materials.len() <= slot as usize && slot > 0 {
        m.materials.resize(slot as usize + 1, String::new());
    }
}

/// Give faces a smoothing group (0 = flat: hard edges all around).
pub fn set_smoothing_group(m: &mut ProMesh, faces: &[usize], group: u32) {
    for f in valid_faces(m, faces) {
        m.faces[f].smoothing_group = group;
    }
}

/// The faces' corners as a translation: every vertex the faces use moves by `delta`.
pub fn move_faces(m: &mut ProMesh, faces: &[usize], delta: Vec3) {
    let verts = vertices_of_faces(m, &valid_faces(m, faces));
    transform_vertices(m, &verts, |p| p + delta);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pro_mesh::ProShape;

    fn cube() -> ProMesh {
        ProShape::Cube { size: Vec3::ONE }.to_pro_mesh()
    }

    /// The cube's face pointing along `dir`.
    fn face_along(m: &ProMesh, dir: Vec3) -> usize {
        (0..m.faces.len()).find(|&f| m.face_normal(f).dot(dir) > 0.99).unwrap()
    }

    fn assert_solid(m: &ProMesh, what: &str) {
        m.validate().unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(m.is_closed(), "{what}: not closed");
        assert!(m.signed_volume() > 0.0, "{what}: inside out");
    }

    #[test]
    fn extruding_the_top_of_a_cube_makes_it_taller() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let moved = extrude_faces(&mut m, &[top], 0.5);
        assert_eq!(moved, vec![top]);
        assert_eq!((m.positions.len(), m.faces.len()), (12, 10));
        assert_solid(&m, "extrude");
        assert!((m.signed_volume() - 1.5).abs() < 1e-4);
        assert!((m.face_center(top).y - 1.0).abs() < 1e-5);
        assert!(m.face_normal(top).y > 0.99, "the moved face still points out");
        // Two neighbouring faces together: no wall between them.
        let mut m = cube();
        let (a, b) = (face_along(&m, Vec3::Y), face_along(&m, Vec3::X));
        extrude_faces(&mut m, &[a, b], 0.25);
        assert_eq!(m.faces.len(), 6 + 6);
        assert_solid(&m, "extrude two");
    }

    #[test]
    fn insetting_keeps_the_cube_closed() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        inset_faces(&mut m, &[top], 0.1);
        assert_eq!((m.positions.len(), m.faces.len()), (12, 10));
        assert_solid(&m, "inset");
        assert!((m.face_area(top) - 0.64).abs() < 1e-4, "{}", m.face_area(top));
        assert!((m.signed_volume() - 1.0).abs() < 1e-4);
        // Inset then extrude: a stud on top.
        extrude_faces(&mut m, &[top], 0.2);
        assert_solid(&m, "inset + extrude");
        assert!((m.signed_volume() - (1.0 + 0.64 * 0.2)).abs() < 1e-4);
    }

    #[test]
    fn deleting_and_flipping() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        delete_faces(&mut m, &[top]);
        assert_eq!((m.positions.len(), m.faces.len()), (8, 5));
        assert!(!m.is_closed());
        let mut m = cube();
        let all: Vec<usize> = (0..m.faces.len()).collect();
        flip_faces(&mut m, &all);
        assert!(m.is_closed());
        assert!((m.signed_volume() + 1.0).abs() < 1e-4, "inside out now");
        let mut m = cube();
        let bottom = face_along(&m, Vec3::NEG_Y);
        flip_faces(&mut m, &[bottom]);
        assert!(!m.is_closed(), "one flipped face breaks the winding");
    }

    #[test]
    fn collapsing_the_top_makes_a_pyramid() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let verts = m.faces[top].indices.clone();
        let v = collapse_vertices(&mut m, &verts).unwrap();
        assert_eq!((m.positions.len(), m.faces.len()), (5, 5));
        assert!((m.positions[v as usize] - Vec3::new(0.0, 0.5, 0.0)).length() < 1e-5);
        assert_solid(&m, "pyramid");
        assert!((m.signed_volume() - 1.0 / 3.0).abs() < 1e-4);
    }

    #[test]
    fn welding_joins_close_vertices() {
        // Two triangles sharing an edge but with separate (nearly equal) corners.
        let mut m = ProMesh {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::new(1.0, 0.0, 0.0005), Vec3::new(1.0, 1.0, 0.0), Vec3::new(0.0, 1.0, 0.0005)],
            faces: vec![ProFace::new(vec![0, 1, 2]), ProFace::new(vec![3, 4, 5])],
            materials: vec![],
        };
        assert_eq!(weld_vertices(&mut m, &[], 0.001), 2);
        assert_eq!(m.positions.len(), 4);
        assert_eq!(m.edges().len(), 5, "the diagonal is shared now");
        assert_eq!(weld_vertices(&mut m, &[], 0.001), 0);
    }

    #[test]
    fn subdividing_a_face_keeps_the_cube_watertight() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let created = subdivide_faces(&mut m, &[top]);
        assert_eq!(created.len(), 4);
        assert_eq!(m.faces.len(), 9);
        // 8 corners + 4 edge midpoints + 1 center.
        assert_eq!(m.positions.len(), 13);
        assert_solid(&m, "subdivide");
        assert!(created.iter().all(|&f| m.faces[f].indices.len() == 4 && m.face_normal(f).y > 0.99));
        // The side faces got the midpoints as corners.
        let side = face_along(&m, Vec3::X);
        assert_eq!(m.faces[side].indices.len(), 5);
        assert!((m.signed_volume() - 1.0).abs() < 1e-4);
    }

    #[test]
    fn connecting_opposite_edges_cuts_the_face() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let corners = m.faces[top].indices.clone();
        let e1 = [corners[0], corners[1]];
        let e2 = [corners[2], corners[3]];
        let new = connect_edges(&mut m, &[e1, e2]);
        assert_eq!(new.len(), 1);
        assert_eq!(m.faces.len(), 7);
        assert_eq!(m.positions.len(), 10);
        assert_solid(&m, "connect");
        // Three edges of one face meet at a center vertex.
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let c = m.faces[top].indices.clone();
        let new = connect_edges(&mut m, &[[c[0], c[1]], [c[1], c[2]], [c[2], c[3]]]);
        assert_eq!(new.len(), 3);
        assert_eq!(m.faces.len(), 5 + 3);
        assert_solid(&m, "connect three");
        // One edge alone on its faces does nothing.
        let mut m = cube();
        assert!(connect_edges(&mut m, &[e1]).is_empty());
        assert_eq!(m.faces.len(), 6);
    }

    #[test]
    fn extruding_a_border_edge_grows_a_plane() {
        let mut m = ProShape::Plane { size: Vec2::ONE, subdivisions: UVec2::ONE }.to_pro_mesh();
        let edges = m.edges();
        let new = extrude_edges(&mut m, &edges[..1], 1.0);
        assert_eq!(new.len(), 1);
        assert_eq!((m.positions.len(), m.faces.len()), (6, 2));
        assert!(m.face_normal(1).y > 0.99, "the new face lies in the plane, facing the same way");
        assert!((m.face_area(1) - 1.0).abs() < 1e-4);
        // A shared edge is not a border: nothing happens.
        let mut c = cube();
        let inner = c.edges();
        assert!(extrude_edges(&mut c, &inner[..1], 1.0).is_empty());
    }

    #[test]
    fn detaching_splits_the_mesh() {
        let mut m = cube();
        m.materials = vec![String::new(), "materials/a.material.ron".into()];
        let top = face_along(&m, Vec3::Y);
        let part = detach_faces(&mut m, &[top]);
        assert_eq!((part.positions.len(), part.faces.len()), (4, 1));
        assert_eq!((m.positions.len(), m.faces.len()), (8, 5));
        assert_eq!(part.materials, m.materials);
    }

    #[test]
    fn material_and_smoothing() {
        let mut m = cube();
        set_material(&mut m, &[0, 1], 2);
        assert_eq!(m.materials.len(), 3);
        assert_eq!(m.faces[1].material, 2);
        set_smoothing_group(&mut m, &[0, 1, 2, 3, 4, 5], 1);
        assert!(m.faces.iter().all(|f| f.smoothing_group == 1));
        let before = m.face_center(0);
        move_faces(&mut m, &[0], Vec3::Y);
        assert!((m.face_center(0) - before - Vec3::Y).length() < 1e-5);
    }
}
