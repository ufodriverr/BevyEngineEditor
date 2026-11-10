//! Time of day: turns the sun (`scripts/time_of_day.rhai` in Rust). The
//! procedural sky (and the light and reflections it gives the scene) follows
//! the sun on its own; see docs/LIGHTING.md. Put it on the scene's
//! directional light.

use engine::prelude::*;

/// Turns this object (the sun) around its X axis.
#[derive(Component, Reflect)]
#[reflect(Component, Default)]
pub struct TimeOfDay {
    /// How fast the sun turns, in degrees per second (a whole day takes 360 / this seconds).
    pub degrees_per_second: f32,
}

impl Default for TimeOfDay {
    fn default() -> Self {
        Self { degrees_per_second: 6.0 }
    }
}

#[system(Update)]
fn turn_sun(time: Res<Time>, mut suns: Query<(&TimeOfDay, &mut Transform)>) {
    for (sun, mut transform) in &mut suns {
        transform.rotate_x(sun.degrees_per_second.to_radians() * time.delta_secs());
    }
}
