//! Physics demo: a sensor (Collider3d with `sensor: true`) that reports what passes through it.

use engine::prelude::*;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
pub struct TriggerZone;

/// Unity's OnTriggerEnter. Both sides hear it: here only the zone answers.
#[observer]
fn report_entering(hit: On<TriggerEnter>, zones: Query<(), With<TriggerZone>>, names: Query<NameOrEntity>) {
    if zones.contains(hit.entity)
        && let Ok(other) = names.get(hit.other)
    {
        info!("'{other}' entered the trigger zone");
    }
}
