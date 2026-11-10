//! Spins the object and makes it bob up and down (`scripts/spinner.rhai` in Rust).
//!
//! A script is a component (its public fields are the Inspector's fields,
//! saved with the scene) and the systems that act on every object that has it.

use engine::prelude::*;

/// Spins the object around its Y axis and bobs it up and down.
#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct Spinner {
    /// Turning speed around the Y axis, in degrees per second.
    pub degrees_per_second: f32,
    /// Move up and down while spinning.
    pub bob: bool,
    /// How fast it bobs: radians per second of the up-and-down wave.
    pub bob_speed: f32,
    /// How far it bobs above and below where it started, in units.
    pub bob_height: f32,
}

impl Default for Spinner {
    fn default() -> Self {
        Self { degrees_per_second: 90.0, bob: true, bob_speed: 2.0, bob_height: 0.25 }
    }
}

/// Where the object was when the game started: the middle of its bob.
/// Runtime only (`LiveState`): the Inspector shows it while playing, scenes
/// never save it, Stop takes it off.
#[derive(Component, Reflect)]
#[reflect(Component, LiveState)]
pub struct SpinnerStart {
    pub base_y: f32,
}

// Unity's Start(): a system over the objects that have a Spinner but no
// SpinnerStart yet. Why not the other two ways Bevy offers:
// - `Added<Spinner>`: game systems wait for Play, and the scene's Spinners
//   were added while editing. A skipped system keeps its last-run tick and
//   Stop puts the scene back without adding them again, so `Added` would not
//   see them again on the next Play.
// - an `On<Add, Spinner>` observer: observers also run while editing, so it
//   would fire when the scene opens, not when the game starts.
// The missing SpinnerStart is the fact itself: Stop removes everything the
// game added, so every Play (and every Spinner spawned while playing) starts.
#[system(Update)]
fn start_spinners(mut commands: Commands, new: Query<(Entity, &Transform), (With<Spinner>, Without<SpinnerStart>)>) {
    for (entity, transform) in &new {
        commands.entity(entity).insert(SpinnerStart { base_y: transform.translation.y });
    }
}

/// Unity's Update(). `after`: a Spinner that started this frame moves this frame.
#[system(Update, after = start_spinners)]
fn spin(time: Res<Time>, mut spinners: Query<(&Spinner, &SpinnerStart, &mut Transform)>) {
    for (spinner, start, mut transform) in &mut spinners {
        transform.rotate_y(spinner.degrees_per_second.to_radians() * time.delta_secs());
        if spinner.bob {
            let wave = (time.elapsed_secs() * spinner.bob_speed).sin();
            transform.translation.y = start.base_y + wave * spinner.bob_height;
        }
    }
}
