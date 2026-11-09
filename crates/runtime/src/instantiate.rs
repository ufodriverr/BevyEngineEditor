//! Instantiate from Rust and scripts (Unity's `Object.Instantiate`) and
//! object pools (Unity's `ObjectPool<T>`).
//!
//! One code path spawns what a kind names: an empty object, a primitive
//! ("cube"), a model ("models/tree.glb") or a prefab
//! ("prefabs/spark.scn.ron"). Rust games use [`InstantiateCommandsExt`]
//! (`commands.instantiate(..)`), [`ObjectPools`] or the `World` functions
//! ([`instantiate`], [`pool_get`], [`pool_release`]); the `Spawner`
//! component and scripts' `instantiate(..)` / `pool_get(..)` call the same
//! functions.
//!
//! A prefab is copied, as Unity's Instantiate does in a running game: the
//! file's objects are spawned at once (the file is read and parsed once per
//! Play session, see [`PrefabCache`]) and the returned entity is the file's
//! root object itself, with all its components and children. (A prefab
//! *instance* placed in the editor stays linked to its file instead, see
//! `Prefab`.) A model's parts load in the background; [`Instantiated`] says
//! when an object is complete.
//!
//! An [`ObjectPool`] keeps released objects for reuse instead of despawning
//! them: [`pool_get`] takes one (or makes one), [`pool_release`] hides it
//! ([`Visibility::Hidden`]) and marks it [`InPool`]. The engine's own
//! components respect that mark (a `Lifetime` releases a pooled object
//! instead of despawning it and starts again when it is taken; a trail
//! restarts); a game's systems can filter `Without<InPool>`.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

use bevy::ecs::entity::EntityHashMap;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::world_serialization::{DynamicWorld, WorldInstanceReady};

use crate::components::{GltfModel, MaterialSpec, MeshPrimitive};
use crate::play::SimulationState;
use crate::retarget::ModelAssetsDir;
use crate::scene::{SceneAppExt, parse_scene, rebuild_children};

/// What to instantiate.
#[derive(Clone, Debug, PartialEq)]
pub enum InstantiateSource {
    /// An empty object (a Transform).
    Empty,
    /// A primitive mesh with its own material.
    Primitive(MeshPrimitive),
    /// A glTF / GLB model (path relative to the assets folder).
    Model(String),
    /// A prefab: a scene file (path relative to the assets folder), copied.
    Prefab(String),
}

impl InstantiateSource {
    /// "empty", a primitive name ("cube", "sphere", "plane", "cylinder",
    /// "capsule", "cone", "torus"), a model path (.glb / .gltf) or a prefab
    /// path (.scn.ron).
    pub fn parse(kind: &str) -> Result<Self, String> {
        let kind = kind.trim();
        let lower = kind.to_ascii_lowercase();
        if lower.is_empty() {
            return Err("nothing to instantiate: the kind is empty".into());
        }
        if lower == "empty" {
            return Ok(Self::Empty);
        }
        if let Some(p) = MeshPrimitive::from_name(&lower) {
            return Ok(Self::Primitive(p));
        }
        let path = kind.replace('\\', "/");
        if lower.ends_with(".glb") || lower.ends_with(".gltf") {
            return Ok(Self::Model(path));
        }
        if lower.ends_with(".scn.ron") {
            return Ok(Self::Prefab(path));
        }
        Err(format!(
            "don't know how to instantiate '{kind}': use empty, a primitive (cube, sphere, plane, cylinder, capsule, cone, torus), a model (.glb / .gltf) or a prefab (.scn.ron)"
        ))
    }

    /// The name a new object gets: the primitive's ("Cube"), the file's
    /// ("tree" for models/tree.glb), or "Empty".
    pub fn default_name(&self) -> String {
        match self {
            Self::Empty => "Empty".into(),
            Self::Primitive(p) => p.kind_name().into(),
            Self::Model(path) | Self::Prefab(path) => file_stem(path),
        }
    }
}

fn file_stem(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let lower = file.to_ascii_lowercase();
    for ext in [".scn.ron", ".glb", ".gltf"] {
        if lower.ends_with(ext) {
            return file[..file.len() - ext.len()].to_string();
        }
    }
    file.to_string()
}

/// A request to instantiate something.
#[derive(Clone, Debug, PartialEq)]
pub struct Instantiate {
    pub source: InstantiateSource,
    /// Where the new object goes. The position replaces the prefab root's;
    /// the rotation and scale apply on top of the root's own (identity keeps
    /// the prefab as it was saved). Local to `parent` when there is one.
    pub transform: Transform,
    /// The new object's name. `None`: a prefab's root keeps its name from
    /// the file, anything else is named after its source.
    pub name: Option<String>,
    /// A primitive's colour. `None`: the default material's.
    pub color: Option<Color>,
    /// Put the new object under this one.
    pub parent: Option<Entity>,
}

impl Instantiate {
    pub fn new(source: InstantiateSource) -> Self {
        Self { source, transform: Transform::IDENTITY, name: None, color: None, parent: None }
    }

    /// [`InstantiateSource::parse`] the kind.
    pub fn parse(kind: &str) -> Result<Self, String> {
        InstantiateSource::parse(kind).map(Self::new)
    }

    /// At this position (rotation and scale as they are).
    pub fn at(mut self, position: Vec3) -> Self {
        self.transform.translation = position;
        self
    }

    pub fn with_transform(mut self, transform: Transform) -> Self {
        self.transform = transform;
        self
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn with_parent(mut self, parent: Entity) -> Self {
        self.parent = Some(parent);
        self
    }
}

/// Sent when an instantiated object is complete: at once for empties,
/// primitives, prefabs and pool objects, when its parts have spawned for a
/// model (they load in the background).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instantiated {
    pub root: Entity,
}

/// Runtime marker: an instantiated model whose parts are still loading.
#[derive(Component, Clone, Copy, Debug)]
pub struct AwaitingModel;

/// Prefab files read for instantiating, parsed once each (cleared when the
/// editor's Play stops, so edited files are read again).
#[derive(Resource, Default)]
pub struct PrefabCache {
    scenes: HashMap<String, Result<Arc<DynamicWorld>, String>>,
}

impl PrefabCache {
    pub fn clear(&mut self) {
        self.scenes.clear();
    }
}

/// The parsed prefab file at `path` (relative to the assets folder).
fn prefab_scene(world: &mut World, path: &str) -> Result<Arc<DynamicWorld>, String> {
    if let Some(found) = world.get_resource::<PrefabCache>().and_then(|c| c.scenes.get(path)) {
        return found.clone();
    }
    let loaded = match world.get_resource::<ModelAssetsDir>().map(|d| d.0.join(path)) {
        None => Err("the project's assets folder is not known (ModelAssetsDir; the gameplay plugin sets it)".to_string()),
        Some(file) => std::fs::read_to_string(&file)
            .map_err(|e| format!("{}: {e}", file.display()))
            .and_then(|text| parse_scene(world, &text).map(Arc::new).map_err(|e| format!("{path}: {e}"))),
    };
    world.get_resource_or_init::<PrefabCache>().scenes.insert(path.to_string(), loaded.clone());
    loaded
}

fn is_child(components: &[Box<dyn PartialReflect>]) -> bool {
    components.iter().any(|c| c.get_represented_type_info().is_some_and(|t| t.type_id() == TypeId::of::<ChildOf>()))
}

/// Copy a prefab's objects into the world, its (first) root object into
/// `target`, and place the roots.
fn spawn_prefab_copy(world: &mut World, target: Entity, scene: &DynamicWorld, req: &Instantiate) -> Result<(), String> {
    let roots: Vec<Entity> = scene.entities.iter().filter(|de| !is_child(&de.components)).map(|de| de.entity).collect();
    let Some(&first) = roots.first() else { return Err("the prefab file has no objects".into()) };
    let mut map: EntityHashMap<Entity> = EntityHashMap::default();
    map.insert(first, target);
    let registry = world.resource::<AppTypeRegistry>().clone();
    scene
        .write_to_world_with(world, &mut map, &registry.read())
        .map_err(|e| format!("failed to spawn the prefab: {e}"))?;
    let ordered: Vec<Entity> = scene.entities.iter().filter_map(|de| map.get(&de.entity).copied()).collect();
    rebuild_children(world, &ordered);
    // The first root goes where asked, turned and scaled on top of its own
    // rotation and scale; the other roots keep their place relative to it.
    let saved = world.get::<Transform>(target).copied().unwrap_or_default();
    let turn = req.transform.rotation;
    for root in roots.iter().filter_map(|r| map.get(r).copied()) {
        let Some(mut t) = world.get_mut::<Transform>(root) else { continue };
        t.translation = req.transform.translation + turn * (t.translation - saved.translation);
        t.rotation = turn * t.rotation;
        t.scale *= req.transform.scale;
    }
    if let Some(name) = &req.name {
        world.entity_mut(target).insert(Name::new(name.clone()));
    }
    Ok(())
}

fn send_instantiated(world: &mut World, root: Entity) {
    if world.contains_resource::<Messages<Instantiated>>() {
        world.write_message(Instantiated { root });
    }
}

/// Fill `entity` (spawned, empty or holding only markers) with `req`; it
/// becomes the new object's root.
pub fn instantiate_into(world: &mut World, entity: Entity, req: &Instantiate) -> Result<(), String> {
    if world.get_entity(entity).is_err() {
        return Err(format!("{entity} was despawned before it was filled"));
    }
    let complete = match &req.source {
        InstantiateSource::Prefab(path) => {
            let scene = prefab_scene(world, path)?;
            spawn_prefab_copy(world, entity, &scene, req)?;
            true
        }
        InstantiateSource::Empty => {
            world.entity_mut(entity).insert((Name::new(req.name.clone().unwrap_or_else(|| req.source.default_name())), req.transform, Visibility::default()));
            true
        }
        InstantiateSource::Primitive(p) => {
            let material = MaterialSpec { base_color: req.color.unwrap_or(MaterialSpec::default().base_color), ..default() };
            world.entity_mut(entity).insert((
                Name::new(req.name.clone().unwrap_or_else(|| req.source.default_name())),
                req.transform,
                Visibility::default(),
                p.clone(),
                material,
            ));
            true
        }
        InstantiateSource::Model(path) => {
            world.entity_mut(entity).insert((
                Name::new(req.name.clone().unwrap_or_else(|| req.source.default_name())),
                req.transform,
                Visibility::default(),
                GltfModel { path: path.clone(), scene: 0 },
                AwaitingModel,
            ));
            false
        }
    };
    if let Some(parent) = req.parent.filter(|p| *p != entity && world.get_entity(*p).is_ok()) {
        world.entity_mut(entity).insert(ChildOf(parent));
    }
    if complete {
        send_instantiated(world, entity);
    }
    Ok(())
}

/// Instantiate now; returns the new object's root (Unity's Instantiate).
pub fn instantiate(world: &mut World, req: &Instantiate) -> Result<Entity, String> {
    let entity = world.spawn_empty().id();
    match instantiate_into(world, entity, req) {
        Ok(()) => Ok(entity),
        Err(e) => {
            world.despawn(entity);
            Err(e)
        }
    }
}

/// `commands.instantiate(..)` for Rust systems.
pub trait InstantiateCommandsExt {
    /// Instantiate when the commands are applied (this frame); returns the
    /// new object's root entity now (Unity's Instantiate). A file that can't
    /// be read leaves an empty object and a warning.
    fn instantiate(&mut self, req: Instantiate) -> Entity;
}

impl InstantiateCommandsExt for Commands<'_, '_> {
    fn instantiate(&mut self, req: Instantiate) -> Entity {
        let entity = self.spawn_empty().id();
        self.queue(move |world: &mut World| {
            if let Err(err) = instantiate_into(world, entity, &req) {
                warn!("instantiate: {err}");
            }
        });
        entity
    }
}

/// A model's parts spawned: it is complete.
fn model_ready(ev: On<WorldInstanceReady>, waiting: Query<(), With<AwaitingModel>>, mut commands: Commands, mut sent: MessageWriter<Instantiated>) {
    if waiting.contains(ev.entity) {
        commands.entity(ev.entity).remove::<AwaitingModel>();
        sent.write(Instantiated { root: ev.entity });
    }
}

// ---------------------------------------------------------------------------
// Object pools
// ---------------------------------------------------------------------------

/// A pool of reusable objects (Unity's `ObjectPool<T>`): put it on an object
/// (a "Bullet Pool"), then get objects from it and release them instead of
/// instantiating and destroying them. Released objects are hidden and kept
/// (up to `max_size`); getting one shows it again where it is asked for.
/// Rust: [`ObjectPools`] / [`pool_get`] / [`pool_release`]; scripts:
/// `pool.pool_get(position)` / `obj.pool_release()`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(ObjectPoolState)]
pub struct ObjectPool {
    /// What the pool makes: a primitive, a model or a prefab. (Not used when
    /// the object also has a [`PoolFactory`].)
    #[reflect(@crate::AssetField::ModelOrPrefab)]
    pub prefab: String,
    /// How many objects to make (hidden, ready) when Play starts.
    pub prewarm: u32,
    /// How many released objects to keep; more are despawned (Unity's maxSize).
    pub max_size: u32,
}

impl Default for ObjectPool {
    fn default() -> Self {
        Self { prefab: String::new(), prewarm: 10, max_size: 100 }
    }
}

/// Rust games: make each new object of this pool in code (Unity's
/// ObjectPool `createFunc`): the function fills the given entity, which
/// already has a `Transform`, a `Visibility` and a `Name`. A pool with a
/// factory does not use its `prefab`.
#[derive(Component, Clone)]
pub struct PoolFactory(pub Arc<dyn Fn(&mut World, Entity) + Send + Sync>);

impl PoolFactory {
    pub fn new(f: impl Fn(&mut World, Entity) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

/// Runtime state of an [`ObjectPool`] (not saved): its released objects.
#[derive(Component, Default, Debug)]
pub struct ObjectPoolState {
    /// Released objects, the last released on top (taken first, like Unity's stack).
    free: Vec<Entity>,
    /// Objects this pool made that still exist (active and released).
    made: u32,
}

/// What releasing an object does to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolRelease {
    /// Kept for reuse (hidden).
    Kept,
    /// The pool is full: despawned.
    Despawn,
    /// It was released already; nothing happens (Unity throws).
    AlreadyReleased,
}

impl ObjectPoolState {
    /// Objects made by this pool that exist (Unity's `CountAll`).
    pub fn count_all(&self) -> u32 {
        self.made
    }

    /// Released objects waiting for reuse (`CountInactive`).
    pub fn count_inactive(&self) -> u32 {
        self.free.len() as u32
    }

    /// Objects in use (`CountActive`).
    pub fn count_active(&self) -> u32 {
        self.made.saturating_sub(self.free.len() as u32)
    }

    pub fn is_released(&self, entity: Entity) -> bool {
        self.free.contains(&entity)
    }

    /// The next released object to reuse.
    pub fn take(&mut self) -> Option<Entity> {
        self.free.pop()
    }

    /// Account for a new object this pool made.
    pub fn add_made(&mut self) {
        self.made += 1;
    }

    /// Take `entity` back: keep it when there is room for `max_size`.
    pub fn release(&mut self, entity: Entity, max_size: u32) -> PoolRelease {
        if self.free.contains(&entity) {
            PoolRelease::AlreadyReleased
        } else if self.free.len() as u32 >= max_size {
            PoolRelease::Despawn
        } else {
            self.free.push(entity);
            PoolRelease::Kept
        }
    }

    /// One of this pool's objects is gone (despawned).
    pub fn forget(&mut self, entity: Entity) {
        self.free.retain(|e| *e != entity);
        self.made = self.made.saturating_sub(1);
    }
}

/// Which pool an object came from.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PooledBy(Entity);

impl PooledBy {
    pub fn pool(&self) -> Entity {
        self.0
    }
}

/// Marks a released object while it waits in its pool (hidden). Removed when
/// it is taken again.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct InPool;

/// Give a taken object its place and show it.
fn activate(world: &mut World, entity: Entity, transform: Transform) {
    let Ok(mut ec) = world.get_entity_mut(entity) else { return };
    if let Some(mut t) = ec.get_mut::<Transform>() {
        t.translation = transform.translation;
        t.rotation = transform.rotation;
    }
    ec.insert(Visibility::Inherited).remove::<InPool>();
}

/// Fill a new pool object (`entity` carries its [`PooledBy`]).
fn fill_pooled(world: &mut World, pool: Entity, entity: Entity, transform: Transform) -> Result<(), String> {
    match world.get::<PoolFactory>(pool).cloned() {
        Some(factory) => {
            world.entity_mut(entity).insert((Name::new("Pooled object"), transform, Visibility::default()));
            (factory.0)(world, entity);
            send_instantiated(world, entity);
            Ok(())
        }
        None => {
            let prefab = world.get::<ObjectPool>(pool).map(|p| p.prefab.clone()).unwrap_or_default();
            let source = InstantiateSource::parse(&prefab).map_err(|e| format!("ObjectPool: {e}"))?;
            instantiate_into(world, entity, &Instantiate::new(source).with_transform(transform))
        }
    }
}

/// Make a new object for `pool` now.
fn make_pooled(world: &mut World, pool: Entity, transform: Transform) -> Result<Entity, String> {
    let entity = world.spawn(PooledBy(pool)).id();
    // Counted before it is filled: a failed fill despawns it, which uncounts it (`forget_pooled`).
    if let Some(mut state) = world.get_mut::<ObjectPoolState>(pool) {
        state.add_made();
    }
    match fill_pooled(world, pool, entity, transform) {
        Ok(()) => Ok(entity),
        Err(e) => {
            world.despawn(entity);
            Err(e)
        }
    }
}

fn pool_error(pool: Entity) -> String {
    format!("{pool} has no ObjectPool")
}

/// Take an object from `pool` (or make one), at `transform`'s position and
/// rotation, shown (Unity's `ObjectPool.Get`).
pub fn pool_get(world: &mut World, pool: Entity, transform: Transform) -> Result<Entity, String> {
    if world.get::<ObjectPool>(pool).is_none() {
        return Err(pool_error(pool));
    }
    if world.get::<ObjectPoolState>(pool).is_none() {
        world.entity_mut(pool).insert(ObjectPoolState::default());
    }
    let reused = world.get_mut::<ObjectPoolState>(pool).and_then(|mut s| s.take());
    match reused {
        Some(entity) => {
            activate(world, entity, transform);
            Ok(entity)
        }
        None => make_pooled(world, pool, transform),
    }
}

/// Give `entity` back to the pool it came from: hidden and kept, or
/// despawned when the pool is full or gone (Unity's `ObjectPool.Release`).
pub fn pool_release(world: &mut World, entity: Entity) -> Result<(), String> {
    let pool = world.get::<PooledBy>(entity).map(|p| p.0).ok_or_else(|| format!("{entity} did not come from an object pool"))?;
    let outcome = match world.get::<ObjectPool>(pool).map(|p| p.max_size) {
        Some(max) => world.get_mut::<ObjectPoolState>(pool).map_or(PoolRelease::Despawn, |mut s| s.release(entity, max)),
        None => PoolRelease::Despawn,
    };
    match outcome {
        PoolRelease::Kept => {
            world.entity_mut(entity).insert((InPool, Visibility::Hidden));
            Ok(())
        }
        PoolRelease::Despawn => {
            world.despawn(entity);
            Ok(())
        }
        PoolRelease::AlreadyReleased => Err(format!("{entity} was already released to its pool")),
    }
}

/// Make objects (hidden, released) until the pool has made `prewarm` (no
/// more than `max_size`).
pub fn pool_prewarm(world: &mut World, pool: Entity) -> Result<(), String> {
    let target = world.get::<ObjectPool>(pool).map(|p| p.prewarm.min(p.max_size)).ok_or_else(|| pool_error(pool))?;
    if world.get::<ObjectPoolState>(pool).is_none() {
        world.entity_mut(pool).insert(ObjectPoolState::default());
    }
    while world.get::<ObjectPoolState>(pool).is_some_and(|s| s.count_all() < target) {
        let entity = make_pooled(world, pool, Transform::IDENTITY)?;
        pool_release(world, entity)?;
    }
    Ok(())
}

/// Instantiate and object pools for Rust systems: everything happens through
/// `Commands`, and the entity is returned at once.
///
/// ```ignore
/// fn fire(mut pools: ObjectPools, pool: Single<Entity, With<BulletPool>>) {
///     let bullet = pools.get(*pool, Transform::from_translation(muzzle))?;
///     // ... later: pools.release(bullet)?;
/// }
/// ```
#[derive(SystemParam)]
pub struct ObjectPools<'w, 's> {
    commands: Commands<'w, 's>,
    pools: Query<'w, 's, (&'static ObjectPool, &'static mut ObjectPoolState)>,
    pooled: Query<'w, 's, &'static PooledBy>,
}

impl ObjectPools<'_, '_> {
    /// Take an object from `pool` (or make one) at `transform`'s position and
    /// rotation. A reused object is shown and placed when the commands apply;
    /// a new one is made then.
    pub fn get(&mut self, pool: Entity, transform: Transform) -> Result<Entity, String> {
        let (_, mut state) = self.pools.get_mut(pool).map_err(|_| pool_error(pool))?;
        if let Some(entity) = state.take() {
            self.commands.queue(move |world: &mut World| activate(world, entity, transform));
            return Ok(entity);
        }
        state.add_made();
        let entity = self.commands.spawn(PooledBy(pool)).id();
        self.commands.queue(move |world: &mut World| {
            if let Err(err) = fill_pooled(world, pool, entity, transform) {
                warn!("ObjectPool {pool}: {err}");
                world.despawn(entity);
            }
        });
        Ok(entity)
    }

    /// Give `entity` back to its pool (hidden and kept, or despawned when the
    /// pool is full or gone).
    pub fn release(&mut self, entity: Entity) -> Result<(), String> {
        let pool = self.pooled.get(entity).map(|p| p.0).map_err(|_| format!("{entity} did not come from an object pool"))?;
        let outcome = match self.pools.get_mut(pool) {
            Ok((cfg, mut state)) => state.release(entity, cfg.max_size),
            Err(_) => PoolRelease::Despawn,
        };
        match outcome {
            PoolRelease::Kept => {
                self.commands.entity(entity).insert((InPool, Visibility::Hidden));
                Ok(())
            }
            PoolRelease::Despawn => {
                self.commands.entity(entity).try_despawn();
                Ok(())
            }
            PoolRelease::AlreadyReleased => Err(format!("{entity} was already released to its pool")),
        }
    }

    /// The pool's counts (made, released).
    pub fn state(&self, pool: Entity) -> Option<&ObjectPoolState> {
        self.pools.get(pool).ok().map(|(_, s)| s)
    }

    /// Instantiate without a pool (as [`InstantiateCommandsExt::instantiate`]).
    pub fn instantiate(&mut self, req: Instantiate) -> Entity {
        self.commands.instantiate(req)
    }
}

/// A pooled object is despawned (by anyone): its pool forgets it.
fn forget_pooled(ev: On<Remove, PooledBy>, pooled: Query<&PooledBy>, mut states: Query<&mut ObjectPoolState>) {
    let Ok(by) = pooled.get(ev.entity) else { return };
    if let Ok(mut state) = states.get_mut(by.0) {
        state.forget(ev.entity);
    }
}

/// A pool goes away: so do its released objects (the ones in use stay, as
/// in Unity).
fn despawn_released(ev: On<Remove, ObjectPoolState>, states: Query<&ObjectPoolState>, mut commands: Commands) {
    if let Ok(state) = states.get(ev.entity) {
        for e in &state.free {
            commands.entity(*e).try_despawn();
        }
    }
}

/// Play started (or resumed): fill every pool up to its `prewarm`.
fn prewarm_all(world: &mut World) {
    let pools: Vec<Entity> = world.query_filtered::<Entity, With<ObjectPool>>().iter(world).collect();
    for pool in pools {
        if let Err(err) = pool_prewarm(world, pool) {
            warn!("ObjectPool {pool}: {err}");
        }
    }
}

/// A pool added while playing (a scene loaded, a game spawned one): prewarm it.
fn prewarm_new_pool(ev: On<Add, ObjectPool>, sim: Option<Res<State<SimulationState>>>, mut commands: Commands) {
    if sim.is_some_and(|s| *s.get() == SimulationState::Playing) {
        let pool = ev.entity;
        commands.queue(move |world: &mut World| {
            if let Err(err) = pool_prewarm(world, pool) {
                warn!("ObjectPool {pool}: {err}");
            }
        });
    }
}

/// Back to editing: the objects pools made are gone with the play session,
/// and prefab files may be edited.
fn reset_on_stop(mut states: Query<&mut ObjectPoolState>, mut cache: ResMut<PrefabCache>) {
    for mut state in &mut states {
        *state = ObjectPoolState::default();
    }
    cache.clear();
}

pub(crate) fn build(app: &mut App) {
    app.add_message::<Instantiated>()
        .init_resource::<PrefabCache>()
        .register_scene_component::<ObjectPool>("Gameplay")
        .add_observer(model_ready)
        .add_observer(forget_pooled)
        .add_observer(despawn_released)
        .add_observer(prewarm_new_pool)
        .add_systems(OnEnter(SimulationState::Playing), prewarm_all)
        .add_systems(OnEnter(SimulationState::Editing), reset_on_stop);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_parse_into_sources() {
        assert_eq!(InstantiateSource::parse(" Cube "), Ok(InstantiateSource::Primitive(MeshPrimitive::Cube { size: Vec3::ONE })));
        assert_eq!(InstantiateSource::parse("empty"), Ok(InstantiateSource::Empty));
        assert_eq!(InstantiateSource::parse("models\\Tree.GLB"), Ok(InstantiateSource::Model("models/Tree.GLB".into())));
        assert_eq!(InstantiateSource::parse("prefabs/spark.scn.ron"), Ok(InstantiateSource::Prefab("prefabs/spark.scn.ron".into())));
        assert!(InstantiateSource::parse("").is_err());
        assert!(InstantiateSource::parse("materials/gold.material.ron").unwrap_err().contains("don't know"));
        assert_eq!(InstantiateSource::parse("prefabs/spark.scn.ron").unwrap().default_name(), "spark");
        assert_eq!(InstantiateSource::parse("models/Tree.GLB").unwrap().default_name(), "Tree");
        assert_eq!(InstantiateSource::parse("sphere").unwrap().default_name(), "Sphere");
    }

    #[test]
    fn a_prefab_is_copied_whole_and_placed() {
        use bevy::world_serialization::DynamicWorldBuilder;
        let registry = AppTypeRegistry::default();
        {
            let mut r = registry.write();
            r.register::<Name>();
            r.register::<Transform>();
            r.register::<ChildOf>();
        }
        let mut world = World::new();
        world.insert_resource(registry.clone());
        let turned = Quat::from_rotation_y(1.0);
        let root = world.spawn((Name::new("Spark"), Transform::from_xyz(0.0, 1.0, 0.0).with_rotation(turned).with_scale(Vec3::splat(2.0)))).id();
        let child = world.spawn((Name::new("Glow"), Transform::from_xyz(0.5, 0.0, 0.0), ChildOf(root))).id();
        let scene = DynamicWorldBuilder::from_world(&world, &registry.read()).extract_entities([root, child].into_iter()).build();
        world.init_resource::<PrefabCache>();
        world.resource_mut::<PrefabCache>().scenes.insert("prefabs/spark.scn.ron".into(), Ok(Arc::new(scene)));

        let req = Instantiate::parse("prefabs/spark.scn.ron").unwrap().with_transform(Transform::from_xyz(5.0, 0.0, 0.0));
        let copy = instantiate(&mut world, &req).unwrap();
        assert_ne!(copy, root);
        assert_eq!(world.get::<Name>(copy).map(|n| n.as_str()), Some("Spark"), "the file's root itself");
        let t = *world.get::<Transform>(copy).unwrap();
        assert_eq!(t.translation, Vec3::new(5.0, 0.0, 0.0));
        assert!(t.rotation.angle_between(turned) < 1e-5, "its own rotation, turned by none");
        assert_eq!(t.scale, Vec3::splat(2.0));
        let children: Vec<Entity> = world.get::<Children>(copy).expect("its child came along").to_vec();
        assert_eq!(children.len(), 1);
        assert_ne!(children[0], child);
        assert_eq!(world.get::<Name>(children[0]).map(|n| n.as_str()), Some("Glow"));
        // Named on request; every call is a new copy.
        let named = instantiate(&mut world, &req.clone().with_name("Spark 2")).unwrap();
        assert_ne!(named, copy);
        assert_eq!(world.get::<Name>(named).map(|n| n.as_str()), Some("Spark 2"));
        // A file that can't be read: an error, and nothing is left behind.
        world.resource_mut::<PrefabCache>().scenes.insert("prefabs/broken.scn.ron".into(), Err("no such file".into()));
        let before = world.entities().count_spawned();
        assert!(instantiate(&mut world, &Instantiate::parse("prefabs/broken.scn.ron").unwrap()).is_err());
        assert_eq!(world.entities().count_spawned(), before);
    }

    #[test]
    fn a_pool_keeps_released_objects_up_to_its_size() {
        let mut state = ObjectPoolState::default();
        let (a, b, c) = (Entity::from_raw_u32(1).unwrap(), Entity::from_raw_u32(2).unwrap(), Entity::from_raw_u32(3).unwrap());
        for _ in 0..3 {
            state.add_made();
        }
        assert_eq!((state.count_all(), state.count_active(), state.count_inactive()), (3, 3, 0));
        assert_eq!(state.release(a, 2), PoolRelease::Kept);
        assert_eq!(state.release(a, 2), PoolRelease::AlreadyReleased);
        assert_eq!(state.release(b, 2), PoolRelease::Kept);
        assert_eq!(state.release(c, 2), PoolRelease::Despawn, "full");
        assert_eq!((state.count_active(), state.count_inactive()), (1, 2));
        assert_eq!(state.take(), Some(b), "the last released first");
        assert!(state.is_released(a) && !state.is_released(b));
        // Despawned objects are forgotten, released or not.
        state.forget(a);
        state.forget(c);
        assert_eq!((state.count_all(), state.count_inactive()), (1, 0));
        assert_eq!(state.take(), None);
    }

    fn pool_app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<Instantiated>()
            .add_observer(forget_pooled)
            .add_observer(despawn_released);
        app
    }

    #[test]
    fn pools_reuse_hide_and_count_their_objects() {
        let mut app = pool_app();
        let world = app.world_mut();
        let pool = world.spawn(ObjectPool { prefab: "cube".into(), prewarm: 2, max_size: 3 }).id();
        assert!(world.get::<ObjectPoolState>(pool).is_some(), "the state comes with the pool");
        pool_prewarm(world, pool).unwrap();
        let state = world.get::<ObjectPoolState>(pool).unwrap();
        assert_eq!((state.count_all(), state.count_inactive()), (2, 2));
        let a = pool_get(world, pool, Transform::from_xyz(1.0, 2.0, 3.0)).unwrap();
        assert_eq!(world.get::<Transform>(a).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(world.get::<Visibility>(a), Some(&Visibility::Inherited));
        assert!(world.get::<InPool>(a).is_none() && world.get::<MeshPrimitive>(a).is_some());
        pool_release(world, a).unwrap();
        assert!(world.get::<InPool>(a).is_some());
        assert_eq!(world.get::<Visibility>(a), Some(&Visibility::Hidden));
        assert!(pool_release(world, a).unwrap_err().contains("already released"));
        // Taking four: two reused, two made.
        let taken: Vec<Entity> = (0..4).map(|_| pool_get(world, pool, Transform::IDENTITY).unwrap()).collect();
        assert!(taken.contains(&a));
        assert_eq!(world.get::<ObjectPoolState>(pool).unwrap().count_all(), 4);
        // Releasing four into a pool of three: the last one is despawned.
        for e in &taken {
            pool_release(world, *e).unwrap();
        }
        assert!(world.get_entity(taken[3]).is_err());
        let state = world.get::<ObjectPoolState>(pool).unwrap();
        assert_eq!((state.count_all(), state.count_inactive()), (3, 3));
        // Despawned by someone else: forgotten.
        world.despawn(taken[0]);
        assert_eq!(world.get::<ObjectPoolState>(pool).unwrap().count_all(), 2);
        // The pool goes: its released objects go with it.
        world.despawn(pool);
        world.flush();
        assert!(world.get_entity(taken[1]).is_err());
        assert!(pool_get(world, pool, Transform::IDENTITY).is_err());
    }

    #[test]
    fn a_factory_makes_the_objects_of_a_rust_pool() {
        let mut app = pool_app();
        let world = app.world_mut();
        let pool = world
            .spawn((
                ObjectPool { prefab: String::new(), prewarm: 0, max_size: 4 },
                PoolFactory::new(|world, e| {
                    world.entity_mut(e).insert(Name::new("Tracer"));
                }),
            ))
            .id();
        let e = pool_get(world, pool, Transform::from_xyz(0.0, 1.0, 0.0)).unwrap();
        assert_eq!(world.get::<Name>(e).map(|n| n.as_str()), Some("Tracer"));
        assert_eq!(world.get::<PooledBy>(e).map(|p| p.pool()), Some(pool));
        assert_eq!(world.get::<Transform>(e).unwrap().translation.y, 1.0);
        let sent = world.resource::<Messages<Instantiated>>().iter_current_update_messages().map(|m| m.root).collect::<Vec<_>>();
        assert_eq!(sent, vec![e]);
        // Without a factory, an empty prefab is an error and nothing stays.
        world.entity_mut(pool).remove::<PoolFactory>();
        world.get_mut::<ObjectPoolState>(pool).unwrap().free.clear();
        assert!(pool_get(world, pool, Transform::IDENTITY).is_err());
        assert_eq!(world.get::<ObjectPoolState>(pool).unwrap().count_all(), 1, "the failed object is not counted");
    }

    #[test]
    fn systems_get_and_release_through_commands() {
        let mut app = pool_app();
        let pool = app.world_mut().spawn(ObjectPool { prefab: "sphere".into(), prewarm: 0, max_size: 8 }).id();
        #[derive(Resource, Default)]
        struct Got(Vec<Entity>);
        app.init_resource::<Got>();
        app.add_systems(Update, move |mut pools: ObjectPools, mut got: ResMut<Got>| {
            if got.0.is_empty() {
                got.0.push(pools.get(pool, Transform::from_xyz(2.0, 0.0, 0.0)).unwrap());
            } else if got.0.len() == 1 {
                let e = got.0[0];
                pools.release(e).unwrap();
                assert!(pools.release(e).is_err(), "twice");
                got.0.push(e);
            }
        });
        app.update();
        let e = app.world().resource::<Got>().0[0];
        assert!(app.world().get::<MeshPrimitive>(e).is_some(), "filled when the commands applied");
        assert_eq!(app.world().get::<Transform>(e).unwrap().translation.x, 2.0);
        app.update();
        assert!(app.world().get::<InPool>(e).is_some());
        assert_eq!(app.world().get::<ObjectPoolState>(pool).unwrap().count_inactive(), 1);
    }
}
