//! Physics demo: a ball you shoot at the pyramid.
//!   Space      launch toward the pyramid (impulse)
//!   W/A/S/D    roll the ball (force)
//!   R          put the ball back
//! Needs a RigidBody3d and a Collider3d on the same object.

use engine::prelude::*;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct Launcher {
    /// Where it started: R puts it back here.
    #[reflect(ignore)]
    home: Vec3,
    /// Collisions so far.
    #[reflect(ignore)]
    hits: u32,
}

#[system(Update)]
fn start_launcher(mut balls: Query<(&mut Launcher, &Transform), Added<Launcher>>) {
    for (mut ball, transform) in &mut balls {
        *ball = Launcher { home: transform.translation, hits: 0 };
    }
}

/// Raycast straight down for the ground, past the ball's own collider, once
/// physics has the colliders: the system waits for `physics_ready`, and
/// `Added` still sees the balls that started while it waited.
#[system(Update, run_if = physics_ready)]
fn report_ground(physics: PhysicsQueries, names: Query<NameOrEntity>, balls: Query<(Entity, &Transform), Added<Launcher>>) {
    for (ball, transform) in &balls {
        if let Some(hit) = physics.raycast(transform.translation, Vec3::NEG_Y, 10.0, &QueryFilter::new().excluding([ball]))
            && let Ok(ground) = names.get(hit.entity)
        {
            info!("ground '{ground}' is {} below, normal {}", hit.distance, hit.normal);
        }
    }
}

/// The keys. `Forces` is the body's velocity, forces and impulses (Unity's Rigidbody).
#[system(Update, after = start_launcher)]
fn control_ball(
    keys: Res<ButtonInput<KeyCode>>,
    objects: SceneObjects,
    targets: Query<&GlobalTransform>,
    mut balls: Query<(&Launcher, &mut Transform, Forces)>,
) {
    for (ball, mut transform, mut forces) in &mut balls {
        if keys.just_pressed(KeyCode::Space) {
            let target = objects.find("Crate 1-1").and_then(|target| targets.get(target).ok());
            let dir = target.map_or(Vec3::NEG_Z, |at| (at.translation() - transform.translation).normalize_or_zero());
            info!("launch! velocity before: {}", forces.linear_velocity());
            forces.apply_linear_impulse(dir * 60.0 + Vec3::Y * 8.0);
        }
        let roll = Vec3::new(keys.axis(KeyCode::KeyA, KeyCode::KeyD), 0.0, keys.axis(KeyCode::KeyW, KeyCode::KeyS));
        if roll != Vec3::ZERO {
            forces.apply_force(roll * 40.0);
        }
        if keys.just_pressed(KeyCode::KeyR) {
            transform.translation = ball.home;
            *forces.linear_velocity_mut() = Vec3::ZERO;
            *forces.angular_velocity_mut() = Vec3::ZERO;
        }
    }
}

/// Unity's OnCollisionEnter (a sensor's overlap is a TriggerEnter instead).
#[observer]
fn count_hits(hit: On<CollisionEnter>, mut balls: Query<(&mut Launcher, &LinearVelocity)>, names: Query<NameOrEntity>) {
    let (Ok((mut ball, velocity)), Ok(other)) = (balls.get_mut(hit.entity), names.get(hit.other)) else { return };
    ball.hits += 1;
    info!("hit '{other}' ({} hits so far), speed {}", ball.hits, velocity.length());
}
