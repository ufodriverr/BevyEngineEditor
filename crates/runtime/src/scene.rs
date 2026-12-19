//! Scene files: which components get saved, and saving / loading / restoring.
//!
//! Scene files use Bevy's standard dynamic-world RON format (`.scn.ron`). Only
//! components registered in [`SceneComponentRegistry`] are written, so files
//! stay small and readable. Hierarchy is stored as `ChildOf` only; `Children`
//! is rebuilt on load in file order.
//!
//! Reading and writing go through [`crate::scene_format`]: components of types
//! this program doesn't know are kept (`MissingComponents`) and written back
//! unchanged, missing fields take their defaults, unknown fields are dropped.

use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use bevy::ecs::entity::{EntityHashMap, EntityHashSet};
use bevy::prelude::*;
use bevy::reflect::{GetTypeRegistration, TypeRegistry};
use bevy::world_serialization::{DynamicWorld, DynamicWorldBuilder, WorldFilter};

use crate::components::{EditorOnly, is_instance_root};

/// One component type that can live in (and be saved with) a scene.
#[derive(Clone, Debug)]
pub struct SceneComponentInfo {
    pub type_id: TypeId,
    /// Full type path, e.g. `editor_runtime::components::Rotator`.
    pub type_path: String,
    /// Short name, e.g. `Rotator`.
    pub name: String,
    /// Menu category, e.g. "Rendering", "Light", "Behaviour".
    pub category: String,
    /// Shown in the inspector's "Add Component" menu.
    pub addable: bool,
}

/// The allow-list of component types saved in scene files.
#[derive(Resource, Default, Clone, Debug)]
pub struct SceneComponentRegistry {
    pub entries: Vec<SceneComponentInfo>,
}

impl SceneComponentRegistry {
    pub fn contains(&self, id: TypeId) -> bool {
        self.entries.iter().any(|e| e.type_id == id)
    }

    pub fn type_ids(&self) -> bevy::platform::collections::HashSet<TypeId> {
        self.entries.iter().map(|e| e.type_id).collect()
    }

    /// Find by short name or full type path (case-insensitive).
    pub fn find(&self, name: &str) -> Option<&SceneComponentInfo> {
        let n = name.trim();
        self.entries
            .iter()
            .find(|e| e.type_path == n || e.name == n)
            .or_else(|| {
                self.entries
                    .iter()
                    .find(|e| e.type_path.eq_ignore_ascii_case(n) || e.name.eq_ignore_ascii_case(n))
            })
    }

    pub fn get(&self, id: TypeId) -> Option<&SceneComponentInfo> {
        self.entries.iter().find(|e| e.type_id == id)
    }
}

pub trait SceneAppExt {
    /// Register a component type as a scene component: it is saved in scene
    /// files and offered in the inspector's "Add Component" menu.
    fn register_scene_component<T>(&mut self, category: &str) -> &mut Self
    where
        T: Component + GetTypeRegistration + TypePath;

    /// Like [`Self::register_scene_component`] but not offered in "Add Component".
    fn register_hidden_scene_component<T>(&mut self, category: &str) -> &mut Self
    where
        T: Component + GetTypeRegistration + TypePath;
}

fn register_impl<T>(app: &mut App, category: &str, addable: bool)
where
    T: Component + GetTypeRegistration + TypePath,
{
    app.register_type::<T>();
    app.init_resource::<SceneComponentRegistry>();
    let mut reg = app.world_mut().resource_mut::<SceneComponentRegistry>();
    let type_id = TypeId::of::<T>();
    if reg.contains(type_id) {
        return;
    }
    reg.entries.push(SceneComponentInfo {
        type_id,
        type_path: T::type_path().to_string(),
        name: T::short_type_path().to_string(),
        category: category.to_string(),
        addable,
    });
}

impl SceneAppExt for App {
    fn register_scene_component<T>(&mut self, category: &str) -> &mut Self
    where
        T: Component + GetTypeRegistration + TypePath,
    {
        register_impl::<T>(self, category, true);
        self
    }

    fn register_hidden_scene_component<T>(&mut self, category: &str) -> &mut Self
    where
        T: Component + GetTypeRegistration + TypePath,
    {
        register_impl::<T>(self, category, false);
        self
    }
}

/// All scene entities in depth-first hierarchy order (roots sorted by entity index).
///
/// A scene entity has a `Transform`, is not [`EditorOnly`], and is not inside a
/// spawned model (children of a [`GltfModel`] are generated, not saved).
pub fn collect_scene_entities(world: &mut World) -> Vec<Entity> {
    let mut q = world.query_filtered::<(Entity, Option<&ChildOf>), (With<Transform>, Without<EditorOnly>)>();
    let candidates: HashMap<Entity, Option<Entity>> =
        q.iter(world).map(|(e, c)| (e, c.map(|c| c.parent()))).collect();
    let mut roots: Vec<Entity> = candidates
        .iter()
        .filter(|(_, parent)| parent.is_none_or(|p| !candidates.contains_key(&p)))
        .map(|(e, _)| *e)
        .collect();
    // Roots keep their order (RootOrder); new ones go to the end.
    {
        let order = world.get_resource_or_insert_with(RootOrder::default);
        let pos: EntityHashMap<usize> = order.0.iter().enumerate().map(|(i, e)| (*e, i)).collect();
        roots.sort_by_key(|e| (pos.get(e).copied().unwrap_or(usize::MAX), e.index()));
        if order.0 != roots {
            world.resource_mut::<RootOrder>().0 = roots.clone();
        }
    }
    // Objects added to prefab instances are saved after their instance.
    let mut added: HashMap<Entity, Vec<Entity>> = HashMap::new();
    for (e, a) in world.query::<(Entity, &crate::prefab_overrides::PrefabAttach)>().iter(world) {
        if candidates.contains_key(&e) {
            added.entry(a.instance).or_default().push(e);
        }
    }
    for list in added.values_mut() {
        list.sort_by_key(|e| e.index());
    }
    let mut out = Vec::with_capacity(candidates.len());
    // (A loaded added object is a root until it is put back: it is saved with its instance.)
    let with_instance = |e: &Entity| world.get::<crate::prefab_overrides::PrefabAttach>(*e).is_some_and(|a| candidates.contains_key(&a.instance));
    let mut stack: Vec<Entity> = roots.into_iter().filter(|e| !with_instance(e)).rev().collect();
    while let Some(e) = stack.pop() {
        out.push(e);
        if is_instance_root(world, e) {
            if let Some(list) = added.get(&e) {
                stack.extend(list.iter().rev().copied());
            }
            continue;
        }
        if let Some(children) = world.get::<Children>(e) {
            for child in children.iter().rev() {
                if candidates.contains_key(&child) {
                    stack.push(child);
                }
            }
        }
    }
    out
}

/// The order of the scene's root objects, like the sibling order of children:
/// the Hierarchy shows roots in this order and scene files store them in it.
/// [`collect_scene_entities`] keeps it up to date (new roots go to the end).
#[derive(Resource, Default, Clone, Debug, PartialEq)]
pub struct RootOrder(pub Vec<Entity>);

/// Take the root order from a list of entities in scene order (a loaded file
/// or a restored snapshot).
pub fn set_root_order(world: &mut World, ordered: &[Entity]) {
    let roots: Vec<Entity> = ordered
        .iter()
        .copied()
        .filter(|e| world.get_entity(*e).is_ok() && world.get::<ChildOf>(*e).is_none())
        .collect();
    world.insert_resource(RootOrder(roots));
}

/// Move a root object to `index` among the roots.
pub fn place_root(world: &mut World, e: Entity, index: usize) {
    let mut order = world.get_resource_or_insert_with(RootOrder::default);
    order.0.retain(|x| *x != e);
    let i = index.min(order.0.len());
    order.0.insert(i, e);
}

/// Position of a root object among the roots.
pub fn root_index(world: &World, e: Entity) -> Option<usize> {
    world.get_resource::<RootOrder>()?.0.iter().position(|x| *x == e)
}

/// Collect `root` and all its scene descendants (depth-first).
pub fn collect_subtree(world: &World, root: Entity) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        if world.get_entity(e).is_err() || world.get::<EditorOnly>(e).is_some() {
            continue;
        }
        out.push(e);
        if is_instance_root(world, e) {
            continue;
        }
        if let Some(children) = world.get::<Children>(e) {
            for child in children.iter().rev() {
                stack.push(child);
            }
        }
    }
    out
}

/// Build a [`DynamicWorld`] containing the given entities (in the given order),
/// keeping only scene components.
pub fn build_dynamic_world(world: &World, entities: &[Entity]) -> DynamicWorld {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let allowed = world.resource::<SceneComponentRegistry>().type_ids();
    let mut dyn_world = DynamicWorldBuilder::from_world(world, &registry)
        .with_component_filter(WorldFilter::Allowlist(allowed))
        .extract_entities(entities.iter().copied())
        .build();
    let order: HashMap<Entity, usize> = entities.iter().enumerate().map(|(i, e)| (*e, i)).collect();
    dyn_world
        .entities
        .sort_by_key(|de| order.get(&de.entity).copied().unwrap_or(usize::MAX));
    // An object added to a prefab instance is saved without its parent link
    // (the parent is spawned from the prefab); `PrefabAttach` says where it goes.
    let child_of = TypeId::of::<ChildOf>();
    // (Also while it waits on the instance itself for a respawn.)
    for de in dyn_world.entities.iter_mut() {
        let Some(a) = world.get::<crate::prefab_overrides::PrefabAttach>(de.entity) else { continue };
        let drop_link = world
            .get::<ChildOf>(de.entity)
            .is_some_and(|c| !order.contains_key(&c.parent()) || (c.parent() == a.instance && !a.path.is_empty()));
        if drop_link {
            de.components.retain(|c| c.get_represented_type_info().map(|t| t.type_id()) != Some(child_of));
        }
    }
    dyn_world
}

/// Serialize the current scene to a RON string.
pub fn save_scene_to_string(world: &mut World) -> Result<String, String> {
    crate::prefab_overrides::refresh(world);
    let entities = collect_scene_entities(world);
    serialize_entities(world, &entities)
}

/// The scene entities that belong in the scene file: all of them, except what
/// a ported game's code built at start-up ([`crate::game_code::GameSpawned`]).
pub fn collect_file_entities(world: &mut World) -> Vec<Entity> {
    let all = collect_scene_entities(world);
    let mut game = world.query_filtered::<(), With<crate::game_code::GameSpawned>>();
    if game.iter(world).next().is_none() {
        return all;
    }
    all.into_iter().filter(|e| world.get::<crate::game_code::GameSpawned>(*e).is_none()).collect()
}

/// The text of the scene file for an editor snapshot: the snapshot itself,
/// or without what the game's code built when there is such a thing.
pub fn file_text(world: &mut World, snapshot: &crate::snapshot::Snapshot) -> Result<String, String> {
    let mut game = world.query_filtered::<(), With<crate::game_code::GameSpawned>>();
    if game.iter(world).next().is_none() {
        return Ok(snapshot.text());
    }
    crate::prefab_overrides::refresh(world);
    let entities = collect_file_entities(world);
    serialize_entities(world, &entities)
}

/// Serialize the given entities (in order) to a RON string.
pub fn serialize_entities(world: &World, entities: &[Entity]) -> Result<String, String> {
    let dyn_world = build_dynamic_world(world, entities);
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    crate::scene_format::write_world(&dyn_world, &registry).map_err(|e| format!("failed to serialize scene: {e}"))
}

/// Serialize `root` and its scene descendants as a prefab file: the root is
/// detached from its parent and gets an identity transform (an instance's own
/// Transform places, rotates and scales it).
pub fn serialize_prefab(world: &World, root: Entity) -> Result<String, String> {
    let entities = collect_subtree(world, root);
    let mut dyn_world = build_dynamic_world(world, &entities);
    let child_of = TypeId::of::<ChildOf>();
    let transform = TypeId::of::<Transform>();
    // Objects added to an instance become the prefab's own objects.
    let attach = TypeId::of::<crate::prefab_overrides::PrefabAttach>();
    for de in dyn_world.entities.iter_mut() {
        de.components.retain(|c| c.get_represented_type_info().map(|t| t.type_id()) != Some(attach));
    }
    if let Some(de) = dyn_world.entities.iter_mut().find(|de| de.entity == root) {
        let type_of = |c: &Box<dyn PartialReflect>| c.get_represented_type_info().map(|t| t.type_id());
        de.components.retain(|c| type_of(c) != Some(child_of));
        for c in de.components.iter_mut() {
            if type_of(c) == Some(transform) {
                *c = Box::new(Transform::IDENTITY);
            }
        }
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    crate::scene_format::write_world(&dyn_world, &registry).map_err(|e| format!("failed to serialize prefab: {e}"))
}

pub fn save_scene_to_file(world: &mut World, path: &Path) -> Result<(), String> {
    let text = save_scene_to_string(world)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Parse a RON scene string into a [`DynamicWorld`].
pub fn parse_scene(world: &World, text: &str) -> Result<DynamicWorld, String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut asset_server = world.resource::<AssetServer>().clone();
    parse_scene_with(&registry, &mut asset_server, text)
}

pub fn parse_scene_with(
    registry: &TypeRegistry,
    asset_server: &mut AssetServer,
    text: &str,
) -> Result<DynamicWorld, String> {
    parse_scene_report(registry, asset_server, text).map(|(scene, _)| scene)
}

/// [`parse_scene_with`], also saying what was kept as Missing, dropped or
/// defaulted (see [`crate::scene_format::ReadReport`]).
pub fn parse_scene_report(
    registry: &TypeRegistry,
    asset_server: &mut AssetServer,
    text: &str,
) -> Result<(DynamicWorld, crate::scene_format::ReadReport), String> {
    crate::scene_format::read_world(text, registry, asset_server).map_err(|e| format!("scene parse error: {e}"))
}

/// Despawn every scene entity (what a ported game's code built stays, see
/// [`crate::game_code::GameSpawned`]).
pub fn clear_scene(world: &mut World) {
    let entities = collect_file_entities(world);
    for e in entities.into_iter().rev() {
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
        }
    }
}

/// Spawn the contents of a scene into the world as new entities.
/// `external` maps entity ids that the scene references but doesn't contain
/// (e.g. the parent of a pasted object) to live entities.
/// Returns the map from scene entity ids to the new world entities, in scene order.
pub fn spawn_dynamic_world(
    world: &mut World,
    scene: &DynamicWorld,
    external: &EntityHashMap<Entity>,
) -> Result<Vec<(Entity, Entity)>, String> {
    let mut map: EntityHashMap<Entity> = external.clone();
    for de in &scene.entities {
        map.remove(&de.entity);
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    scene
        .write_to_world_with(world, &mut map, &registry.read())
        .map_err(|e| format!("failed to spawn scene: {e}"))?;
    let pairs: Vec<(Entity, Entity)> =
        scene.entities.iter().filter_map(|de| map.get(&de.entity).map(|w| (de.entity, *w))).collect();
    let ordered: Vec<Entity> = pairs.iter().map(|(_, w)| *w).collect();
    rebuild_children(world, &ordered);
    Ok(pairs)
}

/// Replace the current scene with the one in `text`.
pub fn load_scene_from_str(world: &mut World, text: &str) -> Result<Vec<Entity>, String> {
    let scene = parse_scene(world, text)?;
    replace_scene(world, &scene)
}

/// Replace the current scene with `scene`; returns the new objects in file order.
fn replace_scene(world: &mut World, scene: &DynamicWorld) -> Result<Vec<Entity>, String> {
    clear_scene(world);
    let pairs = spawn_dynamic_world(world, scene, &EntityHashMap::default())?;
    let entities: Vec<Entity> = pairs.into_iter().map(|(_, w)| w).collect();
    set_root_order(world, &entities);
    Ok(entities)
}

/// Open a scene file: replace the current scene with it. What it kept as
/// Missing, dropped or defaulted goes to the log (the Console).
pub fn load_scene_file(world: &mut World, path: &Path) -> Result<Vec<Entity>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (scene, report) = {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        let mut asset_server = world.resource::<AssetServer>().clone();
        parse_scene_report(&registry, &mut asset_server, &text)?
    };
    report.log(&path.display().to_string());
    replace_scene(world, &scene)
}

/// Restore a snapshot taken earlier in this session (undo/redo, leaving Play mode).
///
/// Entities that still exist keep their ids; components that are not in the
/// snapshot are removed; entities not in the snapshot are despawned; entities
/// that were deleted are spawned again (with new ids). Returns the map from
/// snapshot entity ids to live entities.
pub fn restore_snapshot(world: &mut World, text: &str) -> Result<EntityHashMap<Entity>, String> {
    let current = collect_scene_entities(world);
    restore_onto(world, text, current)
}

/// [`restore_snapshot`] for the text of a scene file ([`file_text`]): what a
/// game's code built at start-up ([`crate::game_code::GameSpawned`]) is not
/// in such a text and stays as it is. The editor uses it when the game's
/// code was loaded again: the new code built its world anew, the scene's
/// own objects get their components back from the text.
pub fn restore_file_snapshot(world: &mut World, text: &str) -> Result<EntityHashMap<Entity>, String> {
    let current = collect_file_entities(world);
    restore_onto(world, text, current)
}

/// Make the scene objects `current` equal to the snapshot `text` (see [`restore_snapshot`]).
fn restore_onto(world: &mut World, text: &str, current: Vec<Entity>) -> Result<EntityHashMap<Entity>, String> {
    let scene = parse_scene(world, text)?;
    let in_snapshot: EntityHashSet = scene.entities.iter().map(|de| de.entity).collect();
    let survivors: Vec<Entity> = current.iter().copied().filter(|e| in_snapshot.contains(e)).collect();

    // 1. Detach survivors from their parents (the snapshot re-adds ChildOf).
    for &e in &survivors {
        if world.get::<ChildOf>(e).is_some() {
            world.entity_mut(e).remove::<ChildOf>();
        }
    }
    // 2. Despawn entities that are not in the snapshot.
    for &e in current.iter().rev() {
        if !in_snapshot.contains(&e)
            && let Ok(ec) = world.get_entity_mut(e)
        {
            ec.despawn();
        }
    }
    // 3. Remove scene components the snapshot doesn't have.
    let survivor_set: EntityHashSet = survivors.iter().copied().collect();
    remove_missing_components(world, &scene, |e| survivor_set.contains(&e));
    // 4. Write the snapshot onto survivors / new entities.
    let registry = world.resource::<AppTypeRegistry>().clone();
    let mut map: EntityHashMap<Entity> = survivors.iter().map(|e| (*e, *e)).collect();
    scene
        .write_to_world_with(world, &mut map, &registry.read())
        .map_err(|e| format!("failed to restore snapshot: {e}"))?;
    replace_shrunk_components(world, &scene, &mut map);
    let ordered: Vec<Entity> = scene.entities.iter().filter_map(|de| map.get(&de.entity).copied()).collect();
    rebuild_children(world, &ordered);
    set_root_order(world, &ordered);
    Ok(map)
}

/// Remove the scene components that `scene` doesn't list from its entities
/// (those `which` accepts); `ChildOf` is left alone.
fn remove_missing_components(world: &mut World, scene: &DynamicWorld, which: impl Fn(Entity) -> bool) {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let allowed: Vec<TypeId> = world.resource::<SceneComponentRegistry>().entries.iter().map(|e| e.type_id).collect();
    for de in &scene.entities {
        if !which(de.entity) {
            continue;
        }
        let present: HashSet<TypeId> =
            de.components.iter().filter_map(|c| c.get_represented_type_info().map(|i| i.type_id())).collect();
        for &type_id in &allowed {
            if present.contains(&type_id) || type_id == TypeId::of::<ChildOf>() {
                continue;
            }
            let Some(rc) = registry.get(type_id).and_then(|r| r.data::<ReflectComponent>()) else {
                continue;
            };
            let mut ec = world.entity_mut(de.entity);
            if rc.contains(ec.as_readonly()) {
                rc.remove(&mut ec);
            }
        }
    }
}

/// Write the entities of a scene text onto the live entities with the same ids:
/// their scene components become exactly the text's. Entities that don't exist
/// are spawned (with new ids; references between the text's entities are mapped).
/// `known` are other live entities the text may refer to (parents, targets);
/// they keep their ids. Returns text ids -> live entities. Parents are written
/// without fixing the parents' `Children` lists; see
/// [`crate::snapshot::restore_changed`].
pub fn apply_entities(world: &mut World, text: &str, known: &[Entity]) -> Result<EntityHashMap<Entity>, String> {
    let scene = parse_scene(world, text)?;
    let existing: EntityHashSet =
        scene.entities.iter().map(|de| de.entity).filter(|e| world.get_entity(*e).is_ok()).collect();
    remove_missing_components(world, &scene, |e| existing.contains(&e));
    let registry = world.resource::<AppTypeRegistry>().clone();
    let mut map: EntityHashMap<Entity> = existing.iter().map(|e| (*e, *e)).collect();
    for &e in known {
        if world.get_entity(e).is_ok() {
            map.insert(e, e);
        }
    }
    scene
        .write_to_world_with(world, &mut map, &registry.read())
        .map_err(|e| format!("failed to apply entities: {e}"))?;
    replace_shrunk_components(world, &scene, &mut map);
    Ok(map)
}

/// Writing a scene onto existing components goes through reflection's
/// `apply`, which leaves a list's extra elements in place (a `Vec` that was
/// shorter in the scene keeps its tail). Components that still differ from
/// the scene after the write are inserted again from it (entities mapped).
fn replace_shrunk_components(world: &mut World, scene: &DynamicWorld, map: &mut EntityHashMap<Entity>) {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let child_of = TypeId::of::<ChildOf>();
    for de in &scene.entities {
        let Some(&live) = map.get(&de.entity) else { continue };
        for c in &de.components {
            let Some(info) = c.get_represented_type_info() else { continue };
            if info.type_id() == child_of {
                continue;
            }
            let Some(rc) = registry.get(info.type_id()).and_then(|r| r.data::<ReflectComponent>()) else { continue };
            let Ok(er) = world.get_entity(live) else { continue };
            let differs = rc.reflect(er).and_then(|now| now.reflect_partial_eq(c.as_partial_reflect())) == Some(false);
            if differs {
                let mut ec = world.entity_mut(live);
                rc.remove(&mut ec);
                rc.apply_or_insert_mapped(&mut ec, c.as_partial_reflect(), &registry, map, bevy::ecs::relationship::RelationshipHookMode::Skip);
            }
        }
    }
}

/// Re-insert `ChildOf` (with hooks) for the given entities in order, so that
/// parents' `Children` lists are correct and follow that order.
pub fn rebuild_children(world: &mut World, ordered: &[Entity]) {
    for &e in ordered {
        let Ok(ec) = world.get_entity(e) else { continue };
        let Some(parent) = ec.get::<ChildOf>().map(|c| c.parent()) else { continue };
        if world.get_entity(parent).is_err() || parent == e {
            world.entity_mut(e).remove::<ChildOf>();
            continue;
        }
        world.entity_mut(e).insert(ChildOf(parent));
    }
}

/// Duplicate entities (each with its scene subtree). Copies are placed next to
/// the originals (same parent). Returns the new root entities.
pub fn duplicate_entities(world: &mut World, roots: &[Entity]) -> Result<Vec<Entity>, String> {
    let mut all = Vec::new();
    let mut seen = EntityHashSet::default();
    // Skip roots that are descendants of other roots.
    let root_set: EntityHashSet = roots.iter().copied().collect();
    let mut top_roots = Vec::new();
    for &r in roots {
        let mut anc = world.get::<ChildOf>(r).map(|c| c.parent());
        let mut nested = false;
        while let Some(a) = anc {
            if root_set.contains(&a) {
                nested = true;
                break;
            }
            anc = world.get::<ChildOf>(a).map(|c| c.parent());
        }
        if !nested {
            top_roots.push(r);
        }
    }
    for &r in &top_roots {
        for e in collect_subtree(world, r) {
            if seen.insert(e) {
                all.push(e);
            }
        }
    }
    let scene = build_dynamic_world(world, &all);
    // Anything referenced but not copied (e.g. the roots' parents) maps to itself.
    let mut external = EntityHashMap::default();
    for e in collect_scene_entities(world) {
        if !seen.contains(&e) {
            external.insert(e, e);
        }
    }
    let pairs = spawn_dynamic_world(world, &scene, &external)?;
    let map: EntityHashMap<Entity> = pairs.into_iter().collect();
    // Root copies go right after their originals.
    for r in &top_roots {
        if let (Some(&copy), Some(i)) = (map.get(r), root_index(world, *r))
            && world.get::<ChildOf>(copy).is_none()
        {
            place_root(world, copy, i + 1);
        }
    }
    Ok(top_roots.iter().filter_map(|r| map.get(r).copied()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefab_overrides::PrefabOverrides;

    #[test]
    fn restoring_a_shorter_list_drops_the_tail() {
        let registry = AppTypeRegistry::default();
        registry.write().register::<PrefabOverrides>();
        // The snapshot: one removed object.
        let mut src = World::new();
        src.insert_resource(registry.clone());
        let saved = src.spawn(PrefabOverrides { entries: vec![], removed: vec!["a".into()] }).id();
        let scene = DynamicWorldBuilder::from_world(&src, &registry.read()).extract_entities([saved].into_iter()).build();
        // The live entity has one more.
        let mut world = World::new();
        world.insert_resource(registry.clone());
        let live = world.spawn(PrefabOverrides { entries: vec![], removed: vec!["a".into(), "b".into()] }).id();
        let mut map: EntityHashMap<Entity> = [(saved, live)].into_iter().collect();
        scene.write_to_world_with(&mut world, &mut map, &registry.read()).unwrap();
        assert_eq!(world.get::<PrefabOverrides>(live).unwrap().removed.len(), 2, "reflection's apply keeps the tail");
        replace_shrunk_components(&mut world, &scene, &mut map);
        assert_eq!(world.get::<PrefabOverrides>(live).unwrap().removed, vec!["a".to_string()]);
    }
}
