//! ProBuilder's Shape tool: parametric shapes that build a [`ProMesh`].
//!
//! Every shape is centered on its bounds (like the primitives), made of
//! planar polygons wound counter-clockwise from outside, and closed
//! (watertight) except the plane. While an object keeps its [`ProShape`],
//! the Inspector edits the parameters and the mesh follows; editing the
//! mesh's elements removes the shape.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use super::{ProFace, ProMesh, polygon_normal};

/// A parametric ProBuilder shape (Unity's ProBuilderShape). Sizes in local units.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub enum ProShape {
    Cube {
        size: Vec3,
    },
    /// A flat, one-sided grid facing +Y.
    Plane {
        size: Vec2,
        /// Quads along X and Z.
        subdivisions: UVec2,
    },
    Cylinder {
        radius: f32,
        height: f32,
        sides: u32,
        height_segments: u32,
        smooth: bool,
    },
    Cone {
        radius: f32,
        height: f32,
        sides: u32,
        smooth: bool,
    },
    /// An icosphere (subdivided icosahedron: even triangles, no poles).
    Sphere {
        radius: f32,
        /// 0 = icosahedron (20 faces); each step x4 (max 5).
        subdivisions: u32,
        smooth: bool,
    },
    Torus {
        major_radius: f32,
        minor_radius: f32,
        /// Segments around the tube.
        rows: u32,
        /// Segments around the ring.
        columns: u32,
        smooth: bool,
    },
    /// Straight stairs climbing towards +Z: size = width, height, depth.
    Stairs {
        size: Vec3,
        steps: u32,
    },
    /// Stairs winding around the Y axis (counter-clockwise from above when `angle_degrees` is positive).
    CurvedStairs {
        inner_radius: f32,
        width: f32,
        height: f32,
        angle_degrees: f32,
        steps: u32,
    },
    /// A curved wall piece; 180 degrees is a classic arch.
    Arch {
        radius: f32,
        thickness: f32,
        depth: f32,
        angle_degrees: f32,
        segments: u32,
    },
    /// A hollow cylinder.
    Pipe {
        radius: f32,
        thickness: f32,
        height: f32,
        sides: u32,
        smooth: bool,
    },
    /// A triangular prism (a roof piece): size = width, height, depth.
    Prism {
        size: Vec3,
    },
    /// A wall with a door opening: size = width, height, thickness; opening = width, height.
    Door {
        size: Vec3,
        opening: Vec2,
    },
    /// ProBuilder's Poly Shape: an outline drawn on a surface, pulled up
    /// into a prism (floors, walls, platforms). `points` are the outline's
    /// corners in the object's X / Z plane (y = 0, either winding, may be
    /// concave); `height` pulls it along +Y (negative: down; 0: a flat,
    /// one-sided face). Not centered: the object's origin stays where the
    /// outline was drawn.
    PolyShape {
        points: Vec<Vec2>,
        height: f32,
    },
}

impl Default for ProShape {
    fn default() -> Self {
        ProShape::Cube { size: Vec3::ONE }
    }
}

impl ProShape {
    /// The API / menu names, in menu order.
    pub const NAMES: &'static [&'static str] =
        &["cube", "plane", "cylinder", "cone", "sphere", "torus", "stairs", "curved_stairs", "arch", "pipe", "prism", "door"];

    /// A shape with ProBuilder-like default parameters by name ("cube", "curved_stairs", ...).
    pub fn from_name(name: &str) -> Option<Self> {
        let n = name.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        Some(match n.as_str() {
            "cube" | "box" => ProShape::Cube { size: Vec3::ONE },
            "plane" => ProShape::Plane { size: Vec2::splat(4.0), subdivisions: UVec2::splat(4) },
            "cylinder" => ProShape::Cylinder { radius: 0.5, height: 1.0, sides: 16, height_segments: 1, smooth: true },
            "cone" => ProShape::Cone { radius: 0.5, height: 1.0, sides: 16, smooth: true },
            "sphere" | "icosphere" => ProShape::Sphere { radius: 0.5, subdivisions: 2, smooth: true },
            "torus" | "donut" => ProShape::Torus { major_radius: 0.5, minor_radius: 0.15, rows: 12, columns: 24, smooth: true },
            "stairs" => ProShape::Stairs { size: Vec3::new(1.0, 1.0, 2.0), steps: 6 },
            "curved_stairs" | "spiral_stairs" => {
                ProShape::CurvedStairs { inner_radius: 0.5, width: 1.0, height: 2.0, angle_degrees: 180.0, steps: 10 }
            }
            "arch" => ProShape::Arch { radius: 1.0, thickness: 0.25, depth: 0.5, angle_degrees: 180.0, segments: 12 },
            "pipe" => ProShape::Pipe { radius: 0.5, thickness: 0.1, height: 1.0, sides: 16, smooth: true },
            "prism" => ProShape::Prism { size: Vec3::ONE },
            "door" => ProShape::Door { size: Vec3::new(2.0, 2.5, 0.25), opening: Vec2::new(1.0, 2.0) },
            _ => return None,
        })
    }

    /// The menu / object name ("Curved Stairs").
    pub fn kind_name(&self) -> &'static str {
        match self {
            ProShape::Cube { .. } => "Cube",
            ProShape::Plane { .. } => "Plane",
            ProShape::Cylinder { .. } => "Cylinder",
            ProShape::Cone { .. } => "Cone",
            ProShape::Sphere { .. } => "Sphere",
            ProShape::Torus { .. } => "Torus",
            ProShape::Stairs { .. } => "Stairs",
            ProShape::CurvedStairs { .. } => "Curved Stairs",
            ProShape::Arch { .. } => "Arch",
            ProShape::Pipe { .. } => "Pipe",
            ProShape::Prism { .. } => "Prism",
            ProShape::Door { .. } => "Door",
            ProShape::PolyShape { .. } => "Poly Shape",
        }
    }

    /// `name`'s default shape with `params` laid over its parameters by
    /// name (`{"size": [2, 1, 1]}`; one number for a vector sets all its
    /// components). The API's and scripts' way to make a shape.
    pub fn from_name_and_params(name: &str, params: Option<&serde_json::Value>) -> Result<ProShape, String> {
        use serde_json::Value;
        let shape = ProShape::from_name(name).ok_or_else(|| format!("unknown shape '{name}' (shapes: {})", ProShape::NAMES.join(", ")))?;
        let Some(given) = params.filter(|p| !p.is_null()) else { return Ok(shape) };
        let given = given.as_object().ok_or("'params' must be an object, e.g. {\"size\": [2, 1, 1]}")?;
        let mut v = serde_json::to_value(&shape).map_err(|e| e.to_string())?;
        let inner = v.as_object_mut().and_then(|o| o.values_mut().next()).and_then(|i| i.as_object_mut()).ok_or("shape has no parameters")?;
        for (k, value) in given {
            let Some(slot) = inner.get_mut(k) else {
                let known: Vec<&String> = inner.keys().collect();
                return Err(format!("unknown parameter '{k}' for {name} (its parameters: {known:?})"));
            };
            // One number for a vector parameter means all its components.
            *slot = match (slot.as_array().map(Vec::len), value.as_f64()) {
                (Some(n), Some(x)) => Value::Array(vec![serde_json::json!(x); n]),
                _ => value.clone(),
            };
        }
        serde_json::from_value(v).map_err(|e| format!("bad parameters for {name}: {e}"))
    }

    /// The API name ("curved_stairs").
    pub fn api_name(&self) -> &'static str {
        match self {
            ProShape::Cube { .. } => "cube",
            ProShape::Plane { .. } => "plane",
            ProShape::Cylinder { .. } => "cylinder",
            ProShape::Cone { .. } => "cone",
            ProShape::Sphere { .. } => "sphere",
            ProShape::Torus { .. } => "torus",
            ProShape::Stairs { .. } => "stairs",
            ProShape::CurvedStairs { .. } => "curved_stairs",
            ProShape::Arch { .. } => "arch",
            ProShape::Pipe { .. } => "pipe",
            ProShape::Prism { .. } => "prism",
            ProShape::Door { .. } => "door",
            ProShape::PolyShape { .. } => "poly_shape",
        }
    }

    /// Build the mesh (parameters are clamped to something buildable).
    pub fn to_pro_mesh(&self) -> ProMesh {
        let tiny = 1e-3;
        let mut b = Builder::default();
        match *self {
            ProShape::Cube { size } => {
                let s = size.abs().max(Vec3::splat(tiny)) * 0.5;
                let profile = [Vec2::new(-s.x, -s.y), Vec2::new(s.x, -s.y), Vec2::new(s.x, s.y), Vec2::new(-s.x, s.y)];
                b.extrude_profile(&profile, -s.z, s.z, |p, t| Vec3::new(p.x, p.y, t), |_| 0);
            }
            ProShape::Plane { size, subdivisions } => {
                let size = size.abs().max(Vec2::splat(tiny));
                let (nx, nz) = (subdivisions.x.clamp(1, 256), subdivisions.y.clamp(1, 256));
                let mut grid = vec![0u32; ((nx + 1) * (nz + 1)) as usize];
                for j in 0..=nz {
                    for i in 0..=nx {
                        let x = -size.x * 0.5 + size.x * i as f32 / nx as f32;
                        let z = -size.y * 0.5 + size.y * j as f32 / nz as f32;
                        grid[(j * (nx + 1) + i) as usize] = b.v(Vec3::new(x, 0.0, z));
                    }
                }
                let at = |i: u32, j: u32| grid[(j * (nx + 1) + i) as usize];
                for j in 0..nz {
                    for i in 0..nx {
                        b.face(vec![at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)], Vec3::Y, 0);
                    }
                }
            }
            ProShape::Cylinder { radius, height, sides, height_segments, smooth } => {
                let (r, h) = (radius.abs().max(tiny), height.abs().max(tiny));
                let (n, rows) = (sides.clamp(3, 256), height_segments.clamp(1, 256));
                let rings: Vec<Vec<u32>> = (0..=rows)
                    .map(|k| {
                        let y = -h * 0.5 + h * k as f32 / rows as f32;
                        (0..n).map(|j| b.v(ring_point(r, angle(j, n), y))).collect()
                    })
                    .collect();
                for k in 0..rows as usize {
                    for j in 0..n as usize {
                        let j2 = (j + 1) % n as usize;
                        // Outward through the middle of the side.
                        let out = ring_point(1.0, angle(j as u32, n) + PI / n as f32, 0.0);
                        b.face(vec![rings[k][j], rings[k][j2], rings[k + 1][j2], rings[k + 1][j]], out, smooth as u32);
                    }
                }
                b.face(rings[0].clone(), Vec3::NEG_Y, 0);
                b.face(rings[rows as usize].clone(), Vec3::Y, 0);
            }
            ProShape::Cone { radius, height, sides, smooth } => {
                let (r, h) = (radius.abs().max(tiny), height.abs().max(tiny));
                let n = sides.clamp(3, 256);
                let base: Vec<u32> = (0..n).map(|j| b.v(ring_point(r, angle(j, n), -h * 0.5))).collect();
                let apex = b.v(Vec3::new(0.0, h * 0.5, 0.0));
                for j in 0..n as usize {
                    let j2 = (j + 1) % n as usize;
                    let out = ring_point(1.0, angle(j as u32, n) + PI / n as f32, 0.0) + Vec3::Y * (r / h);
                    b.face(vec![base[j], base[j2], apex], out, smooth as u32);
                }
                b.face(base, Vec3::NEG_Y, 0);
            }
            ProShape::Sphere { radius, subdivisions, smooth } => {
                b.icosphere(radius.abs().max(tiny), subdivisions.min(5), smooth as u32);
            }
            ProShape::Torus { major_radius, minor_radius, rows, columns, smooth } => {
                let big = major_radius.abs().max(tiny * 2.0);
                let small = minor_radius.abs().clamp(tiny, big * 0.999);
                let (rows, cols) = (rows.clamp(3, 256), columns.clamp(3, 256));
                let mut ids = vec![0u32; (rows * cols) as usize];
                for i in 0..cols {
                    let phi = angle(i, cols);
                    let d = ring_point(1.0, phi, 0.0);
                    for j in 0..rows {
                        let psi = angle(j, rows);
                        ids[(i * rows + j) as usize] = b.v(d * (big + small * psi.cos()) + Vec3::Y * small * psi.sin());
                    }
                }
                let at = |i: u32, j: u32| ids[((i % cols) * rows + (j % rows)) as usize];
                for i in 0..cols {
                    for j in 0..rows {
                        let quad = vec![at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                        let c: Vec3 = quad.iter().map(|&v| b.m.positions[v as usize]).sum::<Vec3>() / 4.0;
                        let ring = Vec3::new(c.x, 0.0, c.z).normalize_or_zero() * big;
                        b.face(quad, c - ring, smooth as u32);
                    }
                }
            }
            ProShape::Stairs { size, steps } => {
                let s = size.abs().max(Vec3::splat(tiny));
                let n = steps.clamp(1, 256);
                let (h, d) = (s.y / n as f32, s.z / n as f32);
                let z0 = -s.z * 0.5;
                // The side profile in (z, y): up the risers and along the treads, then down the back.
                let mut profile = vec![Vec2::new(z0, 0.0)];
                for k in 0..n {
                    profile.push(Vec2::new(z0 + k as f32 * d, (k + 1) as f32 * h));
                    profile.push(Vec2::new(z0 + (k + 1) as f32 * d, (k + 1) as f32 * h));
                }
                profile.push(Vec2::new(s.z * 0.5, 0.0));
                b.extrude_profile(&profile, -s.x * 0.5, s.x * 0.5, |p, t| Vec3::new(t, p.y, p.x), |_| 0);
            }
            ProShape::CurvedStairs { inner_radius, width, height, angle_degrees, steps } => {
                b.curved_stairs(
                    inner_radius.abs(),
                    width.abs().max(tiny),
                    height.abs().max(tiny),
                    angle_degrees.clamp(-360.0, 360.0),
                    steps.clamp(1, 256),
                );
            }
            ProShape::Arch { radius, thickness, depth, angle_degrees, segments } => {
                let outer = radius.abs().max(tiny * 2.0);
                let inner = (outer - thickness.abs()).clamp(tiny, outer - tiny);
                let sweep = angle_degrees.abs().clamp(1.0, 359.0).to_radians();
                let n = segments.clamp(1, 256);
                let a0 = PI * 0.5 - sweep * 0.5;
                let at = |r: f32, i: u32| {
                    let a = a0 + sweep * i as f32 / n as f32;
                    Vec2::new(r * a.cos(), r * a.sin())
                };
                let mut profile: Vec<Vec2> = (0..=n).map(|i| at(outer, i)).collect();
                profile.extend((0..=n).rev().map(|i| at(inner, i)));
                let n = n as usize;
                let dz = depth.abs().max(tiny) * 0.5;
                b.extrude_profile(&profile, -dz, dz, |p, t| Vec3::new(p.x, p.y, t), |e| {
                    if e < n {
                        1
                    } else if e > n && e < 2 * n + 1 {
                        2
                    } else {
                        0
                    }
                });
            }
            ProShape::Pipe { radius, thickness, height, sides, smooth } => {
                let outer = radius.abs().max(tiny * 2.0);
                let inner = (outer - thickness.abs()).clamp(tiny, outer - tiny);
                let h = height.abs().max(tiny) * 0.5;
                let n = sides.clamp(3, 256);
                let ring = |b: &mut Builder, r: f32, y: f32| -> Vec<u32> { (0..n).map(|j| b.v(ring_point(r, angle(j, n), y))).collect() };
                let (ob, ot, ib, it) = (ring(&mut b, outer, -h), ring(&mut b, outer, h), ring(&mut b, inner, -h), ring(&mut b, inner, h));
                for j in 0..n as usize {
                    let j2 = (j + 1) % n as usize;
                    let out = ring_point(1.0, angle(j as u32, n) + PI / n as f32, 0.0);
                    b.face(vec![ob[j], ob[j2], ot[j2], ot[j]], out, smooth as u32);
                    b.face(vec![ib[j], ib[j2], it[j2], it[j]], -out, 2 * smooth as u32);
                    b.face(vec![ot[j], ot[j2], it[j2], it[j]], Vec3::Y, 0);
                    b.face(vec![ob[j], ob[j2], ib[j2], ib[j]], Vec3::NEG_Y, 0);
                }
            }
            ProShape::Prism { size } => {
                let s = size.abs().max(Vec3::splat(tiny)) * 0.5;
                let profile = [Vec2::new(-s.x, -s.y), Vec2::new(s.x, -s.y), Vec2::new(0.0, s.y)];
                b.extrude_profile(&profile, -s.z, s.z, |p, t| Vec3::new(p.x, p.y, t), |_| 0);
            }
            ProShape::Door { size, opening } => {
                let s = size.abs().max(Vec3::splat(tiny));
                let ow = opening.x.abs().clamp(tiny, (s.x - 2.0 * tiny).max(tiny)) * 0.5;
                let oh = opening.y.abs().clamp(tiny, (s.y - tiny).max(tiny));
                let w = s.x * 0.5;
                let profile = [
                    Vec2::new(-w, 0.0),
                    Vec2::new(-ow, 0.0),
                    Vec2::new(-ow, oh),
                    Vec2::new(ow, oh),
                    Vec2::new(ow, 0.0),
                    Vec2::new(w, 0.0),
                    Vec2::new(w, s.y),
                    Vec2::new(-w, s.y),
                ];
                b.extrude_profile(&profile, -s.z * 0.5, s.z * 0.5, |p, t| Vec3::new(p.x, p.y, t), |_| 0);
            }
            // Drawn where it stands: not centered.
            ProShape::PolyShape { ref points, height } => return poly_shape_mesh(points, height),
        }
        let mut m = b.m;
        // Centered on the bounds, like the primitives (the plane stays at y = 0).
        if let Some((lo, hi)) = m.bounds() {
            let c = (lo + hi) * 0.5;
            for p in &mut m.positions {
                *p -= c;
            }
        }
        m
    }
}

/// The angle of corner `j` of `n` around a circle.
fn angle(j: u32, n: u32) -> f32 {
    TAU * j as f32 / n as f32
}

/// A point on a horizontal circle (angle from +X towards +Z).
fn ring_point(r: f32, a: f32, y: f32) -> Vec3 {
    Vec3::new(r * a.cos(), y, r * a.sin())
}

/// A Poly Shape's outline without repeated points (also the last one
/// repeating the first).
pub fn poly_outline(points: &[Vec2]) -> Vec<Vec2> {
    let mut out: Vec<Vec2> = Vec::with_capacity(points.len());
    for p in points {
        if p.is_finite() && out.last().is_none_or(|q| q.distance(*p) > 1e-5) {
            out.push(*p);
        }
    }
    while out.len() > 1 && out[0].distance(out[out.len() - 1]) <= 1e-5 {
        out.pop();
    }
    out
}

/// The signed area of an outline in the X / Z plane (positive when it runs
/// counter-clockwise seen from above, +Y).
pub fn poly_area(points: &[Vec2]) -> f32 {
    let n = points.len();
    // Seen from +Y, x to the right and z towards the viewer's bottom: the
    // usual 2D formula on (x, -z).
    -(0..n).map(|i| points[i].perp_dot(points[(i + 1) % n])).sum::<f32>() * 0.5
}

/// ProBuilder's Poly Shape mesh: the outline (X / Z, either winding,
/// concave allowed) as a bottom and a top face joined by walls, `height` up
/// (+Y; negative goes down). A height near 0 gives one face facing up. Fewer
/// than three distinct points: an empty mesh.
pub fn poly_shape_mesh(points: &[Vec2], height: f32) -> ProMesh {
    let outline = poly_outline(points);
    let mut b = Builder::default();
    if outline.len() < 3 {
        return b.m;
    }
    if height.abs() < 1e-4 {
        let idx: Vec<u32> = outline.iter().map(|p| b.v(Vec3::new(p.x, 0.0, p.y))).collect();
        b.face(idx, Vec3::Y, 0);
        return b.m;
    }
    b.extrude_profile(&outline, 0.0, height, |p, t| Vec3::new(p.x, t, p.y), |_| 0);
    b.m
}

#[derive(Default)]
struct Builder {
    m: ProMesh,
}

impl Builder {
    fn v(&mut self, p: Vec3) -> u32 {
        self.m.positions.push(p);
        self.m.positions.len() as u32 - 1
    }

    /// Add a face, reversed when its normal points away from `out`.
    fn face(&mut self, mut idx: Vec<u32>, out: Vec3, group: u32) {
        let pts: Vec<Vec3> = idx.iter().map(|&i| self.m.positions[i as usize]).collect();
        if polygon_normal(&pts).dot(out) < 0.0 {
            idx.reverse();
        }
        self.m.faces.push(ProFace { indices: idx, smoothing_group: group, ..default() });
    }

    /// A closed solid: the simple polygon `profile` (any winding) swept from
    /// `t0` to `t1` by `to3(point, t)` (affine). Side `i` (from corner i to
    /// i + 1) gets smoothing group `group(i)`.
    fn extrude_profile(&mut self, profile: &[Vec2], t0: f32, t1: f32, to3: impl Fn(Vec2, f32) -> Vec3, group: impl Fn(usize) -> u32) {
        let n = profile.len();
        let a: Vec<u32> = profile.iter().map(|&p| self.v(to3(p, t0))).collect();
        let c: Vec<u32> = profile.iter().map(|&p| self.v(to3(p, t1))).collect();
        let area2: f32 = (0..n).map(|i| profile[i].perp_dot(profile[(i + 1) % n])).sum();
        let s = area2.signum();
        let axis = to3(profile[0], t1) - to3(profile[0], t0);
        self.face(a.clone(), -axis, 0);
        self.face(c.clone(), axis, 0);
        let tm = (t0 + t1) * 0.5;
        for i in 0..n {
            let j = (i + 1) % n;
            let e = profile[j] - profile[i];
            // Outward in 2D: right of the edge for a counter-clockwise profile.
            let out2 = Vec2::new(e.y, -e.x) * s;
            let mid = (profile[i] + profile[j]) * 0.5;
            let out = to3(mid + out2, tm) - to3(mid, tm);
            self.face(vec![a[i], a[j], c[j], c[i]], out, group(i));
        }
    }

    /// An icosahedron subdivided `steps` times, on a sphere.
    fn icosphere(&mut self, radius: f32, steps: u32, group: u32) {
        let t = (1.0 + 5f32.sqrt()) * 0.5;
        let mut pts: Vec<Vec3> = [
            (-1.0, t, 0.0),
            (1.0, t, 0.0),
            (-1.0, -t, 0.0),
            (1.0, -t, 0.0),
            (0.0, -1.0, t),
            (0.0, 1.0, t),
            (0.0, -1.0, -t),
            (0.0, 1.0, -t),
            (t, 0.0, -1.0),
            (t, 0.0, 1.0),
            (-t, 0.0, -1.0),
            (-t, 0.0, 1.0),
        ]
        .iter()
        .map(|&(x, y, z)| Vec3::new(x, y, z).normalize())
        .collect();
        let mut tris: Vec<[u32; 3]> = vec![
            [0, 11, 5],
            [0, 5, 1],
            [0, 1, 7],
            [0, 7, 10],
            [0, 10, 11],
            [1, 5, 9],
            [5, 11, 4],
            [11, 10, 2],
            [10, 7, 6],
            [7, 1, 8],
            [3, 9, 4],
            [3, 4, 2],
            [3, 2, 6],
            [3, 6, 8],
            [3, 8, 9],
            [4, 9, 5],
            [2, 4, 11],
            [6, 2, 10],
            [8, 6, 7],
            [9, 8, 1],
        ];
        for _ in 0..steps {
            let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
            let mut mid = |a: u32, b: u32, pts: &mut Vec<Vec3>| -> u32 {
                *mids.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    pts.push(((pts[a as usize] + pts[b as usize]) * 0.5).normalize());
                    pts.len() as u32 - 1
                })
            };
            let mut next = Vec::with_capacity(tris.len() * 4);
            for [a, b, c] in tris {
                let (ab, bc, ca) = (mid(a, b, &mut pts), mid(b, c, &mut pts), mid(c, a, &mut pts));
                next.extend([[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]);
            }
            tris = next;
        }
        let base = self.m.positions.len() as u32;
        self.m.positions.extend(pts.iter().map(|p| *p * radius));
        for [a, b, c] in tris {
            let center = (pts[a as usize] + pts[b as usize] + pts[c as usize]) / 3.0;
            self.face(vec![base + a, base + b, base + c], center, group);
        }
    }

    /// Stairs around the Y axis: each step is a wedge of `m` arc segments;
    /// the walls between two angles are planar strips, so every face is flat.
    fn curved_stairs(&mut self, inner: f32, width: f32, height: f32, degrees: f32, steps: u32) {
        let outer = inner + width;
        let sweep = if degrees.abs() < 1.0 { 1f32.copysign(degrees) } else { degrees }.to_radians();
        let per_step = (degrees.abs() / steps as f32 / 10.0).ceil().clamp(1.0, 8.0) as u32;
        let lines = steps * per_step + 1;
        let top = |k: u32| height * (k + 1) as f32 / steps as f32;
        let theta = |l: u32| sweep * l as f32 / (lines - 1) as f32;
        // Corner at (angle line, height level, inner / outer). Level 0 = floor, k + 1 = top of step k.
        let mut ids: HashMap<(u32, u32, bool), u32> = HashMap::new();
        let mut v = |b: &mut Builder, l: u32, level: u32, out: bool| -> u32 {
            *ids.entry((l, level, out)).or_insert_with(|| {
                let y = if level == 0 { 0.0 } else { top(level - 1) };
                b.v(ring_point(if out { outer } else { inner.max(1e-4) }, theta(l), y))
            })
        };
        let tangent = |l: u32| Vec3::new(-theta(l).sin(), 0.0, theta(l).cos()) * sweep.signum();
        let wall_group = |g: u32| if per_step > 1 { g } else { 0 };
        for k in 0..steps {
            let (l0, l1) = (k * per_step, (k + 1) * per_step);
            // Tread and floor.
            for (level, up) in [(k + 1, Vec3::Y), (0, Vec3::NEG_Y)] {
                let mut poly: Vec<u32> = (l0..=l1).map(|l| v(self, l, level, true)).collect();
                poly.extend((l0..=l1).rev().map(|l| v(self, l, level, false)));
                self.face(poly, up, 0);
            }
            // Riser (the front face for the first step).
            let below = k;
            let riser = vec![v(self, l0, below, false), v(self, l0, below, true), v(self, l0, k + 1, true), v(self, l0, k + 1, false)];
            self.face(riser, -tangent(l0), 0);
            // Outer and inner walls, one planar strip per arc segment.
            for l in l0..l1 {
                for (out, g) in [(true, 1), (false, 2)] {
                    let mut poly = vec![v(self, l, 0, out), v(self, l + 1, 0, out), v(self, l + 1, k + 1, out), v(self, l, k + 1, out)];
                    if l == l0 && k > 0 {
                        poly.push(v(self, l, k, out));
                    }
                    let mid = (theta(l) + theta(l + 1)) * 0.5;
                    let radial = ring_point(1.0, mid, 0.0);
                    self.face(poly, if out { radial } else { -radial }, wall_group(g));
                }
            }
        }
        // The back.
        let last = lines - 1;
        let back = vec![v(self, last, 0, false), v(self, last, 0, true), v(self, last, steps, true), v(self, last, steps, false)];
        self.face(back, tangent(last), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_shapes() -> Vec<ProShape> {
        ProShape::NAMES.iter().map(|n| ProShape::from_name(n).unwrap()).collect()
    }

    fn max_plane_error(m: &ProMesh, f: usize) -> f32 {
        let n = m.face_normal(f);
        let c = m.face_center(f);
        m.face_points(f).iter().map(|p| n.dot(*p - c).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn every_shape_is_valid_planar_and_closed_with_outward_faces() {
        for shape in all_shapes() {
            let m = shape.to_pro_mesh();
            let name = shape.kind_name();
            m.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!m.faces.is_empty(), "{name}");
            for f in 0..m.faces.len() {
                assert!(m.face_area(f) > 1e-6, "{name}: face {f} has no area");
                assert!(max_plane_error(&m, f) < 1e-4, "{name}: face {f} is not planar ({})", max_plane_error(&m, f));
            }
            let (lo, hi) = m.bounds().unwrap();
            assert!(((lo + hi) * 0.5).length() < 1e-4, "{name}: centered on its bounds");
            if matches!(shape, ProShape::Plane { .. }) {
                assert!(!m.is_closed());
                assert!(m.faces.iter().enumerate().all(|(f, _)| m.face_normal(f).y > 0.99), "the plane faces up");
                continue;
            }
            assert!(m.is_closed(), "{name}: not closed");
            assert!(m.signed_volume() > 1e-4, "{name}: faces point inwards (volume {})", m.signed_volume());
            // Every triangle of the render mesh keeps the face's winding.
            for f in 0..m.faces.len() {
                let n = m.face_normal(f);
                for [a, b, c] in m.face_triangles(f) {
                    let (pa, pb, pc) = (m.positions[a as usize], m.positions[b as usize], m.positions[c as usize]);
                    assert!((pb - pa).cross(pc - pa).dot(n) > 0.0, "{name}: face {f} triangle flipped");
                }
            }
        }
    }

    #[test]
    fn shape_counts_and_sizes() {
        let cube = ProShape::Cube { size: Vec3::new(2.0, 1.0, 1.0) }.to_pro_mesh();
        assert_eq!((cube.positions.len(), cube.faces.len()), (8, 6));
        assert!((cube.signed_volume() - 2.0).abs() < 1e-4);
        let ico = ProShape::Sphere { radius: 1.0, subdivisions: 1, smooth: true }.to_pro_mesh();
        assert_eq!((ico.positions.len(), ico.faces.len()), (42, 80));
        assert!(ico.faces.iter().all(|f| f.smoothing_group == 1));
        let cyl = ProShape::Cylinder { radius: 1.0, height: 2.0, sides: 8, height_segments: 2, smooth: false }.to_pro_mesh();
        assert_eq!((cyl.positions.len(), cyl.faces.len()), (24, 18));
        let stairs = ProShape::Stairs { size: Vec3::new(1.0, 1.0, 1.0), steps: 4 }.to_pro_mesh();
        // Two side polygons, 4 risers + 4 treads, the back and the floor.
        assert_eq!(stairs.faces.len(), 2 + 8 + 2);
        // A staircase holds half its box plus half a step per step.
        assert!((stairs.signed_volume() - (0.5 + 0.5 / 4.0)).abs() < 1e-4, "{}", stairs.signed_volume());
        let door = ProShape::Door { size: Vec3::new(2.0, 2.0, 1.0), opening: Vec2::new(1.0, 1.0) }.to_pro_mesh();
        assert!((door.signed_volume() - 3.0).abs() < 1e-4);
        let plane = ProShape::Plane { size: Vec2::splat(2.0), subdivisions: UVec2::new(2, 3) }.to_pro_mesh();
        assert_eq!((plane.positions.len(), plane.faces.len()), (12, 6));
        let torus = ProShape::Torus { major_radius: 1.0, minor_radius: 0.25, rows: 8, columns: 16, smooth: true }.to_pro_mesh();
        assert_eq!((torus.positions.len(), torus.faces.len()), (128, 128));
    }

    #[test]
    fn curved_stairs_turn_both_ways() {
        for degrees in [90.0, -270.0, 360.0] {
            let m = ProShape::CurvedStairs { inner_radius: 1.0, width: 1.0, height: 2.0, angle_degrees: degrees, steps: 6 }.to_pro_mesh();
            assert!(m.is_closed(), "{degrees}");
            assert!(m.signed_volume() > 0.0, "{degrees}: {}", m.signed_volume());
        }
    }

    #[test]
    fn names_round_trip() {
        for n in ProShape::NAMES {
            assert_eq!(ProShape::from_name(n).unwrap().api_name(), *n);
        }
        assert_eq!(ProShape::from_name("Curved Stairs").unwrap().kind_name(), "Curved Stairs");
        assert!(ProShape::from_name("teapot").is_none());
    }

    #[test]
    fn poly_shapes_are_closed_prisms_either_way_round() {
        let square = vec![Vec2::new(0.0, 0.0), Vec2::new(2.0, 0.0), Vec2::new(2.0, 2.0), Vec2::new(0.0, 2.0)];
        // An L (concave), area 3.
        let l_shape = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(2.0, 0.0),
            Vec2::new(2.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 2.0),
            Vec2::new(0.0, 2.0),
        ];
        for (outline, area) in [(square, 4.0), (l_shape, 3.0)] {
            for reversed in [false, true] {
                let pts: Vec<Vec2> = if reversed { outline.iter().rev().copied().collect() } else { outline.clone() };
                assert!((poly_area(&pts).abs() - area).abs() < 1e-5);
                for height in [1.5f32, -0.5] {
                    let shape = ProShape::PolyShape { points: pts.clone(), height };
                    let m = shape.to_pro_mesh();
                    let what = format!("{} points, reversed {reversed}, height {height}", pts.len());
                    m.validate().unwrap_or_else(|e| panic!("{what}: {e}"));
                    assert_eq!(m.faces.len(), pts.len() + 2, "{what}");
                    assert!(m.is_closed(), "{what}");
                    assert!((m.signed_volume() - area * height.abs()).abs() < 1e-4, "{what}: volume {}", m.signed_volume());
                    let (lo, hi) = m.bounds().unwrap();
                    assert!((lo.y - height.min(0.0)).abs() < 1e-5 && (hi.y - height.max(0.0)).abs() < 1e-5, "{what}: stays where drawn");
                    for f in 0..m.faces.len() {
                        assert!(max_plane_error(&m, f) < 1e-4);
                    }
                }
            }
        }
        // Flat: one face up. Too few points (or repeats): nothing.
        let flat = ProShape::PolyShape { points: vec![Vec2::ZERO, Vec2::X, Vec2::ONE], height: 0.0 }.to_pro_mesh();
        assert_eq!(flat.faces.len(), 1);
        assert!(flat.face_normal(0).y > 0.99);
        let few = poly_shape_mesh(&[Vec2::ZERO, Vec2::X, Vec2::X, Vec2::ZERO], 1.0);
        assert!(few.faces.is_empty());
        assert_eq!(poly_outline(&[Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::ZERO]).len(), 3, "the closing repeat goes");
        assert!(poly_area(&[Vec2::ZERO, Vec2::new(0.0, 1.0), Vec2::ONE]) > 0.0, "counter-clockwise from above is positive");
    }

    #[test]
    fn shapes_from_names_and_params() {
        let s = ProShape::from_name_and_params("cube", Some(&serde_json::json!({ "size": 2 }))).unwrap();
        assert_eq!(s, ProShape::Cube { size: Vec3::splat(2.0) });
        assert!(ProShape::from_name_and_params("cube", Some(&serde_json::json!({ "radius": 1 }))).unwrap_err().contains("size"));
        assert!(ProShape::from_name_and_params("teapot", None).is_err());
        let v = serde_json::to_value(ProShape::PolyShape { points: vec![Vec2::ZERO], height: 1.0 }).unwrap();
        assert!(v["PolyShape"]["points"].is_array(), "{v}");
    }

    #[test]
    fn parameters_round_trip_as_json() {
        let s = ProShape::from_name("arch").unwrap();
        let v = serde_json::to_value(&s).unwrap();
        assert!(v["Arch"]["radius"].is_number(), "{v}");
        assert_eq!(serde_json::from_value::<ProShape>(v).unwrap(), s);
    }
}
