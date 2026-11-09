//! More modeling tools on a [`ProMesh`] (ProBuilder's / Blender's): bevel
//! (chamfer edges), bridge (faces between two open edges or edge loops),
//! insert edge loop (a loop cut across a ring of quads), fill hole, merge
//! faces, triangulate, extrude methods (vertex normals, face normal,
//! individual faces), mirror, moving the origin and vertex colours.
//!
//! Like [`super::ops`] (which re-exports this module), every function is a
//! pure edit of the data that returns the elements selected afterwards.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;

use super::ops::{Corner, cleanup_faces, edge_key, extrude_faces, face_from, valid_faces, vertices_of_faces};
use super::select::{border_loops, edge_owners, ring_quads};
use super::{ProFace, ProMesh, polygon_normal, triangulate};

// ---------------------------------------------------------------------------
// Extrude methods
// ---------------------------------------------------------------------------

/// How Extrude moves faces (ProBuilder's Extrude By).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExtrudeMethod {
    /// Neighbouring faces move together; each vertex along the average
    /// normal of its selected faces (ProBuilder's Vertex Normal).
    #[default]
    VertexNormal,
    /// Neighbouring faces move together along their group's average normal:
    /// the group keeps its shape (ProBuilder's Face Normal).
    FaceNormal,
    /// Each face on its own along its normal, with walls of its own
    /// (ProBuilder's Individual Faces, Blender's Extrude Individual).
    Individual,
}

impl ExtrudeMethod {
    pub const ALL: [ExtrudeMethod; 3] = [ExtrudeMethod::VertexNormal, ExtrudeMethod::FaceNormal, ExtrudeMethod::Individual];

    /// The API name.
    pub fn name(self) -> &'static str {
        match self {
            ExtrudeMethod::VertexNormal => "vertex_normal",
            ExtrudeMethod::FaceNormal => "face_normal",
            ExtrudeMethod::Individual => "individual",
        }
    }

    /// The UI label.
    pub fn label(self) -> &'static str {
        match self {
            ExtrudeMethod::VertexNormal => "Group (vertex normals)",
            ExtrudeMethod::FaceNormal => "Group (face normal)",
            ExtrudeMethod::Individual => "Individual faces",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        let n = s.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        match n.as_str() {
            "vertex_normal" | "vertex" | "group" => Some(ExtrudeMethod::VertexNormal),
            "face_normal" | "face" => Some(ExtrudeMethod::FaceNormal),
            "individual" | "individual_faces" => Some(ExtrudeMethod::Individual),
            _ => None,
        }
    }
}

/// Groups of faces that share a vertex.
fn connected_groups(m: &ProMesh, faces: &[usize]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..faces.len()).collect();
    fn root(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    let mut first_at: HashMap<u32, usize> = HashMap::new();
    for (i, &f) in faces.iter().enumerate() {
        for &v in &m.faces[f].indices {
            match first_at.get(&v) {
                Some(&j) => {
                    let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                    if a != b {
                        parent[a] = b;
                    }
                }
                None => {
                    first_at.insert(v, i);
                }
            }
        }
    }
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    for (i, &f) in faces.iter().enumerate() {
        let r = root(&mut parent, i);
        match groups.iter_mut().find(|(k, _)| *k == r) {
            Some((_, g)) => g.push(f),
            None => groups.push((r, vec![f])),
        }
    }
    groups.into_iter().map(|(_, g)| g).collect()
}

/// Extrude faces `distance` the way `method` says. Returns the moved faces
/// (same indices).
pub fn extrude_faces_by(m: &mut ProMesh, faces: &[usize], distance: f32, method: ExtrudeMethod) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    match method {
        ExtrudeMethod::VertexNormal => extrude_faces(m, &sel, distance),
        ExtrudeMethod::FaceNormal => {
            let groups: Vec<(Vec<usize>, Vec3)> = connected_groups(m, &sel)
                .into_iter()
                .map(|g| {
                    let n: Vec3 = g.iter().map(|&f| polygon_normal(&m.face_points(f))).sum();
                    (g, n.normalize_or_zero())
                })
                .collect();
            let moved = extrude_faces(m, &sel, 0.0);
            for (g, dir) in groups {
                for v in vertices_of_faces(m, &g) {
                    m.positions[v as usize] += dir * distance;
                }
            }
            moved
        }
        ExtrudeMethod::Individual => {
            let normals: Vec<Vec3> = sel.iter().map(|&f| m.face_normal(f)).collect();
            for (&f, n) in sel.iter().zip(normals) {
                extrude_faces(m, &[f], 0.0);
                for v in m.faces[f].indices.clone() {
                    m.positions[v as usize] += n * distance;
                }
            }
            sel
        }
    }
}

// ---------------------------------------------------------------------------
// Bevel
// ---------------------------------------------------------------------------

/// What happens to one corner of a face in a bevel.
#[derive(Clone, Copy, Debug, PartialEq)]
enum BevelCorner {
    /// Neither of the face's edges here is bevelled.
    Keep,
    /// One is: the corner slides along the other edge, towards this vertex.
    Along(u32),
    /// Both are: the corner moves inside the face along both edges.
    Inset,
}

/// The new vertex `d` from `v` along the edge to `w` (at most 45% of the
/// edge), shared by every face that slides there; it and how far along the
/// edge it is (0..1).
fn slide(points: &mut Vec<Vec3>, along: &mut HashMap<(u32, u32), u32>, born: &mut HashMap<u32, u32>, v: u32, w: u32, d: f32) -> (u32, f32) {
    let (pv, pw) = (points[v as usize], points[w as usize]);
    let len = pv.distance(pw);
    let t = d.min(len * 0.45);
    let frac = if len > 0.0 { t / len } else { 0.0 };
    let id = *along.entry((v, w)).or_insert_with(|| {
        points.push(pv + (pw - pv) * frac);
        let id = points.len() as u32 - 1;
        born.insert(id, v);
        id
    });
    (id, frac)
}

/// ProBuilder's Bevel (Blender's chamfer): each selected edge (shared by two
/// faces; border edges are skipped) becomes a strip face `distance` wide.
/// The faces on both sides lose that much along their other edges; where
/// bevels meet or end, the corners are closed with cap faces. Returns the
/// new faces (strips and caps).
pub fn bevel_edges(m: &mut ProMesh, edges: &[[u32; 2]], distance: f32) -> Vec<usize> {
    let owners = edge_owners(m);
    let sel: HashSet<[u32; 2]> = edges
        .iter()
        .map(|e| edge_key(e[0], e[1]))
        .filter(|k| owners.contains_key(&(k[0], k[1])) && owners.contains_key(&(k[1], k[0])))
        .collect();
    if sel.is_empty() || distance <= 0.0 {
        return Vec::new();
    }
    let old_positions = m.positions.len() as u32;
    // Every corner's fate.
    let mut fate: Vec<Vec<BevelCorner>> = Vec::with_capacity(m.faces.len());
    for (f, face) in m.faces.iter().enumerate() {
        let n = face.indices.len();
        if !m.face_is_valid(f) {
            fate.push(vec![BevelCorner::Keep; n]);
            continue;
        }
        fate.push(
            (0..n)
                .map(|k| {
                    let (p, v, nx) = (face.indices[(k + n - 1) % n], face.indices[k], face.indices[(k + 1) % n]);
                    match (sel.contains(&edge_key(p, v)), sel.contains(&edge_key(v, nx))) {
                        (true, true) => BevelCorner::Inset,
                        (false, true) => BevelCorner::Along(p),
                        (true, false) => BevelCorner::Along(nx),
                        (false, false) => BevelCorner::Keep,
                    }
                })
                .collect(),
        );
    }
    let fate_at = |f: usize, v: u32| -> Option<BevelCorner> {
        let k = m.faces[f].indices.iter().position(|&x| x == v)?;
        Some(fate[f][k])
    };
    // The new corners of each face, corner by corner.
    let mut along: HashMap<(u32, u32), u32> = HashMap::new();
    // New vertex -> the old vertex it was made at (for the caps).
    let mut born: HashMap<u32, u32> = HashMap::new();
    let mut points = m.positions.clone();
    let mut lists: Vec<Vec<Vec<Corner>>> = Vec::with_capacity(m.faces.len());
    for (f, face) in m.faces.iter().enumerate() {
        let n = face.indices.len();
        let mut per_corner = Vec::with_capacity(n);
        for k in 0..n {
            let (cp, cv, cn) = (Corner::of(face, (k + n - 1) % n), Corner::of(face, k), Corner::of(face, (k + 1) % n));
            let (p, v, nx) = (cp.v, cv.v, cn.v);
            let list = match fate[f][k] {
                BevelCorner::Along(w) => {
                    let (id, frac) = slide(&mut points, &mut along, &mut born, v, w, distance);
                    let toward = if w == p { &cp } else { &cn };
                    vec![Corner::between(&cv, toward, id, frac)]
                }
                BevelCorner::Inset => {
                    let pv = points[v as usize];
                    let (dp, dn) = (points[p as usize] - pv, points[nx as usize] - pv);
                    let fp = if dp.length() > 0.0 { distance.min(dp.length() * 0.45) / dp.length() } else { 0.0 };
                    let fnx = if dn.length() > 0.0 { distance.min(dn.length() * 0.45) / dn.length() } else { 0.0 };
                    points.push(pv + dp * fp + dn * fnx);
                    let id = points.len() as u32 - 1;
                    born.insert(id, v);
                    let mut corner = Corner::between(&cv, &cp, id, fp);
                    corner.uv = cv.uv.zip(cp.uv).zip(cn.uv).map(|((x, y), z)| x + (y - x) * fp + (z - x) * fnx);
                    corner.color = cv.color.zip(cp.color).zip(cn.color).map(|((x, y), z)| {
                        LinearRgba::from_vec4(x.to_vec4() + (y.to_vec4() - x.to_vec4()) * fp + (z.to_vec4() - x.to_vec4()) * fnx)
                    });
                    vec![corner]
                }
                BevelCorner::Keep => {
                    // Neighbours that slid along this face's edges put a corner on them.
                    let before = owners.get(&(v, p)).is_some_and(|&g| fate_at(g, v) == Some(BevelCorner::Along(p)));
                    let after = owners.get(&(nx, v)).is_some_and(|&g| fate_at(g, v) == Some(BevelCorner::Along(nx)));
                    let mut list = Vec::new();
                    if before {
                        let (id, frac) = slide(&mut points, &mut along, &mut born, v, p, distance);
                        list.push(Corner::between(&cv, &cp, id, frac));
                    }
                    if !(before && after) {
                        list.push(cv);
                    }
                    if after {
                        let (id, frac) = slide(&mut points, &mut along, &mut born, v, nx, distance);
                        list.push(Corner::between(&cv, &cn, id, frac));
                    }
                    list
                }
            };
            per_corner.push(list);
        }
        lists.push(per_corner);
    }
    // A strip per bevelled edge, between the two faces' new edges.
    let corner_list = |f: usize, v: u32| -> Option<&Vec<Corner>> {
        let k = m.faces[f].indices.iter().position(|&x| x == v)?;
        lists[f].get(k)
    };
    let mut strips: Vec<ProFace> = Vec::new();
    let mut keys: Vec<[u32; 2]> = sel.iter().copied().collect();
    keys.sort_unstable();
    for [v, w] in keys {
        let (Some(&fa), Some(&fb)) = (owners.get(&(v, w)), owners.get(&(w, v))) else { continue };
        let (Some(av), Some(aw), Some(bv), Some(bw)) = (corner_list(fa, v), corner_list(fa, w), corner_list(fb, v), corner_list(fb, w)) else {
            continue;
        };
        let (Some(a_w), Some(a_v), Some(b_v), Some(b_w)) = (aw.first(), av.last(), bv.first(), bw.last()) else { continue };
        let mut strip = face_from(&[*a_w, *a_v, *b_v, *b_w], &m.faces[fa]);
        // Two faces' manual UVs don't make one strip's: it projects its own.
        strip.uvs.clear();
        strip.smoothing_group = 0;
        strips.push(strip);
    }
    m.positions = points;
    let old = std::mem::take(&mut m.faces);
    for (face, per_corner) in old.into_iter().zip(lists) {
        let ring: Vec<Corner> = per_corner.into_iter().flatten().collect();
        m.faces.push(face_from(&ring, &face));
    }
    let mut made: Vec<Vec<u32>> = strips.iter().map(|s| s.indices.clone()).collect();
    m.faces.extend(strips);
    // Caps: the holes left around a vertex (all their corners made at it).
    for lp in border_loops(m) {
        let at: HashSet<u32> = lp.iter().map(|v| if *v >= old_positions { born.get(v).copied().unwrap_or(u32::MAX) } else { *v }).collect();
        if at.len() != 1 || !lp.iter().any(|v| *v >= old_positions) {
            continue;
        }
        let owner = edge_owners(m).get(&(lp[1], lp[0])).copied();
        let mut cap = owner.map_or_else(|| ProFace::new(lp.clone()), |g| m.faces[g].like(lp.clone()));
        cap.smoothing_group = 0;
        made.push(cap.indices.clone());
        m.faces.push(cap);
    }
    cleanup_faces(m);
    let made: HashSet<Vec<u32>> = made.into_iter().collect();
    let out: Vec<usize> = (0..m.faces.len()).filter(|&f| made.contains(&m.faces[f].indices)).collect();
    m.remove_unused_positions();
    out
}

/// The edges around a face selection (each edge with a selected face on one
/// side only); all the faces' edges when the selection has no rim.
pub fn rim_edges(m: &ProMesh, faces: &[usize]) -> Vec<[u32; 2]> {
    let sel = valid_faces(m, faces);
    let directed: HashSet<(u32, u32)> = sel.iter().flat_map(|&f| m.faces[f].edges().collect::<Vec<_>>()).collect();
    let mut rim: Vec<[u32; 2]> = directed.iter().filter(|(a, b)| !directed.contains(&(*b, *a))).map(|&(a, b)| edge_key(a, b)).collect();
    if rim.is_empty() {
        rim = directed.iter().map(|&(a, b)| edge_key(a, b)).collect();
    }
    rim.sort_unstable();
    rim.dedup();
    rim
}

/// Bevel in face mode: the edges around the selected faces.
pub fn bevel_faces(m: &mut ProMesh, faces: &[usize], distance: f32) -> Vec<usize> {
    let rim = rim_edges(m, faces);
    bevel_edges(m, &rim, distance)
}

// ---------------------------------------------------------------------------
// Bridge
// ---------------------------------------------------------------------------

/// A chain of border edges: its vertices in the border's direction.
struct Chain {
    verts: Vec<u32>,
    closed: bool,
    /// A face the chain borders (the new faces copy its material).
    face: usize,
}

fn chains(border: &[(u32, u32, usize)]) -> Result<Vec<Chain>, String> {
    let mut next: HashMap<u32, (u32, usize)> = HashMap::new();
    let mut has_prev: HashSet<u32> = HashSet::new();
    for &(a, b, f) in border {
        if next.insert(a, (b, f)).is_some() {
            return Err("the open edges branch at a vertex (pick two separate edges or loops)".into());
        }
        has_prev.insert(b);
    }
    let mut used: HashSet<u32> = HashSet::new();
    let mut out = Vec::new();
    let mut starts: Vec<u32> = next.keys().copied().filter(|a| !has_prev.contains(a)).collect();
    starts.sort_unstable();
    // Open chains first (from their ends), then closed loops.
    let mut rest: Vec<u32> = next.keys().copied().collect();
    rest.sort_unstable();
    starts.extend(rest);
    for s in starts {
        if used.contains(&s) {
            continue;
        }
        let mut verts = vec![s];
        let mut cur = s;
        let mut closed = false;
        let mut face = usize::MAX;
        used.insert(s);
        while let Some(&(n, f)) = next.get(&cur) {
            if face == usize::MAX {
                face = f;
            }
            if n == s {
                closed = true;
                break;
            }
            if !used.insert(n) {
                break;
            }
            verts.push(n);
            cur = n;
        }
        if verts.len() >= 2 || closed {
            out.push(Chain { verts, closed, face });
        }
    }
    Ok(out)
}

/// ProBuilder's Bridge Edges (Blender's Bridge Edge Loops): faces that join
/// two open (border) edges, or two chains / loops of open edges with the
/// same number of edges. Returns the new faces.
pub fn bridge_edges(m: &mut ProMesh, edges: &[[u32; 2]]) -> Result<Vec<usize>, String> {
    let owners = edge_owners(m);
    let mut border: Vec<(u32, u32, usize)> = Vec::new();
    let mut seen = HashSet::new();
    for e in edges {
        let k = edge_key(e[0], e[1]);
        if !seen.insert(k) {
            continue;
        }
        match (owners.get(&(k[0], k[1])), owners.get(&(k[1], k[0]))) {
            (Some(&f), None) => border.push((k[0], k[1], f)),
            (None, Some(&f)) => border.push((k[1], k[0], f)),
            _ => {}
        }
    }
    if border.len() < 2 {
        return Err("Bridge needs two open edges (edges with a face on one side only) or two open edge loops".into());
    }
    let groups = chains(&border)?;
    let [a, b] = groups.as_slice() else {
        return Err(format!("Bridge needs exactly two separate groups of open edges, the selection has {}", groups.len()));
    };
    let count = |c: &Chain| if c.closed { c.verts.len() } else { c.verts.len() - 1 };
    if a.closed != b.closed || count(a) != count(b) {
        return Err(format!(
            "Bridge needs two groups with the same number of edges, both open or both closed loops (got {} and {})",
            count(a),
            count(b)
        ));
    }
    let like = m.faces[a.face].clone();
    let pos = |v: u32| m.positions[v as usize];
    let mut quads: Vec<Vec<u32>> = Vec::new();
    if a.closed {
        let n = a.verts.len();
        // a_i meets b_(k - i): the turn of B that puts them closest.
        let cost = |k: usize| -> f32 { (0..n).map(|i| pos(a.verts[i]).distance(pos(b.verts[(k + n - i % n) % n]))).sum() };
        let best = (0..n).min_by(|&x, &y| cost(x).total_cmp(&cost(y))).unwrap_or(0);
        for i in 0..n {
            let bj1 = b.verts[(best + n - i % n) % n];
            let bj = b.verts[(best + 2 * n - i % n - 1) % n];
            quads.push(vec![a.verts[(i + 1) % n], a.verts[i], bj1, bj]);
        }
    } else {
        let n = a.verts.len() - 1;
        for i in 0..n {
            quads.push(vec![a.verts[i + 1], a.verts[i], b.verts[n - i], b.verts[n - i - 1]]);
        }
    }
    let mut out = Vec::new();
    for mut q in quads {
        q.dedup();
        while q.len() > 1 && q.first() == q.last() {
            q.pop();
        }
        if q.len() >= 3 {
            let mut face = like.like(q);
            face.smoothing_group = 0;
            out.push(m.faces.len());
            m.faces.push(face);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Insert Edge Loop
// ---------------------------------------------------------------------------

/// ProBuilder's Insert Edge Loop (Blender's Loop Cut): a new edge loop
/// across the ring of quads through each selected edge, `t` of the way
/// along the ring's edges (0.5 = the middle; measured from the selected
/// edge's lower-numbered vertex and kept consistent around the ring). Faces
/// at the ring's ends get the new vertices on their edges, so nothing
/// cracks. Returns the new edges.
pub fn insert_edge_loop(m: &mut ProMesh, edges: &[[u32; 2]], t: f32) -> Vec<[u32; 2]> {
    let t = t.clamp(0.01, 0.99);
    let owners = edge_owners(m);
    // Edge -> (the vertex `t` is measured from).
    let mut splits: HashMap<[u32; 2], u32> = HashMap::new();
    // Cut quad -> the two edges it is cut between.
    let mut cuts: HashMap<usize, ([u32; 2], [u32; 2])> = HashMap::new();
    let mut visited: HashSet<usize> = HashSet::new();
    for e in edges {
        let key = edge_key(e[0], e[1]);
        if splits.contains_key(&key) {
            continue;
        }
        for start in [(key[0], key[1]), (key[1], key[0])] {
            let mut cur = start;
            let mut from = key[0];
            loop {
                let Some(&f) = owners.get(&cur) else { break };
                let q = m.faces[f].indices.clone();
                if q.len() != 4 || visited.contains(&f) {
                    break;
                }
                let Some(k) = (0..4).find(|&k| q[k] == cur.0 && q[(k + 1) % 4] == cur.1) else { break };
                visited.insert(f);
                let entered = edge_key(cur.0, cur.1);
                splits.entry(entered).or_insert(from);
                // The opposite edge runs q[k+2] -> q[k+3]; q[k] faces q[k+3], q[k+1] faces q[k+2].
                let (o0, o1) = (q[(k + 2) % 4], q[(k + 3) % 4]);
                let next_from = if from == q[k] { o1 } else { o0 };
                let opposite = edge_key(o0, o1);
                splits.entry(opposite).or_insert(next_from);
                cuts.insert(f, (entered, opposite));
                cur = (o1, o0);
                from = next_from;
            }
        }
    }
    if cuts.is_empty() {
        return Vec::new();
    }
    let mut keys: Vec<[u32; 2]> = splits.keys().copied().collect();
    keys.sort_unstable();
    let mut vert_of: HashMap<[u32; 2], u32> = HashMap::new();
    for k in keys {
        let from = splits[&k];
        let to = if from == k[0] { k[1] } else { k[0] };
        let p = m.positions[from as usize].lerp(m.positions[to as usize], t);
        m.positions.push(p);
        vert_of.insert(k, m.positions.len() as u32 - 1);
    }
    let old = std::mem::take(&mut m.faces);
    let mut new_edges = Vec::new();
    for (f, face) in old.into_iter().enumerate() {
        let n = face.indices.len();
        let mut ring: Vec<Corner> = Vec::with_capacity(n + 2);
        for i in 0..n {
            let (a, b) = (Corner::of(&face, i), Corner::of(&face, (i + 1) % n));
            ring.push(a);
            let k = edge_key(a.v, b.v);
            if let (Some(&from), Some(&v)) = (splits.get(&k), vert_of.get(&k)) {
                let frac = if from == a.v { t } else { 1.0 - t };
                ring.push(Corner::between(&a, &b, v, frac));
            }
        }
        let cut = cuts.get(&f).and_then(|(e1, e2)| {
            let (v1, v2) = (vert_of[e1], vert_of[e2]);
            Some((ring.iter().position(|c| c.v == v1)?, ring.iter().position(|c| c.v == v2)?))
        });
        match cut {
            Some((i1, i2)) => {
                let len = ring.len();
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
                m.faces.push(face_from(&span(i1, i2), &face));
                m.faces.push(face_from(&span(i2, i1), &face));
                new_edges.push(edge_key(ring[i1].v, ring[i2].v));
            }
            None => m.faces.push(face_from(&ring, &face)),
        }
    }
    new_edges.sort_unstable();
    new_edges.dedup();
    new_edges
}

/// The faces of the rings through the edges (to show what a loop cut cuts).
pub fn ring_faces(m: &ProMesh, edges: &[[u32; 2]]) -> Vec<usize> {
    let owners = edge_owners(m);
    let mut out = Vec::new();
    for e in edges {
        let mut visited = HashSet::new();
        out.extend(ring_quads(m, &owners, edge_key(e[0], e[1]), &mut visited).iter().map(|s| s.face));
    }
    out.sort_unstable();
    out.dedup();
    out
}

// ---------------------------------------------------------------------------
// Fill Hole, Merge, Triangulate
// ---------------------------------------------------------------------------

/// ProBuilder's Fill Hole: a face closes each open border that touches
/// `vertices` (every border when none are given), with the material of a
/// face next to it. Returns the new faces.
pub fn fill_holes(m: &mut ProMesh, vertices: &[u32]) -> Vec<usize> {
    let touch: HashSet<u32> = vertices.iter().copied().collect();
    let owners = edge_owners(m);
    let mut out = Vec::new();
    for lp in border_loops(m) {
        if !touch.is_empty() && !lp.iter().any(|v| touch.contains(v)) {
            continue;
        }
        let face = match owners.get(&(lp[1], lp[0])) {
            Some(&g) => m.faces[g].like(lp),
            None => ProFace::new(lp),
        };
        out.push(m.faces.len());
        m.faces.push(face);
    }
    out
}

/// ProBuilder's Merge Faces: each group of neighbouring selected faces
/// becomes one polygon (its outline). A group whose outline is not one
/// simple loop (it would have a hole) stays as it is. Returns the merged
/// faces.
pub fn merge_faces(m: &mut ProMesh, faces: &[usize]) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    let owners = edge_owners(m);
    // Groups joined by shared edges.
    let set: HashSet<usize> = sel.iter().copied().collect();
    let mut group_of: HashMap<usize, usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &f in &sel {
        if group_of.contains_key(&f) {
            continue;
        }
        let g = groups.len();
        let mut stack = vec![f];
        let mut list = Vec::new();
        group_of.insert(f, g);
        while let Some(x) = stack.pop() {
            list.push(x);
            for (a, b) in m.faces[x].edges() {
                if let Some(&y) = owners.get(&(b, a))
                    && set.contains(&y)
                    && !group_of.contains_key(&y)
                {
                    group_of.insert(y, g);
                    stack.push(y);
                }
            }
        }
        groups.push(list);
    }
    let mut remove: HashSet<usize> = HashSet::new();
    let mut merged: Vec<ProFace> = Vec::new();
    for g in groups {
        if g.len() < 2 {
            continue;
        }
        let directed: HashSet<(u32, u32)> = g.iter().flat_map(|&f| m.faces[f].edges().collect::<Vec<_>>()).collect();
        let mut next: HashMap<u32, u32> = HashMap::new();
        let mut simple = true;
        for &(a, b) in &directed {
            if !directed.contains(&(b, a)) && next.insert(a, b).is_some() {
                simple = false;
            }
        }
        let Some(&start) = next.keys().min() else { continue };
        let mut lp = vec![start];
        let mut cur = start;
        while let Some(&n) = next.get(&cur) {
            if n == start || lp.len() > next.len() {
                break;
            }
            lp.push(n);
            cur = n;
        }
        if !simple || lp.len() != next.len() || next.get(&cur) != Some(&start) || lp.len() < 3 {
            continue;
        }
        let first = &m.faces[g[0]];
        let mut face = first.like(lp.clone());
        // Corner UVs / colours from a merged face that had that vertex (when all had them).
        let corner = |v: u32| g.iter().find_map(|&f| m.faces[f].indices.iter().position(|&x| x == v).map(|k| Corner::of(&m.faces[f], k)));
        let ring: Option<Vec<Corner>> = lp.iter().map(|&v| corner(v)).collect();
        if let Some(ring) = ring {
            let uvs: Option<Vec<Vec2>> = ring.iter().map(|c| c.uv).collect();
            let colors: Option<Vec<LinearRgba>> = ring.iter().map(|c| c.color).collect();
            face.uvs = uvs.unwrap_or_default();
            face.colors = colors.unwrap_or_default();
        }
        remove.extend(g.iter().copied());
        merged.push(face);
    }
    if merged.is_empty() {
        return Vec::new();
    }
    let old = std::mem::take(&mut m.faces);
    m.faces = old.into_iter().enumerate().filter(|(f, _)| !remove.contains(f)).map(|(_, face)| face).collect();
    let first = m.faces.len();
    m.faces.extend(merged);
    let out = (first..m.faces.len()).collect();
    m.remove_unused_positions();
    out
}

/// Triangulate Faces: each face becomes triangles (same material, smoothing
/// group, UVs and colours). Returns all the triangles.
pub fn triangulate_faces(m: &mut ProMesh, faces: &[usize]) -> Vec<usize> {
    let mut out = Vec::new();
    for f in valid_faces(m, faces) {
        let face = m.faces[f].clone();
        let pts = m.face_points(f);
        let tris = triangulate(&pts, polygon_normal(&pts));
        if tris.is_empty() {
            continue;
        }
        let ring: Vec<Corner> = (0..face.indices.len()).map(|k| Corner::of(&face, k)).collect();
        for (i, [a, b, c]) in tris.into_iter().enumerate() {
            let tri = face_from(&[ring[a], ring[b], ring[c]], &face);
            if i == 0 {
                m.faces[f] = tri;
                out.push(f);
            } else {
                out.push(m.faces.len());
                m.faces.push(tri);
            }
        }
    }
    out.sort_unstable();
    out
}

// ---------------------------------------------------------------------------
// Mirror, origin
// ---------------------------------------------------------------------------

/// Mirror: copies of the faces (all faces when none are given) mirrored
/// across the object's own plane through its origin, normal to `axis`
/// (0 = X, 1 = Y, 2 = Z), wound to face outwards. With `weld`, vertices on
/// the plane are shared by both halves and faces lying in the plane go (they
/// would be inside), so a half model becomes one closed mesh. Returns the
/// new faces.
pub fn mirror_faces(m: &mut ProMesh, faces: &[usize], axis: usize, weld: bool) -> Vec<usize> {
    let axis = axis.min(2);
    let src = if faces.is_empty() { (0..m.faces.len()).filter(|&f| m.face_is_valid(f)).collect() } else { valid_faces(m, faces) };
    if src.is_empty() {
        return Vec::new();
    }
    let size = m.bounds().map_or(1.0, |(lo, hi)| (hi - lo).max_element().max(1e-6));
    let eps = size * 1e-5;
    let on_plane = |p: Vec3| p[axis].abs() <= eps;
    let flat: HashSet<usize> =
        if weld { src.iter().copied().filter(|&f| m.face_points(f).iter().all(|p| on_plane(*p))).collect() } else { HashSet::new() };
    let mut copy_of: HashMap<u32, u32> = HashMap::new();
    let mut new_faces = Vec::new();
    for &f in &src {
        if flat.contains(&f) {
            continue;
        }
        let face = m.faces[f].clone();
        let mut indices = Vec::with_capacity(face.indices.len());
        for &v in &face.indices {
            let p = m.positions[v as usize];
            let id = if weld && on_plane(p) {
                v
            } else {
                *copy_of.entry(v).or_insert_with(|| {
                    let mut q = p;
                    q[axis] = -q[axis];
                    m.positions.push(q);
                    m.positions.len() as u32 - 1
                })
            };
            indices.push(id);
        }
        let mut copy = face.clone();
        copy.indices = indices;
        copy.indices.reverse();
        copy.uvs.reverse();
        copy.colors.reverse();
        new_faces.push(copy);
    }
    let old = std::mem::take(&mut m.faces);
    m.faces = old.into_iter().enumerate().filter(|(f, _)| !flat.contains(f)).map(|(_, face)| face).collect();
    let first = m.faces.len();
    m.faces.extend(new_faces);
    let out = (first..m.faces.len()).collect();
    m.remove_unused_positions();
    out
}

/// Move the mesh so `origin` (object space) becomes its new origin (the
/// object's transform moves the other way to keep it in place: ProBuilder's
/// Center Pivot / Set Pivot).
pub fn shift_origin(m: &mut ProMesh, origin: Vec3) {
    for p in &mut m.positions {
        *p -= origin;
    }
}

/// The center of the mesh's bounds (Center Pivot's new origin).
pub fn bounds_center(m: &ProMesh) -> Vec3 {
    m.bounds().map_or(Vec3::ZERO, |(lo, hi)| (lo + hi) * 0.5)
}

// ---------------------------------------------------------------------------
// Vertex colours
// ---------------------------------------------------------------------------

/// Paint whole faces one colour (ProBuilder's Vertex Colors on faces).
pub fn set_face_colors(m: &mut ProMesh, faces: &[usize], color: LinearRgba) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    for &f in &sel {
        let n = m.faces[f].indices.len();
        m.faces[f].colors = vec![color; n];
    }
    sel
}

/// Paint vertices: every face corner at these positions gets the colour
/// (faces without colours become white first).
pub fn set_vertex_colors(m: &mut ProMesh, vertices: &[u32], color: LinearRgba) {
    let set: HashSet<u32> = vertices.iter().copied().collect();
    for face in &mut m.faces {
        if !face.indices.iter().any(|v| set.contains(v)) {
            continue;
        }
        if !face.has_colors() {
            face.colors = vec![LinearRgba::WHITE; face.indices.len()];
        }
        for (k, v) in face.indices.iter().enumerate() {
            if set.contains(v) {
                face.colors[k] = color;
            }
        }
    }
}

/// Take the faces' vertex colours off (white).
pub fn clear_colors(m: &mut ProMesh, faces: &[usize]) -> Vec<usize> {
    let sel = valid_faces(m, faces);
    for &f in &sel {
        m.faces[f].colors.clear();
    }
    sel
}

#[cfg(test)]
mod tests {
    use bevy::mesh::VertexAttributeValues;

    use super::*;
    use crate::pro_mesh::ProShape;
    use crate::pro_mesh::ops::{delete_faces, subdivide_faces};

    fn cube() -> ProMesh {
        ProShape::Cube { size: Vec3::ONE }.to_pro_mesh()
    }

    fn face_along(m: &ProMesh, dir: Vec3) -> usize {
        (0..m.faces.len()).find(|&f| m.face_normal(f).dot(dir) > 0.99).unwrap()
    }

    fn shared_edge(m: &ProMesh, a: Vec3, b: Vec3) -> [u32; 2] {
        let (fa, fb) = (face_along(m, a), face_along(m, b));
        let eb: HashSet<[u32; 2]> = m.faces[fb].edges().map(|(x, y)| edge_key(x, y)).collect();
        m.faces[fa].edges().map(|(x, y)| edge_key(x, y)).find(|e| eb.contains(e)).unwrap()
    }

    fn assert_solid(m: &ProMesh, what: &str, volume: f32) {
        m.validate().unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(m.is_closed(), "{what}: not closed");
        assert!((m.signed_volume() - volume).abs() < 1e-4, "{what}: volume {} (want {volume})", m.signed_volume());
    }

    #[test]
    fn bevelling_one_cube_edge_cuts_a_chamfer() {
        let mut m = cube();
        let e = shared_edge(&m, Vec3::Y, Vec3::Z);
        let made = bevel_edges(&mut m, &[e], 0.1);
        assert_eq!(made.len(), 1, "one strip, no caps at three-edge corners");
        assert_eq!((m.positions.len(), m.faces.len()), (10, 7));
        assert_solid(&m, "bevel edge", 1.0 - 0.1 * 0.1 / 2.0);
        let n = m.face_normal(made[0]);
        assert!((n - Vec3::new(0.0, 1.0, 1.0).normalize()).length() < 1e-4, "the strip faces between the two: {n}");
        // A border edge is not bevelled.
        let mut plane = ProShape::Plane { size: Vec2::ONE, subdivisions: UVec2::ONE }.to_pro_mesh();
        let edges = plane.edges();
        assert!(bevel_edges(&mut plane, &edges, 0.1).is_empty());
    }

    #[test]
    fn bevelling_a_face_rounds_its_rim() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let made = bevel_faces(&mut m, &[top], 0.1);
        assert_eq!(made.len(), 4);
        assert_eq!((m.positions.len(), m.faces.len()), (12, 10));
        // A 0.9 high box and a 0.1 high frustum from 1 x 1 to 0.8 x 0.8.
        assert_solid(&m, "bevel face", 0.9 + 0.1 / 3.0 * (1.0 + 0.64 + 0.8));
    }

    #[test]
    fn bevelling_at_a_four_edge_vertex_closes_it_with_a_cap() {
        // A box with its top subdivided: the top's middle vertex has four edges.
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let quads = subdivide_faces(&mut m, &[top]);
        // An edge from the top's center to an edge midpoint.
        let center = *m.faces[quads[0]].indices.iter().find(|&&v| m.positions[v as usize].distance(Vec3::new(0.0, 0.5, 0.0)) < 1e-4).unwrap();
        let other = m.edges().into_iter().find(|e| e.contains(&center)).unwrap();
        let before = m.signed_volume();
        bevel_edges(&mut m, &[other], 0.05);
        m.validate().unwrap();
        assert!(m.is_closed(), "the hole at the center vertex is capped");
        assert!((m.signed_volume() - before).abs() < 1e-4, "a flat bevel keeps the volume");
    }

    /// Bevels on a convex solid cut material off: the result is valid, closed
    /// and a little smaller.
    fn assert_cut(m: &ProMesh, what: &str, before: f32) {
        m.validate().unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(m.is_closed(), "{what}: not closed");
        let after = m.signed_volume();
        assert!(after < before - 1e-6 && after > before * 0.5, "{what}: volume {after} (before {before})");
    }

    #[test]
    fn bevelling_at_a_vertex_with_five_or_more_edges() {
        // A six-sided cone's tip has six edges.
        let cone = ProShape::Cone { radius: 0.5, height: 1.0, sides: 6, smooth: false }.to_pro_mesh();
        let tip = (0..cone.positions.len() as u32).max_by(|&a, &b| cone.positions[a as usize].y.total_cmp(&cone.positions[b as usize].y)).unwrap();
        let mut around: Vec<[u32; 2]> = cone.edges().into_iter().filter(|e| e.contains(&tip)).collect();
        assert_eq!(around.len(), 6);
        // Order them around the tip (by the angle of their other end).
        let angle = |e: &[u32; 2]| {
            let p = cone.positions[if e[0] == tip { e[1] } else { e[0] } as usize];
            p.z.atan2(p.x)
        };
        around.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
        let before = cone.signed_volume();
        let cases: [(&str, Vec<[u32; 2]>); 4] = [
            ("one tip edge", vec![around[0]]),
            ("two neighbouring tip edges", vec![around[0], around[1]]),
            ("two opposite tip edges", vec![around[0], around[3]]),
            ("all six tip edges", around.clone()),
        ];
        for (what, edges) in cases {
            let mut m = cone.clone();
            let made = bevel_edges(&mut m, &edges, 0.05);
            assert!(made.len() >= edges.len(), "{what}: {} new faces", made.len());
            assert_cut(&m, what, before);
        }
        // An icosahedron: every vertex has five edges; bevel them all.
        let ico = ProShape::Sphere { radius: 1.0, subdivisions: 0, smooth: false }.to_pro_mesh();
        let before = ico.signed_volume();
        let mut m = ico.clone();
        let all = m.edges();
        assert_eq!(all.len(), 30);
        let made = bevel_edges(&mut m, &all, 0.05);
        // 30 strips and a pentagon cap at each of the 12 vertices.
        assert_eq!(made.len(), 42, "strips and caps");
        assert_cut(&m, "every icosahedron edge", before);
        // The five edges around one vertex only.
        let mut m = ico.clone();
        let star: Vec<[u32; 2]> = m.edges().into_iter().filter(|e| e.contains(&0)).collect();
        assert_eq!(star.len(), 5);
        bevel_edges(&mut m, &star, 0.05);
        assert_cut(&m, "the five edges at one vertex", before);
    }

    #[test]
    fn bridging_two_squares_makes_a_box() {
        // The bottom (facing down) and top (facing up) of a unit box.
        let mut m = ProMesh {
            positions: vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 1.0),
                Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(1.0, 1.0, 1.0),
                Vec3::new(0.0, 1.0, 1.0),
            ],
            faces: vec![ProFace::new(vec![0, 1, 2, 3]), ProFace::new(vec![4, 7, 6, 5])],
            materials: vec![],
        };
        assert!(m.face_normal(0).y < 0.0 && m.face_normal(1).y > 0.0);
        let all = m.edges();
        let made = bridge_edges(&mut m, &all).unwrap();
        assert_eq!(made.len(), 4);
        assert_solid(&m, "bridge loops", 1.0);
        // Two single edges: one wall.
        let mut m2 = ProMesh { positions: m.positions.clone(), faces: m.faces[..2].to_vec(), materials: vec![] };
        let made = bridge_edges(&mut m2, &[[0, 1], [4, 5]]).unwrap();
        assert_eq!(made.len(), 1);
        assert!(m2.face_normal(made[0]).z < -0.99, "the wall faces out (-Z): {}", m2.face_normal(made[0]));
        // Errors.
        let mut m3 = ProMesh { positions: m.positions.clone(), faces: m.faces[..2].to_vec(), materials: vec![] };
        assert!(bridge_edges(&mut m3, &[[0, 1]]).is_err());
        assert!(bridge_edges(&mut m3, &[[0, 1], [1, 2], [4, 5]]).unwrap_err().contains("same number"));
    }

    #[test]
    fn a_loop_cut_splits_the_ring_consistently() {
        let mut m = cube();
        let e = shared_edge(&m, Vec3::Y, Vec3::Z);
        let new = insert_edge_loop(&mut m, &[e], 0.25);
        assert_eq!(new.len(), 4);
        assert_eq!((m.positions.len(), m.faces.len()), (12, 10));
        assert_solid(&m, "loop cut", 1.0);
        // The four new vertices lie in one plane across the ring.
        let axis = (m.positions[e[1] as usize] - m.positions[e[0] as usize]).normalize();
        let new_verts: Vec<u32> = (8..12).collect();
        let d0 = m.positions[8].dot(axis);
        assert!(new_verts.iter().all(|&v| (m.positions[v as usize].dot(axis) - d0).abs() < 1e-5), "a straight loop");
        assert!((d0.abs() - 0.25).abs() < 1e-5, "a quarter of the way along: {d0}");
        // A ring that ends at non-quads: the end faces get the new vertex.
        let mut prism = ProShape::Prism { size: Vec3::ONE }.to_pro_mesh();
        let tri = (0..prism.faces.len()).find(|&f| prism.faces[f].indices.len() == 3).unwrap();
        let t0 = prism.faces[tri].indices.clone();
        let edge = [t0[0], t0[1]];
        let new = insert_edge_loop(&mut prism, &[edge], 0.5);
        assert!(!new.is_empty());
        prism.validate().unwrap();
        assert!(prism.is_closed());
    }

    #[test]
    fn fill_hole_merge_and_triangulate() {
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        delete_faces(&mut m, &[top]);
        let made = fill_holes(&mut m, &[]);
        assert_eq!(made.len(), 1);
        assert_solid(&m, "filled", 1.0);
        assert!(m.face_normal(made[0]).y > 0.99);

        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        let quads = subdivide_faces(&mut m, &[top]);
        let merged = merge_faces(&mut m, &quads);
        assert_eq!(merged.len(), 1);
        assert_eq!(m.faces.len(), 6);
        assert_eq!(m.faces[merged[0]].indices.len(), 8, "the corners and the edge midpoints the sides share");
        assert_eq!(m.positions.len(), 12, "the center vertex went");
        assert_solid(&m, "merged", 1.0);

        let mut m = cube();
        let all: Vec<usize> = (0..6).collect();
        let tris = triangulate_faces(&mut m, &all);
        assert_eq!(tris.len(), 12);
        assert!(m.faces.iter().all(|f| f.indices.len() == 3));
        assert_solid(&m, "triangulated", 1.0);
    }

    #[test]
    fn extrude_methods() {
        // Top and front together: vertex normals tilt the shared edge, face normal moves both along their average.
        let mut a = cube();
        let (top, front) = (face_along(&a, Vec3::Y), face_along(&a, Vec3::Z));
        extrude_faces_by(&mut a, &[top, front], 0.5, ExtrudeMethod::FaceNormal);
        assert_solid(&a, "face normal", a.signed_volume());
        assert!(a.is_closed());
        let mut b = cube();
        let moved = extrude_faces_by(&mut b, &[top, front], 0.5, ExtrudeMethod::Individual);
        assert_eq!(moved, vec![top.min(front), top.max(front)]);
        assert_eq!(b.faces.len(), 6 + 8, "four walls each");
        assert!((b.face_center(top).y - 1.0).abs() < 1e-5 && (b.face_center(front).z - 1.0).abs() < 1e-5);
        assert_solid(&b, "individual", 1.0 + 0.5 + 0.5);
        assert_eq!(ExtrudeMethod::from_name("Individual"), Some(ExtrudeMethod::Individual));
    }

    #[test]
    fn mirroring_a_half_box_closes_it() {
        let mut m = cube();
        for p in &mut m.positions {
            p.x += 0.5;
        }
        let mut no_weld = m.clone();
        let made = mirror_faces(&mut m, &[], 0, true);
        assert_eq!(made.len(), 5);
        assert_eq!((m.positions.len(), m.faces.len()), (12, 10));
        assert_solid(&m, "mirrored", 2.0);
        mirror_faces(&mut no_weld, &[], 0, false);
        assert_eq!((no_weld.positions.len(), no_weld.faces.len()), (16, 12));
        assert!((no_weld.signed_volume() - 2.0).abs() < 1e-4);
    }

    #[test]
    fn origin_and_colors() {
        let mut m = cube();
        shift_origin(&mut m, Vec3::new(1.0, 0.0, 0.0));
        assert!((bounds_center(&m) - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-5);
        let mut m = cube();
        let top = face_along(&m, Vec3::Y);
        set_face_colors(&mut m, &[top], LinearRgba::RED);
        assert!(m.faces[top].has_colors() && m.has_colors());
        // Colours follow the operations.
        extrude_faces(&mut m, &[top], 0.5);
        crate::pro_mesh::ops::inset_faces(&mut m, &[top], 0.1);
        subdivide_faces(&mut m, &[top]);
        m.validate().unwrap();
        let mesh = m.to_mesh();
        let Some(VertexAttributeValues::Float32x4(c)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!("no colours") };
        assert!(c.iter().any(|c| *c == [1.0, 0.0, 0.0, 1.0]) && c.iter().any(|c| *c == [1.0, 1.0, 1.0, 1.0]));
        set_vertex_colors(&mut m, &[0], LinearRgba::BLUE);
        m.validate().unwrap();
        let all: Vec<usize> = (0..m.faces.len()).collect();
        clear_colors(&mut m, &all);
        assert!(!m.has_colors());
        assert!(cube().to_mesh().attribute(Mesh::ATTRIBUTE_COLOR).is_none(), "no colour attribute without colours");
    }
}
