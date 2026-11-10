//! Moving bodies while playing, the way Unity's `Rigidbody` does:
//! `AddForce` / `AddRelativeForce` / `AddTorque` / `AddRelativeTorque` /
//! `AddForceAtPosition` / `AddExplosionForce` with a `ForceMode`
//! ([`push_body`]), `Sleep` / `WakeUp` ([`set_sleeping`]) and
//! `MovePosition` / `MoveRotation` ([`KinematicMove`]). Scripts, the
//! Inspector's Apply row and `editor.physics_apply` all come here.
//!
//! The plain parts (`ForceMode`, `BodyPush`, `explosion_force`) live in
//! `editor_runtime::physics_debug`, so the editor can name them without this
//! crate.
//!
//! Unity's explosion acts at the point of the body's colliders closest to
//! it (so it turns an off-centre body too) and its falloff is measured from
//! that point ([`closest_surface_point`]). A force held for a while (the
//! Apply row's Duration, `BodyPush::Held`) is one of avian's constant-force
//! components plus a [`HeldPushes`] timer that takes it off again.

use avian3d::dynamics::rigid_body::forces::{ConstantLocalAngularAcceleration, ConstantLocalTorque};
use avian3d::prelude::*;
use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::physics_debug::{BodyPush, ForceMode, explosion_force};

pub(crate) fn build(app: &mut App) {
    app.add_systems(
        FixedPostUpdate,
        (
            start_kinematic_moves.after(PhysicsSystems::Prepare).before(PhysicsSystems::StepSimulation),
            finish_kinematic_moves.after(PhysicsSystems::StepSimulation),
            tick_held_pushes.after(PhysicsSystems::StepSimulation),
        ),
    )
    // Stop: nothing held stays on a body.
    .add_systems(OnEnter(SimulationState::Editing), end_held_pushes);
}

/// The simulated body of `e`: `e` itself, or the body its collider belongs to.
pub fn simulated_body(world: &World, e: Entity) -> Option<Entity> {
    if world.get::<RigidBody>(e).is_some() {
        return Some(e);
    }
    world.get::<ColliderOf>(e).map(|c| c.body).filter(|b| world.get::<RigidBody>(*b).is_some())
}

/// Give the dynamic body of `e` (it, or the body its collider belongs to)
/// a force, torque, impulse or explosion (see [`BodyPush`]). An error says
/// why not: no simulated body (not playing, no `RigidBody3d`) or not a
/// dynamic one (Unity ignores forces on kinematic bodies too).
pub fn push_body(world: &mut World, e: Entity, push: &BodyPush) -> Result<(), String> {
    let body = simulated_body(world, e).ok_or("it has no simulated body (only while playing, with a RigidBody3d)")?;
    match world.get::<RigidBody>(body).copied() {
        Some(RigidBody::Dynamic) => {}
        Some(other) => return Err(format!("its body is {other:?}: only Dynamic bodies are moved by forces")),
        None => return Err("it has no simulated body".into()),
    }
    if let BodyPush::Held { vector, torque, mode, relative, seconds } = *push
        && let Some(kind) = ConstantKind::of(torque, mode, relative)
        && seconds > 0.0
    {
        // A sleeping body skips the constant forces: wake it.
        WakeBody(body).apply(world).map_err(|e| e.to_string())?;
        start_held(world, body, HeldPush { kind, value: vector, remaining: seconds });
        return Ok(());
    }
    let surface = match push {
        BodyPush::Explosion { center, .. } => closest_surface_point(world, body, *center),
        _ => None,
    };
    let mass = world.get::<ComputedMass>(body).map_or(0.0, |m| m.value());
    let rotation = world.get::<Rotation>(body).map_or(Quat::IDENTITY, |r| r.0);
    let position = world.get::<Position>(body).map_or(Vec3::ZERO, |p| p.0);
    let center_of_mass = position + rotation * world.get::<ComputedCenterOfMass>(body).map_or(Vec3::ZERO, |c| c.0);
    let inertia = world.get::<ComputedAngularInertia>(body).map(|i| i.principal_angular_inertia_with_local_frame());
    let mut q = world.query::<Forces>();
    let mut forces = q.get_mut(world, body).map_err(|e| format!("its body can't take forces ({e})"))?;
    apply(&mut forces, push, &BodyFrame { mass, rotation, center_of_mass, inertia, surface });
    Ok(())
}

/// [`push_body`] from a normal system (Unity's `AddForce` family without
/// `&mut World`): the push is queued and applied when the commands are.
///
/// ```ignore
/// fn kick(mut commands: Commands, balls: Query<Entity, With<Ball>>) {
///     for ball in &balls {
///         commands.entity(ball).push_body(BodyPush::impulse(Vec3::Y * 5.0));
///         commands.entity(ball).push_body(BodyPush::force(Vec3::X, ForceMode::Acceleration));
///     }
/// }
/// ```
///
/// The entity may be the body or one of its colliders. What [`push_body`]
/// refuses (no simulated body yet, a Kinematic or Static one, an entity
/// that is gone) is dropped, as Unity ignores `AddForce` on a kinematic
/// body; the reason goes to the debug log.
pub trait BodyCommandsExt {
    /// Queue [`push_body`] for this entity.
    fn push_body(&mut self, push: BodyPush) -> &mut Self;
}

impl BodyCommandsExt for EntityCommands<'_> {
    fn push_body(&mut self, push: BodyPush) -> &mut Self {
        self.queue_silenced(move |mut entity: EntityWorldMut| {
            let id = entity.id();
            if let Err(why) = entity.world_scope(|world| push_body(world, id, &push)) {
                debug!("push_body on {id}: {why}");
            }
        })
    }
}

/// The point of `body`'s colliders closest to `point` (world space), where
/// Unity's explosion acts; `None` when `point` is inside one of them or the
/// body has no collider (Unity then uses the center of mass). Triggers
/// (sensors) don't count.
pub fn closest_surface_point(world: &World, body: Entity, point: Vec3) -> Option<Vec3> {
    let colliders: Vec<Entity> = world.get::<RigidBodyColliders>(body).map(|c| c.iter().collect()).unwrap_or_default();
    let mut best: Option<(f32, Vec3)> = None;
    for c in colliders {
        if world.get::<Sensor>(c).is_some() {
            continue;
        }
        let (Some(collider), Some(position), Some(rotation)) = (world.get::<Collider>(c), world.get::<Position>(c), world.get::<Rotation>(c))
        else {
            continue;
        };
        let (on, inside) = collider.project_point(*position, *rotation, point, true);
        if inside {
            return None;
        }
        let d = on.distance_squared(point);
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, on));
        }
    }
    best.map(|(_, p)| p)
}

/// What a push needs to know about the body.
struct BodyFrame {
    mass: f32,
    rotation: Quat,
    /// World space.
    center_of_mass: Vec3,
    /// The principal moments of inertia and their axes in the body's space.
    inertia: Option<(Vec3, Quat)>,
    /// For an explosion: where it acts ([`closest_surface_point`]); `None`:
    /// at the center of mass.
    surface: Option<Vec3>,
}

impl BodyFrame {
    /// The angular impulse that changes the spin by `dw` (world space): the
    /// world inertia tensor times `dw`.
    fn angular_impulse_for(&self, dw: Vec3) -> Vec3 {
        let Some((principal, frame)) = self.inertia else { return dw };
        let axes = self.rotation * frame;
        axes * (principal * (axes.inverse() * dw))
    }
}

fn apply<F: WriteRigidBodyForces>(f: &mut F, push: &BodyPush, body: &BodyFrame) {
    match *push {
        BodyPush::Force { vector, mode, relative, at_point } => {
            let v = if relative { body.rotation * vector } else { vector };
            linear(f, mode, v, at_point, body.mass);
        }
        BodyPush::Torque { vector, mode, relative } => {
            let t = if relative { body.rotation * vector } else { vector };
            match mode {
                ForceMode::Force => f.apply_torque(t),
                ForceMode::Acceleration => f.apply_angular_acceleration(t),
                ForceMode::Impulse => f.apply_angular_impulse(t),
                ForceMode::VelocityChange => f.apply_angular_impulse(body.angular_impulse_for(t)),
            }
        }
        BodyPush::Explosion { force, center, radius, upwards_modifier, mode } => {
            let at = body.surface.unwrap_or(body.center_of_mass);
            let v = explosion_force(at, center, force, radius, upwards_modifier);
            if v != Vec3::ZERO {
                linear(f, mode, v, body.surface, body.mass);
            }
        }
        // Held for a while: started in `push_body`; here only what acts as
        // the plain push (an instant mode, no time).
        BodyPush::Held { vector, torque: false, mode, relative, .. } => {
            apply(f, &BodyPush::Force { vector, mode, relative, at_point: None }, body);
        }
        BodyPush::Held { vector, torque: true, mode, relative, .. } => {
            apply(f, &BodyPush::Torque { vector, mode, relative }, body);
        }
    }
}

/// Which of avian's constant-force components holds a [`HeldPush`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstantKind {
    Force,
    LocalForce,
    Acceleration,
    LocalAcceleration,
    Torque,
    LocalTorque,
    AngularAcceleration,
    LocalAngularAcceleration,
}

/// Add `$v` to the body's `$ty` (inserted when missing, removed when it is
/// back to nothing).
macro_rules! add_constant {
    ($world:expr, $body:expr, $ty:ident, $v:expr) => {{
        let mut e = $world.entity_mut($body);
        let sum = e.get::<$ty>().map_or(Vec3::ZERO, |c| c.0) + $v;
        if sum.length_squared() < 1e-12 {
            e.remove::<$ty>();
        } else {
            e.insert($ty(sum));
        }
    }};
}

impl ConstantKind {
    /// The component for a held push of `mode` (Force and Acceleration only:
    /// the instant modes have nothing to hold).
    pub fn of(torque: bool, mode: ForceMode, relative: bool) -> Option<Self> {
        Some(match (torque, mode, relative) {
            (false, ForceMode::Force, false) => Self::Force,
            (false, ForceMode::Force, true) => Self::LocalForce,
            (false, ForceMode::Acceleration, false) => Self::Acceleration,
            (false, ForceMode::Acceleration, true) => Self::LocalAcceleration,
            (true, ForceMode::Force, false) => Self::Torque,
            (true, ForceMode::Force, true) => Self::LocalTorque,
            (true, ForceMode::Acceleration, false) => Self::AngularAcceleration,
            (true, ForceMode::Acceleration, true) => Self::LocalAngularAcceleration,
            (_, ForceMode::Impulse | ForceMode::VelocityChange, _) => return None,
        })
    }

    /// Add `v` to `body`'s component of this kind (a negative `v` takes a
    /// held push off again; a constant the game set itself stays).
    fn add(self, world: &mut World, body: Entity, v: Vec3) {
        match self {
            Self::Force => add_constant!(world, body, ConstantForce, v),
            Self::LocalForce => add_constant!(world, body, ConstantLocalForce, v),
            Self::Acceleration => add_constant!(world, body, ConstantLinearAcceleration, v),
            Self::LocalAcceleration => add_constant!(world, body, ConstantLocalLinearAcceleration, v),
            Self::Torque => add_constant!(world, body, ConstantTorque, v),
            Self::LocalTorque => add_constant!(world, body, ConstantLocalTorque, v),
            Self::AngularAcceleration => add_constant!(world, body, ConstantAngularAcceleration, v),
            Self::LocalAngularAcceleration => add_constant!(world, body, ConstantLocalAngularAcceleration, v),
        }
    }
}

/// One held push: `value` on the body's [`ConstantKind`] component for
/// `remaining` more seconds of physics time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldPush {
    pub kind: ConstantKind,
    pub value: Vec3,
    pub remaining: f32,
}

/// The pushes held on a body (`BodyPush::Held`); [`tick_held_pushes`]
/// counts their time down after each physics step and takes each off when
/// its time is up.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct HeldPushes(pub Vec<HeldPush>);

fn start_held(world: &mut World, body: Entity, push: HeldPush) {
    push.kind.add(world, body, push.value);
    match world.get_mut::<HeldPushes>(body) {
        Some(mut held) => held.0.push(push),
        None => {
            world.entity_mut(body).insert(HeldPushes(vec![push]));
        }
    }
}

/// After each physics step: the held pushes' time counts down; the ones
/// whose time is up come off their bodies.
fn tick_held_pushes(world: &mut World) {
    let dt = world.resource::<Time<Fixed>>().timestep().as_secs_f32();
    let mut ended: Vec<(Entity, HeldPush)> = Vec::new();
    let mut emptied: Vec<Entity> = Vec::new();
    let mut held = world.query::<(Entity, &mut HeldPushes)>();
    for (e, mut pushes) in held.iter_mut(world) {
        pushes.0.retain_mut(|p| {
            p.remaining -= dt;
            let done = p.remaining <= 1e-6;
            if done {
                ended.push((e, *p));
            }
            !done
        });
        if pushes.0.is_empty() {
            emptied.push(e);
        }
    }
    for (e, p) in ended {
        p.kind.add(world, e, -p.value);
    }
    for e in emptied {
        world.entity_mut(e).remove::<HeldPushes>();
    }
}

/// Stop: every held push comes off.
fn end_held_pushes(world: &mut World) {
    let mut held = world.query::<(Entity, &HeldPushes)>();
    let all: Vec<(Entity, Vec<HeldPush>)> = held.iter(world).map(|(e, h)| (e, h.0.clone())).collect();
    for (e, pushes) in all {
        for p in pushes {
            p.kind.add(world, e, -p.value);
        }
        world.entity_mut(e).remove::<HeldPushes>();
    }
}

/// A linear push at the center of mass, or at a world point (which also turns the body).
fn linear<F: WriteRigidBodyForces>(f: &mut F, mode: ForceMode, v: Vec3, at: Option<Vec3>, mass: f32) {
    match (mode, at) {
        (ForceMode::Force, None) => f.apply_force(v),
        (ForceMode::Force, Some(p)) => f.apply_force_at_point(v, p),
        (ForceMode::Acceleration, None) => f.apply_linear_acceleration(v),
        (ForceMode::Acceleration, Some(p)) => f.apply_linear_acceleration_at_point(v, p),
        (ForceMode::Impulse, None) => f.apply_linear_impulse(v),
        (ForceMode::Impulse, Some(p)) => f.apply_linear_impulse_at_point(v, p),
        // An impulse of mass × Δv changes the velocity by Δv (locked axes stay locked).
        (ForceMode::VelocityChange, None) => f.apply_linear_impulse(v * mass),
        (ForceMode::VelocityChange, Some(p)) => f.apply_linear_impulse_at_point(v * mass, p),
    }
}

/// Unity's `Rigidbody.Sleep()` (`true`) / `WakeUp()` (`false`) for the body
/// of `e`: avian's `SleepBody` / `WakeBody`, which put its whole island
/// (what it touches) to sleep or wake it.
pub fn set_sleeping(world: &mut World, e: Entity, sleep: bool) -> Result<(), String> {
    let body = simulated_body(world, e).ok_or("it has no simulated body (only while playing, with a RigidBody3d)")?;
    let done = if sleep { SleepBody(body).apply(world) } else { WakeBody(body).apply(world) };
    done.map_err(|e| e.to_string())
}

/// Where a [`KinematicMove`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MoveStage {
    /// Asked for; the next physics step starts it.
    #[default]
    Requested,
    /// The step is running with the velocity that gets the body there; the
    /// velocity is taken away when it ends.
    Stepping,
}

/// A body's `move_position` / `move_rotation` (Unity's `Rigidbody.MovePosition`
/// / `MoveRotation`) for the next physics step. A kinematic body gets the
/// velocity that takes it there in that one step (so it pushes dynamic bodies
/// on the way, like a moving platform), and after the step that velocity is
/// taken away again; a dynamic body is put there. Insert it (a newer one
/// replaces an older request); the physics systems remove it when done.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct KinematicMove {
    pub position: Option<Vec3>,
    pub rotation: Option<Quat>,
    pub stage: MoveStage,
}

impl KinematicMove {
    pub fn to(position: Option<Vec3>, rotation: Option<Quat>) -> Self {
        Self { position, rotation, stage: MoveStage::Requested }
    }
}

/// The spin (rad/s, world space) that turns `from` into `to` in `dt` seconds, the short way round.
pub fn spin_between(from: Quat, to: Quat, dt: f32) -> Vec3 {
    if dt <= 0.0 {
        return Vec3::ZERO;
    }
    let delta = (to * from.inverse()).normalize();
    // The same rotation with w >= 0 is the short way.
    let delta = if delta.w < 0.0 { -delta } else { delta };
    let (axis, angle) = delta.to_axis_angle();
    if angle.abs() < 1e-6 { Vec3::ZERO } else { axis * (angle / dt) }
}

/// Before the step: kinematic bodies get their velocities, dynamic bodies
/// are put where they were asked to be.
#[allow(clippy::type_complexity)]
fn start_kinematic_moves(
    time: Res<Time<Fixed>>,
    mut commands: Commands,
    mut q: Query<(Entity, &mut KinematicMove, &RigidBody, &mut Position, &mut Rotation, &mut LinearVelocity, &mut AngularVelocity)>,
) {
    let dt = time.timestep().as_secs_f32();
    for (e, mut mv, rb, mut pos, mut rot, mut lin, mut ang) in &mut q {
        if mv.stage != MoveStage::Requested {
            continue;
        }
        match rb {
            RigidBody::Kinematic if dt > 0.0 => {
                if let Some(p) = mv.position {
                    lin.0 = (p - pos.0) / dt;
                }
                if let Some(r) = mv.rotation {
                    ang.0 = spin_between(rot.0, r, dt);
                }
                mv.stage = MoveStage::Stepping;
            }
            RigidBody::Dynamic => {
                if let Some(p) = mv.position {
                    pos.0 = p;
                }
                if let Some(r) = mv.rotation {
                    rot.0 = r.normalize();
                }
                commands.entity(e).remove::<KinematicMove>();
            }
            // A static body doesn't move (nor a kinematic one without a step length).
            _ => {
                commands.entity(e).remove::<KinematicMove>();
            }
        }
    }
}

/// After the step: the kinematic body arrived; its move's velocity goes.
fn finish_kinematic_moves(mut commands: Commands, mut q: Query<(Entity, &KinematicMove, &mut LinearVelocity, &mut AngularVelocity)>) {
    for (e, mv, mut lin, mut ang) in &mut q {
        if mv.stage != MoveStage::Stepping {
            continue;
        }
        if mv.position.is_some() {
            lin.0 = Vec3::ZERO;
        }
        if mv.rotation.is_some() {
            ang.0 = Vec3::ZERO;
        }
        commands.entity(e).remove::<KinematicMove>();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;

    use super::*;

    const STEP: f32 = 1.0 / 64.0;

    /// avian alone (no gravity), one physics step per `update`.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::mesh::MeshPlugin, TransformPlugin, PhysicsPlugins::default()));
        build(&mut app);
        app.insert_resource(Gravity(Vec3::ZERO));
        app.insert_resource(Time::<Fixed>::from_duration(Duration::from_secs_f32(STEP)));
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(STEP)));
        app.finish();
        app
    }

    fn body(app: &mut App, kind: RigidBody, mass: f32, at: Vec3) -> Entity {
        app.world_mut().spawn((kind, Mass(mass), AngularInertia::new(Vec3::splat(1.0)), Transform::from_translation(at))).id()
    }

    fn velocity(app: &App, e: Entity) -> Vec3 {
        app.world().get::<LinearVelocity>(e).unwrap().0
    }

    #[test]
    fn force_modes_change_velocity_by_mass_and_time() {
        let mut app = app();
        let light = body(&mut app, RigidBody::Dynamic, 1.0, Vec3::new(0.0, 0.0, 0.0));
        let heavy = body(&mut app, RigidBody::Dynamic, 2.0, Vec3::new(10.0, 0.0, 0.0));
        let still = body(&mut app, RigidBody::Static, 1.0, Vec3::new(20.0, 0.0, 0.0));
        app.update();
        let push = |mode| BodyPush::Force { vector: Vec3::X * 4.0, mode, relative: false, at_point: None };
        let w = app.world_mut();
        // Instant: an impulse depends on mass, a velocity change doesn't.
        push_body(w, heavy, &push(ForceMode::Impulse)).unwrap();
        assert!((velocity(&app, heavy).x - 2.0).abs() < 1e-4, "4 N·s on 2 kg: 2 m/s");
        let w = app.world_mut();
        w.get_mut::<LinearVelocity>(heavy).unwrap().0 = Vec3::ZERO;
        push_body(w, heavy, &push(ForceMode::VelocityChange)).unwrap();
        push_body(w, light, &push(ForceMode::VelocityChange)).unwrap();
        assert!((velocity(&app, heavy).x - 4.0).abs() < 1e-4 && (velocity(&app, light).x - 4.0).abs() < 1e-4);
        // Over one step: a force depends on mass, an acceleration doesn't.
        let w = app.world_mut();
        w.get_mut::<LinearVelocity>(heavy).unwrap().0 = Vec3::ZERO;
        w.get_mut::<LinearVelocity>(light).unwrap().0 = Vec3::ZERO;
        push_body(w, heavy, &push(ForceMode::Force)).unwrap();
        push_body(w, light, &push(ForceMode::Acceleration)).unwrap();
        app.update();
        assert!((velocity(&app, heavy).x - 2.0 * STEP).abs() < 1e-3, "F/m·dt, got {}", velocity(&app, heavy).x);
        assert!((velocity(&app, light).x - 4.0 * STEP).abs() < 1e-3, "a·dt, got {}", velocity(&app, light).x);
        // Static bodies take no forces.
        assert!(push_body(app.world_mut(), still, &push(ForceMode::Impulse)).unwrap_err().contains("Static"));
    }

    #[test]
    fn commands_push_a_body_and_drop_what_cant_be_pushed() {
        let mut app = app();
        let ball = body(&mut app, RigidBody::Dynamic, 2.0, Vec3::ZERO);
        let wall = body(&mut app, RigidBody::Static, 1.0, Vec3::new(10.0, 0.0, 0.0));
        app.update();
        let gone = app.world_mut().spawn_empty().id();
        app.world_mut().despawn(gone);
        let w = app.world_mut();
        w.commands().entity(ball).push_body(BodyPush::impulse(Vec3::X * 4.0));
        w.commands().entity(wall).push_body(BodyPush::impulse(Vec3::X));
        w.commands().entity(gone).push_body(BodyPush::impulse(Vec3::X));
        assert_eq!(velocity(&app, ball), Vec3::ZERO, "queued, not applied yet");
        app.world_mut().flush();
        assert!((velocity(&app, ball).x - 2.0).abs() < 1e-4, "4 N·s on 2 kg");
        assert_eq!(velocity(&app, wall), Vec3::ZERO, "a static body takes none, without an error");
    }

    #[test]
    fn an_explosion_pushes_away_from_its_center() {
        let mut app = app();
        let near = body(&mut app, RigidBody::Dynamic, 2.0, Vec3::new(5.0, 0.0, 0.0));
        let far = body(&mut app, RigidBody::Dynamic, 2.0, Vec3::new(0.0, 0.0, -20.0));
        app.update();
        let boom = BodyPush::Explosion { force: 100.0, center: Vec3::ZERO, radius: 10.0, upwards_modifier: 0.0, mode: ForceMode::Impulse };
        push_body(app.world_mut(), near, &boom).unwrap();
        push_body(app.world_mut(), far, &boom).unwrap();
        // Halfway to the edge: 50 N·s on 2 kg, away from the center.
        assert!(velocity(&app, near).distance(Vec3::new(25.0, 0.0, 0.0)) < 1e-3, "{}", velocity(&app, near));
        assert_eq!(velocity(&app, far), Vec3::ZERO, "outside the radius");
    }

    /// Unity's explosion acts at the closest point of the body's colliders:
    /// the falloff counts from there, and a blast level with the box's upper
    /// half turns it.
    #[test]
    fn an_explosion_acts_at_the_closest_point_and_turns_the_body() {
        let mut app = app();
        let crate_box = app
            .world_mut()
            .spawn((
                RigidBody::Dynamic,
                Collider::cuboid(2.0, 2.0, 2.0),
                Mass(2.0),
                AngularInertia::new(Vec3::splat(1.0)),
                Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)),
            ))
            .id();
        app.update();
        let center = Vec3::new(0.0, 0.5, 0.0);
        let at = closest_surface_point(app.world(), crate_box, center).expect("outside the box");
        assert!(at.distance(Vec3::new(4.0, 0.5, 0.0)) < 1e-3, "{at}");
        let boom = BodyPush::Explosion { force: 100.0, center, radius: 10.0, upwards_modifier: 0.0, mode: ForceMode::Impulse };
        push_body(app.world_mut(), crate_box, &boom).unwrap();
        // 4 m from the center: 60 % of 100 N·s on 2 kg, straight away.
        assert!(velocity(&app, crate_box).distance(Vec3::new(30.0, 0.0, 0.0)) < 1e-2, "{}", velocity(&app, crate_box));
        let spin = app.world().get::<AngularVelocity>(crate_box).unwrap().0;
        assert!(spin.z < -1.0, "pushed above its center of mass, it tips over: {spin}");
        // Inside the box: the center of mass (no point on the surface).
        assert_eq!(closest_surface_point(app.world(), crate_box, Vec3::new(5.0, 0.0, 0.5)), None);
    }

    #[test]
    fn a_held_force_acts_for_its_time_and_comes_off() {
        let mut app = app();
        let ball = body(&mut app, RigidBody::Dynamic, 1.0, Vec3::ZERO);
        app.update();
        let hold = BodyPush::Held { vector: Vec3::X * 2.0, torque: false, mode: ForceMode::Force, relative: false, seconds: 0.25 };
        push_body(app.world_mut(), ball, &hold).unwrap();
        assert_eq!(app.world().get::<ConstantForce>(ball).map(|c| c.0), Some(Vec3::X * 2.0));
        for _ in 0..24 {
            app.update();
        }
        // 2 N on 1 kg for 16 steps of 1/64 s.
        assert!((velocity(&app, ball).x - 0.5).abs() < 1e-3, "{}", velocity(&app, ball));
        assert!(app.world().get::<ConstantForce>(ball).is_none(), "taken off when the time is up");
        assert!(app.world().get::<HeldPushes>(ball).is_none());
        // An instant mode has nothing to hold: it acts at once.
        let kick = BodyPush::Held { vector: Vec3::Y, torque: false, mode: ForceMode::VelocityChange, relative: false, seconds: 1.0 };
        push_body(app.world_mut(), ball, &kick).unwrap();
        assert!((velocity(&app, ball).y - 1.0).abs() < 1e-4);
    }

    #[test]
    fn a_kinematic_move_arrives_in_one_step_and_stops() {
        let mut app = app();
        let platform = body(&mut app, RigidBody::Kinematic, 1.0, Vec3::ZERO);
        app.update();
        app.world_mut().entity_mut(platform).insert(KinematicMove::to(Some(Vec3::new(1.0, 0.0, 0.0)), None));
        app.update();
        let at = app.world().get::<Position>(platform).unwrap().0;
        assert!(at.distance(Vec3::new(1.0, 0.0, 0.0)) < 1e-3, "{at}");
        assert_eq!(velocity(&app, platform), Vec3::ZERO, "the move's velocity is gone");
        assert!(app.world().get::<KinematicMove>(platform).is_none());
        let spin = spin_between(Quat::IDENTITY, Quat::from_rotation_y(0.5), 0.5);
        assert!(spin.distance(Vec3::Y) < 1e-4, "{spin}");
    }
}
