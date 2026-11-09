//! The physics side of navigation (`editor_runtime::navmesh`):
//! - what the NavMesh bake needs to know about bodies and colliders (which
//!   objects move in Play, their layer, their collider as triangles);
//! - the [`NavMeshAgent`] system: it applies the agents' requests, plans
//!   their paths and walks them. An agent moves its own transform, kept on
//!   the mesh (sliding along its edges). An agent with a
//!   [`CharacterController3d`] steers the controller instead (its
//!   `move_input`), so it collides, falls and climbs like any character;
//!   the controller's speed caps the agent's.

use bevy::math::Affine3A;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::navmesh::collect::mesh_triangles;
use editor_runtime::navmesh::{
    NavAgentCommand, NavAgentRequest, NavAgentState, NavMeshAgent, NavMeshHooks, NavMeshPhysicsHooks, NavMeshes, NavPathStatus, NavPoint,
};
use editor_runtime::{EditorOnly, GltfModel, MeshPrimitive};

use crate::character::{direction_yaw, heading_yaw, turn_toward};
use crate::shapes::{ShapeDesc, describe};
use crate::{BodyKind, CharacterController3d, CharacterState, Collider3d, RigidBody3d};

/// A corner counts as reached this close (plus the frame's step).
const CORNER_REACH: f32 = 0.1;
/// The destination counts as reached this close when the stopping distance is 0.
const ARRIVE_DISTANCE: f32 = 0.05;

pub(crate) fn build(app: &mut App) {
    app.world_mut().get_resource_or_init::<NavMeshHooks>().physics =
        Some(NavMeshPhysicsHooks { moves: body_moves, layer: collider_layer, collider_triangles });
    // After the scripts (their set_destination this frame), before the
    // controllers read their move input.
    app.add_systems(
        Update,
        run_nav_agents.in_set(crate::PhysicsSetupSystems::Characters).before(crate::character::run_character_controllers),
    );
}

// ---------------------------------------------------------------------------
// Bake hooks
// ---------------------------------------------------------------------------

/// A dynamic or kinematic body, a character or a hitbox (it rides on a
/// bone): it moves in Play, so it is not baked.
fn body_moves(world: &World, e: Entity) -> bool {
    world.get::<RigidBody3d>(e).is_some_and(|b| b.kind != BodyKind::Static)
        || world.get::<CharacterController3d>(e).is_some()
        || world.get::<editor_runtime::hitbox::Hitbox>(e).is_some()
}

fn collider_layer(world: &World, e: Entity) -> Option<String> {
    world
        .get::<Collider3d>(e)
        .map(|c| c.layer.clone())
        .or_else(|| world.get::<CharacterController3d>(e).map(|c| c.layer.clone()))
}

/// The object's `Collider3d` as world triangles (triggers: none).
fn collider_triangles(world: &World, e: Entity) -> Option<Vec<[Vec3; 3]>> {
    let col = world.get::<Collider3d>(e)?;
    if col.sensor {
        return None;
    }
    let global = world.get::<GlobalTransform>(e)?;
    let prim = world.get::<MeshPrimitive>(e);
    let is_model = world.get::<GltfModel>(e).is_some();
    // As a static collider (a mesh shape is a triangle mesh, not a hull).
    let (desc, center) = describe(col, prim, None, is_model, false);
    let to_world = global.affine() * Affine3A::from_translation(center);
    let mut out = Vec::new();
    let eps = 1e-4;
    let simple: Option<Mesh> = match desc {
        ShapeDesc::Box(s) => Some(Cuboid::new(s.x.max(eps), s.y.max(eps), s.z.max(eps)).into()),
        ShapeDesc::Sphere(r) => Some(Sphere::new(r.max(eps)).mesh().uv(16, 8)),
        ShapeDesc::Capsule(r, l) => Some(Capsule3d::new(r.max(eps), l).into()),
        ShapeDesc::Cylinder(r, h) => Some(Cylinder::new(r.max(eps), h.max(eps)).into()),
        ShapeDesc::Cone(r, h) => Some(Cone { radius: r.max(eps), height: h.max(eps) }.into()),
        ShapeDesc::Mesh { .. } => None,
    };
    match simple {
        Some(mesh) => {
            mesh_triangles(&mesh, &to_world, &mut out);
        }
        None => {
            if let Some(p) = prim {
                mesh_triangles(&p.to_mesh(), &to_world, &mut out);
            } else if is_model {
                // Every mesh below the model, where it is.
                let meshes = world.get_resource::<Assets<Mesh>>()?;
                let mut stack = vec![e];
                while let Some(cur) = stack.pop() {
                    if cur != e
                        && let (Some(m), Some(g)) = (world.get::<Mesh3d>(cur), world.get::<GlobalTransform>(cur))
                        && let Some(mesh) = meshes.get(&m.0)
                    {
                        mesh_triangles(mesh, &g.affine(), &mut out);
                    }
                    if let Some(children) = world.get::<Children>(cur) {
                        stack.extend(children.iter());
                    }
                }
            }
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Agents
// ---------------------------------------------------------------------------

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// Distance left along `path` from `pos` through corner `corner` to the end.
fn remaining(path: &[Vec3], corner: usize, pos: Vec3) -> f32 {
    let Some(next) = path.get(corner) else { return 0.0 };
    let mut d = flat(*next - pos).length();
    for w in path[corner..].windows(2) {
        d += w[0].distance(w[1]);
    }
    d
}

/// Make a path to the destination (or say why there is none).
fn plan(st: &mut NavAgentState, pos: Vec3, meshes: &NavMeshes) {
    st.corner = 0;
    st.path.clear();
    st.remaining_distance = 0.0;
    let Some(dest) = st.destination else {
        st.status = NavPathStatus::Idle;
        return;
    };
    if meshes.is_empty() {
        st.status = NavPathStatus::Pending;
        return;
    }
    match meshes.find_path(pos, dest) {
        Some(path) => {
            st.corner = 1.min(path.len() - 1);
            st.remaining_distance = remaining(&path, st.corner, pos);
            st.path = path;
            st.status = NavPathStatus::Following;
        }
        None => st.status = NavPathStatus::Unreachable,
    }
}

#[allow(clippy::type_complexity)]
pub(crate) fn run_nav_agents(
    mut commands: Commands,
    time: Res<Time>,
    navmeshes: Res<NavMeshes>,
    mut requests: MessageReader<NavAgentRequest>,
    mut agents: Query<
        (
            Entity,
            &NavMeshAgent,
            &mut Transform,
            Option<&mut NavAgentState>,
            Option<&mut CharacterState>,
            Option<&CharacterController3d>,
            Option<&ChildOf>,
        ),
        Without<EditorOnly>,
    >,
    parents: Query<&GlobalTransform>,
) {
    let dt = time.delta_secs();
    let mut asked: HashMap<Entity, Vec<NavAgentCommand>> = HashMap::new();
    for r in requests.read() {
        asked.entry(r.entity).or_default().push(r.command);
    }
    let frame = |child_of: Option<&ChildOf>| -> Transform {
        child_of.and_then(|c| parents.get(c.parent()).ok()).map(|g| g.compute_transform()).unwrap_or_default()
    };
    // Where every agent that keeps its distance is (for separation).
    let others: Vec<(Entity, Vec3, f32)> = agents
        .iter()
        .filter(|(_, a, ..)| a.avoidance)
        .map(|(e, a, t, _, _, _, child_of)| (e, frame(child_of).transform_point(t.translation), a.radius))
        .collect();
    let rebaked = navmeshes.is_changed();

    for (e, agent, mut transform, state, cstate, cc, child_of) in &mut agents {
        let parent = frame(child_of);
        let mut pos = parent.transform_point(transform.translation);
        let mut fresh: Option<NavAgentState> = None;
        let st: &mut NavAgentState = match state {
            Some(s) => s.into_inner(),
            None => fresh.insert(NavAgentState::default()),
        };
        if rebaked {
            // Polygon numbers of an old mesh mean nothing in the new one.
            st.on_mesh = None;
        }

        // What it was asked to do this frame.
        for command in asked.remove(&e).unwrap_or_default() {
            match command {
                NavAgentCommand::SetDestination(d) => {
                    st.destination = Some(d);
                    plan(st, pos, &navmeshes);
                }
                NavAgentCommand::Stop => st.stopped = true,
                NavAgentCommand::Resume => st.stopped = false,
                NavAgentCommand::ResetPath => {
                    st.destination = None;
                    plan(st, pos, &navmeshes);
                }
                NavAgentCommand::Warp(p) => {
                    let snapped = navmeshes.nearest(p, Vec3::new(5.0, 5.0, 5.0));
                    let to = snapped.map_or(p, |(_, hit)| hit.point);
                    st.on_mesh = snapped.map(|(s, hit)| (s, hit.poly));
                    pos = to;
                    transform.translation = parent.compute_affine().inverse().transform_point3(to);
                    st.velocity = Vec3::ZERO;
                    st.destination = None;
                    plan(st, pos, &navmeshes);
                }
            }
        }
        // A mesh was loaded or baked: destinations waiting for one (or not
        // reachable on the old one) get their path now.
        if rebaked && matches!(st.status, NavPathStatus::Pending | NavPathStatus::Unreachable | NavPathStatus::Following) {
            plan(st, pos, &navmeshes);
        }

        // Steering toward the next corner.
        let mut desired = Vec3::ZERO;
        if st.status == NavPathStatus::Following && !st.path.is_empty() {
            let last = st.path.len() - 1;
            let reach = CORNER_REACH + st.velocity.length() * dt;
            while st.corner < last && flat(st.path[st.corner] - pos).length() <= reach {
                st.corner += 1;
            }
            let to_corner = flat(st.path[st.corner] - pos);
            st.remaining_distance = remaining(&st.path, st.corner, pos);
            let stop_at = agent.stopping_distance.max(ARRIVE_DISTANCE);
            if st.corner == last && st.remaining_distance <= stop_at {
                st.status = NavPathStatus::Arrived;
            } else {
                let mut speed = agent.speed.max(0.0);
                if agent.auto_braking && st.corner == last {
                    // The speed it can still stop from before the destination.
                    let room = (st.remaining_distance - agent.stopping_distance).max(0.0);
                    speed = speed.min((2.0 * agent.acceleration.max(0.01) * room).sqrt());
                }
                desired = to_corner.normalize_or_zero() * speed;
            }
        } else if st.status == NavPathStatus::Arrived
            && let Some(end) = st.path.last()
        {
            st.remaining_distance = flat(*end - pos).length();
        }
        if st.stopped {
            desired = Vec3::ZERO;
        }
        let change = (desired - st.velocity).clamp_length_max(agent.acceleration.max(0.0) * dt);
        st.velocity = flat(st.velocity + change);

        // Keep apart from other agents.
        let mut push = Vec3::ZERO;
        if agent.avoidance {
            for (other, at, radius) in &others {
                if *other == e {
                    continue;
                }
                let away = flat(pos - *at);
                let gap = agent.radius + radius;
                let d = away.length();
                if d < gap {
                    let dir = if d > 1e-4 { away / d } else { Vec3::X };
                    push += dir * (gap - d) * (5.0 * dt).min(0.5);
                }
            }
        }

        let step = st.velocity * dt + push;
        if cc.is_some() {
            // Steer the character controller (it moves, collides and turns)
            // at the agent's own speed: a velocity for this frame (Unity's
            // SimpleMove), not a fraction of the controller's walking speed.
            if let Some(mut cs) = cstate
                && dt > 0.0
            {
                let wanted = step / dt;
                cs.motion = Some(cs.motion.unwrap_or(Vec3::ZERO) + wanted);
            }
        } else if step.length_squared() > 1e-12 && !navmeshes.is_empty() {
            // Move along the mesh, sliding along its edges.
            let located = st
                .on_mesh
                .and_then(|(surface, poly)| {
                    let m = navmeshes.get(surface)?;
                    ((poly as usize) < m.data.polygons.len()).then(|| {
                        (surface, NavPoint { poly, point: Vec3::new(pos.x, m.data.height_at(poly as usize, pos), pos.z) })
                    })
                })
                .or_else(|| navmeshes.nearest(pos, Vec3::new(2.0, 4.0, 2.0)));
            if let Some((surface, start)) = located
                && let Some(m) = navmeshes.get(surface)
            {
                let moved = m.data.move_along(start, start.point + step);
                st.on_mesh = Some((surface, moved.poly));
                pos = moved.point;
                transform.translation = parent.compute_affine().inverse().transform_point3(pos);
            }
            if agent.update_rotation && flat(st.velocity).length_squared() > 1e-4 {
                let world_rotation = parent.rotation * transform.rotation;
                let yaw = turn_toward(heading_yaw(world_rotation), direction_yaw(st.velocity), agent.angular_speed.max(0.0).to_radians() * dt);
                transform.rotation = (parent.rotation.inverse() * Quat::from_rotation_y(yaw)).normalize();
            }
        }
        if let Some(f) = fresh {
            commands.entity(e).insert(f);
        }
    }
}
