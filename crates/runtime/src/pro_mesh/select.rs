//! Selection helpers for mesh editing (ProBuilder's / Blender's Select
//! Loop, Select Ring, Grow, Shrink, Select Hole, Select by Material /
//! Smoothing Group). Pure functions: they read the mesh and return elements
//! (faces by index, edges as `[low, high]` position pairs, vertices by
//! position index), sorted and without duplicates.

use std::collections::{HashMap, HashSet};

use super::ProMesh;
use super::ops::{edge_key, valid_faces};

/// Directed edge `(a, b)` -> the face that runs it.
pub fn edge_owners(m: &ProMesh) -> HashMap<(u32, u32), usize> {
    let mut out = HashMap::new();
    for (f, face) in m.faces.iter().enumerate() {
        if m.face_is_valid(f) {
            for e in face.edges() {
                out.insert(e, f);
            }
        }
    }
    out
}

/// Undirected edge -> the faces that use it.
pub fn edge_faces(m: &ProMesh) -> HashMap<[u32; 2], Vec<usize>> {
    let mut out: HashMap<[u32; 2], Vec<usize>> = HashMap::new();
    for (f, face) in m.faces.iter().enumerate() {
        if m.face_is_valid(f) {
            for (a, b) in face.edges() {
                let list = out.entry(edge_key(a, b)).or_default();
                if !list.contains(&f) {
                    list.push(f);
                }
            }
        }
    }
    out
}

/// Vertex -> the vertices joined to it by an edge (sorted).
pub fn vertex_neighbours(m: &ProMesh) -> HashMap<u32, Vec<u32>> {
    let mut out: HashMap<u32, Vec<u32>> = HashMap::new();
    for e in m.edges() {
        out.entry(e[0]).or_default().push(e[1]);
        out.entry(e[1]).or_default().push(e[0]);
    }
    for list in out.values_mut() {
        list.sort_unstable();
        list.dedup();
    }
    out
}

fn sorted<T: Ord>(mut v: Vec<T>) -> Vec<T> {
    v.sort_unstable();
    v.dedup();
    v
}

/// One quad of a ring walk: the face and the corner where the edge the
/// walk came in through starts (`indices[k] -> indices[k + 1]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingStep {
    pub face: usize,
    pub k: usize,
}

/// The quads of the ring through edge `e`, walked from it both ways: in
/// each quad the walk goes on through the opposite edge, and stops at a
/// face that is not a quad, a border, or a quad already in `visited`.
pub fn ring_quads(m: &ProMesh, owners: &HashMap<(u32, u32), usize>, e: [u32; 2], visited: &mut HashSet<usize>) -> Vec<RingStep> {
    let mut out = Vec::new();
    for start in [(e[0], e[1]), (e[1], e[0])] {
        let mut cur = start;
        loop {
            let Some(&f) = owners.get(&cur) else { break };
            let q = &m.faces[f].indices;
            if q.len() != 4 || visited.contains(&f) {
                break;
            }
            let Some(k) = (0..4).find(|&k| q[k] == cur.0 && q[(k + 1) % 4] == cur.1) else { break };
            visited.insert(f);
            out.push(RingStep { face: f, k });
            // Across the quad, into the neighbour over the opposite edge.
            cur = (q[(k + 3) % 4], q[(k + 2) % 4]);
        }
    }
    out
}

/// Select Ring (edges): the edges across from the selected ones, quad after
/// quad (the "rungs" of the ladder they are on).
pub fn edge_ring(m: &ProMesh, edges: &[[u32; 2]]) -> Vec<[u32; 2]> {
    let owners = edge_owners(m);
    let mut out: Vec<[u32; 2]> = edges.iter().map(|e| edge_key(e[0], e[1])).collect();
    for e in edges {
        // (Each ring on its own: two rings may cross the same quad.)
        let mut visited = HashSet::new();
        for s in ring_quads(m, &owners, edge_key(e[0], e[1]), &mut visited) {
            let q = &m.faces[s.face].indices;
            out.push(edge_key(q[s.k], q[(s.k + 1) % 4]));
            out.push(edge_key(q[(s.k + 2) % 4], q[(s.k + 3) % 4]));
        }
    }
    sorted(out)
}

/// The next edge of a loop after `a -> b`: across `b` on a quad grid (the
/// one of its 4 edges that shares no face with `a-b`), or along the border
/// for a border edge. None where the loop ends (a pole, a triangle fan...).
fn loop_next(ef: &HashMap<[u32; 2], Vec<usize>>, nb: &HashMap<u32, Vec<u32>>, a: u32, b: u32) -> Option<u32> {
    let here = ef.get(&edge_key(a, b))?;
    let around = nb.get(&b)?;
    let others: Vec<u32> = if here.len() == 1 {
        around.iter().copied().filter(|&c| c != a && ef.get(&edge_key(b, c)).is_some_and(|f| f.len() == 1)).collect()
    } else if around.len() == 4 {
        around.iter().copied().filter(|&c| c != a && ef.get(&edge_key(b, c)).is_some_and(|f| f.iter().all(|x| !here.contains(x)))).collect()
    } else {
        Vec::new()
    };
    (others.len() == 1).then(|| others[0])
}

/// Select Loop (edges): the line of edges each selected edge continues
/// in, through vertices where four edges meet (or along a border).
pub fn edge_loop(m: &ProMesh, edges: &[[u32; 2]]) -> Vec<[u32; 2]> {
    let ef = edge_faces(m);
    let nb = vertex_neighbours(m);
    let mut out: HashSet<[u32; 2]> = HashSet::new();
    for e in edges {
        let key = edge_key(e[0], e[1]);
        if !ef.contains_key(&key) {
            continue;
        }
        out.insert(key);
        for (a, b) in [(key[0], key[1]), (key[1], key[0])] {
            let (mut prev, mut cur) = (a, b);
            for _ in 0..ef.len() {
                let Some(next) = loop_next(&ef, &nb, prev, cur) else { break };
                if !out.insert(edge_key(cur, next)) {
                    // Around and back at the start (a closed loop).
                    break;
                }
                (prev, cur) = (cur, next);
            }
        }
    }
    sorted(out.into_iter().collect())
}

/// Face mode Select Loop / Ring: the strip of quads through the selected
/// faces. A face with a selected neighbour runs through the edge they share
/// (Loop) or across it (Ring); a face alone runs through its first edge
/// (Loop) or its second (Ring).
pub fn face_loop(m: &ProMesh, faces: &[usize], ring: bool) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    let set: HashSet<usize> = sel.iter().copied().collect();
    let owners = edge_owners(m);
    let mut through = Vec::new();
    for &f in &sel {
        let q = &m.faces[f].indices;
        if q.len() != 4 {
            continue;
        }
        let shared = (0..4).find(|&k| owners.get(&(q[(k + 1) % 4], q[k])).is_some_and(|g| *g != f && set.contains(g)));
        let k = shared.unwrap_or(0) + usize::from(ring);
        through.push(edge_key(q[k % 4], q[(k + 1) % 4]));
    }
    let mut out = sel.clone();
    for e in through {
        let mut visited = HashSet::new();
        out.extend(ring_quads(m, &owners, e, &mut visited).iter().map(|s| s.face));
    }
    sorted(out)
}

/// Grow Selection (faces): add the faces that share an edge with them.
pub fn grow_faces(m: &ProMesh, faces: &[usize]) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    let owners = edge_owners(m);
    let mut out = sel.clone();
    for &f in &sel {
        for (a, b) in m.faces[f].edges() {
            if let Some(&g) = owners.get(&(b, a)) {
                out.push(g);
            }
        }
    }
    sorted(out)
}

/// Shrink Selection (faces): drop the faces on the selection's rim (with a
/// neighbour that is not selected).
pub fn shrink_faces(m: &ProMesh, faces: &[usize]) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    let set: HashSet<usize> = sel.iter().copied().collect();
    let owners = edge_owners(m);
    sel.into_iter().filter(|&f| m.faces[f].edges().all(|(a, b)| owners.get(&(b, a)).is_none_or(|g| set.contains(g)))).collect()
}

/// Grow Selection (vertices): add the vertices joined to them by an edge.
pub fn grow_vertices(m: &ProMesh, vertices: &[u32]) -> Vec<u32> {
    let nb = vertex_neighbours(m);
    let mut out: Vec<u32> = vertices.to_vec();
    for v in vertices {
        out.extend(nb.get(v).into_iter().flatten().copied());
    }
    sorted(out)
}

/// Shrink Selection (vertices): drop the vertices with an unselected neighbour.
pub fn shrink_vertices(m: &ProMesh, vertices: &[u32]) -> Vec<u32> {
    let nb = vertex_neighbours(m);
    let set: HashSet<u32> = vertices.iter().copied().collect();
    sorted(vertices.iter().copied().filter(|v| nb.get(v).is_some_and(|l| l.iter().all(|n| set.contains(n)))).collect())
}

/// Grow Selection (edges): add the edges that touch them.
pub fn grow_edges(m: &ProMesh, edges: &[[u32; 2]]) -> Vec<[u32; 2]> {
    let verts: HashSet<u32> = edges.iter().flat_map(|e| [e[0], e[1]]).collect();
    let mut out: Vec<[u32; 2]> = edges.iter().map(|e| edge_key(e[0], e[1])).collect();
    out.extend(m.edges().into_iter().filter(|e| verts.contains(&e[0]) || verts.contains(&e[1])));
    sorted(out)
}

/// Shrink Selection (edges): drop the edges with an end where an unselected edge meets them.
pub fn shrink_edges(m: &ProMesh, edges: &[[u32; 2]]) -> Vec<[u32; 2]> {
    let set: HashSet<[u32; 2]> = edges.iter().map(|e| edge_key(e[0], e[1])).collect();
    let nb = vertex_neighbours(m);
    let full = |v: u32| nb.get(&v).is_some_and(|l| l.iter().all(|&n| set.contains(&edge_key(v, n))));
    sorted(set.iter().copied().filter(|e| full(e[0]) && full(e[1])).collect())
}

/// Every open border as a loop of vertices, in the order a face filling
/// the hole runs them (each border edge the other way round).
pub fn border_loops(m: &ProMesh) -> Vec<Vec<u32>> {
    let owners = edge_owners(m);
    let mut border: Vec<(u32, u32)> = owners.keys().copied().filter(|&(a, b)| !owners.contains_key(&(b, a))).collect();
    border.sort_unstable();
    let total = border.len();
    // The hole runs border edge a -> b as b -> a.
    let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
    for (a, b) in border {
        next.entry(b).or_default().push(a);
    }
    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut loops = Vec::new();
    for s in starts {
        while next.get(&s).is_some_and(|l| !l.is_empty()) {
            let mut lp = vec![s];
            let mut cur = s;
            let mut closed = false;
            while lp.len() <= total {
                let Some(n) = next.get_mut(&cur).and_then(Vec::pop) else { break };
                if n == s {
                    closed = true;
                    break;
                }
                lp.push(n);
                cur = n;
            }
            if closed && lp.len() >= 3 {
                loops.push(lp);
            }
        }
    }
    loops
}

/// Select Hole: the edges of the open borders that touch `vertices` (all
/// borders when none are given).
pub fn hole_edges(m: &ProMesh, vertices: &[u32]) -> Vec<[u32; 2]> {
    let touch: HashSet<u32> = vertices.iter().copied().collect();
    let mut out = Vec::new();
    for lp in border_loops(m) {
        if !touch.is_empty() && !lp.iter().any(|v| touch.contains(v)) {
            continue;
        }
        let n = lp.len();
        out.extend((0..n).map(|i| edge_key(lp[i], lp[(i + 1) % n])));
    }
    sorted(out)
}

/// What [`similar_faces`] compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimilarBy {
    Material,
    SmoothingGroup,
}

/// Select by Material / Smoothing Group: every face with the same material
/// slot (smoothing group) as one of the selected faces.
pub fn similar_faces(m: &ProMesh, faces: &[usize], by: SimilarBy) -> Vec<usize> {
    let key = |f: usize| match by {
        SimilarBy::Material => m.faces[f].material,
        SimilarBy::SmoothingGroup => m.faces[f].smoothing_group,
    };
    let wanted: HashSet<u32> = valid_faces(m, faces).into_iter().map(key).collect();
    (0..m.faces.len()).filter(|&f| m.face_is_valid(f) && wanted.contains(&key(f))).collect()
}

#[cfg(test)]
mod tests {
    use bevy::prelude::*;

    use super::*;
    use crate::pro_mesh::ProShape;

    fn cube() -> ProMesh {
        ProShape::Cube { size: Vec3::ONE }.to_pro_mesh()
    }

    fn face_along(m: &ProMesh, dir: Vec3) -> usize {
        (0..m.faces.len()).find(|&f| m.face_normal(f).dot(dir) > 0.99).unwrap()
    }

    /// The cube's edge between the faces along `a` and `b`.
    fn shared_edge(m: &ProMesh, a: Vec3, b: Vec3) -> [u32; 2] {
        let (fa, fb) = (face_along(m, a), face_along(m, b));
        let eb: HashSet<[u32; 2]> = m.faces[fb].edges().map(|(x, y)| edge_key(x, y)).collect();
        m.faces[fa].edges().map(|(x, y)| edge_key(x, y)).find(|e| eb.contains(e)).unwrap()
    }

    #[test]
    fn a_ring_goes_around_the_cube() {
        let m = cube();
        let e = shared_edge(&m, Vec3::Y, Vec3::Z);
        let ring = edge_ring(&m, &[e]);
        assert_eq!(ring.len(), 4, "the four edges parallel to it");
        let dir = (m.positions[e[1] as usize] - m.positions[e[0] as usize]).normalize();
        for r in &ring {
            let d = (m.positions[r[1] as usize] - m.positions[r[0] as usize]).normalize();
            assert!(d.dot(dir).abs() > 0.99, "parallel rungs");
        }
        let faces = face_loop(&m, &[face_along(&m, Vec3::Y), face_along(&m, Vec3::Z)], false);
        assert_eq!(faces.len(), 4, "the band through two neighbours");
        assert!(!faces.contains(&face_along(&m, Vec3::X)));
        let across = face_loop(&m, &[face_along(&m, Vec3::Y), face_along(&m, Vec3::Z)], true);
        assert_eq!(across.len(), 6, "each face's strip across: the top's and the front's bands make up the cube");
    }

    #[test]
    fn a_loop_runs_along_a_quad_grid() {
        // A 3 x 3 plane: an inner edge's loop crosses the grid (3 edges); a border edge's loop is the whole border.
        let m = ProShape::Plane { size: Vec2::splat(3.0), subdivisions: UVec2::splat(3) }.to_pro_mesh();
        let ef = edge_faces(&m);
        let inner = *ef.iter().find(|(e, f)| {
            f.len() == 2 && {
                let (a, b) = (m.positions[e[0] as usize], m.positions[e[1] as usize]);
                (a.x - b.x).abs() < 1e-4 && a.x.abs() < 1.0 && a.z.min(b.z) > -0.6 && a.z.max(b.z) < 0.6
            }
        })
        .unwrap()
        .0;
        assert_eq!(edge_loop(&m, &[inner]).len(), 3, "{:?}", edge_loop(&m, &[inner]));
        let border = *ef.iter().find(|(_, f)| f.len() == 1).unwrap().0;
        assert_eq!(edge_loop(&m, &[border]).len(), 12, "the whole border");
        // A cube's corners have three edges: a loop stops there.
        let c = cube();
        assert_eq!(edge_loop(&c, &[shared_edge(&c, Vec3::Y, Vec3::Z)]).len(), 1);
    }

    #[test]
    fn grow_and_shrink() {
        let m = cube();
        let top = face_along(&m, Vec3::Y);
        let grown = grow_faces(&m, &[top]);
        assert_eq!(grown.len(), 5, "the top and its four sides");
        assert_eq!(shrink_faces(&m, &grown), vec![top]);
        assert_eq!(grow_faces(&m, &grown).len(), 6);
        let v = m.faces[top].indices[0];
        assert_eq!(grow_vertices(&m, &[v]).len(), 4);
        let all: Vec<u32> = (0..8).collect();
        assert_eq!(shrink_vertices(&m, &all).len(), 8);
        assert_eq!(shrink_vertices(&m, &grow_vertices(&m, &[v])), vec![v], "only the middle one has all its neighbours");
        let e = shared_edge(&m, Vec3::Y, Vec3::Z);
        assert_eq!(grow_edges(&m, &[e]).len(), 5, "itself and the four edges at its ends");
        assert_eq!(shrink_edges(&m, &m.edges()).len(), 12);
        assert!(shrink_edges(&m, &[e]).is_empty());
    }

    #[test]
    fn holes_are_found() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let corners = m.faces[top].indices.clone();
        crate::pro_mesh::ops::delete_faces(&mut m, &[top]);
        let loops = border_loops(&m);
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].len(), 4);
        assert_eq!(hole_edges(&m, &[]).len(), 4);
        // The hole runs the way the deleted face did.
        let filled = crate::pro_mesh::ProFace::new(loops[0].clone());
        let n = crate::pro_mesh::polygon_normal(&filled.indices.iter().map(|&i| m.positions[i as usize]).collect::<Vec<_>>());
        assert!(n.y > 0.0, "{n}");
        assert_eq!(corners.len(), 4);
        assert!(border_loops(&cube()).is_empty());
    }

    #[test]
    fn similar_faces_by_material() {
        let mut m = cube();
        crate::pro_mesh::ops::set_material(&mut m, &[1, 3], 2);
        assert_eq!(similar_faces(&m, &[1], SimilarBy::Material), vec![1, 3]);
        assert_eq!(similar_faces(&m, &[0], SimilarBy::Material).len(), 4);
        assert_eq!(similar_faces(&m, &[0], SimilarBy::SmoothingGroup).len(), 6);
    }
}
