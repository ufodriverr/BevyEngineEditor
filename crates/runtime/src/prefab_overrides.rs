//! Prefab overrides, like Unity's: changes made to the objects inside a
//! prefab instance are saved with the instance and re-applied whenever the
//! prefab spawns (on load, after Stop, after the prefab file changes).
//!
//! Nothing records edits as they happen. When an instance has spawned, the
//! values the prefab produced are kept as a [`PrefabBaseline`] (not saved);
//! [`refresh`] (run before every undo snapshot and every save) compares the
//! instance's objects with it and writes the differences into
//! [`PrefabOverrides`] on the instance, a normal saved component. So any way
//! of editing (Inspector, gizmo, API, scripts in edit mode) is covered, and
//! undo / redo restore overrides like any other component: when
//! `PrefabOverrides` changes, [`apply_changed_overrides`] makes the objects
//! match it (an override's value, else the baseline's).
//!
//! Objects are named by their path below the instance ("Lamp/Bulb"); a
//! repeated name gets `#n` ("Bulb#1"), an unnamed object `#n` by position
//! among the unnamed. Nested prefab instances and models are objects too, but
//! their own children belong to them (they keep their own overrides).
//!
//! Added and deleted objects: an object put under an instance's object (or
//! under the instance) is an *added object*. [`refresh`] marks it with
//! [`PrefabAttach`] (instance + the path of its parent), so the scene saves
//! it like any other object, without its `ChildOf` (the parent is spawned
//! from the prefab, not saved); after the instance spawns it is put back
//! under that path ([`reattach_added`]). Before an instance respawns (prefab
//! file changed, Stop, a deleted object coming back) its added objects are
//! detached ([`detach_added`]), or the respawn would despawn them with their
//! parent. A deleted object of the prefab is listed in
//! [`PrefabOverrides::removed`] and despawned again whenever the instance spawns.

use std::collections::HashMap;

use bevy::asset::{EphemeralHandleBehavior, HandleDeserializeProcessor, HandleSerializeProcessor};
use bevy::ecs::archetype::ArchetypeId;
use bevy::prelude::*;
use bevy::reflect::TypeRegistry;
use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use bevy::world_serialization::WorldInstanceReady;
use serde::de::DeserializeSeed;

use crate::components::{EditorOnly, Prefab, is_instance_root};
use crate::play::SimulationState;
use crate::scene::SceneComponentRegistry;

/// One changed component of an object inside a prefab instance.
#[derive(Reflect, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[reflect(Default, Debug, Clone)]
pub struct PrefabOverride {
    /// The object's path below the instance, e.g. "Lamp/Bulb".
    pub object: String,
    /// The component's type path.
    pub component: String,
    /// The component as RON; empty = the component was removed.
    pub value: String,
}

/// The overrides of a prefab instance (saved with the scene). Maintained by
/// the editor: edit the instance's objects and they appear here.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct PrefabOverrides {
    pub entries: Vec<PrefabOverride>,
    /// Paths of the prefab's objects deleted from this instance.
    /// (Scenes saved before this field existed load with it empty.)
    pub removed: Vec<String>,
}

impl PrefabOverrides {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.removed.is_empty()
    }
}

/// An object added to a prefab instance: saved with the scene and put under
/// the instance's object at `path` ("" = the instance itself) when it spawns.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct PrefabAttach {
    #[entities]
    pub instance: Entity,
    pub path: String,
}

impl Default for PrefabAttach {
    fn default() -> Self {
        Self { instance: Entity::PLACEHOLDER, path: String::new() }
    }
}

/// An added object waiting for its instance to spawn (runtime only).
#[derive(Component)]
pub struct PrefabAttachPending;

/// An instance whose objects are about to be spawned again: its added objects
/// wait for the new ones, and its overrides are not recomputed meanwhile.
#[derive(Component)]
pub struct PrefabRespawning;

/// Set with [`PrefabRespawning`] when the prefab file changed: Bevy decides in
/// the same `SpawnScene` run whether to respawn (it doesn't when the instance
/// was just spawned from the new file), so by `Last` either the instance
/// spawned or it never will.
#[derive(Component)]
pub struct PrefabRespawnCheck;

fn is_removed(removed: &[String], path: &str) -> bool {
    removed.iter().any(|r| r == path || path.strip_prefix(r.as_str()).is_some_and(|rest| rest.starts_with('/')))
}

/// What the prefab file spawned into an instance (runtime only).
#[derive(Component, Default)]
pub struct PrefabBaseline {
    /// (object path, entity, component type path -> RON)
    objects: Vec<(String, Entity, HashMap<String, String>)>,
    /// Frames in which values that systems fill in after spawning (script
    /// parameters, default materials) still go into the baseline.
    settle_frames: u8,
    /// Per object: archetype and component RON as of the last [`refresh`],
    /// so unchanged objects are not serialized again.
    seen: HashMap<Entity, (ArchetypeId, HashMap<String, String>)>,
    seen_at: Option<bevy::ecs::change_detection::Tick>,
    /// The overrides the objects match (last applied or found). When the
    /// stored ones differ (undo, a loaded scene), they are applied first.
    known: Option<Vec<PrefabOverride>>,
    known_removed: Vec<String>,
    /// The change tick right after [`mark_added`] last ran: a `PrefabAttach`
    /// written later came from outside (a loaded scene, undo / redo).
    attach_at: Option<bevy::ecs::change_detection::Tick>,
}

/// Instances that spawned this frame (set by the observer, handled in `Last`).
#[derive(Component)]
pub struct PrefabSpawned;

const SETTLE_FRAMES: u8 = 3;

pub fn on_instance_ready(ev: On<WorldInstanceReady>, prefabs: Query<(), With<Prefab>>, mut commands: Commands) {
    if prefabs.contains(ev.entity)
        && let Ok(mut ec) = commands.get_entity(ev.entity)
    {
        debug!("prefab instance {} spawned", ev.entity);
        ec.insert(PrefabSpawned);
    }
}

fn component_types(world: &World) -> Vec<(std::any::TypeId, bevy::ecs::component::ComponentId)> {
    let skip = [std::any::TypeId::of::<ChildOf>(), std::any::TypeId::of::<PrefabAttach>()];
    world
        .resource::<SceneComponentRegistry>()
        .entries
        .iter()
        .filter(|e| !skip.contains(&e.type_id))
        .filter_map(|e| world.components().get_id(e.type_id).map(|c| (e.type_id, c)))
        .collect()
}

/// The objects of an instance with their paths (depth first, not into nested instances).
fn objects(world: &World, root: Entity) -> Vec<(String, Entity)> {
    let mut out = Vec::new();
    let mut stack: Vec<(String, Entity)> = Vec::new();
    let push_children = |stack: &mut Vec<(String, Entity)>, prefix: &str, e: Entity| {
        let Some(children) = world.get::<Children>(e) else { return };
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut named: Vec<(String, Entity)> = Vec::new();
        for c in children.iter() {
            if world.get::<EditorOnly>(c).is_some() || world.get::<Transform>(c).is_none() || world.get::<PrefabAttach>(c).is_some() {
                continue;
            }
            let base = world.get::<Name>(c).map(|n| n.as_str().replace('/', "_")).unwrap_or_default();
            let k = seen.entry(base.clone()).or_insert(0);
            let name = match (base.is_empty(), *k) {
                (true, k) => format!("#{k}"),
                (false, 0) => base,
                (false, k) => format!("{base}#{k}"),
            };
            *k += 1;
            let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            named.push((path, c));
        }
        stack.extend(named.into_iter().rev());
    };
    push_children(&mut stack, "", root);
    while let Some((path, e)) = stack.pop() {
        if !is_instance_root(world, e) {
            push_children(&mut stack, &path, e);
        }
        out.push((path, e));
    }
    out
}

fn to_ron(world: &World, registry: &TypeRegistry, e: Entity, t: std::any::TypeId) -> Option<(String, String)> {
    let reg = registry.get(t)?;
    let value = reg.data::<ReflectComponent>()?.reflect(world.get_entity(e).ok()?)?;
    let processor = HandleSerializeProcessor { ephemeral_handle_behavior: EphemeralHandleBehavior::Silent };
    let ser = TypedReflectSerializer::with_processor(value.as_partial_reflect(), registry, &processor);
    Some((reg.type_info().type_path().to_string(), ron::to_string(&ser).ok()?))
}

/// Every scene component of `e` as (type path -> RON).
fn values(world: &World, registry: &TypeRegistry, types: &[(std::any::TypeId, bevy::ecs::component::ComponentId)], e: Entity) -> HashMap<String, String> {
    let Ok(er) = world.get_entity(e) else { return HashMap::new() };
    types.iter().filter(|(_, c)| er.contains_id(*c)).filter_map(|(t, _)| to_ron(world, registry, e, *t)).collect()
}

/// Set (or with an empty `value`, remove) component `type_path` on `e`.
fn write_component(world: &mut World, e: Entity, type_path: &str, value: &str) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = registry.get_with_type_path(type_path).ok_or_else(|| format!("unknown component {type_path}"))?;
    let rc = reg.data::<ReflectComponent>().ok_or_else(|| format!("{type_path} is not a component"))?.clone();
    if value.is_empty() {
        if let Ok(mut em) = world.get_entity_mut(e) {
            rc.remove(&mut em);
        }
        return Ok(());
    }
    let mut server = world.resource::<AssetServer>().clone();
    let mut processor = HandleDeserializeProcessor { load_from_path: &mut server };
    let mut de = ron::de::Deserializer::from_str(value).map_err(|e| e.to_string())?;
    let v = TypedReflectDeserializer::with_processor(reg, &registry, &mut processor).deserialize(&mut de).map_err(|e| e.to_string())?;
    let mut em = world.get_entity_mut(e).map_err(|e| e.to_string())?;
    rc.insert(&mut em, v.as_partial_reflect(), &registry);
    Ok(())
}

fn editing(world: &World) -> bool {
    world.get_resource::<State<SimulationState>>().is_none_or(|s| *s.get() == SimulationState::Editing)
}

/// Make the objects of `root` match its overrides (an override's value, else
/// the baseline's); components that are in neither are removed. Only what
/// differs is written.
pub fn apply(world: &mut World, root: Entity) {
    let Some(baseline) = world.get::<PrefabBaseline>(root) else { return };
    let overrides = world.get::<PrefabOverrides>(root).map(|o| o.entries.clone()).unwrap_or_default();
    let removed = world.get::<PrefabOverrides>(root).map(|o| o.removed.clone()).unwrap_or_default();
    let mut sorted = overrides.clone();
    sorted.sort();
    let objects = baseline.objects.clone();
    // A deleted object that should be back (undo, revert) only returns with a respawn.
    if objects.iter().any(|(p, e, _)| world.get_entity(*e).is_err() && !is_removed(&removed, p)) {
        respawn(world, root);
        return;
    }
    let types = component_types(world);
    let registry = world.resource::<AppTypeRegistry>().clone();
    for (path, e, base) in objects {
        if world.get_entity(e).is_err() {
            continue;
        }
        if is_removed(&removed, &path) {
            if let Ok(ec) = world.get_entity_mut(e) {
                ec.despawn();
            }
            continue;
        }
        let mut desired: HashMap<String, String> = base.clone();
        for o in overrides.iter().filter(|o| o.object == path) {
            desired.insert(o.component.clone(), o.value.clone());
        }
        let current = values(world, &registry.read(), &types, e);
        let mut writes: Vec<(String, String)> = Vec::new();
        for (t, v) in &desired {
            let have = current.get(t);
            if (v.is_empty() && have.is_some()) || (!v.is_empty() && have != Some(v)) {
                writes.push((t.clone(), v.clone()));
            }
        }
        for t in current.keys().filter(|t| !desired.contains_key(*t)) {
            writes.push((t.clone(), String::new()));
        }
        for (t, v) in writes {
            if let Err(err) = write_component(world, e, &t, &v) {
                warn!("prefab override {path} {t}: {err}");
            }
        }
    }
    if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
        b.known = Some(sorted);
        b.known_removed = removed;
    }
}

/// The instance's object at `path` ("" = the instance itself).
fn object_at(world: &World, root: Entity, path: &str) -> Option<Entity> {
    if path.is_empty() {
        return Some(root);
    }
    world.get::<PrefabBaseline>(root)?.objects.iter().find(|(p, e, _)| p == path && world.get_entity(*e).is_ok()).map(|(_, e, _)| *e)
}

/// The added objects of an instance.
fn added_of(world: &mut World, root: Entity) -> Vec<Entity> {
    world.query::<(Entity, &PrefabAttach)>().iter(world).filter(|(_, a)| a.instance == root).map(|(e, _)| e).collect()
}

/// Take an instance's added objects off its spawned objects (they would be
/// despawned with them); they go back after the next spawn.
pub fn detach_added(world: &mut World, root: Entity) {
    if world.get::<Prefab>(root).is_some() && world.get::<bevy::world_serialization::DynamicWorldRoot>(root).is_some() {
        world.entity_mut(root).insert(PrefabRespawning);
    }
    for e in added_of(world, root) {
        if world.get::<ChildOf>(e).is_some_and(|c| c.parent() != root) {
            world.entity_mut(e).insert(ChildOf(root));
        }
        world.entity_mut(e).insert(PrefabAttachPending);
    }
}

/// Spawn the instance's objects again from the prefab (keeping added objects).
pub fn respawn(world: &mut World, root: Entity) {
    detach_added(world, root);
    if let Some(mut r) = world.get_mut::<bevy::world_serialization::DynamicWorldRoot>(root) {
        r.set_changed();
    }
}

/// Put waiting added objects under their object, once their instance has spawned.
pub fn reattach_added(world: &mut World) {
    let pending: Vec<(Entity, Entity, String)> = world
        .query_filtered::<(Entity, &PrefabAttach), With<PrefabAttachPending>>()
        .iter(world)
        .map(|(e, a)| (e, a.instance, a.path.clone()))
        .collect();
    for (e, root, path) in pending {
        let Ok(rc) = world.get_entity(root) else {
            // The instance is gone: the object stays where it is.
            world.entity_mut(e).remove::<(PrefabAttach, PrefabAttachPending)>();
            continue;
        };
        if rc.get::<PrefabBaseline>().is_none() || rc.get::<PrefabSpawned>().is_some() || rc.get::<PrefabRespawning>().is_some() {
            continue; // not spawned (again) yet
        }
        let target = object_at(world, root, &path).unwrap_or_else(|| {
            warn!("prefab object '{path}' is gone; the added object stays under the instance");
            root
        });
        if world.get::<ChildOf>(e).map(|c| c.parent()) != Some(target) {
            world.entity_mut(e).insert(ChildOf(target));
        }
        world.entity_mut(e).remove::<PrefabAttachPending>();
    }
}

/// Added objects that were just written (a loaded scene, undo / redo) and are
/// not under anything wait for their instance.
fn mark_loaded_added(world: &mut World, state: &mut QueryState<(Entity, Option<&ChildOf>), (Changed<PrefabAttach>, Without<PrefabAttachPending>)>) {
    let loose: Vec<Entity> = state.iter(world).filter(|(_, c)| c.is_none()).map(|(e, _)| e).collect();
    for e in loose {
        world.entity_mut(e).insert(PrefabAttachPending);
    }
}

/// `SpawnScene`, right before Bevy's spawner (which reads the same events in
/// the same run): an instance's prefab file was reloaded and Bevy is about to
/// respawn its objects, so its added objects step aside first.
pub fn protect_added_on_reload(world: &mut World, mut reader: Local<Option<bevy::ecs::message::MessageCursor<AssetEvent<bevy::world_serialization::DynamicWorld>>>>) {
    let reader = reader.get_or_insert_with(Default::default);
    let modified: Vec<AssetId<bevy::world_serialization::DynamicWorld>> = reader
        .read(world.resource::<Messages<AssetEvent<bevy::world_serialization::DynamicWorld>>>())
        .filter_map(|ev| match ev {
            AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    if modified.is_empty() {
        return;
    }
    let roots: Vec<Entity> = world
        .query_filtered::<(Entity, &bevy::world_serialization::DynamicWorldRoot), With<Prefab>>()
        .iter(world)
        .filter(|(_, r)| modified.contains(&r.0.id()))
        .map(|(e, _)| e)
        .collect();
    for root in roots {
        debug!("prefab instance {root}: file modified, waiting for it to respawn (spawned before: {})", world.get::<PrefabBaseline>(root).is_some());
        detach_added(world, root);
        world.entity_mut(root).insert(PrefabRespawnCheck);
    }
}

/// Last: baseline for instances that just spawned (before their overrides are
/// applied), let derived values settle, and follow changed overrides.
#[allow(clippy::type_complexity)]
pub fn prefab_override_system(
    world: &mut World,
    mut changed_state: Local<Option<QueryState<Entity, (Changed<PrefabOverrides>, With<PrefabBaseline>)>>>,
    mut attach_state: Local<Option<QueryState<(Entity, Option<&ChildOf>), (Changed<PrefabAttach>, Without<PrefabAttachPending>)>>>,
) {
    let attach_state = attach_state.get_or_insert_with(|| QueryState::new(world));
    // 0. A reloaded file Bevy did not respawn from (the instance had just
    //    spawned from it): nothing is coming, stop waiting.
    let checked: Vec<(Entity, bool)> =
        world.query_filtered::<(Entity, Has<PrefabSpawned>), With<PrefabRespawnCheck>>().iter(world).collect();
    for (root, spawned) in checked {
        let mut ec = world.entity_mut(root);
        ec.remove::<PrefabRespawnCheck>();
        if !spawned {
            debug!("prefab instance {root}: Bevy kept its objects");
            ec.remove::<PrefabRespawning>();
        }
    }
    mark_loaded_added(world, attach_state);
    let types = component_types(world);
    let registry = world.resource::<AppTypeRegistry>().clone();
    // 1. Just spawned: take the baseline, then apply the saved overrides.
    let spawned: Vec<Entity> = world.query_filtered::<Entity, With<PrefabSpawned>>().iter(world).collect();
    for root in &spawned {
        let objs = objects(world, *root);
        let reg = registry.read();
        let baseline = PrefabBaseline {
            objects: objs.into_iter().map(|(p, e)| (p, e, values(world, &reg, &types, e))).collect(),
            settle_frames: SETTLE_FRAMES,
            ..default()
        };
        drop(reg);
        world.entity_mut(*root).remove::<(PrefabSpawned, PrefabRespawning)>().insert(baseline);
        apply(world, *root);
    }
    // 2. Settling: values filled in after spawning join the baseline (only
    //    where there is no override).
    let settling: Vec<Entity> = world
        .query::<(Entity, &PrefabBaseline)>()
        .iter(world)
        .filter(|(e, b)| b.settle_frames > 0 && !spawned.contains(e))
        .map(|(e, _)| e)
        .collect();
    for root in settling {
        let overridden: Vec<(String, String)> = world
            .get::<PrefabOverrides>(root)
            .map(|o| o.entries.iter().map(|x| (x.object.clone(), x.component.clone())).collect())
            .unwrap_or_default();
        let Some(mut baseline) = world.entity_mut(root).take::<PrefabBaseline>() else { continue };
        {
            let reg = registry.read();
            for (path, e, base) in baseline.objects.iter_mut() {
                for (t, v) in values(world, &reg, &types, *e) {
                    if !overridden.iter().any(|(p, c)| p == path && *c == t) {
                        base.insert(t, v);
                    }
                }
            }
        }
        baseline.settle_frames -= 1;
        world.entity_mut(root).insert(baseline);
    }
    // 3. Overrides changed (undo / redo, revert, a loaded scene): follow them.
    let state = changed_state.get_or_insert_with(|| QueryState::new(world));
    let mut changed: Vec<Entity> = state.iter(world).filter(|e| !spawned.contains(e)).collect();
    // Undo to before an instance's first override removes the component
    // (no change event): the objects still match the old overrides.
    changed.extend(
        world
            .query_filtered::<(Entity, &PrefabBaseline), Without<PrefabOverrides>>()
            .iter(world)
            .filter(|(e, b)| !spawned.contains(e) && (b.known.as_ref().is_some_and(|k| !k.is_empty()) || !b.known_removed.is_empty()))
            .map(|(e, _)| e),
    );
    for root in changed {
        apply(world, root);
    }
    // 4. Added objects back under their objects.
    reattach_added(world);
}

/// Recompute every instance's overrides from its objects (call before saving
/// or taking an undo snapshot). Writes `PrefabOverrides` only where it changed.
pub fn refresh(world: &mut World) {
    if !editing(world) {
        return;
    }
    let roots: Vec<Entity> = world.query_filtered::<Entity, With<PrefabBaseline>>().iter(world).collect();
    if roots.is_empty() {
        return;
    }
    let types = component_types(world);
    let ids: Vec<bevy::ecs::component::ComponentId> = types.iter().map(|(_, c)| *c).collect();
    let registry = world.resource::<AppTypeRegistry>().clone();
    let this_run = world.read_change_tick();
    for root in roots {
        // Stored overrides the objects do not match yet (undo / redo, a
        // loaded scene): apply them before comparing.
        let mut stored = world.get::<PrefabOverrides>(root).map(|o| o.entries.clone()).unwrap_or_default();
        stored.sort();
        let stored_removed = world.get::<PrefabOverrides>(root).map(|o| o.removed.clone()).unwrap_or_default();
        if world.get::<PrefabBaseline>(root).is_some_and(|b| b.known.as_ref() != Some(&stored) || b.known_removed != stored_removed) {
            apply(world, root);
        }
        // Respawning: the stored overrides stand until the objects are back.
        if world.get::<PrefabRespawning>(root).is_some() {
            continue;
        }
        mark_added(world, root);
        // (Its own inserts run observers, which advance the tick: take it after.)
        let attach_at = world.read_change_tick();
        world.increment_change_tick();
        if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
            b.attach_at = Some(attach_at);
        }
        let Some(mut baseline) = world.entity_mut(root).take::<PrefabBaseline>() else { continue };
        let mut entries: Vec<PrefabOverride> = Vec::new();
        let mut removed: Vec<String> = Vec::new();
        {
            let reg = registry.read();
            for (path, e, base) in &baseline.objects {
                let Ok(er) = world.get_entity(*e) else {
                    // Deleted (its children went with it: only the topmost is listed).
                    if !removed.iter().any(|r| path.starts_with(&format!("{r}/"))) {
                        removed.push(path.clone());
                    }
                    continue;
                };
                let archetype = er.archetype().id();
                let fresh = match (baseline.seen.get(e), baseline.seen_at) {
                    (Some((a, _)), Some(at)) if *a == archetype => {
                        ids.iter().any(|&id| er.get_change_ticks_by_id(id).is_some_and(|t| t.is_changed(at, this_run)))
                    }
                    _ => true,
                };
                if fresh {
                    let now = values(world, &reg, &types, *e);
                    baseline.seen.insert(*e, (archetype, now));
                }
                let now = &baseline.seen[e].1;
                for (t, v) in now {
                    if base.get(t) != Some(v) {
                        entries.push(PrefabOverride { object: path.clone(), component: t.clone(), value: v.clone() });
                    }
                }
                for t in base.keys().filter(|t| !now.contains_key(*t)) {
                    entries.push(PrefabOverride { object: path.clone(), component: t.clone(), value: String::new() });
                }
            }
        }
        entries.sort();
        removed.sort();
        baseline.seen_at = Some(this_run);
        baseline.known = Some(entries.clone());
        baseline.known_removed = removed.clone();
        // Writes after this point carry a newer tick than `seen_at`.
        world.increment_change_tick();
        world.entity_mut(root).insert(baseline);
        let fresh = PrefabOverrides { entries, removed };
        let unchanged = world.get::<PrefabOverrides>(root).map_or(fresh.is_empty(), |o| *o == fresh);
        if !unchanged {
            world.entity_mut(root).insert(fresh);
        }
    }
}

/// Drop an instance's overrides: its objects go back to the prefab's values.
pub fn revert(world: &mut World, root: Entity) {
    // Added objects go, deleted ones come back.
    for e in added_of(world, root) {
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
        }
    }
    if let Some(mut o) = world.get_mut::<PrefabOverrides>(root) {
        o.entries.clear();
        o.removed.clear();
    }
    apply(world, root);
    if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
        b.seen.clear();
    }
}

/// The objects now are what the prefab gives (after writing the instance into
/// the prefab file): take them as the baseline and clear the overrides.
pub fn rebase(world: &mut World, root: Entity) {
    // Added objects were written into the prefab: they are its objects now.
    for e in added_of(world, root) {
        world.entity_mut(e).remove::<(PrefabAttach, PrefabAttachPending)>();
    }
    let types = component_types(world);
    let registry = world.resource::<AppTypeRegistry>().clone();
    let objs = objects(world, root);
    let reg = registry.read();
    let baseline = PrefabBaseline {
        objects: objs.into_iter().map(|(p, e)| (p, e, values(world, &reg, &types, e))).collect(),
        ..default()
    };
    drop(reg);
    world.entity_mut(root).insert(baseline);
    if let Some(mut o) = world.get_mut::<PrefabOverrides>(root) {
        o.entries.clear();
        o.removed.clear();
    }
}

/// The objects under an instance that are not the prefab's (direct children of
/// its objects or of the instance) get [`PrefabAttach`] with their parent's path;
/// a `PrefabAttach` on an object that left the instance is dropped.
fn mark_added(world: &mut World, root: Entity) {
    let Some(baseline) = world.get::<PrefabBaseline>(root) else { return };
    let mut parents: HashMap<Entity, String> = baseline.objects.iter().map(|(p, e, _)| (*e, p.clone())).collect();
    parents.insert(root, String::new());
    let mut want: Vec<(Entity, String)> = Vec::new();
    for (&parent, path) in &parents {
        // Nested instances and models own their children.
        if parent != root && is_instance_root(world, parent) {
            continue;
        }
        let Some(children) = world.get::<Children>(parent) else { continue };
        for c in children.iter() {
            if parents.contains_key(&c) || world.get::<EditorOnly>(c).is_some() || world.get::<Transform>(c).is_none() {
                continue;
            }
            want.push((c, path.clone()));
        }
    }
    // Like Unity: an object put on an instance whose prefab has one root
    // object goes under that object (the Hierarchy shows them as one).
    let tops: Vec<(String, Entity)> = baseline_tops(world, root);
    if let [(top_path, top)] = &tops[..] {
        for (e, path) in want.iter_mut() {
            if path.is_empty() {
                world.entity_mut(*e).insert(ChildOf(*top));
                *path = top_path.clone();
            }
        }
    }
    for (e, path) in &want {
        let next = PrefabAttach { instance: root, path: path.clone() };
        if world.get::<PrefabAttach>(*e) != Some(&next) && world.get::<PrefabAttachPending>(*e).is_none() {
            world.entity_mut(*e).insert(next);
        }
    }
    // Not under the instance: just written without a parent (a loaded scene,
    // undo / redo) and waiting to go back, or dragged out by the user (its
    // marker is older than the last refresh), then an ordinary object again.
    let seen_at = world.get::<PrefabBaseline>(root).and_then(|b| b.attach_at);
    let now = world.read_change_tick();
    for e in added_of(world, root) {
        if want.iter().any(|(w, _)| *w == e) || world.get::<PrefabAttachPending>(e).is_some() {
            continue;
        }
        let just_written = world.get::<ChildOf>(e).is_none()
            && match (seen_at, world.entity(e).get_change_ticks::<PrefabAttach>()) {
                (Some(at), Some(t)) => t.is_changed(at, now),
                _ => true,
            };
        if just_written {
            world.entity_mut(e).insert(PrefabAttachPending);
        } else {
            world.entity_mut(e).remove::<PrefabAttach>();
        }
    }
}

/// The prefab's top-level objects in an instance (that still exist).
fn baseline_tops(world: &World, root: Entity) -> Vec<(String, Entity)> {
    world
        .get::<PrefabBaseline>(root)
        .map(|b| b.objects.iter().filter(|(p, e, _)| !p.contains('/') && world.get_entity(*e).is_ok()).map(|(p, e, _)| (p.clone(), *e)).collect())
        .unwrap_or_default()
}

/// The overridden components of `object` (an entity inside an instance): the
/// instance and the type paths.
pub fn overrides_of(world: &World, object: Entity) -> Option<(Entity, Vec<String>)> {
    let mut cur = world.get::<ChildOf>(object).map(|c| c.parent());
    while let Some(root) = cur {
        if let Some(b) = world.get::<PrefabBaseline>(root) {
            let (path, _, _) = b.objects.iter().find(|(_, e, _)| *e == object)?;
            let list = world
                .get::<PrefabOverrides>(root)
                .map(|o| o.entries.iter().filter(|x| x.object == *path).map(|x| x.component.clone()).collect())
                .unwrap_or_default();
            return Some((root, list));
        }
        cur = world.get::<ChildOf>(root).map(|c| c.parent());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_paths_cover_their_children() {
        let removed = vec!["Lamp/Shade".to_string()];
        assert!(is_removed(&removed, "Lamp/Shade"));
        assert!(is_removed(&removed, "Lamp/Shade/Glass"));
        assert!(!is_removed(&removed, "Lamp/Shade2"), "a prefix of the name is not a child");
        assert!(!is_removed(&removed, "Lamp"));
    }

    #[test]
    fn objects_are_named_by_path() {
        let mut world = World::new();
        let root = world.spawn((Prefab { path: "p.scn.ron".into() }, Transform::default())).id();
        let lamp = world.spawn((Name::new("Lamp"), Transform::default(), ChildOf(root))).id();
        let a = world.spawn((Name::new("Bulb"), Transform::default(), ChildOf(lamp))).id();
        let b = world.spawn((Name::new("Bulb"), Transform::default(), ChildOf(lamp))).id();
        let c = world.spawn((Transform::default(), ChildOf(lamp))).id();
        // A nested instance is an object, its children are not.
        let nested = world.spawn((Name::new("Inner"), Prefab { path: "q.scn.ron".into() }, Transform::default(), ChildOf(lamp))).id();
        world.spawn((Name::new("Hidden"), Transform::default(), ChildOf(nested)));
        let found = objects(&world, root);
        assert_eq!(
            found,
            vec![
                ("Lamp".to_string(), lamp),
                ("Lamp/Bulb".to_string(), a),
                ("Lamp/Bulb#1".to_string(), b),
                ("Lamp/#0".to_string(), c),
                ("Lamp/Inner".to_string(), nested),
            ]
        );
    }
}
