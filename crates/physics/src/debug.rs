//! The physics side of the Physics Debugger (`editor_runtime::physics_debug`):
//! the one-shot systems the editor runs for numbers, and the contact points
//! drawn in the Scene view.

use avian3d::prelude::*;
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::relationship::RelationshipTarget;
use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::physics_debug::{
    BodyInfo, DebugBodyKind, DebugContact, PhysicsDebugCast, PhysicsDebugQueries, PhysicsDebugSettings, PhysicsQueryLog, PhysicsStats,
    QueryRecord,
};
use editor_runtime::physics_query::QueryShape;

use crate::gizmos::ColliderGizmos;
use crate::{EDITOR_GIZMO_LAYER, JointApplied};

/// Contact points farther than this from the Scene camera are not drawn.
const CONTACT_DRAW_DISTANCE: f32 = 60.0;
/// At most this many contact points a frame.
const CONTACT_BUDGET: usize = 4_000;
/// A normal's length: this, plus a little per N·s of impulse (capped).
const NORMAL_LENGTH: f32 = 0.25;
const CONTACT_COLOR: Color = Color::srgb(1.0, 0.3, 0.25);
const NORMAL_COLOR: Color = Color::srgb(1.0, 0.85, 0.3);

pub(crate) fn build(app: &mut App) {
    let stats = app.world_mut().register_system(stats);
    let body = app.world_mut().register_system(body_info);
    app.insert_resource(PhysicsDebugQueries { stats, body, push: crate::body::push_body });
    app.init_resource::<PhysicsQueryLog>().init_resource::<PhysicsDebugCast>();
}

pub(crate) fn kind_of(rb: &RigidBody) -> DebugBodyKind {
    match rb {
        RigidBody::Dynamic => DebugBodyKind::Dynamic,
        RigidBody::Kinematic => DebugBodyKind::Kinematic,
        RigidBody::Static => DebugBodyKind::Static,
    }
}

fn stats(
    bodies: Query<(&RigidBody, Has<Sleeping>)>,
    colliders: Query<Has<Sensor>, With<Collider>>,
    joints: Query<&JointApplied>,
    graph: Res<ContactGraph>,
) -> PhysicsStats {
    let mut s = PhysicsStats::default();
    for (rb, sleeping) in &bodies {
        match kind_of(rb) {
            DebugBodyKind::Dynamic => s.dynamic_bodies += 1,
            DebugBodyKind::Kinematic => s.kinematic_bodies += 1,
            DebugBodyKind::Static => s.static_bodies += 1,
        }
        s.sleeping_bodies += usize::from(sleeping);
    }
    for sensor in &colliders {
        s.colliders += 1;
        s.triggers += usize::from(sensor);
    }
    s.joints = joints.iter().filter(|j| j.joint.is_some()).count();
    for pair in graph.iter_active().chain(graph.iter_sleeping()) {
        s.pairs += 1;
        if pair.is_touching() {
            s.touching_pairs += 1;
            s.contact_points += pair.manifolds.iter().map(|m| m.points.len()).sum::<usize>();
        }
    }
    s
}

#[allow(clippy::type_complexity)]
fn body_info(
    In(e): In<Entity>,
    of: Query<&ColliderOf>,
    bodies: Query<(
        &RigidBody,
        Option<&ComputedMass>,
        Option<&ComputedCenterOfMass>,
        Option<&LinearVelocity>,
        Option<&AngularVelocity>,
        Has<Sleeping>,
        Option<&RigidBodyColliders>,
    )>,
    poses: Query<(&Position, &Rotation, Option<&ComputedAngularInertia>)>,
    graph: Res<ContactGraph>,
) -> Option<BodyInfo> {
    let body = if bodies.contains(e) { e } else { of.get(e).ok()?.body };
    let (rb, mass, com, lin, ang, sleeping, colliders) = bodies.get(body).ok()?;
    let local_com = com.map_or(Vec3::ZERO, |c| c.0);
    let (world_com, (inertia, inertia_rotation)) = match poses.get(body) {
        Ok((p, r, inertia)) => (
            p.0 + r.0 * local_com,
            inertia.map_or((Vec3::ZERO, Quat::IDENTITY), |i| i.principal_angular_inertia_with_local_frame()),
        ),
        Err(_) => (local_com, (Vec3::ZERO, Quat::IDENTITY)),
    };
    let own: Vec<Entity> = colliders.map_or_else(Vec::new, |c| c.iter().collect());
    let mut contacts: Vec<DebugContact> = Vec::new();
    for &c in &own {
        for pair in graph.contact_pairs_with(c).filter(|p| p.is_touching()) {
            let (other, other_body) = if pair.collider1 == c { (pair.collider2, pair.body2) } else { (pair.collider1, pair.body1) };
            let points = pair.manifolds.iter().map(|m| m.points.len()).sum();
            let penetration = pair.manifolds.iter().flat_map(|m| &m.points).map(|p| p.penetration).fold(0.0, f32::max);
            contacts.push(DebugContact { other, other_body, points, impulse: pair.total_normal_impulse_magnitude(), penetration });
        }
    }
    contacts.sort_by(|a, b| b.impulse.total_cmp(&a.impulse));
    Some(BodyInfo {
        body,
        kind: kind_of(rb),
        mass: mass.map_or(0.0, |m| m.value()),
        center_of_mass: local_com,
        world_center_of_mass: world_com,
        inertia,
        inertia_rotation,
        linear_velocity: lin.map_or(Vec3::ZERO, |v| v.0),
        angular_velocity: ang.map_or(Vec3::ZERO, |v| v.0),
        sleeping,
        colliders: own.len(),
        contacts,
    })
}

/// Contact points (red) and their normals (yellow, longer for a harder push)
/// near the Scene camera while playing (Unity's Physics Debugger ▸ Show
/// Contacts). Only when switched on: off by default.
pub(crate) fn draw_contacts(
    settings: Res<PhysicsDebugSettings>,
    state: Res<State<SimulationState>>,
    cameras: Query<(&Camera, &RenderLayers, &GlobalTransform)>,
    graph: Res<ContactGraph>,
    mut gizmos: Gizmos<ColliderGizmos>,
) {
    if !settings.show_contacts || *state.get() == SimulationState::Editing {
        return;
    }
    let layer = RenderLayers::layer(EDITOR_GIZMO_LAYER);
    let Some(eye) = cameras.iter().find(|(c, l, _)| c.is_active && l.intersects(&layer)).map(|(_, _, t)| t.translation())
    else {
        return;
    };
    let mut left = CONTACT_BUDGET;
    for pair in graph.iter_active_touching().chain(graph.iter_sleeping_touching()) {
        for m in &pair.manifolds {
            for p in &m.points {
                if p.point.distance(eye) > CONTACT_DRAW_DISTANCE {
                    continue;
                }
                let size = 0.04 + 0.002 * p.point.distance(eye);
                gizmos.sphere(Isometry3d::from_translation(p.point), size, CONTACT_COLOR);
                let length = NORMAL_LENGTH + (p.normal_impulse.abs() * 0.05).min(0.75);
                gizmos.arrow(p.point, p.point + m.normal * length, NORMAL_COLOR);
                left -= 1;
                if left == 0 {
                    return;
                }
            }
        }
    }
}

/// A query that hit something.
const QUERY_HIT: Color = Color::srgb(1.0, 0.5, 0.15);
/// A query that found nothing.
const QUERY_MISS: Color = Color::srgb(0.3, 0.85, 1.0);
/// Where a cast hit, and the shape there.
const QUERY_POINT: Color = Color::srgb(1.0, 0.2, 0.2);
/// How far a ray or cast without an end is drawn.
const QUERY_REACH: f32 = 200.0;
/// At most this many shapes along one cast (its hits).
const QUERY_SHAPES: usize = 16;

/// The Physics Debugger's queries in the Scene view (Unity's Physics
/// Debugger ▸ Queries): its own cast until the next one or Clear, and the
/// queries scripts and game code made for `frames` frames while "Show
/// script queries" is on (the log takes in this frame's queries here).
pub(crate) fn draw_queries(mut log: ResMut<PhysicsQueryLog>, cast: Res<PhysicsDebugCast>, mut gizmos: Gizmos<ColliderGizmos>) {
    if log.enabled() {
        log.next_frame();
        for (_, r) in log.shown() {
            draw_query(&mut gizmos, r, 0.6);
        }
    }
    if let Some(r) = &cast.result {
        draw_query(&mut gizmos, r, 1.0);
    }
}

fn draw_query(gizmos: &mut Gizmos<ColliderGizmos>, r: &QueryRecord, alpha: f32) {
    let color = (if r.hit() { QUERY_HIT } else { QUERY_MISS }).with_alpha(alpha);
    let Some(dir) = r.direction else {
        // An overlap: the shape where it tested.
        if let Some(shape) = &r.shape {
            draw_shape(gizmos, shape, color);
        }
        return;
    };
    let reach = if r.max_distance.is_finite() { r.max_distance.clamp(0.0, QUERY_REACH) } else { QUERY_REACH };
    // The path to the first hit (or the end), fainter past it.
    let first = r.hits.first().map_or(reach, |h| h.distance.clamp(0.0, reach));
    gizmos.line(r.origin, r.origin + dir * first, color);
    if first < reach {
        gizmos.line(r.origin + dir * first, r.origin + dir * reach, color.with_alpha(alpha * 0.3));
    }
    if let Some(shape) = &r.shape {
        draw_shape(gizmos, shape, color);
        if r.hits.is_empty() {
            draw_shape(gizmos, &shape.moved(dir * reach), color.with_alpha(alpha * 0.4));
        }
        for h in r.hits.iter().take(QUERY_SHAPES) {
            draw_shape(gizmos, &shape.moved(dir * h.distance), QUERY_POINT.with_alpha(alpha * 0.8));
        }
    }
    for h in &r.hits {
        gizmos.sphere(Isometry3d::from_translation(h.point), 0.05, QUERY_POINT.with_alpha(alpha));
        gizmos.arrow(h.point, h.point + h.normal * NORMAL_LENGTH * 1.6, NORMAL_COLOR.with_alpha(alpha));
    }
}

fn draw_shape(gizmos: &mut Gizmos<ColliderGizmos>, shape: &QueryShape, color: Color) {
    match *shape {
        QueryShape::Sphere { center, radius } => {
            gizmos.sphere(Isometry3d::from_translation(center), radius, color);
        }
        QueryShape::Box { center, half_extents, rotation } => {
            gizmos.cube(Transform { translation: center, rotation, scale: (half_extents * 2.0).max(Vec3::splat(1e-3)) }, color);
        }
        QueryShape::Capsule { a, b, radius } => {
            let (center, rotation) = shape.pose();
            gizmos.primitive_3d(&Capsule3d::new(radius, a.distance(b)), Isometry3d::new(center, rotation), color);
        }
    }
}
