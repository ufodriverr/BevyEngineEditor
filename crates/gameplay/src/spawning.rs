//! [`Lifetime`] and [`Spawner`].

use std::collections::HashMap;
use std::path::PathBuf;

use bevy::ecs::entity::EntityHashMap;
use bevy::prelude::*;
use editor_runtime::scene::{parse_scene, spawn_dynamic_world};
use editor_runtime::{GltfModel, MaterialSpec, MeshPrimitive, Mover, SimulationState};

use crate::Rng;

/// Despawns the entity (and its children) after `seconds` of play time.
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
    /// Prefab scene files, read once.
    prefab_text: HashMap<String, Result<String, String>>,
    assets_dir: PathBuf,
}

pub(crate) fn build(app: &mut App, assets_dir: PathBuf) {
    app.insert_resource(SpawnQueue { assets_dir, ..default() })
        .add_systems(
            Update,
            (tick_lifetimes, tick_spawners, process_spawn_queue).chain().run_if(in_state(SimulationState::Playing)),
        )
        .add_systems(OnEnter(SimulationState::Editing), clear_spawn_state);
}

fn tick_lifetimes(time: Res<Time>, mut commands: Commands, mut q: Query<(Entity, &Lifetime, Option<&mut LifetimeAge>)>) {
    let dt = time.delta_secs();
    for (e, lifetime, age) in &mut q {
        match age {
            Some(mut age) => {
                age.0 += dt;
                if age.0 >= lifetime.seconds {
                    commands.entity(e).try_despawn();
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

/// Exclusive: spawning prefab scenes needs the whole world.
fn process_spawn_queue(world: &mut World) {
    let requests = std::mem::take(&mut world.resource_mut::<SpawnQueue>().requests);
    for req in requests {
        let roots = match spawn_one(world, &req) {
            Ok(roots) => roots,
            Err(err) => {
                let name = world.get::<Name>(req.spawner).map(|n| n.as_str().to_string()).unwrap_or_default();
                warn_once!("Spawner '{name}': {err}");
                continue;
            }
        };
        for root in roots {
            let mut ec = world.entity_mut(root);
            if !req.name.is_empty() {
                ec.insert(Name::new(req.name.clone()));
            }
            if req.scale != 1.0
                && let Some(mut t) = ec.get_mut::<Transform>()
            {
                t.scale *= req.scale;
            }
            if req.velocity != Vec3::ZERO {
                ec.insert(Mover { velocity: req.velocity });
            }
            if req.lifetime > 0.0 {
                ec.insert(Lifetime { seconds: req.lifetime });
            }
        }
    }
}

fn spawn_one(world: &mut World, req: &SpawnRequest) -> Result<Vec<Entity>, String> {
    let lower = req.prefab.to_ascii_lowercase();
    let base_name = req.prefab.rsplit(['/', '\\']).next().unwrap_or(&req.prefab).to_string();
    if let Some(p) = MeshPrimitive::from_name(&lower) {
        let e = world
            .spawn((
                Name::new(format!("{} (spawned)", p.kind_name())),
                Transform::from_translation(req.position).with_rotation(req.rotation),
                Visibility::default(),
                p,
                MaterialSpec::with_color(req.color),
            ))
            .id();
        return Ok(vec![e]);
    }
    if lower.ends_with(".glb") || lower.ends_with(".gltf") {
        let e = world
            .spawn((
                Name::new(format!("{base_name} (spawned)")),
                Transform::from_translation(req.position).with_rotation(req.rotation),
                Visibility::default(),
                GltfModel { path: req.prefab.clone(), scene: 0 },
            ))
            .id();
        return Ok(vec![e]);
    }
    if lower.ends_with(".ron") {
        let text = {
            let mut queue = world.resource_mut::<SpawnQueue>();
            let path = queue.assets_dir.join(&req.prefab);
            queue
                .prefab_text
                .entry(req.prefab.clone())
                .or_insert_with(|| std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display())))
                .clone()?
        };
        let scene = parse_scene(world, &text)?;
        let pairs = spawn_dynamic_world(world, &scene, &EntityHashMap::default())?;
        // Move the prefab's root entities to the spawn point.
        let mut roots = Vec::new();
        for (_, e) in pairs {
            if world.get::<ChildOf>(e).is_some() {
                continue;
            }
            if let Some(mut t) = world.get_mut::<Transform>(e) {
                t.translation += req.position;
            }
            roots.push(e);
        }
        return Ok(roots);
    }
    Err(format!("don't know how to spawn '{}' (use a primitive name, a .glb or a .scn.ron)", req.prefab))
}

fn clear_spawn_state(
    mut commands: Commands,
    mut queue: ResMut<SpawnQueue>,
    spawners: Query<Entity, With<SpawnerState>>,
    ages: Query<Entity, With<LifetimeAge>>,
) {
    queue.requests.clear();
    // Prefab files may have been edited while stopped.
    queue.prefab_text.clear();
    for e in &spawners {
        commands.entity(e).remove::<SpawnerState>();
    }
    for e in &ages {
        commands.entity(e).remove::<LifetimeAge>();
    }
}
