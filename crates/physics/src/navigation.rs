//! The physics side of navigation (`editor_runtime::navmesh`):
//! - what the NavMesh bake needs to know about bodies and colliders (which
//!   objects move in Play, their layer, their collider as triangles);
//! - the [`NavMeshAgent`] system: it applies the agents' requests, plans
//!   their paths (never through the areas they avoid) and walks them. An
//!   agent moves its own transform, kept on the mesh (sliding along its
//!   edges). An agent with a [`CharacterController3d`] steers the controller
//!   instead (its `motion`), so it collides, falls and climbs like any
//!   character; the controller's speed caps the agent's.
//! - off-mesh links on the path: reaching a link's start the agent's state
//!   becomes `OnLink` and a [`NavLinkEvent`] says so; it crosses the link
//!   (a straight move or an arc over its duration; a character jumps and
//!   steers there) and walks on, with another event.
//! - obstacles that don't carve: agents steer along their outline instead of
//!   into them.

use bevy::math::Affine3A;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::navmesh::collect::mesh_triangles;
use editor_runtime::navmesh::{
    NavAgentCommand, NavAgentRequest, NavAgentState, NavCarveState, NavLinkEvent, NavLinkMotion, NavLinkPhase, NavLinkTraversal, NavMeshAgent,
    NavMeshHooks, NavMeshObstacle, NavMeshPhysicsHooks, NavMeshes, NavObstacleOutline, NavObstacleState, NavPathLink, NavPathStatus, NavPoint,
    OffMeshLink,
};
use editor_runtime::project::GameSettings;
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

/// Make a path to the destination (or say why there is none), never
/// through the areas whose bits are in `avoid`.
fn plan(st: &mut NavAgentState, pos: Vec3, meshes: &NavMeshes, avoid: u32) {
    st.corner = 0;
    st.path.clear();
    st.path_links.clear();
    st.remaining_distance = 0.0;
    let Some(dest) = st.destination else {
        st.status = NavPathStatus::Idle;
        return;
    };
    if meshes.is_empty() {
        st.status = NavPathStatus::Pending;
        return;
    }
    match meshes.find_path_detailed(pos, dest, avoid) {
        Some(path) => {
            // A link right at the start: its start is the corner to reach first.
            let first = if path.link_at(0).is_some() { 0 } else { 1 };
            st.corner = first.min(path.points.len() - 1);
            st.remaining_distance = remaining(&path.points, st.corner, pos);
            st.path = path.points;
            st.path_links = path.links;
            st.status = NavPathStatus::Following;
        }
        None => st.status = NavPathStatus::Unreachable,
    }
}

/// How long crossing a link takes: walking speed along a straight one; a
/// jump at least as long as falling its drop takes.
fn link_duration(l: &OffMeshLink, speed: f32) -> f32 {
    let speed = speed.max(0.1);
    match l.motion {
        NavLinkMotion::Straight => (l.start.distance(l.end) / speed).max(0.1),
        NavLinkMotion::Jump => {
            let across = flat(l.end - l.start).length() / speed;
            let fall = (2.0 * (l.start.y - l.end.y).abs() / 9.81).sqrt() + 0.2;
            across.max(fall).max(0.4)
        }
    }
}

/// Start crossing the path's link at `corner`.
fn start_link(st: &mut NavAgentState, link: &NavPathLink, speed: f32) -> NavLinkTraversal {
    let l = link.link;
    let tr = NavLinkTraversal {
        start: l.start,
        end: l.end,
        elapsed: 0.0,
        duration: link_duration(&l, speed),
        motion: l.motion,
        corner: link.index,
        link: l.owner,
        replan: false,
    };
    st.status = NavPathStatus::OnLink(tr);
    tr
}

fn link_event(entity: Entity, tr: &NavLinkTraversal, phase: NavLinkPhase) -> NavLinkEvent {
    NavLinkEvent { entity, phase, start: tr.start, end: tr.end, motion: tr.motion, link: tr.link }
}

/// Steer `desired` (flat velocity) round the outlines of obstacles that
/// don't carve (or haven't cut their hole yet): the part heading into one
/// close by turns along its edge. Returns the push out of any it overlaps.
fn avoid_obstacles(outlines: &[NavObstacleOutline], pos: Vec3, radius: f32, height: f32, desired: &mut Vec3, dt: f32) -> Vec3 {
    const LOOK: f32 = 0.75;
    let mut push = Vec3::ZERO;
    let here = Vec2::new(pos.x, pos.z);
    for o in outlines {
        if o.max_y < pos.y - 0.5 || o.min_y > pos.y + height || o.points.len() < 3 {
            continue;
        }
        let (q, inside) = o.closest_edge_point(here);
        let mut normal = (here - q).normalize_or_zero();
        if inside {
            normal = -normal;
        }
        let clearance = here.distance(q) * if inside { -1.0 } else { 1.0 } - radius;
        if clearance >= LOOK || normal == Vec2::ZERO {
            continue;
        }
        let v = Vec2::new(desired.x, desired.z);
        let into = -v.dot(normal);
        if into > 0.0 {
            // Keep the speed: what went into the obstacle goes along its edge.
            let mut tangent = Vec2::new(-normal.y, normal.x);
            if tangent.dot(v) < 0.0 {
                tangent = -tangent;
            }
            let along = v + normal * into + tangent * into;
            let along = along.clamp_length_max(v.length());
            *desired = Vec3::new(along.x, desired.y, along.y);
        }
        if clearance < 0.0 {
            push += Vec3::new(normal.x, 0.0, normal.y) * (-clearance) * (5.0 * dt).min(0.5);
        }
    }
    push
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn run_nav_agents(
    mut commands: Commands,
    time: Res<Time>,
    navmeshes: Res<NavMeshes>,
    settings: Option<Res<GameSettings>>,
    mut requests: MessageReader<NavAgentRequest>,
    mut link_events: MessageWriter<NavLinkEvent>,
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
    obstacles: Query<(&NavMeshObstacle, &GlobalTransform, Option<&NavObstacleState>), Without<EditorOnly>>,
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
    // Obstacles agents steer round: the ones without a hole cut for them.
    let outlines: Vec<NavObstacleOutline> = if others.is_empty() {
        Vec::new()
    } else {
        obstacles
            .iter()
            .filter(|(_, _, s)| !s.is_some_and(|s| matches!(s.carving, NavCarveState::Carved { .. })))
            .map(|(o, g, _)| NavObstacleOutline::of(o, g))
            .collect()
    };
    let rebaked = navmeshes.is_changed();
    let nav_settings = settings.as_ref().map(|s| &s.navigation);

    for (e, agent, mut transform, state, cstate, cc, child_of) in &mut agents {
        let parent = frame(child_of);
        let mut pos = parent.transform_point(transform.translation);
        let mut fresh: Option<NavAgentState> = None;
        let st: &mut NavAgentState = match state {
            Some(s) => s.into_inner(),
            None => fresh.insert(NavAgentState::default()),
        };
        let avoid = nav_settings.map_or(0, |n| n.mask_of(&agent.avoid_areas).0);
        if rebaked {
            // Polygon numbers of an old mesh mean nothing in the new one.
            st.on_mesh = None;
        }
        // Put the agent at `p` (world).
        let place = |transform: &mut Transform, p: Vec3| {
            transform.translation = parent.compute_affine().inverse().transform_point3(p);
        };

        // What it was asked to do this frame.
        for command in asked.remove(&e).unwrap_or_default() {
            match command {
                NavAgentCommand::SetDestination(d) => {
                    st.destination = Some(d);
                    if !st.is_on_link() {
                        plan(st, pos, &navmeshes, avoid);
                    } else if let NavPathStatus::OnLink(tr) = &mut st.status {
                        // Mid-link: plan once it lands.
                        tr.replan = true;
                    }
                }
                NavAgentCommand::Stop => st.stopped = true,
                NavAgentCommand::Resume => st.stopped = false,
                NavAgentCommand::ResetPath => {
                    st.destination = None;
                    plan(st, pos, &navmeshes, avoid);
                }
                NavAgentCommand::Warp(p) => {
                    let snapped = navmeshes.nearest(p, Vec3::new(5.0, 5.0, 5.0));
                    let to = snapped.map_or(p, |(_, hit)| hit.point);
                    st.on_mesh = snapped.map(|(s, hit)| (s, hit.poly));
                    pos = to;
                    place(&mut *transform, to);
                    st.velocity = Vec3::ZERO;
                    st.destination = None;
                    plan(st, pos, &navmeshes, avoid);
                }
                NavAgentCommand::CompleteLink => {
                    if let NavPathStatus::OnLink(tr) = st.status {
                        pos = tr.end;
                        place(&mut *transform, pos);
                        st.on_mesh = None;
                        st.status = NavPathStatus::Following;
                        st.corner = (tr.corner + 1).min(st.path.len().saturating_sub(1));
                        link_events.write(link_event(e, &tr, NavLinkPhase::Finished));
                        if tr.replan {
                            plan(st, pos, &navmeshes, avoid);
                        }
                    }
                }
            }
        }
        // A mesh was loaded, baked or cut: destinations waiting for one (or not
        // reachable on the old one) get their path now; one mid-link plans when it lands.
        if rebaked {
            if matches!(st.status, NavPathStatus::Pending | NavPathStatus::Unreachable | NavPathStatus::Following) {
                plan(st, pos, &navmeshes, avoid);
            } else if let NavPathStatus::OnLink(tr) = &mut st.status {
                tr.replan = true;
            }
        }

        // Steering toward the next corner, or crossing a link.
        let mut desired = Vec3::ZERO;
        let mut jump = false;
        let mut on_link_moved = false;
        if st.status == NavPathStatus::Following && !st.path.is_empty() {
            let last = st.path.len() - 1;
            let reach = CORNER_REACH + st.velocity.length() * dt;
            let mut link_here: Option<NavPathLink> = None;
            while flat(st.path[st.corner] - pos).length() <= reach {
                if let Some(l) = st.path_links.iter().find(|l| l.index == st.corner) {
                    link_here = Some(*l);
                    break;
                }
                if st.corner >= last {
                    break;
                }
                st.corner += 1;
            }
            if let Some(l) = link_here {
                let tr = start_link(st, &l, agent.speed);
                link_events.write(link_event(e, &tr, NavLinkPhase::Started));
                // A character jumps unless it only steps off a ledge.
                jump = tr.motion == NavLinkMotion::Jump && tr.end.y > tr.start.y - 0.3;
            } else {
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
            }
        } else if st.status == NavPathStatus::Arrived
            && let Some(end) = st.path.last()
        {
            st.remaining_distance = flat(*end - pos).length();
        }
        if let NavPathStatus::OnLink(mut tr) = st.status {
            // Crossing a link: along its line or arc on its own, or steering a
            // character there (it jumps and falls itself).
            let mut done = false;
            if agent.auto_traverse_links {
                tr.elapsed += dt;
                if cc.is_some() {
                    let to_end = flat(tr.end - pos);
                    desired = to_end.normalize_or_zero() * agent.speed.max(0.0);
                    let landed = cstate.as_ref().is_some_and(|c| c.grounded) && tr.elapsed > 0.15;
                    // (A character that can't make it gives up after a while and plans again.)
                    done = (landed && to_end.length() < 0.35) || tr.elapsed > tr.duration * 3.0 + 1.0;
                    if tr.elapsed > tr.duration * 3.0 + 1.0 {
                        tr.replan = true;
                    }
                } else {
                    let t = (tr.elapsed / tr.duration.max(1e-3)).min(1.0);
                    let at = tr.point_at(t);
                    st.velocity = flat(tr.end - tr.start) / tr.duration.max(1e-3);
                    pos = at;
                    place(&mut *transform, at);
                    on_link_moved = true;
                    done = t >= 1.0;
                }
            }
            st.remaining_distance = flat(tr.end - pos).length() + remaining(&st.path, (tr.corner + 1).min(st.path.len()), tr.end);
            if done {
                st.on_mesh = None;
                st.status = NavPathStatus::Following;
                st.corner = (tr.corner + 1).min(st.path.len().saturating_sub(1));
                link_events.write(link_event(e, &tr, NavLinkPhase::Finished));
                if tr.replan {
                    plan(st, pos, &navmeshes, avoid);
                }
            } else {
                st.status = NavPathStatus::OnLink(tr);
            }
        }
        if st.stopped {
            desired = Vec3::ZERO;
        }

        // Keep apart from other agents, and steer round obstacles.
        let mut push = Vec3::ZERO;
        if agent.avoidance && !st.is_on_link() {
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
            push += avoid_obstacles(&outlines, pos, agent.radius, agent.height, &mut desired, dt);
        }
        if !on_link_moved {
            let change = (desired - st.velocity).clamp_length_max(agent.acceleration.max(0.0) * dt);
            st.velocity = flat(st.velocity + change);
            if st.is_on_link() && cc.is_some() {
                // In the air the character keeps its line to the link's end.
                st.velocity = desired;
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
                if jump {
                    cs.jump = true;
                }
            }
        } else if !on_link_moved && step.length_squared() > 1e-12 && !navmeshes.is_empty() {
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
                place(&mut *transform, pos);
            }
        }
        if cc.is_none() && agent.update_rotation && flat(st.velocity).length_squared() > 1e-4 {
            let world_rotation = parent.rotation * transform.rotation;
            let yaw = turn_toward(heading_yaw(world_rotation), direction_yaw(st.velocity), agent.angular_speed.max(0.0).to_radians() * dt);
            transform.rotation = (parent.rotation.inverse() * Quat::from_rotation_y(yaw)).normalize();
        }
        if let Some(f) = fresh {
            commands.entity(e).insert(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jumps_last_at_least_their_fall_and_straight_links_their_walk() {
        let drop = OffMeshLink { start: Vec3::new(0.0, 2.0, 0.0), end: Vec3::new(1.0, 0.0, 0.0), ..Default::default() };
        let d = link_duration(&drop, 3.5);
        assert!(d >= (2.0f32 * 2.0 / 9.81).sqrt(), "{d}");
        let ladder = OffMeshLink { start: Vec3::ZERO, end: Vec3::new(0.0, 3.5, 0.0), motion: NavLinkMotion::Straight, ..Default::default() };
        assert!((link_duration(&ladder, 3.5) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn agents_turn_along_an_obstacle_instead_of_into_it() {
        let o = NavObstacleOutline {
            points: vec![Vec2::new(-1.0, -1.0), Vec2::new(-1.0, 1.0), Vec2::new(1.0, 1.0), Vec2::new(1.0, -1.0)],
            min_y: 0.0,
            max_y: 1.0,
        };
        // Walking +x at the box's -x face, a little off its middle.
        let mut desired = Vec3::new(3.0, 0.0, 0.0);
        let push = avoid_obstacles(&[o.clone()], Vec3::new(-1.8, 0.0, 0.2), 0.5, 2.0, &mut desired, 1.0 / 60.0);
        assert_eq!(push, Vec3::ZERO);
        assert!(desired.x.abs() < 1e-3 && desired.z.abs() > 2.9, "slides along the face: {desired}");
        // Overlapping it: pushed out.
        let mut still = Vec3::ZERO;
        let out = avoid_obstacles(&[o], Vec3::new(-1.2, 0.0, 0.0), 0.5, 2.0, &mut still, 1.0 / 60.0);
        assert!(out.x < 0.0, "{out}");
    }
}
