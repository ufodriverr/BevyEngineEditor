//! Spins the object and makes it bob up and down.
//!
//! A script is a component plus the systems that act on every object that has it.
//! - The component's `pub` fields are its Inspector fields, saved with the scene;
//!   `Default` gives a new component its values.
//! - Start (Unity's `Start`) is a system over `Added<Spinner>`: at every Play it
//!   sees each Spinner once, at the first frame (and one spawned later, once).
//! - Update is a plain `#[system(Update)]`, every frame while playing.
//!   `after = start_spinner`: a Spinner that starts this frame also moves this frame.
//! - Runtime state is a private `#[reflect(ignore)]` field (`base_y`), Unity's
//!   `private float baseY`: hidden in the Inspector, never saved. Stop doesn't
//!   reset it, so Start sets it at every Play (every script here does the same).

use engine::prelude::*;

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
    /// Where it was at Start: the middle of its bob.
    #[reflect(ignore)]
    base_y: f32,
}

impl Default for Spinner {
    fn default() -> Self {
        Self { degrees_per_second: 90.0, bob: true, bob_speed: 2.0, bob_height: 0.25, base_y: 0.0 }
    }
}

/// Start.
#[system(Update)]
fn start_spinner(mut spinners: Query<(&mut Spinner, &Transform), Added<Spinner>>) {
    for (mut spinner, transform) in &mut spinners {
        spinner.base_y = transform.translation.y;
    }
}

/// Update.
#[system(Update, after = start_spinner)]
fn spin(time: Res<Time>, mut spinners: Query<(&Spinner, &mut Transform)>) {
    for (spinner, mut transform) in &mut spinners {
        transform.rotate_y(spinner.degrees_per_second.to_radians() * time.delta_secs());
        if spinner.bob {
            transform.translation.y = spinner.base_y + (time.elapsed_secs() * spinner.bob_speed).sin() * spinner.bob_height;
        }
    }
}
