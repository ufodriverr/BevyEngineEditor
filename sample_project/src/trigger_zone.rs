//! Physics demo: a sensor (Collider3d with `sensor: true`) that reports what
//! passes through it (`scripts/trigger_zone.rhai` in Rust).

use engine::avian3d::prelude::CollisionStart;
use engine::prelude::*;

/// Put it on the object with the sensor collider.
#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct TriggerZone;

/// Unity's OnTriggerEnter. Physics sends `CollisionStart` once for each side
/// of a new contact; `collider1` is that side, so this is the zone's own.
#[observer]
fn report_entering(entered: On<CollisionStart>, zones: Query<(), With<TriggerZone>>, names: Query<NameOrEntity>) {
    if !zones.contains(entered.collider1) {
        return;
    }
    // What came in: its rigid body, or the collider itself when it has none.
    if let Ok(other) = names.get(entered.body2.unwrap_or(entered.collider2)) {
        info!("'{other}' entered the trigger zone");
    }
}
