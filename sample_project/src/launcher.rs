//! Physics demo: a ball you shoot at the pyramid (`scripts/launcher.rhai` in Rust).
//!   Space      launch toward the pyramid (impulse)
//!   W/A/S/D    roll the ball (force)
//!   R          put the ball back
//! Needs a RigidBody3d and a Collider3d on the same object.

use engine::avian3d::prelude::{CollisionStart, Forces, LinearVelocity, ReadRigidBodyForces, Sensor, WriteRigidBodyForces};
use engine::prelude::*;

/// The ball: launch, roll and reset it with the keys.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct Launcher;

/// Runtime only.
#[derive(Component, Reflect)]
#[reflect(Component, LiveState)]
pub struct LauncherState {
    /// Where it started: R puts it back here.
    pub home: Vec3,
    /// Collisions so far.
    pub hits: u32,
    /// Colliders exist from the first physics step on: look for the ground a moment after the start.
    pub ground_check: Timer,
}

/// What Space aims at.
const TARGET: &str = "Crate 1-1";
/// The launch's push toward the target, and up (N·s).
const LAUNCH_IMPULSE: f32 = 60.0;
const LAUNCH_LIFT: f32 = 8.0;
/// W/A/S/D's push (N).
const ROLL_FORCE: f32 = 40.0;
const GROUND_CHECK_DELAY: f32 = 0.25;
const GROUND_CHECK_DISTANCE: f32 = 10.0;

/// Start: see spinner.rs.
#[system(Update)]
fn start_launchers(mut commands: Commands, new: Query<(Entity, &Transform), (With<Launcher>, Without<LauncherState>)>) {
    for (ball, transform) in &new {
        commands.entity(ball).insert(LauncherState {
            home: transform.translation,
            hits: 0,
            ground_check: Timer::from_seconds(GROUND_CHECK_DELAY, TimerMode::Once),
        });
    }
}

/// Raycast straight down for the ground, ignoring the ball's own collider.
#[system(Update, after = start_launchers)]
fn report_ground(
    time: Res<Time>,
    physics: PhysicsQueries,
    names: Query<NameOrEntity>,
    mut balls: Query<(Entity, &Transform, &mut LauncherState)>,
) {
    for (ball, transform, mut state) in &mut balls {
        if !state.ground_check.tick(time.delta()).just_finished() {
            continue;
        }
        let filter = QueryFilter::new().excluding([ball]);
        if let Some(hit) = physics.raycast(transform.translation, Vec3::NEG_Y, GROUND_CHECK_DISTANCE, &filter)
            && let Ok(ground) = names.get(hit.entity)
        {
            info!("ground '{ground}' is {} below, normal {}", hit.distance, hit.normal);
        }
    }
}

/// The keys. `Forces` is avian's handle on a body's velocity, forces and impulses.
#[system(Update, after = start_launchers)]
fn control_ball(
    keys: Res<ButtonInput<KeyCode>>,
    targets: Query<(&Name, &Transform), Without<Launcher>>,
    mut balls: Query<(&LauncherState, &mut Transform, Forces), With<Launcher>>,
) {
    for (state, mut transform, mut forces) in &mut balls {
        if keys.just_pressed(KeyCode::Space) {
            let target = targets.iter().find(|(name, _)| name.as_str() == TARGET);
            let dir = target.map_or(Vec3::NEG_Z, |(_, at)| (at.translation - transform.translation).normalize_or_zero());
            info!("launch! velocity before: {}", forces.linear_velocity());
            forces.apply_linear_impulse(dir * LAUNCH_IMPULSE + Vec3::Y * LAUNCH_LIFT);
        }
        let roll = Vec3::new(axis(&keys, KeyCode::KeyA, KeyCode::KeyD), 0.0, axis(&keys, KeyCode::KeyW, KeyCode::KeyS));
        if roll != Vec3::ZERO {
            forces.apply_force(roll * ROLL_FORCE);
        }
        if keys.just_pressed(KeyCode::KeyR) {
            transform.translation = state.home;
            *forces.linear_velocity_mut() = Vec3::ZERO;
            *forces.angular_velocity_mut() = Vec3::ZERO;
        }
    }
}

/// Unity's OnCollisionEnter: this body started touching another collider
/// (one of a trigger's sensors is a trigger, not a collision).
#[observer]
fn count_hits(
    hit: On<CollisionStart>,
    sensors: Query<(), With<Sensor>>,
    mut balls: Query<(&mut LauncherState, &LinearVelocity), With<Launcher>>,
    names: Query<NameOrEntity>,
) {
    if sensors.contains(hit.collider1) || sensors.contains(hit.collider2) {
        return;
    }
    let Ok((mut state, velocity)) = balls.get_mut(hit.body1.unwrap_or(hit.collider1)) else { return };
    let Ok(other) = names.get(hit.body2.unwrap_or(hit.collider2)) else { return };
    state.hits += 1;
    info!("hit '{other}' ({} hits so far), speed {}", state.hits, velocity.0.length());
}

/// -1, 0 or +1 from two keys (the Rhai `axis("A", "D")`).
fn axis(keys: &ButtonInput<KeyCode>, negative: KeyCode, positive: KeyCode) -> f32 {
    (keys.pressed(positive) as i8 - keys.pressed(negative) as i8) as f32
}
