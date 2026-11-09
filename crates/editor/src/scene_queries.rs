//! Asking the scene questions while building a level (for an LLM through the
//! API, and the End key): `editor.raycast`, `editor.overlap`, `editor.bounds`,
//! `editor.drop_to_ground` (Move To Ground), `editor.place_between`, and
//! `editor.spawn`'s `components` / `from` + `to` options.
//!
//! Colliders are queried through `editor_runtime::physics_query`'s hooks (the
//! physics crate builds them from `Collider3d` in Edit mode, so the same
//! layer / trigger rules as games' `PhysicsQueries` apply). Objects without a
//! collider are found by their render meshes (Bevy's mesh ray cast; their
//! layer counts as Default, as for the NavMesh bake).

use bevy::camera::primitives::{Aabb, MeshAabb};
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use editor_runtime::physics_query::{PhysicsQueryFns, PhysicsQueryHooks, QueryFilter, QueryHit, QueryLayers, QueryShape, QueryTriggers};
use editor_runtime::project::{GameSettings, PhysicsSettings};
use editor_runtime::{EditorOnly, MeshPrimitive};
use serde_json::{Value, json};

use crate::ops::{compute_global_transform, entity_label};
use crate::remote::{entity_ref_json, json_vec3, p, p_bool, p_f32, p_str, resolve_entity, vec3_json};
use crate::state::Selection;

/// How far a query looks when the call names no distance (world units).
pub const DEFAULT_REACH: f32 = 1000.0;
/// Half the height of the thin box `drop_to_ground` lowers from an object's top.
const SLAB: f32 = 0.005;

pub(crate) fn hooks(world: &World) -> Option<PhysicsQueryFns> {
    world.get_resource::<PhysicsQueryHooks>().and_then(|h| h.physics)
}

fn physics_settings(world: &World) -> PhysicsSettings {
    world.get_resource::<GameSettings>().map(|s| s.physics.clone()).unwrap_or_default()
}

/// `root` and everything below it.
pub fn hierarchy(world: &World, root: Entity) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        if out.len() > 100_000 {
            break;
        }
        out.push(e);
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
    }
    out
}

fn is_generated_part(world: &World, e: Entity) -> bool {
    world.get::<editor_runtime::pro_mesh::ProMeshPart>(e).is_some() || world.get::<editor_runtime::terrain::TerrainChunk>(e).is_some()
}

/// The scene object a mesh belongs to: a ProBuilder mesh's material part or a
/// terrain chunk (editor-only, generated) is its object; other editor-only
/// meshes (gizmos, helpers) are none.
fn mesh_owner(world: &World, e: Entity) -> Option<Entity> {
    if is_generated_part(world, e) {
        return world.get::<ChildOf>(e).map(|c| c.parent());
    }
    world.get::<EditorOnly>(e).is_none().then_some(e)
}

fn ancestors_or_self(world: &World, e: Entity) -> Vec<Entity> {
    let mut out = vec![e];
    let mut cur = e;
    while let Some(parent) = world.get::<ChildOf>(cur).map(|c| c.parent()) {
        if out.contains(&parent) || out.len() > 1024 {
            break;
        }
        out.push(parent);
        cur = parent;
    }
    out
}

// ---------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------

/// `layers` (names, or "all"), `include_triggers` (default `triggers`) or
/// `triggers` (Unity's QueryTriggerInteraction: `use_global`, `ignore`,
/// `collide`), and `exclude` (objects, each with everything below it).
pub fn filter_param(world: &mut World, params: &Option<Value>, triggers: QueryTriggers) -> Result<QueryFilter, String> {
    let mut filter = QueryFilter::new();
    match p(params, "layers") {
        None => {}
        Some(Value::String(s)) if s.eq_ignore_ascii_case("all") => filter.layers = QueryLayers::All,
        Some(Value::Array(names)) => {
            let names: Vec<String> = names.iter().map(|n| n.as_str().map(String::from).ok_or("'layers' are layer names")).collect::<Result<_, _>>()?;
            filter.layers = QueryLayers::named(&physics_settings(world), &names)?;
        }
        Some(other) => return Err(format!("'layers' is a list of layer names or \"all\", not {other}")),
    }
    filter.triggers = match (p_str(params, "triggers"), p_bool(params, "include_triggers")) {
        (Some(rule), _) => QueryTriggers::parse(&rule)?,
        (None, Some(true)) => QueryTriggers::Collide,
        (None, Some(false)) => QueryTriggers::Ignore,
        (None, None) => triggers,
    };
    if let Some(list) = p(params, "exclude").cloned() {
        let list = match list {
            Value::Array(a) => a,
            one => vec![one],
        };
        for v in &list {
            let e = resolve_entity(world, v)?;
            filter.exclude.extend(hierarchy(world, e));
        }
    }
    Ok(filter)
}

/// A point: `[x, y, z]` or an object (its world position).
pub fn point_or_entity(world: &mut World, v: &Value) -> Result<Vec3, String> {
    if v.is_array() || v.is_object() {
        return json_vec3(v);
    }
    let e = resolve_entity(world, v)?;
    Ok(compute_global_transform(world, e).translation())
}

fn required_point(world: &mut World, params: &Option<Value>, key: &str) -> Result<Vec3, String> {
    let v = p(params, key).cloned().ok_or_else(|| format!("missing '{key}' ([x, y, z] or an object)"))?;
    point_or_entity(world, &v)
}

fn direction_param(params: &Option<Value>) -> Result<Vec3, String> {
    let d = match p(params, "direction") {
        Some(v) => json_vec3(v)?,
        None => Vec3::NEG_Y,
    };
    d.try_normalize().ok_or_else(|| "'direction' can't be [0, 0, 0]".to_string())
}

pub(crate) fn hit_json(world: &World, hit: &QueryHit, source: &str) -> Value {
    json!({
        "hit": true,
        "entity": entity_ref_json(world, hit.entity),
        "body": hit.body.map(|b| entity_ref_json(world, b)),
        "point": vec3_json(hit.point),
        "normal": vec3_json(hit.normal),
        "distance": (hit.distance as f64 * 10000.0).round() / 10000.0,
        "source": source,
        "hitbox": crate::hitbox_ops::hitbox_json(world, hit.entity),
    })
}

// ---------------------------------------------------------------------------
// Render meshes (objects without a collider)
// ---------------------------------------------------------------------------

/// The meshes a query sees besides colliders: of objects with no collider on
/// themselves or above them, not excluded, when the query's layers include
/// Default (a mesh-only object's layer).
fn mesh_candidates(world: &mut World, filter: &QueryFilter) -> HashSet<Entity> {
    let default_bit = 1u32;
    let mask = filter.layers.bits(physics_settings(world).raycast_mask());
    if mask & default_bit == 0 {
        return HashSet::new();
    }
    let hooks = hooks(world);
    let meshes: Vec<Entity> = world.query_filtered::<Entity, With<Mesh3d>>().iter(world).collect();
    let mut out = HashSet::new();
    for e in meshes {
        let Some(owner) = mesh_owner(world, e) else { continue };
        if filter.exclude.contains(&e) || filter.exclude.contains(&owner) {
            continue;
        }
        let chain = ancestors_or_self(world, owner);
        if chain.iter().any(|a| world.get::<EditorOnly>(*a).is_some() && !is_generated_part(world, *a)) {
            continue;
        }
        if hooks.is_some_and(|h| chain.iter().any(|a| (h.has_collider)(world, *a))) {
            continue;
        }
        out.insert(e);
    }
    out
}

/// The nearest render mesh along a ray: (its object, point, normal, distance).
fn mesh_raycast(world: &mut World, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<(Entity, Vec3, Vec3, f32)> {
    use bevy::ecs::system::RunSystemOnce;
    let dir = Dir3::new(dir).ok()?;
    let allowed = mesh_candidates(world, filter);
    if allowed.is_empty() {
        return None;
    }
    let hit = world
        .run_system_once(move |mut ray_cast: MeshRayCast| {
            let keep = |e: Entity| allowed.contains(&e);
            let settings = MeshRayCastSettings::default().with_visibility(RayCastVisibility::Visible).with_filter(&keep);
            ray_cast.cast_ray(Ray3d::new(origin, dir), &settings).first().map(|(e, h)| (*e, h.point, h.normal, h.distance))
        })
        .ok()
        .flatten()?;
    let (e, point, normal, distance) = hit;
    if distance > max_distance {
        return None;
    }
    Some((mesh_owner(world, e).unwrap_or(e), point, normal.normalize_or_zero(), distance))
}

/// The nearest thing along a ray: a collider or a render mesh.
pub(crate) fn scene_raycast(world: &mut World, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter, meshes: bool) -> Option<(QueryHit, &'static str)> {
    let collider = hooks(world).and_then(|h| (h.raycast)(world, origin, dir, max_distance, filter)).map(|h| (h, "collider"));
    let mesh = if meshes {
        mesh_raycast(world, origin, dir, max_distance, filter)
            .map(|(entity, point, normal, distance)| (QueryHit { entity, body: None, point, normal, distance }, "mesh"))
    } else {
        None
    };
    match (collider, mesh) {
        (Some(c), Some(m)) => Some(if m.0.distance < c.0.distance { m } else { c }),
        (c, m) => c.or(m),
    }
}

// ---------------------------------------------------------------------------
// Bounds
// ---------------------------------------------------------------------------

/// An object's mesh bounds in its own space: its `Aabb`, or (spawned this
/// frame, before Bevy computed one) its primitive's or mesh asset's.
fn local_mesh_box(world: &World, e: Entity) -> Option<(Vec3, Vec3)> {
    if let Some(a) = world.get::<Aabb>(e) {
        return Some((Vec3::from(a.center), Vec3::from(a.half_extents)));
    }
    let aabb = match world.get::<MeshPrimitive>(e) {
        Some(prim) => prim.to_mesh().compute_aabb(),
        None => {
            let handle = world.get::<Mesh3d>(e)?;
            world.get_resource::<Assets<Mesh>>()?.get(&handle.0)?.compute_aabb()
        }
    }?;
    Some((Vec3::from(aabb.center), Vec3::from(aabb.half_extents)))
}

const CORNERS: [Vec3; 8] = [
    Vec3::new(-1., -1., -1.),
    Vec3::new(1., -1., -1.),
    Vec3::new(-1., 1., -1.),
    Vec3::new(1., 1., -1.),
    Vec3::new(-1., -1., 1.),
    Vec3::new(1., -1., 1.),
    Vec3::new(-1., 1., 1.),
    Vec3::new(1., 1., 1.),
];

/// The world box around the render meshes of these entities (transforms
/// worked out from the hierarchy, so a move this frame counts).
fn render_bounds(world: &World, entities: &[Entity]) -> Option<(Vec3, Vec3, usize)> {
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut count = 0;
    for &e in entities {
        if world.get::<EditorOnly>(e).is_some() && !is_generated_part(world, e) {
            continue;
        }
        if world.get::<Mesh3d>(e).is_none() && world.get::<MeshPrimitive>(e).is_none() {
            continue;
        }
        let Some((center, half)) = local_mesh_box(world, e) else { continue };
        let gt = compute_global_transform(world, e);
        for c in CORNERS {
            let p = gt.transform_point(center + half * c);
            min = min.min(p);
            max = max.max(p);
        }
        count += 1;
    }
    (count > 0).then_some((min, max, count))
}

/// An object's world bounds: its render meshes and colliders and those of
/// everything below it. (min, max, renderers, colliders).
pub fn object_bounds(world: &mut World, root: Entity) -> Option<(Vec3, Vec3, Option<(Vec3, Vec3, usize)>, Option<(Vec3, Vec3, usize)>)> {
    let all = hierarchy(world, root);
    let render = render_bounds(world, &all);
    let colliders = hooks(world).and_then(|h| (h.bounds)(world, &all));
    let (min, max) = match (render, colliders) {
        (Some(r), Some(c)) => (r.0.min(c.0), r.1.max(c.1)),
        (Some(r), None) => (r.0, r.1),
        (None, Some(c)) => (c.0, c.1),
        (None, None) => return None,
    };
    Some((min, max, render, colliders))
}

fn box_json(b: Option<(Vec3, Vec3, usize)>) -> Value {
    match b {
        Some((min, max, count)) => json!({ "min": vec3_json(min), "max": vec3_json(max), "count": count }),
        None => Value::Null,
    }
}

// ---------------------------------------------------------------------------
// Move To Ground
// ---------------------------------------------------------------------------

/// What [`drop_to_ground`] did with one object.
#[derive(Clone, Debug)]
pub struct Dropped {
    pub entity: Entity,
    /// World positions before and after.
    pub from: Vec3,
    pub to: Vec3,
    /// The surface it landed on, or why it stayed.
    pub landing: Result<Landing, String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Landing {
    pub ground: Entity,
    pub point: Vec3,
    pub normal: Vec3,
}

/// The highest surface under an object's footprint (its bounding box seen
/// from above): a thin box lowered from the object's top (colliders), and
/// rays down from the footprint's middle and corners (render meshes). The
/// object itself and everything below it are passed through, and so are
/// triggers. Returns the surface height and what is there.
fn surface_below(world: &mut World, root: Entity, reach: f32) -> Result<(f32, Landing, f32), String> {
    let (min, max, ..) = object_bounds(world, root).ok_or("it has no mesh or collider to measure")?;
    let filter = QueryFilter::new().ignore_triggers().excluding(hierarchy(world, root));
    let reach = reach + (max.y - min.y);
    let mut best: Option<(f32, Landing)> = None;
    fn consider(height: f32, landing: Landing, best: &mut Option<(f32, Landing)>) {
        if best.is_none_or(|b| height > b.0) {
            *best = Some((height, landing));
        }
    }
    if let Some(h) = hooks(world) {
        let half = Vec3::new(((max.x - min.x) * 0.49 - SLAB).max(SLAB), SLAB, ((max.z - min.z) * 0.49 - SLAB).max(SLAB));
        let center = Vec3::new((min.x + max.x) * 0.5, max.y - SLAB, (min.z + max.z) * 0.5);
        let slab = QueryShape::Box { center, half_extents: half, rotation: Quat::IDENTITY };
        if let Some(hit) = (h.shape_cast)(world, &slab, Vec3::NEG_Y, reach, &filter) {
            if hit.distance <= 1e-4 {
                return Err(format!("its top is inside {}", entity_label(world, hit.entity)));
            }
            consider(max.y - 2.0 * SLAB - hit.distance, Landing { ground: hit.entity, point: hit.point, normal: hit.normal }, &mut best);
        }
    }
    let mid = Vec3::new((min.x + max.x) * 0.5, max.y, (min.z + max.z) * 0.5);
    let dx = (max.x - min.x) * 0.45;
    let dz = (max.z - min.z) * 0.45;
    for offset in [Vec3::ZERO, Vec3::new(dx, 0.0, dz), Vec3::new(-dx, 0.0, dz), Vec3::new(dx, 0.0, -dz), Vec3::new(-dx, 0.0, -dz)] {
        if let Some((e, point, normal, distance)) = mesh_raycast(world, mid + offset, Vec3::NEG_Y, reach, &filter) {
            consider(max.y - distance, Landing { ground: e, point, normal }, &mut best);
        }
    }
    let (height, landing) = best.ok_or_else(|| format!("nothing below it within {reach} units"))?;
    Ok((height, landing, min.y))
}

/// Move a world-space offset / rotation onto an object's local transform.
fn move_in_world(world: &mut World, e: Entity, offset: Vec3, turn: Quat) {
    let parent = world.get::<ChildOf>(e).map(|c| c.parent()).map(|p| compute_global_transform(world, p));
    let Some(mut t) = world.get_mut::<Transform>(e) else { return };
    match parent {
        Some(pg) => {
            let (_, parent_rot, _) = pg.to_scale_rotation_translation();
            t.translation += pg.affine().inverse().transform_vector3(offset);
            t.rotation = (parent_rot.inverse() * turn * parent_rot * t.rotation).normalize();
        }
        None => {
            t.translation += offset;
            t.rotation = (turn * t.rotation).normalize();
        }
    }
}

/// Unity's / Unreal's End key: put each object on the surface below it (its
/// bounds' bottom on the highest surface under its footprint). With
/// `align_to_normal` it also tilts to the surface (its up along the normal)
/// and lands again. An object below another listed one moves with it. The
/// caller commits history.
pub fn drop_to_ground(world: &mut World, entities: &[Entity], align_to_normal: bool, reach: f32) -> Vec<Dropped> {
    let mut out = Vec::new();
    for &e in entities {
        if world.get_entity(e).is_err() || world.get::<Transform>(e).is_none() {
            continue;
        }
        if entities.iter().any(|&o| o != e && ancestors_or_self(world, e).contains(&o)) {
            continue;
        }
        let from = compute_global_transform(world, e).translation();
        let landing = match surface_below(world, e, reach) {
            Ok((height, landing, bottom)) if align_to_normal => {
                let up = compute_global_transform(world, e).rotation() * Vec3::Y;
                let normal = landing.normal.try_normalize().unwrap_or(Vec3::Y);
                move_in_world(world, e, Vec3::Y * (height - bottom), Quat::from_rotation_arc(up, normal));
                // Tilted, its bounds changed: land once more.
                match surface_below(world, e, reach) {
                    Ok((height, again, bottom)) => {
                        move_in_world(world, e, Vec3::Y * (height - bottom), Quat::IDENTITY);
                        Ok(again)
                    }
                    Err(_) => Ok(landing),
                }
            }
            Ok((height, landing, bottom)) => {
                move_in_world(world, e, Vec3::Y * (height - bottom), Quat::IDENTITY);
                Ok(landing)
            }
            Err(why) => Err(why),
        };
        let to = compute_global_transform(world, e).translation();
        out.push(Dropped { entity: e, from, to, landing });
    }
    out
}

/// The End key / Ctrl+K "Move To Ground" on the selection (one undo step).
pub fn move_selection_to_ground(world: &mut World) {
    let sel = world.resource::<Selection>().entities.clone();
    if sel.is_empty() {
        crate::state::set_status(world, "Select objects to move to the ground first");
        return;
    }
    let done = drop_to_ground(world, &sel, false, DEFAULT_REACH);
    let moved = done.iter().filter(|d| d.landing.is_ok()).count();
    if moved > 0 {
        crate::history::commit(world, "Move To Ground");
    }
    let status = match done.iter().find_map(|d| d.landing.as_ref().err().map(|why| (d.entity, why.clone()))) {
        Some((e, why)) => format!("Move To Ground: {moved} object(s) moved; {} stayed: {why}", entity_label(world, e)),
        None => format!("Move To Ground: {moved} object(s)"),
    };
    crate::state::set_status(world, status);
}

// ---------------------------------------------------------------------------
// Place between two points
// ---------------------------------------------------------------------------

/// Which part of an object `place_between` puts on the line between the points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceAnchor {
    /// Its middle (a beam, a rope, a pipe).
    Center,
    /// Its top face (a ramp or a bridge you walk on from `from` to `to`).
    Top,
}

/// The object's mesh size in its own units (its primitive's or mesh's
/// bounds; 1 along an axis where it has none).
fn local_size(world: &World, e: Entity) -> Vec3 {
    let size = local_mesh_box(world, e).map_or(Vec3::ONE, |(_, half)| half * 2.0);
    Vec3::new(
        if size.x > 1e-4 { size.x } else { 1.0 },
        if size.y > 1e-4 { size.y } else { 1.0 },
        if size.z > 1e-4 { size.z } else { 1.0 },
    )
}

/// The world pose that stretches an object of `size` (its own units) from
/// `from` to `to`: its local -Z (forward) along the line, its up as close to
/// world up as the line allows, its Z scale making it exactly as long. `thickness`
/// / `width` (world units) set its Y / X size, else `scale` keeps them.
pub fn pose_between(from: Vec3, to: Vec3, size: Vec3, scale: Vec3, thickness: Option<f32>, width: Option<f32>, anchor: PlaceAnchor) -> Result<Transform, String> {
    let line = to - from;
    let length = line.length();
    if length < 1e-4 {
        return Err("'from' and 'to' are the same point".into());
    }
    let dir = line / length;
    let up = if dir.y.abs() > 0.999 { Vec3::Z } else { Vec3::Y };
    let rotation = Transform::default().looking_to(dir, up).rotation;
    let scale = Vec3::new(width.map_or(scale.x, |w| w / size.x), thickness.map_or(scale.y, |t| t / size.y), length / size.z);
    let mut center = (from + to) * 0.5;
    if anchor == PlaceAnchor::Top {
        center -= rotation * Vec3::Y * (scale.y * size.y * 0.5);
    }
    Ok(Transform { translation: center, rotation, scale })
}

/// Stretch `e` between two world points (see [`pose_between`]).
pub fn place_between(world: &mut World, e: Entity, from: Vec3, to: Vec3, thickness: Option<f32>, width: Option<f32>, anchor: PlaceAnchor) -> Result<Transform, String> {
    let current = compute_global_transform(world, e).compute_transform();
    let target = pose_between(from, to, local_size(world, e), current.scale, thickness, width, anchor)?;
    let local = match world.get::<ChildOf>(e).map(|c| c.parent()) {
        Some(p) => GlobalTransform::from(target).reparented_to(&compute_global_transform(world, p)),
        None => target,
    };
    let mut t = world.get_mut::<Transform>(e).ok_or("the object has no Transform")?;
    *t = local;
    Ok(target)
}

fn place_params(world: &mut World, params: &Option<Value>) -> Result<(Vec3, Vec3, Option<f32>, Option<f32>, PlaceAnchor), String> {
    let from = required_point(world, params, "from")?;
    let to = required_point(world, params, "to")?;
    let anchor = match p_str(params, "anchor").as_deref() {
        None | Some("center") => PlaceAnchor::Center,
        Some("top") => PlaceAnchor::Top,
        Some(other) => return Err(format!("unknown anchor '{other}' (center or top)")),
    };
    Ok((from, to, p_f32(params, "thickness"), p_f32(params, "width"), anchor))
}

fn pose_json(t: &Transform) -> Value {
    let (y, x, z) = t.rotation.to_euler(EulerRot::YXZ);
    json!({
        "position": vec3_json(t.translation),
        "rotation": vec3_json(Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())),
        "scale": vec3_json(t.scale),
    })
}

// ---------------------------------------------------------------------------
// editor.spawn's extras
// ---------------------------------------------------------------------------

/// After `editor.spawn` made an object: its `components` (type path or short
/// name -> value, as editor.set_component takes it) and its `from` / `to`
/// placement, in the same undo step. When one fails, the new object is
/// removed again and the call fails.
pub fn spawn_extras(world: &mut World, spawned: Value, params: &Option<Value>) -> Result<Value, String> {
    let components = p(params, "components").cloned();
    let between = p(params, "from").is_some() || p(params, "to").is_some();
    if components.is_none() && !between {
        return Ok(spawned);
    }
    let id = spawned.get("id").and_then(|v| v.as_u64()).ok_or("spawn returned no id")?;
    let e = Entity::try_from_bits(id).ok_or("spawn returned a bad id")?;
    match apply_extras(world, e, components, between, params) {
        Ok(extra) => {
            let mut out = entity_ref_json(world, e);
            if let (Some(o), Value::Object(x)) = (out.as_object_mut(), extra) {
                o.extend(x);
            }
            Ok(out)
        }
        Err(err) => {
            if world.get_entity(e).is_ok() {
                world.despawn(e);
            }
            world.resource_mut::<Selection>().entities.retain(|x| *x != e);
            Err(format!("{err} (the new object was removed again)"))
        }
    }
}

fn apply_extras(world: &mut World, e: Entity, components: Option<Value>, between: bool, params: &Option<Value>) -> Result<Value, String> {
    let mut extra = serde_json::Map::new();
    if let Some(c) = components {
        let map = c.as_object().ok_or("'components' is an object: {\"ComponentName\": value, ...}")?.clone();
        let mut applied = Vec::new();
        for (name, value) in map {
            let r = crate::remote_world::m_set_component(world, Some(json!({ "entity": e.to_bits(), "component": name, "value": value })))
                .map_err(|err| format!("components.{name}: {err}"))?;
            applied.push(r.get("component").cloned().unwrap_or(Value::String(name)));
        }
        extra.insert("components".into(), Value::Array(applied));
    }
    if between {
        let (from, to, thickness, width, anchor) = place_params(world, params)?;
        let pose = place_between(world, e, from, to, thickness, width, anchor)?;
        extra.insert("placed".into(), pose_json(&pose));
    }
    Ok(Value::Object(extra))
}

// ---------------------------------------------------------------------------
// The API
// ---------------------------------------------------------------------------

/// `editor.raycast`.
pub fn m_raycast(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let origin = required_point(world, &params, "origin")?;
    let dir = direction_param(&params)?;
    let reach = p_f32(&params, "max_distance").unwrap_or(DEFAULT_REACH).max(0.0);
    let filter = filter_param(world, &params, QueryTriggers::Ignore)?;
    let meshes = p_bool(&params, "meshes").unwrap_or(true);
    Ok(match scene_raycast(world, origin, dir, reach, &filter, meshes) {
        Some((hit, source)) => hit_json(world, &hit, source),
        None => json!({ "hit": false, "colliders_checked": hooks(world).is_some() }),
    })
}

fn shape_param(params: &Option<Value>) -> Result<QueryShape, String> {
    let center = p(params, "center").map(json_vec3).transpose()?;
    // Euler degrees [pitch, yaw, roll], applied YXZ (as editor.spawn's rotation).
    let rotation = p(params, "rotation")
        .map(json_vec3)
        .transpose()?
        .map_or(Quat::IDENTITY, |d| Quat::from_euler(EulerRot::YXZ, d.y.to_radians(), d.x.to_radians(), d.z.to_radians()));
    match p_str(params, "shape").as_deref().unwrap_or("sphere") {
        "sphere" => Ok(QueryShape::Sphere {
            center: center.ok_or("a sphere needs 'center'")?,
            radius: p_f32(params, "radius").ok_or("a sphere needs 'radius'")?,
        }),
        "box" => {
            let half = match (p(params, "half_extents"), p(params, "size")) {
                (Some(h), _) => json_vec3(h)?,
                (None, Some(s)) => json_vec3(s)? * 0.5,
                (None, None) => return Err("a box needs 'half_extents' (or 'size')".into()),
            };
            Ok(QueryShape::Box { center: center.ok_or("a box needs 'center'")?, half_extents: half, rotation })
        }
        "capsule" => Ok(QueryShape::Capsule {
            a: json_vec3(p(params, "point1").ok_or("a capsule needs 'point1' and 'point2' (its end spheres' centers)")?)?,
            b: json_vec3(p(params, "point2").ok_or("a capsule needs 'point2'")?)?,
            radius: p_f32(params, "radius").ok_or("a capsule needs 'radius'")?,
        }),
        other => Err(format!("unknown shape '{other}' (sphere, box or capsule)")),
    }
}

/// The world box around a query shape.
fn shape_box(shape: &QueryShape) -> (Vec3, Vec3) {
    match *shape {
        QueryShape::Sphere { center, radius } => (center - Vec3::splat(radius), center + Vec3::splat(radius)),
        QueryShape::Box { center, half_extents, rotation } => {
            let m = Mat3::from_quat(rotation);
            let ext = m.x_axis.abs() * half_extents.x + m.y_axis.abs() * half_extents.y + m.z_axis.abs() * half_extents.z;
            (center - ext, center + ext)
        }
        QueryShape::Capsule { a, b, radius } => (a.min(b) - Vec3::splat(radius), a.max(b) + Vec3::splat(radius)),
    }
}

/// `editor.overlap`.
pub fn m_overlap(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let shape = shape_param(&params)?;
    let filter = filter_param(world, &params, QueryTriggers::Ignore)?;
    let mut rows: Vec<Value> = Vec::new();
    let mut seen: HashSet<Entity> = HashSet::new();
    if let Some(h) = hooks(world) {
        for e in (h.overlap)(world, &shape, &filter) {
            if seen.insert(e) {
                let mut row = entity_ref_json(world, e);
                row["by"] = json!("collider");
                rows.push(row);
            }
        }
    }
    if p_bool(&params, "meshes").unwrap_or(true) {
        // Objects without a collider: their mesh bounds against the shape's.
        let (lo, hi) = shape_box(&shape);
        let mut candidates: Vec<Entity> = mesh_candidates(world, &filter).into_iter().collect();
        candidates.sort();
        for mesh in candidates {
            let Some(owner) = mesh_owner(world, mesh) else { continue };
            if seen.contains(&owner) {
                continue;
            }
            if let Some((min, max, _)) = render_bounds(world, &[mesh])
                && min.cmple(hi).all()
                && max.cmpge(lo).all()
            {
                seen.insert(owner);
                let mut row = entity_ref_json(world, owner);
                row["by"] = json!("bounds");
                rows.push(row);
            }
        }
    }
    Ok(json!({ "count": rows.len(), "entities": rows, "colliders_checked": hooks(world).is_some() }))
}

/// `editor.shape_cast`: Unity's SphereCast / CapsuleCast / BoxCast (and
/// their `*All` forms with `all`), on colliders only.
pub fn m_shape_cast(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let mut params = params;
    if p_str(&params, "shape").is_none() {
        return Err("'shape' is sphere, box or capsule".into());
    }
    // `origin` (a point or an object) is where a sphere or box starts, as `center`.
    if p(&params, "center").is_none()
        && let Some(origin) = p(&params, "origin").cloned()
    {
        let at = point_or_entity(world, &origin)?;
        if let Some(Value::Object(o)) = params.as_mut() {
            o.insert("center".into(), vec3_json(at));
        }
    }
    let shape = shape_param(&params)?;
    let dir = direction_param(&params)?;
    let reach = p_f32(&params, "max_distance").unwrap_or(DEFAULT_REACH).max(0.0);
    let filter = filter_param(world, &params, QueryTriggers::Ignore)?;
    let all = p_bool(&params, "all").unwrap_or(false);
    let h = hooks(world).ok_or("this editor runs without the physics plugin (shape casts need colliders)")?;
    let hits: Vec<QueryHit> = if all {
        (h.shape_cast_all)(world, &shape, dir, reach, &filter)
    } else {
        (h.shape_cast)(world, &shape, dir, reach, &filter).into_iter().collect()
    };
    let rows: Vec<Value> = hits.iter().map(|hit| hit_json(world, hit, "collider")).collect();
    Ok(json!({
        "hit": !rows.is_empty(),
        "count": rows.len(),
        "nearest": rows.first().cloned(),
        "hits": rows,
    }))
}

/// `editor.bounds`.
pub fn m_bounds(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = crate::remote::entity_param(world, &params)?;
    let Some((min, max, render, colliders)) = object_bounds(world, e) else {
        let at = compute_global_transform(world, e).translation();
        return Ok(json!({
            "entity": entity_ref_json(world, e),
            "empty": true,
            "position": vec3_json(at),
            "note": "no mesh or collider on it or below it",
        }));
    };
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "min": vec3_json(min),
        "max": vec3_json(max),
        "center": vec3_json((min + max) * 0.5),
        "size": vec3_json(max - min),
        "renderers": box_json(render),
        "colliders": box_json(colliders),
    }))
}

/// `editor.drop_to_ground`.
pub fn m_drop_to_ground(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let entities: Vec<Entity> = match p(&params, "entities").cloned() {
        Some(Value::Array(list)) => list.iter().map(|v| resolve_entity(world, v)).collect::<Result<_, _>>()?,
        Some(one) => vec![resolve_entity(world, &one)?],
        None => match p(&params, "entity").cloned() {
            Some(v) => vec![resolve_entity(world, &v)?],
            None => world.resource::<Selection>().entities.clone(),
        },
    };
    if entities.is_empty() {
        return Err("nothing to move (pass 'entities' or select objects)".into());
    }
    let align = p_bool(&params, "align_to_normal").unwrap_or(false);
    let reach = p_f32(&params, "max_distance").unwrap_or(DEFAULT_REACH).max(0.0);
    let done = drop_to_ground(world, &entities, align, reach);
    let rows: Vec<Value> = done
        .iter()
        .map(|d| {
            let mut row = json!({
                "entity": entity_ref_json(world, d.entity),
                "from": vec3_json(d.from),
                "to": vec3_json(d.to),
                "moved": d.landing.is_ok(),
            });
            match &d.landing {
                Ok(l) => {
                    row["ground"] = entity_ref_json(world, l.ground);
                    row["point"] = vec3_json(l.point);
                    row["normal"] = vec3_json(l.normal);
                }
                Err(why) => row["reason"] = json!(why),
            }
            row
        })
        .collect();
    let moved = done.iter().filter(|d| d.landing.is_ok()).count();
    if moved == 0 {
        let why: Vec<String> = done.iter().filter_map(|d| d.landing.as_ref().err().map(|w| format!("{}: {w}", entity_label(world, d.entity)))).collect();
        return Err(format!("nothing was moved ({})", why.join("; ")));
    }
    Ok(json!({ "moved": moved, "objects": rows }))
}

/// `editor.place_between`.
pub fn m_place_between(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = crate::remote::entity_param(world, &params)?;
    let (from, to, thickness, width, anchor) = place_params(world, &params)?;
    let pose = place_between(world, e, from, to, thickness, width, anchor)?;
    let mut out = pose_json(&pose);
    out["entity"] = entity_ref_json(world, e);
    out["length"] = json!((from.distance(to) as f64 * 10000.0).round() / 10000.0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_beam_between_two_points_spans_them() {
        let from = Vec3::new(0.0, 0.0, 0.0);
        let to = Vec3::new(0.0, 2.0, -8.0);
        // A unit cube: Z scale = the length, its forward (-Z) from `from` to `to`.
        let t = pose_between(from, to, Vec3::ONE, Vec3::ONE, Some(0.4), Some(3.0), PlaceAnchor::Center).unwrap();
        let length = from.distance(to);
        assert!((t.scale.z - length).abs() < 1e-4 && (t.scale.y - 0.4).abs() < 1e-5 && (t.scale.x - 3.0).abs() < 1e-5);
        assert!(t.translation.distance((from + to) * 0.5) < 1e-5);
        assert!((t.rotation * Vec3::NEG_Z).distance((to - from).normalize()) < 1e-5);
        // Its ends are the two points.
        assert!(t.transform_point(Vec3::new(0.0, 0.0, 0.5)).distance(from) < 1e-4);
        assert!(t.transform_point(Vec3::new(0.0, 0.0, -0.5)).distance(to) < 1e-4);
        // Up stays as close to world up as the slope allows (no roll).
        assert!((t.rotation * Vec3::X).y.abs() < 1e-5);
        assert!((t.rotation * Vec3::Y).y > 0.9);
    }

    #[test]
    fn a_ramp_puts_its_top_face_on_the_line() {
        let from = Vec3::new(0.0, 0.0, 12.0);
        let to = Vec3::new(0.0, 2.0, 4.0);
        let t = pose_between(from, to, Vec3::ONE, Vec3::ONE, Some(0.4), None, PlaceAnchor::Top).unwrap();
        // The middle of the top face is the line's middle.
        assert!(t.transform_point(Vec3::new(0.0, 0.5, 0.0)).distance((from + to) * 0.5) < 1e-4);
        assert!(t.transform_point(Vec3::new(0.0, 0.5, 0.5)).distance(from) < 1e-4);
        // An object 2 units long in its own space is scaled by half as much.
        let long = pose_between(from, to, Vec3::new(1.0, 1.0, 2.0), Vec3::ONE, None, None, PlaceAnchor::Center).unwrap();
        assert!((long.scale.z - from.distance(to) / 2.0).abs() < 1e-4);
        // A vertical line still has a well-defined pose.
        let pole = pose_between(Vec3::ZERO, Vec3::Y * 3.0, Vec3::ONE, Vec3::ONE, None, None, PlaceAnchor::Center).unwrap();
        assert!((pole.rotation * Vec3::NEG_Z).distance(Vec3::Y) < 1e-5);
        assert!(pose_between(Vec3::ONE, Vec3::ONE, Vec3::ONE, Vec3::ONE, None, None, PlaceAnchor::Center).is_err());
    }

    #[test]
    fn a_rotated_box_query_has_wider_world_bounds() {
        let shape = QueryShape::Box { center: Vec3::ZERO, half_extents: Vec3::new(1.0, 1.0, 1.0), rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_4) };
        let (lo, hi) = shape_box(&shape);
        assert!((hi.x - std::f32::consts::SQRT_2).abs() < 1e-4 && (lo.y + 1.0).abs() < 1e-5);
    }

    #[test]
    fn render_bounds_follow_a_fresh_move() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        let parent = world.spawn(Transform::from_xyz(10.0, 0.0, 0.0)).id();
        let cube = world.spawn((Transform::from_xyz(0.0, 1.0, 0.0), MeshPrimitive::Cube { size: Vec3::new(2.0, 2.0, 2.0) }, ChildOf(parent))).id();
        let (min, max, n) = render_bounds(&world, &hierarchy(&world, parent)).unwrap();
        assert_eq!(n, 1);
        assert!(min.distance(Vec3::new(9.0, 0.0, -1.0)) < 1e-4 && max.distance(Vec3::new(11.0, 2.0, 1.0)) < 1e-4, "{min} {max}");
        assert_eq!(hierarchy(&world, parent), vec![parent, cube]);
        assert!((local_size(&world, cube) - Vec3::splat(2.0)).length() < 1e-5);
    }
}
