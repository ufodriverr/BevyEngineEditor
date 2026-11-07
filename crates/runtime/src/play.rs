//! Simulation state and the built-in behaviours that run while playing.

use bevy::prelude::*;

use crate::components::*;

/// Whether the game simulation is running.
///
/// The editor starts in `Editing`; a standalone game (the player) goes straight to `Playing`.
#[derive(States, Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect)]
pub enum SimulationState {
    #[default]
    Editing,
    Playing,
    Paused,
}

/// Run condition: the simulation is running (not editing, not paused).
pub fn is_playing(state: Res<State<SimulationState>>) -> bool {
    *state.get() == SimulationState::Playing
}

/// Project Settings ▸ Time: the fixed timestep always, the time scale only
/// while playing (the editor itself runs at real speed).
pub fn apply_time_settings(
    settings: Option<Res<crate::project::GameSettings>>,
    state: Option<Res<State<SimulationState>>>,
    mut fixed: ResMut<Time<Fixed>>,
    mut virt: ResMut<Time<Virtual>>,
) {
    let Some(settings) = settings else { return };
    if !settings.is_changed() && !state.as_ref().is_some_and(|s| s.is_changed()) {
        return;
    }
    let step = settings.time.fixed_timestep.clamp(0.0005, 1.0);
    if (fixed.timestep().as_secs_f64() - step).abs() > 1e-9 {
        fixed.set_timestep_seconds(step);
    }
    let playing = state.is_none_or(|s| *s.get() == SimulationState::Playing);
    let speed = if playing { settings.time.time_scale.clamp(0.0, 100.0) as f32 } else { 1.0 };
    if virt.relative_speed() != speed {
        virt.set_relative_speed(speed);
    }
}

pub fn pause_virtual_time_on_pause(mut time: ResMut<Time<Virtual>>) {
    time.pause();
}

pub fn unpause_virtual_time(mut time: ResMut<Time<Virtual>>) {
    time.unpause();
}

pub fn record_oscillator_origins(
    mut commands: Commands,
    q: Query<(Entity, &Transform), (With<Oscillator>, Without<OscillatorOrigin>)>,
) {
    for (e, t) in &q {
        commands.entity(e).insert(OscillatorOrigin(t.translation));
    }
}

pub fn clear_oscillator_origins(mut commands: Commands, q: Query<Entity, With<OscillatorOrigin>>) {
    for e in &q {
        commands.entity(e).remove::<OscillatorOrigin>();
    }
}

pub fn run_rotators(time: Res<Time>, mut q: Query<(&Rotator, &mut Transform)>) {
    for (r, mut t) in &mut q {
        let axis = r.axis.try_normalize().unwrap_or(Vec3::Y);
        t.rotate(Quat::from_axis_angle(axis, r.degrees_per_second.to_radians() * time.delta_secs()));
    }
}

pub fn run_oscillators(time: Res<Time>, mut q: Query<(&Oscillator, &OscillatorOrigin, &mut Transform)>) {
    let t_now = time.elapsed_secs();
    for (o, origin, mut t) in &mut q {
        let axis = o.axis.try_normalize().unwrap_or(Vec3::Y);
        let offset = (t_now * o.frequency_hz * std::f32::consts::TAU).sin() * o.amplitude;
        t.translation = origin.0 + axis * offset;
    }
}

pub fn run_movers(time: Res<Time>, mut q: Query<(&Mover, &mut Transform)>) {
    for (m, mut t) in &mut q {
        t.translation += m.velocity * time.delta_secs();
    }
}

pub fn run_keyboard_controllers(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut q: Query<(&KeyboardController, &mut Transform)>,
) {
    let mut dir = Vec3::ZERO;
    if keys.any_pressed([KeyCode::KeyW, KeyCode::ArrowUp]) {
        dir.z -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyS, KeyCode::ArrowDown]) {
        dir.z += 1.0;
    }
    if keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]) {
        dir.x -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]) {
        dir.x += 1.0;
    }
    let mut vertical = 0.0;
    if keys.any_pressed([KeyCode::Space, KeyCode::KeyE]) {
        vertical += 1.0;
    }
    if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::KeyQ]) {
        vertical -= 1.0;
    }
    for (c, mut t) in &mut q {
        let mut d = dir;
        if c.allow_vertical {
            d.y = vertical;
        }
        if d == Vec3::ZERO {
            continue;
        }
        let d = d.normalize();
        t.translation += d * c.speed * time.delta_secs();
        let flat = Vec3::new(d.x, 0.0, d.z);
        if c.face_movement && flat.length_squared() > 1e-4 {
            let target = t.translation + flat;
            t.look_at(target, Vec3::Y);
        }
    }
}

pub fn run_follow_targets(
    time: Res<Time>,
    targets: Query<(&Name, &GlobalTransform)>,
    mut q: Query<(&FollowTarget, &mut Transform)>,
) {
    for (f, mut t) in &mut q {
        if f.target.is_empty() {
            continue;
        }
        let Some((_, target)) = targets.iter().find(|(n, _)| n.as_str() == f.target) else {
            continue;
        };
        let target_pos = target.translation();
        let desired = target_pos + f.offset;
        if f.smoothing > 0.0 {
            let k = 1.0 - (-f.smoothing * time.delta_secs()).exp();
            t.translation = t.translation.lerp(desired, k);
        } else {
            t.translation = desired;
        }
        if f.look_at && (target_pos - t.translation).length_squared() > 1e-6 {
            t.look_at(target_pos, Vec3::Y);
        }
    }
}
