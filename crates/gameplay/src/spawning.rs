//! [`Lifetime`] and [`Spawner`]. What a spawner makes is instantiated by
//! `editor_runtime::instantiate`, the code Rust games and scripts use too.

use bevy::prelude::*;
use editor_runtime::instantiate::{InPool, Instantiate, InstantiateSource, ObjectPools, PooledBy, instantiate};
use editor_runtime::{Mover, SimulationState};

use crate::Rng;

/// Despawns the entity (and its children) after `seconds` of play time. On
/// an object from an `ObjectPool` it releases the object to its pool instead
/// (and counts from zero again when the object is taken).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Lifetime {
    pub seconds: f32,
}

impl Default for Lifetime {
    fn default() -> Self {
        Self { seconds: 5.0 }
    }
}

/// Runtime: play time an entity with a [`Lifetime`] has lived.
#[derive(Component, Default)]
pub struct LifetimeAge(pub f32);

/// Spawns copies of something at the entity's position on an interval while playing.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Spawner {
    /// What to spawn: a primitive ("cube", "sphere", "capsule"…), a model
    /// ("models/crate.glb") or a prefab scene file ("prefabs/coin.scn.ron").
    #[reflect(@editor_runtime::AssetField::ModelOrPrefab)]
    pub prefab: String,
    /// Seconds between spawns.
    pub interval: f32,
    /// How many to spawn in total (0 = no limit).
    pub count: u32,
    /// Spawn one immediately when Play starts (otherwise after the first interval).
    pub spawn_on_start: bool,
    /// Random offset (radius, world units) around the spawner.
    pub random_radius: f32,
    /// Velocity given to spawned objects (adds a `Mover`). Zero = static.
    pub velocity: Vec3,
    /// Give spawned objects a `Lifetime` (seconds, 0 = live forever).
    pub lifetime: f32,
    /// Colour of spawned primitives.
    pub color: Color,
    /// Uniform scale of spawned objects.
    pub scale: f32,
    /// `Name` given to spawned objects (scripts find them with `find_all(name)`). Empty = automatic.
    pub name: String,
}

impl Default for Spawner {
    fn default() -> Self {
        Self {
            prefab: "sphere".into(),
            interval: 1.0,
            count: 0,
            spawn_on_start: true,
            random_radius: 0.0,
            velocity: Vec3::ZERO,
            lifetime: 5.0,
            color: Color::srgb(0.9, 0.9, 0.9),
            scale: 1.0,
            name: String::new(),
        }
    }
}

/// Runtime state of a [`Spawner`].
#[derive(Component)]
pub struct SpawnerState {
    timer: f32,
    spawned: u32,
    rng: Rng,
}

struct SpawnRequest {
    spawner: Entity,
    prefab: String,
    position: Vec3,
    rotation: Quat,
    velocity: Vec3,
    lifetime: f32,
    color: Color,
    scale: f32,
    name: String,
}

#[derive(Resource, Default)]
struct SpawnQueue {
    requests: Vec<SpawnRequest>,
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<SpawnQueue>()
        .add_observer(restart_lifetime)
        .add_systems(
            Update,
            (tick_lifetimes, tick_spawners, process_spawn_queue).chain().run_if(in_state(SimulationState::Playing)),
        )
        .add_systems(OnEnter(SimulationState::Editing), clear_spawn_state);
}

fn tick_lifetimes(
    time: Res<Time>,
    mut commands: Commands,
    mut pools: ObjectPools,
    mut q: Query<(Entity, &Lifetime, Option<&mut LifetimeAge>, Has<PooledBy>), Without<InPool>>,
) {
    let dt = time.delta_secs();
    for (e, lifetime, age, pooled) in &mut q {
        match age {
            Some(mut age) => {
                age.0 += dt;
                if age.0 >= lifetime.seconds {
                    if !pooled {
                        commands.entity(e).try_despawn();
                    } else if let Err(err) = pools.release(e) {
                        warn_once!("Lifetime: {err}");
                    }
                }
            }
            None => {
                commands.entity(e).insert(LifetimeAge(dt));
            }
        }
    }
}

fn tick_spawners(
    time: Res<Time>,
    mut commands: Commands,
    mut queue: ResMut<SpawnQueue>,
    mut q: Query<(Entity, &Spawner, &GlobalTransform, Option<&mut SpawnerState>)>,
) {
    let dt = time.delta_secs();
    for (entity, spawner, xf, state) in &mut q {
        let Some(mut state) = state else {
            commands.entity(entity).insert(SpawnerState {
                timer: if spawner.spawn_on_start { spawner.interval.max(0.01) } else { 0.0 },
                spawned: 0,
                rng: Rng::new(entity.to_bits() ^ 0xA5A5),
            });
            continue;
        };
        if spawner.prefab.trim().is_empty() || (spawner.count > 0 && state.spawned >= spawner.count) {
            continue;
        }
        state.timer += dt;
        let interval = spawner.interval.max(0.01);
        // At most a few per frame, so a tiny interval can't flood the world.
        let mut budget = 16;
        while state.timer >= interval && budget > 0 && (spawner.count == 0 || state.spawned < spawner.count) {
            state.timer -= interval;
            state.spawned += 1;
            budget -= 1;
            let mut offset = Vec3::ZERO;
            if spawner.random_radius > 0.0 {
                offset = state.rng.in_unit_sphere() * spawner.random_radius;
            }
            queue.requests.push(SpawnRequest {
                spawner: entity,
                prefab: spawner.prefab.trim().to_string(),
                position: xf.translation() + offset,
                rotation: xf.rotation(),
                velocity: spawner.velocity,
                lifetime: spawner.lifetime,
                color: spawner.color,
                scale: spawner.scale,
                name: spawner.name.trim().to_string(),
            });
        }
        if budget == 0 {
            state.timer = state.timer.min(interval);
        }
    }
}

/// A pooled object was taken again: its lifetime starts over.
fn restart_lifetime(ev: On<Remove, InPool>, ages: Query<(), With<LifetimeAge>>, mut commands: Commands) {
    if ages.contains(ev.entity) {
        commands.entity(ev.entity).try_remove::<LifetimeAge>();
    }
}

/// The instantiate request for a spawn. A primitive or a model is named
/// "<Kind> (spawned)" and a prefab's root keeps its name from the file,
/// unless the spawner gives a name.
fn instantiate_request(req: &SpawnRequest) -> Result<Instantiate, String> {
    let mut out = Instantiate::parse(&req.prefab)?
        .with_transform(Transform { translation: req.position, rotation: req.rotation, scale: Vec3::splat(req.scale) })
        .with_color(req.color);
    out.name = match (&out.source, req.name.is_empty()) {
        (_, false) => Some(req.name.clone()),
        (InstantiateSource::Prefab(_), true) => None,
        (source, true) => Some(format!("{} (spawned)", source.default_name())),
    };
    Ok(out)
}

/// Exclusive: instantiating prefabs needs the whole world.
fn process_spawn_queue(world: &mut World) {
    let requests = std::mem::take(&mut world.resource_mut::<SpawnQueue>().requests);
    for req in requests {
        let root = match instantiate_request(&req).and_then(|r| instantiate(world, &r)) {
            Ok(root) => root,
            Err(err) => {
                let name = world.get::<Name>(req.spawner).map(|n| n.as_str().to_string()).unwrap_or_default();
                warn_once!("Spawner '{name}': {err}");
                continue;
            }
        };
        let mut ec = world.entity_mut(root);
        if req.velocity != Vec3::ZERO {
            ec.insert(Mover { velocity: req.velocity });
        }
        if req.lifetime > 0.0 {
            ec.insert(Lifetime { seconds: req.lifetime });
        }
    }
}

fn clear_spawn_state(
    mut commands: Commands,
    mut queue: ResMut<SpawnQueue>,
    spawners: Query<Entity, With<SpawnerState>>,
    ages: Query<Entity, With<LifetimeAge>>,
) {
    queue.requests.clear();
    for e in &spawners {
        commands.entity(e).remove::<SpawnerState>();
    }
    for e in &ages {
        commands.entity(e).remove::<LifetimeAge>();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(prefab: &str, name: &str) -> SpawnRequest {
        SpawnRequest {
            spawner: Entity::PLACEHOLDER,
            prefab: prefab.into(),
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            lifetime: 0.0,
            color: Color::WHITE,
            scale: 2.0,
            name: name.into(),
        }
    }

    #[test]
    fn spawns_become_instantiate_requests() {
        let r = instantiate_request(&request("cube", "")).unwrap();
        assert_eq!(r.name.as_deref(), Some("Cube (spawned)"));
        assert_eq!(r.transform.translation, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(r.transform.scale, Vec3::splat(2.0));
        assert_eq!(r.color, Some(Color::WHITE));
        let r = instantiate_request(&request("prefabs/coin.scn.ron", "")).unwrap();
        assert_eq!(r.source, InstantiateSource::Prefab("prefabs/coin.scn.ron".into()));
        assert_eq!(r.name, None, "a prefab keeps its own name");
        assert_eq!(instantiate_request(&request("prefabs/coin.scn.ron", "Coin")).unwrap().name.as_deref(), Some("Coin"));
        assert!(instantiate_request(&request("nonsense", "")).is_err());
    }
}
