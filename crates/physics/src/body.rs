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

use avian3d::prelude::*;
use bevy::prelude::*;
use editor_runtime::physics_debug::{BodyPush, ForceMode, explosion_force};

pub(crate) fn build(app: &mut App) {
    app.add_systems(
        FixedPostUpdate,
        (
            start_kinematic_moves.after(PhysicsSystems::Prepare).before(PhysicsSystems::StepSimulation),
            finish_kinematic_moves.after(PhysicsSystems::StepSimulation),
        ),
    );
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
    let mass = world.get::<ComputedMass>(body).map_or(0.0, |m| m.value());
    let rotation = world.get::<Rotation>(body).map_or(Quat::IDENTITY, |r| r.0);
    let position = world.get::<Position>(body).map_or(Vec3::ZERO, |p| p.0);
    let center_of_mass = position + rotation * world.get::<ComputedCenterOfMass>(body).map_or(Vec3::ZERO, |c| c.0);
    let inertia = world.get::<ComputedAngularInertia>(body).map(|i| i.principal_angular_inertia_with_local_frame());
    let mut q = world.query::<Forces>();
    let mut forces = q.get_mut(world, body).map_err(|e| format!("its body can't take forces ({e})"))?;
    apply(&mut forces, push, &BodyFrame { mass, rotation, center_of_mass, inertia });
    Ok(())
}

/// What a push needs to know about the body.
struct BodyFrame {
    mass: f32,
    rotation: Quat,
    /// World space.
    center_of_mass: Vec3,
    /// The principal moments of inertia and their axes in the body's space.
    inertia: Option<(Vec3, Quat)>,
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
            let v = explosion_force(body.center_of_mass, center, force, radius, upwards_modifier);
            if v != Vec3::ZERO {
                linear(f, mode, v, None, body.mass);
            }
        }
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
