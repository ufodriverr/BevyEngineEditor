//! Particle systems' Collision ▸ World mode: each particle casts a ray from
//! its last position to its new one against the scene's colliders (the
//! module's layers; triggers are passed through), in the runtime's
//! `ParticleSystems::Collide` step. While playing the rays use avian's live
//! colliders ([`PhysicsQueries`]); while a system is previewed in the editor
//! they use the colliders built from their components ([`ColliderSet`], made
//! once a frame, only when a previewed system collides with the world).
//! About a microsecond per particle: use Planes for thousands of particles.

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::particles::{CollisionMode, ParticleSystem, ParticleSystemState, ParticleSystems, WorldHit};
use editor_runtime::physics_query::{QueryFilter, QueryHit, QueryLayers};
use editor_runtime::project::{GameSettings, PhysicsSettings};

use crate::queries::{ColliderSet, PhysicsQueries};

pub(crate) fn build(app: &mut App) {
    app.add_systems(
        PostUpdate,
        (
            collide_while_playing.run_if(not(in_state(SimulationState::Editing))),
            collide_while_editing.run_if(in_state(SimulationState::Editing)),
        )
            .in_set(ParticleSystems::Collide),
    );
}

fn wants_world(ps: &ParticleSystem) -> bool {
    ps.collision.enabled && ps.collision.mode == CollisionMode::World
}

/// What a system's rays see: its layers (every layer but Ignore Raycast when
/// none are named), no triggers, not its own object.
fn filter_for(owner: Entity, ps: &ParticleSystem, settings: &PhysicsSettings) -> QueryFilter {
    let mut filter = QueryFilter::new().ignore_triggers().excluding([owner]);
    if !ps.collision.collides_with.is_empty() {
        match QueryLayers::named(settings, ps.collision.collides_with.as_slice()) {
            Ok(layers) => filter = filter.with_layers(layers),
            Err(e) => bevy::log::warn_once!("particle system {owner}: Collision ▸ Collides With: {e}"),
        }
    }
    filter
}

fn hit(h: QueryHit) -> WorldHit {
    WorldHit { entity: h.entity, point: h.point, normal: h.normal }
}

fn collide_while_playing(
    queries: PhysicsQueries,
    settings: Option<Res<GameSettings>>,
    mut systems: Query<(Entity, &ParticleSystem, &mut ParticleSystemState)>,
) {
    let defaults = PhysicsSettings::default();
    let physics = settings.as_deref().map_or(&defaults, |s| &s.physics);
    for (entity, ps, mut state) in &mut systems {
        if !wants_world(ps) {
            continue;
        }
        let filter = filter_for(entity, ps, physics);
        state.sim.collide_world(ps, |origin, dir, max| queries.raycast(origin, dir, max, &filter).map(hit));
    }
}

fn collide_while_editing(world: &mut World) {
    let mut q = world.query::<(Entity, &ParticleSystem, &ParticleSystemState)>();
    if !q.iter(world).any(|(_, ps, _)| wants_world(ps)) {
        return;
    }
    let colliders = ColliderSet::from_scene(world, None);
    let physics = world.get_resource::<GameSettings>().map(|s| s.physics.clone()).unwrap_or_default();
    let mut q = world.query::<(Entity, &ParticleSystem, &mut ParticleSystemState)>();
    for (entity, ps, mut state) in q.iter_mut(world) {
        if !wants_world(ps) {
            continue;
        }
        let filter = filter_for(entity, ps, &physics);
        state.sim.collide_world(ps, |origin, dir, max| colliders.raycast(origin, dir, max, &filter).map(hit));
    }
}
