//! The ground under the feet of a `FootPlacement` (`editor_runtime::ik`):
//! the rays the IK asked for this frame, cast in `IkSystems::Probe`.
//!
//! While playing (or paused) they hit the avian colliders, the way scripts'
//! `raycast` does (`editor_scripting`'s physics functions): every collider
//! on the wanted layers but triggers, nearest first. While editing there are
//! no avian colliders (they are built when Play starts), so the rays hit the
//! meshes of the objects that have a `Collider3d`, on its layer: the feet
//! stand on what will be the ground in Play.
//!
//! The character's own colliders (the model object, the objects above it
//! such as a character controller's capsule, and the objects below it) are
//! never ground.

use avian3d::prelude::*;
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::ik::{FootPlacement, FootPlacementState, GroundHit, GroundRay, IkSystems};

use crate::Collider3d;

pub(crate) fn build(app: &mut App) {
    app.add_systems(PostUpdate, probe_feet.in_set(IkSystems::Probe));
}

/// The objects above `e` (not `e`).
fn ancestors(e: Entity, parents: &Query<&ChildOf>) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut cur = e;
    while let Ok(p) = parents.get(cur) {
        cur = p.parent();
        out.push(cur);
        if out.len() >= 256 {
            break;
        }
    }
    out
}

/// Whether `e` is part of the character: the model, above it or below it.
fn is_own(e: Entity, model: Entity, above: &[Entity], parents: &Query<&ChildOf>) -> bool {
    if e == model || above.contains(&e) {
        return true;
    }
    let mut cur = e;
    for _ in 0..256 {
        match parents.get(cur) {
            Ok(p) => cur = p.parent(),
            Err(_) => return false,
        }
        if cur == model {
            return true;
        }
    }
    false
}

/// Whether a ray (unit direction) passes through a box within `max` (slab test).
pub(crate) fn ray_meets_box(origin: Vec3, dir: Vec3, max: f32, lo: Vec3, hi: Vec3) -> bool {
    let (mut t0, mut t1) = (0.0f32, max);
    for axis in 0..3 {
        let (o, d, a, b) = (origin[axis], dir[axis], lo[axis], hi[axis]);
        if d.abs() < 1e-12 {
            if o < a || o > b {
                return false;
            }
            continue;
        }
        let (mut near, mut far) = ((a - o) / d, (b - o) / d);
        if near > far {
            std::mem::swap(&mut near, &mut far);
        }
        t0 = t0.max(near);
        t1 = t1.min(far);
        if t0 > t1 {
            return false;
        }
    }
    true
}

/// The layers a foot placement stands on, as bits.
fn layer_mask(fp: &FootPlacement, settings: Option<&editor_runtime::project::GameSettings>) -> u32 {
    let Some(s) = settings else { return u32::MAX };
    let names: Vec<&str> = fp.layers.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if names.is_empty() { s.physics.raycast_mask() } else { s.physics.mask_of(names) }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn probe_feet(
    sim: Option<Res<State<SimulationState>>>,
    settings: Option<Res<editor_runtime::project::GameSettings>>,
    mut feet: Query<(&FootPlacement, &mut FootPlacementState)>,
    colliders: Query<(Entity, &Collider, &Position, &Rotation, Option<&CollisionLayers>, &ColliderAabb), Without<Sensor>>,
    authored: Query<&Collider3d>,
    parents: Query<&ChildOf>,
    mut meshes: MeshRayCast,
) {
    let playing = sim.is_some_and(|s| *s.get() != SimulationState::Editing);
    for (fp, mut state) in &mut feet {
        let Some(model) = state.model else { continue };
        if state.legs.iter().all(|l| l.ray.is_none()) {
            continue;
        }
        let mask = layer_mask(fp, settings.as_deref());
        let above = ancestors(model, &parents);
        for leg in &mut state.legs {
            let Some(GroundRay { origin, direction, max_distance }) = leg.ray else { continue };
            let Some(dir) = direction.try_normalize() else { continue };
            leg.hit = if playing {
                cast_colliders(&colliders, origin, dir, max_distance, mask, |e| is_own(e, model, &above, &parents))
            } else {
                // A mesh counts when it or an object above it has a solid Collider3d on a wanted layer.
                let ground = |e: Entity| {
                    let mut cur = e;
                    for _ in 0..32 {
                        if let Ok(c) = authored.get(cur) {
                            let bits = settings.as_deref().map_or(1, |s| s.physics.layer_masks(&c.layer).0);
                            return !c.sensor && bits & mask != 0 && !is_own(cur, model, &above, &parents);
                        }
                        match parents.get(cur) {
                            Ok(p) => cur = p.parent(),
                            Err(_) => return false,
                        }
                    }
                    false
                };
                let cast = MeshRayCastSettings::default().with_visibility(RayCastVisibility::Any).with_filter(&ground);
                let ray = Ray3d::new(origin, Dir3::new_unchecked(dir));
                meshes
                    .cast_ray(ray, &cast)
                    .iter()
                    .find(|(_, h)| h.distance <= max_distance)
                    .map(|(e, h)| GroundHit { point: h.point, normal: h.normal.normalize_or_zero(), entity: *e })
            };
        }
    }
}

/// The nearest solid collider a ray meets (scripts' `raycast`, minus the
/// character's own colliders).
#[allow(clippy::type_complexity)]
fn cast_colliders(
    colliders: &Query<(Entity, &Collider, &Position, &Rotation, Option<&CollisionLayers>, &ColliderAabb), Without<Sensor>>,
    origin: Vec3,
    dir: Vec3,
    max: f32,
    mask: u32,
    own: impl Fn(Entity) -> bool,
) -> Option<GroundHit> {
    let mut best: Option<(f32, Vec3, Entity)> = None;
    for (e, col, pos, rot, layers, aabb) in colliders {
        // A collider without CollisionLayers is on the first layer (avian's default too).
        let bits = layers.map_or(1, |l| l.memberships.0);
        if bits & mask == 0 || !ray_meets_box(origin, dir, max, aabb.min, aabb.max) || own(e) {
            continue;
        }
        if let Some((distance, normal)) = col.cast_ray(*pos, *rot, origin, dir, max, true)
            && best.is_none_or(|b| distance < b.0)
        {
            best = Some((distance, normal, e));
        }
    }
    best.map(|(distance, normal, entity)| GroundHit { point: origin + dir * distance, normal: normal.normalize_or_zero(), entity })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_meet_boxes_only_within_reach() {
        let (lo, hi) = (Vec3::new(-1.0, -0.5, -1.0), Vec3::new(1.0, 0.0, 1.0));
        let down = Vec3::NEG_Y;
        assert!(ray_meets_box(Vec3::new(0.0, 1.0, 0.0), down, 2.0, lo, hi));
        assert!(!ray_meets_box(Vec3::new(0.0, 1.0, 0.0), down, 0.5, lo, hi), "too short");
        assert!(!ray_meets_box(Vec3::new(3.0, 1.0, 0.0), down, 5.0, lo, hi), "beside it");
        assert!(ray_meets_box(Vec3::new(0.5, -0.2, 0.5), down, 0.1, lo, hi), "starting inside");
    }

    #[test]
    fn a_floor_collider_is_ground_and_the_character_is_not() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let floor = world.spawn_empty().id();
        let character = world.spawn_empty().id();
        let model = world.spawn(ChildOf(character)).id();
        let capsule = (Collider::capsule(0.4, 1.0), Position(Vec3::new(0.0, 0.9, 0.0)), Rotation::default());
        let floor_parts = (Collider::cuboid(10.0, 1.0, 10.0), Position(Vec3::new(0.0, -0.5, 0.0)), Rotation::default());
        world.entity_mut(character).insert(capsule);
        world.entity_mut(floor).insert(floor_parts);
        for e in [character, floor] {
            let (c, p, r) = {
                let er = world.entity(e);
                (er.get::<Collider>().unwrap().clone(), *er.get::<Position>().unwrap(), *er.get::<Rotation>().unwrap())
            };
            let aabb = c.aabb(p.0, r);
            world.entity_mut(e).insert(aabb);
        }
        let hit = world
            .run_system_once(
                move |colliders: Query<(Entity, &Collider, &Position, &Rotation, Option<&CollisionLayers>, &ColliderAabb), Without<Sensor>>,
                      parents: Query<&ChildOf>| {
                    let above = ancestors(model, &parents);
                    cast_colliders(&colliders, Vec3::new(0.1, 1.0, 0.0), Vec3::NEG_Y, 2.0, u32::MAX, |e| is_own(e, model, &above, &parents))
                },
            )
            .unwrap()
            .expect("the floor");
        assert_eq!(hit.entity, floor, "the capsule above the model is the character's own");
        assert!((hit.point.y - 0.0).abs() < 1e-4 && hit.normal.dot(Vec3::Y) > 0.99, "{hit:?}");
    }
}
