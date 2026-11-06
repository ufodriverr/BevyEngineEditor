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
}

/// Instances that spawned this frame (set by the observer, handled in `Last`).
#[derive(Component)]
pub struct PrefabSpawned;

const SETTLE_FRAMES: u8 = 3;

pub fn on_instance_ready(ev: On<WorldInstanceReady>, prefabs: Query<(), With<Prefab>>, mut commands: Commands) {
    if prefabs.contains(ev.entity)
        && let Ok(mut ec) = commands.get_entity(ev.entity)
    {
        ec.insert(PrefabSpawned);
    }
}

fn component_types(world: &World) -> Vec<(std::any::TypeId, bevy::ecs::component::ComponentId)> {
    let child_of = std::any::TypeId::of::<ChildOf>();
    world
        .resource::<SceneComponentRegistry>()
        .entries
        .iter()
        .filter(|e| e.type_id != child_of)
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
            if world.get::<EditorOnly>(c).is_some() || world.get::<Transform>(c).is_none() {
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
    let mut sorted = overrides.clone();
    sorted.sort();
    let objects = baseline.objects.clone();
    let types = component_types(world);
    let registry = world.resource::<AppTypeRegistry>().clone();
    for (path, e, base) in objects {
        if world.get_entity(e).is_err() {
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
    }
}

/// Last: baseline for instances that just spawned (before their overrides are
/// applied), let derived values settle, and follow changed overrides.
pub fn prefab_override_system(world: &mut World, mut changed_state: Local<Option<QueryState<Entity, (Changed<PrefabOverrides>, With<PrefabBaseline>)>>>) {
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
        world.entity_mut(*root).remove::<PrefabSpawned>().insert(baseline);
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
    let changed: Vec<Entity> = state.iter(world).filter(|e| !spawned.contains(e)).collect();
    for root in changed {
        apply(world, root);
    }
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
        if world.get::<PrefabBaseline>(root).is_some_and(|b| b.known.as_ref() != Some(&stored)) {
            apply(world, root);
        }
        let Some(mut baseline) = world.entity_mut(root).take::<PrefabBaseline>() else { continue };
        let mut entries: Vec<PrefabOverride> = Vec::new();
        {
            let reg = registry.read();
            for (path, e, base) in &baseline.objects {
                let Ok(er) = world.get_entity(*e) else { continue };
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
        baseline.seen_at = Some(this_run);
        baseline.known = Some(entries.clone());
        // Writes after this point carry a newer tick than `seen_at`.
        world.increment_change_tick();
        world.entity_mut(root).insert(baseline);
        let unchanged = world.get::<PrefabOverrides>(root).map_or(entries.is_empty(), |o| o.entries == entries);
        if !unchanged {
            world.entity_mut(root).insert(PrefabOverrides { entries });
        }
    }
}

/// Drop an instance's overrides: its objects go back to the prefab's values.
pub fn revert(world: &mut World, root: Entity) {
    if let Some(mut o) = world.get_mut::<PrefabOverrides>(root) {
        o.entries.clear();
    }
    apply(world, root);
    if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
        b.seen.clear();
    }
}

/// The objects now are what the prefab gives (after writing the instance into
/// the prefab file): take them as the baseline and clear the overrides.
pub fn rebase(world: &mut World, root: Entity) {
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
    }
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
