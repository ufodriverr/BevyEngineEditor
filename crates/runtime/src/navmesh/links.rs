//! Off-mesh links: the ones the bake generates (Unity's Generate Links) and
//! putting the scene's `NavMeshLink`s onto a mesh.
//!
//! Generate Links walks every outer edge of the mesh (an edge no other
//! polygon shares) in steps and looks straight out from it:
//! - **drop**: mesh below, deeper than a step and no deeper than
//!   `drop_height`, a little beyond the edge (where an agent lands after
//!   stepping off) - a one-way link down, both ways when the drop is no
//!   higher than `jump_up_height`;
//! - **jump**: otherwise, mesh at about the same height (up to a step
//!   higher, down to the drop height) across a gap no wider than
//!   `jump_distance`, with no walkable ground in the gap - a link both ways.
//!
//! Neither goes through something solid: the heightfield is checked along
//! the way at the agent's height. Neighbouring samples of one edge that land
//! on the same polygon become one link as wide as they span.

use std::collections::HashMap;

use bevy::math::{Vec2, Vec3};

use super::bake::Heightfield;
use super::query::contains_xz;
use super::{AREA_JUMP, NavLinkMotion, NavMeshBuildSettings, NavMeshData, OffMeshLink};

/// One look out from an edge that found somewhere to go.
#[derive(Clone, Copy, Debug)]
struct Hit {
    /// Where along the edge (0..1).
    t: f32,
    start: Vec3,
    end: Vec3,
    end_poly: u32,
    bidirectional: bool,
}

/// The polygon containing (x, z) seen from above whose surface there is
/// within `lo..=hi`, the highest such: (polygon, height).
fn poly_at(data: &NavMeshData, x: f32, z: f32, lo: f32, hi: f32) -> Option<(u32, f32)> {
    let p = Vec3::new(x, 0.0, z);
    let mut best: Option<(u32, f32)> = None;
    for poly in 0..data.polygons.len() {
        let (bmin, bmax) = data.poly_bounds(poly);
        if x < bmin.x || x > bmax.x || z < bmin.z || z > bmax.z || bmax.y < lo - 0.5 || bmin.y > hi + 0.5 {
            continue;
        }
        if !contains_xz(&data.points(poly), p) {
            continue;
        }
        let y = data.poly_height(poly, x, z);
        if (lo..=hi).contains(&y) && best.is_none_or(|b| y > b.1) {
            best = Some((poly as u32, y));
        }
    }
    best
}

/// Nothing solid between `a` and `b` (seen from above, sampled every half
/// cell) from `climb` above the lower ground up to the agent's height above `top`.
fn clear_way(hf: &Heightfield, a: Vec3, b: Vec3, bottom: f32, top: f32, step: f32) -> bool {
    let len = Vec2::new(b.x - a.x, b.z - a.z).length();
    let n = ((len / step).ceil() as usize).max(1);
    (0..=n).all(|k| {
        let p = a.lerp(b, k as f32 / n as f32);
        !hf.solid_between(p.x, p.z, bottom, top)
    })
}

/// The links Generate Links makes for `data` (baked from `hf`).
pub(super) fn generate(hf: &Heightfield, data: &NavMeshData, s: &NavMeshBuildSettings) -> Vec<OffMeshLink> {
    let cs = s.cell_size;
    let r = s.agent_radius;
    let climb = s.step_height.max(s.cell_height);
    let can_drop = s.drop_height > climb;
    let can_jump = s.jump_distance > cs;
    if !can_drop && !can_jump {
        return Vec::new();
    }
    // Outer edges: shared by no other polygon.
    let mut count: HashMap<(u32, u32), u32> = HashMap::new();
    for p in &data.polygons {
        let n = p.vertices.len();
        for k in 0..n {
            let (a, b) = (p.vertices[k], p.vertices[(k + 1) % n]);
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let spacing = (r * 2.0).max(cs * 4.0).max(0.4);
    let mut links: Vec<OffMeshLink> = Vec::new();
    for (pi, p) in data.polygons.iter().enumerate() {
        let n = p.vertices.len();
        let center = data.poly_center(pi);
        for k in 0..n {
            let (ia, ib) = (p.vertices[k], p.vertices[(k + 1) % n]);
            if count.get(&(ia.min(ib), ia.max(ib))).copied().unwrap_or(0) != 1 {
                continue;
            }
            let (a, b) = (data.vertices[ia as usize], data.vertices[ib as usize]);
            let edge = Vec2::new(b.x - a.x, b.z - a.z);
            let len = edge.length();
            if len < 1e-3 {
                continue;
            }
            let mut out = Vec2::new(edge.y, -edge.x) / len;
            if out.dot(Vec2::new(center.x - a.x, center.z - a.z)) > 0.0 {
                out = -out;
            }
            let samples = ((len / spacing).floor() as usize).max(1);
            let mut hits: Vec<Hit> = Vec::new();
            for j in 0..samples {
                let t = (j as f32 + 0.5) / samples as f32;
                let at = a.lerp(b, t);
                let start = Vec3::new(at.x, data.poly_height(pi, at.x, at.z), at.z);
                let look = |d: f32| (start.x + out.x * d, start.z + out.y * d);
                let headroom = start.y + s.agent_height;
                let mut found: Option<Hit> = None;
                if can_drop {
                    // Where it lands after stepping off: just past the radius
                    // the lower mesh keeps from the ledge's wall.
                    for d in [r * 2.0 + cs, r * 2.0 + cs * 3.0, r * 2.0 + cs * 6.0] {
                        let (x, z) = look(d);
                        let Some((poly, y)) = poly_at(data, x, z, start.y - s.drop_height, start.y - climb) else { continue };
                        let end = Vec3::new(x, y, z);
                        let level = Vec3::new(x, start.y, z);
                        if clear_way(hf, start, level, start.y + climb, headroom, cs * 0.5) && !hf.solid_between(x, z, y + climb, headroom) {
                            let bidirectional = start.y - y <= s.jump_up_height;
                            found = Some(Hit { t, start, end, end_poly: poly, bidirectional });
                            break;
                        }
                    }
                }
                if found.is_none() && can_jump {
                    let mut d = r * 2.0 + cs * 2.0;
                    while d <= s.jump_distance + r * 2.0 + 1e-4 {
                        let (x, z) = look(d);
                        let lowest = start.y - s.drop_height.max(climb);
                        if let Some((poly, y)) = poly_at(data, x, z, lowest, start.y + climb) {
                            // A gap: no walkable ground at about this height half way.
                            let (mx, mz) = look(d * 0.5);
                            let gap = poly_at(data, mx, mz, start.y - climb, start.y + climb).is_none();
                            let end = Vec3::new(x, y, z);
                            if gap && clear_way(hf, start, Vec3::new(x, start.y.max(y), z), start.y.max(y) + climb, headroom.max(y + s.agent_height), cs * 0.5) {
                                found = Some(Hit { t, start, end, end_poly: poly, bidirectional: (y - start.y).abs() <= climb || start.y - y <= s.jump_up_height });
                            }
                            break;
                        }
                        d += cs * 2.0;
                    }
                }
                if let Some(h) = found {
                    hits.push(h);
                }
            }
            // Neighbouring hits landing on the same polygon: one wide link.
            let mut group: Vec<Hit> = Vec::new();
            let flush = |group: &mut Vec<Hit>, links: &mut Vec<OffMeshLink>| {
                let (Some(first), Some(last)) = (group.first().copied(), group.last().copied()) else { return };
                let start = (first.start + last.start) * 0.5;
                let end = (first.end + last.end) * 0.5;
                links.push(OffMeshLink {
                    start: Vec3::new(start.x, data.poly_height(pi, start.x, start.z), start.z),
                    end: Vec3::new(end.x, data.poly_height(first.end_poly as usize, end.x, end.z), end.z),
                    start_poly: pi as u32,
                    end_poly: first.end_poly,
                    width: Vec2::new(last.start.x - first.start.x, last.start.z - first.start.z).length(),
                    bidirectional: group.iter().all(|h| h.bidirectional),
                    area: AREA_JUMP,
                    cost: None,
                    motion: NavLinkMotion::Jump,
                    owner: None,
                });
                group.clear();
            };
            let step = 1.0 / samples as f32 + 1e-4;
            for h in hits {
                let joins = group.last().is_some_and(|g| g.end_poly == h.end_poly && h.t - g.t <= step && (h.end.y - g.end.y).abs() <= climb);
                if !joins {
                    flush(&mut group, &mut links);
                }
                group.push(h);
            }
            flush(&mut group, &mut links);
        }
    }
    // A gap jumped from both sides: keep one link (both ways).
    let mut kept: Vec<OffMeshLink> = Vec::new();
    for l in links {
        let twin = kept.iter_mut().find(|k| {
            k.bidirectional && l.bidirectional && k.start_poly == l.end_poly && k.end_poly == l.start_poly && k.start.distance(l.end) < r * 2.0 + cs * 4.0
        });
        if twin.is_none() {
            kept.push(l);
        }
    }
    kept
}

/// A scene link's ends snapped onto `data` (each within `snap` meters, on
/// different polygons), or None when either end is off the mesh.
pub(super) fn place(data: &NavMeshData, start: Vec3, end: Vec3, snap: f32, link: OffMeshLink) -> Option<OffMeshLink> {
    let extent = Vec3::new(snap, data.settings.agent_height.max(snap), snap);
    let a = data.nearest_point(start, extent)?;
    let b = data.nearest_point(end, extent)?;
    if a.poly == b.poly {
        return None;
    }
    Some(OffMeshLink { start: a.point, end: b.point, start_poly: a.poly, end_poly: b.poly, ..link })
}
