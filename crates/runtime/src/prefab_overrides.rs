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
//!
//! **Model instances** (a [`GltfModel`] object, Unity's model prefab instance)
//! use the same machinery: renaming a part, moving it, hiding it, adding or
//! removing components on it, adding objects under it and deleting parts are
//! saved as the model object's `PrefabOverrides` and re-applied whenever the
//! model spawns (scene load, reimport of the file, Stop). Bevy spawns a glTF
//! scene as one root entity (named after the scene, "Scene0") holding the top
//! nodes; the file has no such node, so it is marked [`ModelSceneRoot`] and
//! skipped: paths start below it ("Armature/Hips"), the Hierarchy lists its
//! children directly under the model object, and objects added to the model
//! object go under it ([`content_root`]). Every part keeps the name it has in
//! the file as [`ModelNodeName`]: animation binds by those names (Bevy's
//! `AnimationTargetId` is set when the model spawns), so renaming a part is a
//! label in this scene and does not change what animates it.
//!
//! Animated parts: while an animation plays on a model in edit mode (an
//! Animator or ModelAnimation preview), the Transform of the parts it drives
//! is the animation's, not an edit: it is neither recorded as an override nor
//! taken into the baseline ([`is_driven`]).
//!
//! **Per property** (Unity's): a changed field of a component is stored as
//! that field alone ([`PrefabOverride::field`], a reflect path like
//! ".translation", see [`properties`]), so the prefab's later changes to the
//! component's other fields still arrive and one field can be reverted
//! ([`revert_property`]) or applied ([`rebase_property`]) by itself. Added
//! and removed components, and components that are one value (Name), are
//! stored whole (an empty `field`). Scenes saved before this load as whole
//! components and are split on the next [`refresh`].
//!
//! **Objects added by a file to an instance nested in it** (a prefab
//! variant's added objects: the variant file holds them with a
//! [`PrefabAttach`] to its root, an instance of the base) are parts of the
//! outer instance like its other objects, named "<nested>/<path>/+<name>"
//! ([`objects`]); they go under their object once the nested instance has
//! spawned. Objects put in a scene under a nested instance's objects are
//! added objects of the outermost instance (the nested one is not saved in
//! the scene), with the path through it ("Lamp Variant/Lamp/Bulb").

pub mod properties;

use std::collections::HashMap;

use bevy::asset::{EphemeralHandleBehavior, HandleDeserializeProcessor, HandleSerializeProcessor};
use bevy::ecs::archetype::ArchetypeId;
use bevy::prelude::*;
use bevy::reflect::TypeRegistry;
use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use bevy::world_serialization::{DynamicWorldRoot, WorldAssetRoot, WorldInstanceReady, WorldInstanceSpawner};
use serde::de::DeserializeSeed;

use crate::components::{EditorOnly, GltfModel, Prefab, is_instance_root};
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
    /// One property of the component, as a reflect path (".translation",
    /// ".settings.radius"); `value` is then that property's value. Empty =
    /// the whole component (added, removed, or one value like Name).
    /// (Scenes saved before this field existed load with it empty.)
    pub field: String,
    /// The component (or the property) as RON; empty with no `field` = the
    /// component was removed.
    pub value: String,
}

impl PrefabOverride {
    /// The same object, component and property.
    pub fn same_key(&self, other: &PrefabOverride) -> bool {
        self.object == other.object && self.component == other.component && self.field == other.field
    }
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

/// The entity Bevy's spawner puts between a glTF scene's object and the
/// scene's top nodes (named after the scene, "Scene0"). The model file has no
/// such node and Unity shows none, so the editor never shows it: its children
/// are listed under the model object, paths skip it. It stays because it
/// carries the file's coordinate conversion. Set when the scene spawns
/// (runtime only, never saved).
#[derive(Component, Clone, Copy, Debug)]
pub struct ModelSceneRoot;

/// A model part's name in the model file, set when the model spawns (runtime
/// only). Animation and retargeting go by these names, so a renamed part
/// (an override) still animates.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct ModelNodeName(pub String);

/// The `ModelSceneRoot` under a model object (a `GltfModel`, or a glTF scene
/// a game spawns with `WorldAssetRoot`), once the scene has spawned.
pub fn model_scene_root(world: &World, model: Entity) -> Option<Entity> {
    world.get::<Children>(model)?.iter().find(|c| world.get::<ModelSceneRoot>(*c).is_some())
}

/// The entity whose children are an instance's top objects: a model's scene
/// root, else the instance itself. Objects added at the top of an instance
/// go under it.
pub fn content_root(world: &World, root: Entity) -> Entity {
    model_scene_root(world, root).unwrap_or(root)
}

/// The parent as the editor shows it: a model's top node's parent is the
/// model object (its [`ModelSceneRoot`] is skipped).
pub fn shown_parent(world: &World, e: Entity) -> Option<Entity> {
    let p = world.get::<ChildOf>(e)?.parent();
    if world.get::<ModelSceneRoot>(p).is_some() { world.get::<ChildOf>(p).map(|c| c.parent()) } else { Some(p) }
}

/// The children as the editor shows them: a [`ModelSceneRoot`] child is
/// replaced by its own children.
pub fn shown_children(world: &World, e: Entity) -> Vec<Entity> {
    let Some(children) = world.get::<Children>(e) else { return Vec::new() };
    let mut out = Vec::with_capacity(children.len());
    for c in children.iter() {
        if world.get::<ModelSceneRoot>(c).is_some() {
            out.extend(world.get::<Children>(c).map(|cc| cc.to_vec()).unwrap_or_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// An instance whose objects carry overrides: a prefab instance or a model.
pub fn is_override_root(world: &World, e: Entity) -> bool {
    world.get::<Prefab>(e).is_some() || world.get::<GltfModel>(e).is_some()
}

/// The type path of `Transform` (what an animation drives).
fn transform_path() -> &'static str {
    <Transform as bevy::reflect::TypePath>::type_path()
}

/// The type path of [`PrefabOverrides`].
fn overrides_path() -> &'static str {
    <PrefabOverrides as bevy::reflect::TypePath>::type_path()
}

// ---- nested instances (prefab variants) -------------------------------------
//
// An instance inside another instance (a prefab variant's root, which is an
// instance of its base, inside an instance of the variant; a prefab placed in
// a prefab) arrives with the `PrefabOverrides` its file gave it. The outer
// instance's override of that component is stored as a *delta* against the
// file's value ([`overrides_delta`]) and applied by merging
// ([`overrides_merge`]), so a later change of the file's own overrides (the
// variant's) still reaches instances that changed something else.

/// In a delta, an entry with this value means "this component is not
/// overridden here": the file's override of it is dropped.
pub const NOT_OVERRIDDEN: &str = "#inherit";

/// In a delta's `removed`, a path with this prefix brings back an object the
/// file's overrides delete.
pub const RESTORED_PREFIX: &str = "!";

/// What `now` changes in `base` (both a nested instance's overrides), as
/// another `PrefabOverrides`: new or changed entries, [`NOT_OVERRIDDEN`] for
/// entries of `base` that `now` lacks, extra deleted paths, and
/// [`RESTORED_PREFIX`]ed paths that `base` deletes and `now` doesn't.
pub fn overrides_delta(base: &PrefabOverrides, now: &PrefabOverrides) -> PrefabOverrides {
    let mut entries: Vec<PrefabOverride> = now.entries.iter().filter(|o| !base.entries.contains(o)).cloned().collect();
    for b in &base.entries {
        if !now.entries.iter().any(|o| o.same_key(b)) {
            entries.push(PrefabOverride { value: NOT_OVERRIDDEN.to_string(), ..b.clone() });
        }
    }
    let mut removed: Vec<String> = now.removed.iter().filter(|r| !base.removed.contains(r)).cloned().collect();
    removed.extend(base.removed.iter().filter(|r| !now.removed.contains(r)).map(|r| format!("{RESTORED_PREFIX}{r}")));
    entries.sort();
    removed.sort();
    PrefabOverrides { entries, removed }
}

/// `base` with `delta` ([`overrides_delta`]) applied.
pub fn overrides_merge(base: &PrefabOverrides, delta: &PrefabOverrides) -> PrefabOverrides {
    let mut entries = base.entries.clone();
    for d in &delta.entries {
        entries.retain(|e| !e.same_key(d));
        if d.value != NOT_OVERRIDDEN {
            entries.push(d.clone());
        }
    }
    let mut removed = base.removed.clone();
    for r in &delta.removed {
        match r.strip_prefix(RESTORED_PREFIX) {
            Some(path) => removed.retain(|x| x != path),
            None if !removed.contains(r) => removed.push(r.clone()),
            None => {}
        }
    }
    entries.sort();
    removed.sort();
    PrefabOverrides { entries, removed }
}

/// Read a `PrefabOverrides` value written as RON (by [`overrides_ron`] or a
/// scene file).
pub fn parse_overrides(registry: &TypeRegistry, text: &str) -> Option<PrefabOverrides> {
    let reg = registry.get(std::any::TypeId::of::<PrefabOverrides>())?;
    let mut de = ron::de::Deserializer::from_str(text).ok()?;
    let v = TypedReflectDeserializer::new(reg, registry).deserialize(&mut de).ok()?;
    <PrefabOverrides as bevy::reflect::FromReflect>::from_reflect(v.as_partial_reflect())
}

/// A `PrefabOverrides` value as RON, as the overrides machinery writes components.
pub fn overrides_ron(registry: &TypeRegistry, value: &PrefabOverrides) -> Option<String> {
    let ser = TypedReflectSerializer::new(value, registry);
    ron::to_string(&ser).ok()
}

/// The outer instance's override of a nested instance's overrides, from the
/// file's value (`base`) and the value now: `Some(None)` = no difference,
/// `Some(Some(delta))`, or `None` when either can't be read.
fn nested_delta(registry: &TypeRegistry, base: &str, now: &str) -> Option<Option<String>> {
    let (b, n) = (parse_overrides(registry, base)?, parse_overrides(registry, now)?);
    let delta = overrides_delta(&b, &n);
    if delta.is_empty() {
        return Some(None);
    }
    overrides_ron(registry, &delta).map(Some)
}

/// The value a nested instance's overrides get: the file's (`base`) merged
/// with the outer override (`delta`). An override that isn't a delta (an
/// older scene stored the whole value) merges the same way.
fn nested_merged(registry: &TypeRegistry, base: &str, delta: &str) -> Option<String> {
    let merged = overrides_merge(&parse_overrides(registry, base)?, &parse_overrides(registry, delta)?);
    overrides_ron(registry, &merged)
}

/// The overrides `root` (an instance inside another instance: a prefab
/// variant's root in an instance of the variant, a prefab nested in a prefab)
/// got from the file that spawned it, as the outer instance's baseline holds
/// them. None for an instance of the scene itself (or the one open in Prefab
/// Mode): all its overrides are its own.
pub fn inherited_overrides(world: &World, root: Entity) -> Option<PrefabOverrides> {
    let (outer, _) = part_of(world, root)?;
    let baseline = world.get::<PrefabBaseline>(outer)?;
    let text = baseline.objects.iter().find(|(_, e, _)| *e == root)?.2.get(overrides_path())?;
    let registry = world.resource::<AppTypeRegistry>().read();
    parse_overrides(&registry, text)
}

/// Whether an animation plays on `e` now (its player is playing a clip): its
/// Transform is the animation's. Only in edit mode does this matter (an
/// Animator or ModelAnimation preview); overrides are not recorded in Play.
pub fn is_driven(world: &World, e: Entity) -> bool {
    world
        .get::<bevy::animation::AnimatedBy>(e)
        .and_then(|by| world.get::<bevy::animation::AnimationPlayer>(by.0))
        .is_some_and(|p| p.playing_animations().next().is_some())
}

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
    /// Per (object, component): the changed properties last found for a
    /// (baseline, current) pair of values, so [`refresh`] reads the two
    /// values again only when one of them changed.
    props: HashMap<(Entity, String), PropsFound>,
}

/// What [`refresh`] found for one overridden component of one object.
struct PropsFound {
    base: String,
    now: String,
    /// (property path, its value as RON); None = stored whole.
    props: Option<Vec<(String, String)>>,
}

/// The changed properties of `component` between `base` and `now` (both
/// RON), each with its value now; None when it is stored whole.
fn find_props(world: &World, registry: &TypeRegistry, component: &str, base: &str, now: &str) -> Option<Vec<(String, String)>> {
    let paths = properties::changed(world, registry, component, base, now)?;
    paths.into_iter().map(|p| properties::property(world, registry, component, now, &p).map(|v| (p, v))).collect()
}

/// Instances that spawned this frame (set by the observer, handled in `Last`).
#[derive(Component)]
pub struct PrefabSpawned;

const SETTLE_FRAMES: u8 = 3;

/// An instance spawned (Bevy's `WorldInstanceReady`, which carries the
/// instance id): a glTF scene's own root entity is marked
/// [`ModelSceneRoot`] and its parts get their file names
/// ([`ModelNodeName`]); prefab and model instances take their baseline in
/// `Last` ([`PrefabSpawned`]).
pub fn on_instance_ready(
    ev: On<WorldInstanceReady>,
    roots: Query<(Has<Prefab>, Has<GltfModel>, Has<WorldAssetRoot>)>,
    parents: Query<&ChildOf>,
    names: Query<&Name>,
    spawner: Res<WorldInstanceSpawner>,
    mut commands: Commands,
) {
    let Ok((prefab, model, gltf_scene)) = roots.get(ev.entity) else { return };
    if gltf_scene {
        // The instance's entities as the spawner mapped them: exactly one of
        // them (the scene's root) hangs directly from the object.
        for e in spawner.iter_instance_entities(ev.instance_id) {
            let Ok(mut ec) = commands.get_entity(e) else { continue };
            if parents.get(e).is_ok_and(|c| c.parent() == ev.entity) {
                ec.insert(ModelSceneRoot);
            } else if let Ok(name) = names.get(e) {
                ec.insert(ModelNodeName(name.as_str().to_string()));
            }
        }
    }
    if (prefab || model)
        && let Ok(mut ec) = commands.get_entity(ev.entity)
    {
        debug!("instance {} spawned", ev.entity);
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

/// The objects of an instance with their paths (depth first, not into nested
/// instances). A model's paths start below its scene root ([`content_root`]).
/// The objects the file attached to a nested instance (a variant's added
/// objects, see [`PrefabAttach`]) are this instance's, named
/// "<nested>/<their parent's path in it>/+<name>".
fn objects(world: &World, root: Entity) -> Vec<(String, Entity)> {
    // (Read only when the instance holds a nested one.)
    let mut attached: Option<AttachedObjects> = None;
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
    push_children(&mut stack, "", content_root(world, root));
    while let Some((path, e)) = stack.pop() {
        if !is_instance_root(world, e) {
            push_children(&mut stack, &path, e);
        } else {
            let by_instance = attached.get_or_insert_with(|| attached_objects(world));
            if let Some(list) = by_instance.get(&e) {
                let mut seen: HashMap<String, usize> = HashMap::new();
                let mut named: Vec<(String, Entity)> = Vec::new();
                for (under, name, c) in list {
                    let k = seen.entry(format!("{under}/{name}")).or_insert(0);
                    let leaf = if *k == 0 { format!("+{name}") } else { format!("+{name}#{k}") };
                    *k += 1;
                    let at = if under.is_empty() { format!("{path}/{leaf}") } else { format!("{path}/{under}/{leaf}") };
                    named.push((at, *c));
                }
                stack.extend(named.into_iter().rev());
            }
        }
        out.push((path, e));
    }
    out
}

/// Objects attached to instances, by instance: (their parent's path there,
/// their name, the object).
type AttachedObjects = HashMap<Entity, Vec<(String, String, Entity)>>;

/// Every object attached to an instance ([`PrefabAttach`]), by instance,
/// in a stable order.
fn attached_objects(world: &World) -> AttachedObjects {
    let mut map: AttachedObjects = HashMap::new();
    let Some(mut q) = world.try_query::<(Entity, &PrefabAttach, Option<&Name>)>() else { return map };
    for (e, a, name) in q.iter(world) {
        if world.get::<EditorOnly>(e).is_some() {
            continue;
        }
        let name = name.map(|n| n.as_str().replace('/', "_")).unwrap_or_default();
        map.entry(a.instance).or_default().push((a.path.clone(), name, e));
    }
    for list in map.values_mut() {
        list.sort_by(|a, b| (&a.0, &a.1, a.2.index()).cmp(&(&b.0, &b.1, b.2.index())));
    }
    map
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
    let mut de = ron::de::Deserializer::from_str(value).map_err(|e| e.to_string())?;
    // (Without an asset server, as in unit tests, asset handles can't load.)
    let v = match world.get_resource::<AssetServer>().cloned() {
        Some(mut server) => {
            let mut processor = HandleDeserializeProcessor { load_from_path: &mut server };
            TypedReflectDeserializer::with_processor(reg, &registry, &mut processor).deserialize(&mut de)
        }
        None => TypedReflectDeserializer::new(reg, &registry).deserialize(&mut de),
    }
    .map_err(|e| e.to_string())?;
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
        // Whole components first, then single properties on top of them.
        for o in overrides.iter().filter(|o| o.object == path && o.field.is_empty()) {
            // A nested instance's overrides: the file's merged with this override (a delta).
            let merged = (o.component == overrides_path() && !o.value.is_empty())
                .then(|| base.get(&o.component).and_then(|b| nested_merged(&registry.read(), b, &o.value)))
                .flatten();
            desired.insert(o.component.clone(), merged.unwrap_or_else(|| o.value.clone()));
        }
        let mut by_component: Vec<(&str, Vec<(&str, &str)>)> = Vec::new();
        for o in overrides.iter().filter(|o| o.object == path && !o.field.is_empty()) {
            match by_component.iter_mut().find(|(c, _)| *c == o.component) {
                Some((_, props)) => props.push((o.field.as_str(), o.value.as_str())),
                None => by_component.push((o.component.as_str(), vec![(o.field.as_str(), o.value.as_str())])),
            }
        }
        for (component, props) in by_component {
            // (A component the object no longer has: nothing to set the properties on.)
            let Some(start) = desired.get(component).filter(|v| !v.is_empty()) else { continue };
            match properties::patch(world, &registry.read(), component, start, &props) {
                Some(v) => {
                    desired.insert(component.to_string(), v);
                }
                None => warn!("prefab override {path} {component}: its properties can't be applied"),
            }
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
        // A playing animation owns the Transform (its rest pose has the override).
        if is_driven(world, e) {
            writes.retain(|(t, _)| t != transform_path());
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

/// The instance's object at `path` ("" = the instance itself; a model's
/// scene root).
fn object_at(world: &World, root: Entity, path: &str) -> Option<Entity> {
    if path.is_empty() {
        return Some(content_root(world, root));
    }
    world.get::<PrefabBaseline>(root)?.objects.iter().find(|(p, e, _)| p == path && world.get_entity(*e).is_ok()).map(|(_, e, _)| *e)
}

/// The instance has spawned its objects and is not about to spawn them again.
fn has_spawned(world: &World, root: Entity) -> bool {
    world.get_entity(root).is_ok_and(|rc| {
        rc.get::<PrefabBaseline>().is_some() && rc.get::<PrefabSpawned>().is_none() && rc.get::<PrefabRespawning>().is_none()
    })
}

/// Where an added object's parent path leads.
enum AttachTarget {
    /// The object it goes under.
    Found(Entity),
    /// Inside a nested instance that has not spawned (again) yet.
    Waiting,
    /// No such object (any more).
    Gone,
}

/// The object at `path` in `root` (spawned), also through the instances
/// nested in it ("Lamp Variant/Lamp/Bulb": the part "Lamp/Bulb" of the
/// nested instance "Lamp Variant").
fn attach_target(world: &World, root: Entity, path: &str) -> AttachTarget {
    if let Some(e) = object_at(world, root, path) {
        return AttachTarget::Found(e);
    }
    let Some(b) = world.get::<PrefabBaseline>(root) else { return AttachTarget::Waiting };
    for (p, e, _) in &b.objects {
        let Some(rest) = path.strip_prefix(p.as_str()).and_then(|r| r.strip_prefix('/')) else { continue };
        if world.get_entity(*e).is_err() || !is_instance_root(world, *e) {
            continue;
        }
        if !has_spawned(world, *e) {
            return AttachTarget::Waiting;
        }
        return attach_target(world, *e, rest);
    }
    AttachTarget::Gone
}

/// The added objects of an instance.
fn added_of(world: &mut World, root: Entity) -> Vec<Entity> {
    world.query::<(Entity, &PrefabAttach)>().iter(world).filter(|(_, a)| a.instance == root).map(|(e, _)| e).collect()
}

/// Take an instance's added objects off its spawned objects (they would be
/// despawned with them); they go back after the next spawn.
pub fn detach_added(world: &mut World, root: Entity) {
    let spawns = world.get::<DynamicWorldRoot>(root).is_some() || world.get::<WorldAssetRoot>(root).is_some();
    if is_override_root(world, root) && spawns {
        world.entity_mut(root).insert(PrefabRespawning);
    }
    // Its own added objects, and an outer instance's put under its objects
    // (a variant instance's objects added under the base's): each waits on
    // its own instance.
    let attached: Vec<(Entity, Entity)> = world.query::<(Entity, &PrefabAttach)>().iter(world).map(|(e, a)| (e, a.instance)).collect();
    for (e, instance) in attached {
        if instance != root && !is_below(world, e, root) {
            continue;
        }
        if world.get_entity(instance).is_err() {
            continue;
        }
        if world.get::<ChildOf>(e).is_some_and(|c| c.parent() != instance) {
            world.entity_mut(e).insert(ChildOf(instance));
        }
        world.entity_mut(e).insert(PrefabAttachPending);
    }
}

/// Whether `e` is somewhere below `ancestor`.
fn is_below(world: &World, e: Entity, ancestor: Entity) -> bool {
    let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
    while let Some(p) = cur {
        if p == ancestor {
            return true;
        }
        cur = world.get::<ChildOf>(p).map(|c| c.parent());
    }
    false
}

/// Spawn the instance's objects again from the prefab or model file
/// (keeping added objects).
pub fn respawn(world: &mut World, root: Entity) {
    detach_added(world, root);
    if let Some(mut r) = world.get_mut::<DynamicWorldRoot>(root) {
        r.set_changed();
    }
    if let Some(mut r) = world.get_mut::<WorldAssetRoot>(root) {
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
        if world.get_entity(root).is_err() {
            // The instance is gone: the object stays where it is.
            world.entity_mut(e).remove::<(PrefabAttach, PrefabAttachPending)>();
            continue;
        }
        if !has_spawned(world, root) {
            continue; // not spawned (again) yet
        }
        let target = match attach_target(world, root, &path) {
            AttachTarget::Found(t) => t,
            AttachTarget::Waiting => continue,
            AttachTarget::Gone => {
                warn!("prefab object '{path}' is gone; the added object stays under the instance");
                root
            }
        };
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

/// Which reloads Bevy's spawner respawns from: a file's `Modified` counts
/// only when that file had no `Added` / `Modified` in the last few runs (its
/// debounce: an entry per file, set to 0 by each event, dropped once older
/// than 2, aged after each run). The same bookkeeping as
/// `world_instance_spawner_system`, fed the same events in the same
/// `SpawnScene` run, so it agrees with it.
pub struct ReloadDebounce<A: Asset> {
    ages: HashMap<AssetId<A>, u32>,
}

impl<A: Asset> Default for ReloadDebounce<A> {
    fn default() -> Self {
        Self { ages: HashMap::new() }
    }
}

impl<A: Asset> ReloadDebounce<A> {
    /// One event, in order; true for a `Modified` that Bevy respawns from.
    pub fn event(&mut self, ev: &AssetEvent<A>) -> bool {
        match ev {
            AssetEvent::Added { id } => {
                self.ages.insert(*id, 0);
                false
            }
            AssetEvent::Modified { id } => self.ages.insert(*id, 0).is_none(),
            _ => false,
        }
    }

    /// After each run's events, as Bevy does.
    pub fn age(&mut self) {
        self.ages.retain(|_, age| {
            if *age > 2 {
                return false;
            }
            *age += 1;
            true
        });
    }
}

/// `SpawnScene`, right before Bevy's spawner (which reads the same events in
/// the same run): an instance's prefab file (or a model's file: reimported,
/// changed on disk) was reloaded and Bevy is about to respawn its objects, so
/// its added objects step aside first, and the instances nested in it are
/// unregistered (see [`unregister_nested`]).
#[allow(clippy::type_complexity)]
pub fn protect_added_on_reload(
    world: &mut World,
    mut reader: Local<Option<bevy::ecs::message::MessageCursor<AssetEvent<bevy::world_serialization::DynamicWorld>>>>,
    mut model_reader: Local<Option<bevy::ecs::message::MessageCursor<AssetEvent<bevy::world_serialization::WorldAsset>>>>,
    mut debounce: Local<ReloadDebounce<bevy::world_serialization::DynamicWorld>>,
    mut model_debounce: Local<ReloadDebounce<bevy::world_serialization::WorldAsset>>,
) {
    let reader = reader.get_or_insert_with(Default::default);
    let mut modified: Vec<AssetId<bevy::world_serialization::DynamicWorld>> = Vec::new();
    let mut respawned: Vec<AssetId<bevy::world_serialization::DynamicWorld>> = Vec::new();
    for ev in reader.read(world.resource::<Messages<AssetEvent<bevy::world_serialization::DynamicWorld>>>()) {
        if debounce.event(ev) {
            respawned.extend(match ev {
                AssetEvent::Modified { id } => Some(*id),
                _ => None,
            });
        }
        if let AssetEvent::Modified { id } = ev {
            modified.push(*id);
        }
    }
    debounce.age();
    let model_reader = model_reader.get_or_insert_with(Default::default);
    let mut models_modified: Vec<AssetId<bevy::world_serialization::WorldAsset>> = Vec::new();
    let mut models_respawned: Vec<AssetId<bevy::world_serialization::WorldAsset>> = Vec::new();
    if let Some(messages) = world.get_resource::<Messages<AssetEvent<bevy::world_serialization::WorldAsset>>>() {
        for ev in model_reader.read(messages) {
            if model_debounce.event(ev) {
                models_respawned.extend(match ev {
                    AssetEvent::Modified { id } => Some(*id),
                    _ => None,
                });
            }
            if let AssetEvent::Modified { id } = ev {
                models_modified.push(*id);
            }
        }
    }
    model_debounce.age();
    if modified.is_empty() && models_modified.is_empty() {
        return;
    }
    let mut roots: Vec<Entity> = world
        .query_filtered::<(Entity, &DynamicWorldRoot), With<Prefab>>()
        .iter(world)
        .filter(|(_, r)| modified.contains(&r.0.id()))
        .map(|(e, _)| e)
        .collect();
    roots.extend(
        world
            .query_filtered::<(Entity, &WorldAssetRoot), With<GltfModel>>()
            .iter(world)
            .filter(|(_, r)| models_modified.contains(&r.0.id()))
            .map(|(e, _)| e),
    );
    for root in roots {
        debug!("prefab instance {root}: file modified, waiting for it to respawn (spawned before: {})", world.get::<PrefabBaseline>(root).is_some());
        detach_added(world, root);
        world.entity_mut(root).insert(PrefabRespawnCheck);
    }
    // (After the added objects stepped aside: they and what they hold stay.)
    unregister_nested(world, &respawned, &models_respawned);
}

/// Instances nested in the ones Bevy respawns in this run (a prefab inside a
/// prefab, a model inside a prefab; a variant holds its base) are despawned
/// with them, but inside Bevy's spawner run their remove hooks can't reach
/// the spawner (it is taken out of the world) to unregister them. It would
/// keep them with a dead parent and panic ("Entity despawned") once their
/// own file reloads: in the same run when a variant and its base were saved
/// together, or later. So they are unregistered here, while it can be
/// reached; their entities go with the outer instance anyway.
fn unregister_nested(
    world: &mut World,
    respawned: &[AssetId<bevy::world_serialization::DynamicWorld>],
    models_respawned: &[AssetId<bevy::world_serialization::WorldAsset>],
) {
    if respawned.is_empty() && models_respawned.is_empty() {
        return;
    }
    let mut outer: Vec<Entity> = world
        .query::<(Entity, &DynamicWorldRoot)>()
        .iter(world)
        .filter(|(_, r)| respawned.contains(&r.0.id()))
        .map(|(e, _)| e)
        .collect();
    outer.extend(
        world.query::<(Entity, &WorldAssetRoot)>().iter(world).filter(|(_, r)| models_respawned.contains(&r.0.id())).map(|(e, _)| e),
    );
    let mut nested: Vec<bevy::world_serialization::InstanceId> = Vec::new();
    for root in outer {
        let mut stack: Vec<Entity> = world.get::<Children>(root).map(|c| c.to_vec()).unwrap_or_default();
        while let Some(e) = stack.pop() {
            if let Some(instance) = world.get::<bevy::world_serialization::WorldInstance>(e) {
                nested.push(**instance);
            }
            if let Some(children) = world.get::<Children>(e) {
                stack.extend(children.iter());
            }
        }
    }
    if nested.is_empty() {
        return;
    }
    debug!("unregistering {} nested instance(s) before their outer instances respawn", nested.len());
    let mut spawner = world.resource_mut::<WorldInstanceSpawner>();
    for id in nested {
        spawner.unregister_instance(id);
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
        // Objects the file attaches to an instance nested in it (a variant's
        // added objects) spawned right under this one: they go under their
        // object once that instance has spawned.
        let content = content_root(world, *root);
        let foreign: Vec<Entity> = world
            .get::<Children>(content)
            .map(|c| c.iter().filter(|c| world.get::<PrefabAttach>(*c).is_some_and(|a| a.instance != *root)).collect())
            .unwrap_or_default();
        for e in foreign {
            world.entity_mut(e).insert(PrefabAttachPending);
        }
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
                // (A preview that started meanwhile poses parts: not the file's values.)
                let driven = is_driven(world, *e);
                for (t, v) in values(world, &reg, &types, *e) {
                    if driven && t == transform_path() {
                        continue;
                    }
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
    // (Editor-only instances are never saved: the scene shown around a
    // prefab in Prefab Mode In Context, previews.)
    let mut roots: Vec<Entity> = world.query_filtered::<Entity, (With<PrefabBaseline>, Without<EditorOnly>)>().iter(world).collect();
    if roots.is_empty() {
        return;
    }
    // Inner instances first (a model inside a prefab): their overrides are a
    // component the outer instance records in the same pass.
    roots.sort_by_cached_key(|e| std::cmp::Reverse(depth(world, *e)));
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
        // (Objects put under a nested instance's objects are the outermost
        // instance's added objects: it is the one saved in the scene.)
        if part_of(world, root).is_none() {
            mark_added(world, root);
        }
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
                // A playing preview poses the part: its Transform override stays as it was.
                let driven = is_driven(world, *e);
                if driven {
                    entries.extend(stored.iter().filter(|o| o.object == *path && o.component == transform_path()).cloned());
                }
                for (t, v) in now {
                    if driven && t == transform_path() {
                        continue;
                    }
                    if base.get(t) != Some(v) {
                        // A nested instance's overrides: only what differs from the file's.
                        if t == overrides_path()
                            && let Some(b) = base.get(t)
                        {
                            if let Some(delta) = nested_delta(&reg, b, v) {
                                if let Some(delta) = delta {
                                    entries.push(PrefabOverride { object: path.clone(), component: t.clone(), field: String::new(), value: delta });
                                }
                                continue;
                            }
                        } else if let Some(b) = base.get(t) {
                            // A component of the file: one entry per changed property.
                            let key = (*e, t.clone());
                            let known = baseline.props.get(&key).filter(|f| f.base == *b && f.now == *v).map(|f| f.props.clone());
                            let props = match known {
                                Some(props) => props,
                                None => {
                                    let props = find_props(world, &reg, t, b, v);
                                    baseline.props.insert(key, PropsFound { base: b.clone(), now: v.clone(), props: props.clone() });
                                    props
                                }
                            };
                            if let Some(props) = props {
                                entries.extend(props.into_iter().map(|(field, value)| PrefabOverride {
                                    object: path.clone(),
                                    component: t.clone(),
                                    field,
                                    value,
                                }));
                                continue;
                            }
                        }
                        entries.push(PrefabOverride { object: path.clone(), component: t.clone(), field: String::new(), value: v.clone() });
                    }
                }
                for t in base.keys().filter(|t| !now.contains_key(*t)) {
                    entries.push(PrefabOverride { object: path.clone(), component: t.clone(), field: String::new(), value: String::new() });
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

/// How many ancestors `e` has.
fn depth(world: &World, e: Entity) -> usize {
    let mut n = 0;
    let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
    while let Some(p) = cur {
        n += 1;
        cur = world.get::<ChildOf>(p).map(|c| c.parent());
    }
    n
}

/// Drop one override of an instance: the object's component goes back to
/// the file's value (an added component goes, a removed one comes back).
/// Returns whether there was such an override.
pub fn revert_component(world: &mut World, root: Entity, object: &str, component: &str) -> bool {
    revert_matching(world, root, &|x: &PrefabOverride| x.object == object && x.component == component)
}

/// Drop one property override of an instance (`field`, a reflect path like
/// ".translation"; its parts too): the property goes back to the file's
/// value, the component's other overrides stay. Returns whether there was
/// such an override.
pub fn revert_property(world: &mut World, root: Entity, object: &str, component: &str, field: &str) -> bool {
    let field = properties::normalize_field(field);
    revert_matching(world, root, &|x: &PrefabOverride| {
        x.object == object && x.component == component && !x.field.is_empty() && properties::covers(&field, &x.field)
    })
}

/// Drop the overrides `matches` picks; a nested instance (a variant's root)
/// goes back to its file's overrides of them, if it has some.
fn revert_matching(world: &mut World, root: Entity, matches: &dyn Fn(&PrefabOverride) -> bool) -> bool {
    let mut inherited: Vec<PrefabOverride> =
        inherited_overrides(world, root).map(|i| i.entries.into_iter().filter(|x| matches(x)).collect()).unwrap_or_default();
    inherited.sort();
    let mut current: Vec<PrefabOverride> =
        world.get::<PrefabOverrides>(root).map(|o| o.entries.iter().filter(|x| matches(x)).cloned().collect()).unwrap_or_default();
    current.sort();
    if current == inherited {
        return false;
    }
    if world.get::<PrefabOverrides>(root).is_some() {
        if let Some(mut o) = world.get_mut::<PrefabOverrides>(root) {
            o.entries.retain(|x| !matches(x));
            o.entries.extend(inherited);
            o.entries.sort();
        }
    } else if !inherited.is_empty() {
        world.entity_mut(root).insert(PrefabOverrides { entries: inherited, removed: Vec::new() });
    }
    apply(world, root);
    if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
        b.seen.clear();
    }
    true
}

/// Drop an instance's overrides: its objects go back to the prefab's values.
pub fn revert(world: &mut World, root: Entity) {
    // Added objects go, deleted ones come back.
    for e in added_of(world, root) {
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
        }
    }
    // (A nested instance, a variant's root: back to its file's overrides.)
    let inherited = inherited_overrides(world, root).unwrap_or_default();
    if let Some(mut o) = world.get_mut::<PrefabOverrides>(root) {
        o.entries = inherited.entries;
        o.removed = inherited.removed;
    }
    apply(world, root);
    if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
        b.seen.clear();
    }
}

/// Apply to the prefab for one component: the prefab file now has `object`'s
/// current `component` (the caller wrote it), so the baseline takes it and
/// the override goes. The file reloading later respawns the instance with
/// the same values.
pub fn rebase_component(world: &mut World, root: Entity, object: &str, component: &str) {
    let types = component_types(world);
    let registry = world.resource::<AppTypeRegistry>().clone();
    let now = match part_at(world, root, object) {
        Some(e) => values(world, &registry.read(), &types, e).remove(component),
        None => None,
    };
    if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
        if let Some((_, _, base)) = b.objects.iter_mut().find(|(p, _, _)| p == object) {
            match now {
                Some(v) => {
                    base.insert(component.to_string(), v);
                }
                None => {
                    base.remove(component);
                }
            }
        }
        b.seen.clear();
    }
    if let Some(mut o) = world.get_mut::<PrefabOverrides>(root) {
        o.entries.retain(|x| !(x.object == object && x.component == component));
    }
}

/// Apply to the prefab for one property: the prefab file now has `object`'s
/// current `field` of `component` (the caller wrote it), so the baseline
/// takes that property and its override goes; the component's other
/// overrides stay.
pub fn rebase_property(world: &mut World, root: Entity, object: &str, component: &str, field: &str) {
    let field = properties::normalize_field(field);
    let types = component_types(world);
    let registry = world.resource::<AppTypeRegistry>().clone();
    let now = part_at(world, root, object).and_then(|e| values(world, &registry.read(), &types, e).remove(component));
    let base = world
        .get::<PrefabBaseline>(root)
        .and_then(|b| b.objects.iter().find(|(p, _, _)| p == object).and_then(|(_, _, base)| base.get(component).cloned()));
    let patched = match (base, now) {
        (Some(base), Some(now)) => {
            let reg = registry.read();
            properties::property(world, &reg, component, &now, &field)
                .and_then(|value| properties::patch(world, &reg, component, &base, &[(field.as_str(), value.as_str())]))
        }
        _ => None,
    };
    if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
        if let Some(v) = patched
            && let Some((_, _, base)) = b.objects.iter_mut().find(|(p, _, _)| p == object)
        {
            base.insert(component.to_string(), v);
        }
        b.seen.clear();
    }
    if let Some(mut o) = world.get_mut::<PrefabOverrides>(root) {
        o.entries.retain(|x| !(x.object == object && x.component == component && properties::covers(&field, &x.field) && !x.field.is_empty()));
    }
}

/// The prefab file of a nested instance (`object`, at that path in `root`)
/// now holds `entry` among that instance's overrides (the caller wrote it:
/// Unity's "Apply as Override in Prefab '<outer>'"), so the baseline's value
/// of the nested instance's overrides takes it.
pub fn rebase_nested_override(world: &mut World, root: Entity, object: &str, entry: &PrefabOverride) {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let path = overrides_path();
    if let Some(mut b) = world.get_mut::<PrefabBaseline>(root) {
        if let Some((_, _, base)) = b.objects.iter_mut().find(|(p, _, _)| p == object) {
            let reg = registry.read();
            let mut file = base.get(path).and_then(|t| parse_overrides(&reg, t)).unwrap_or_default();
            file.entries.retain(|x| !x.same_key(entry));
            file.entries.push(entry.clone());
            file.entries.sort();
            if let Some(text) = overrides_ron(&reg, &file) {
                base.insert(path.to_string(), text);
            }
        }
        b.seen.clear();
    }
}

/// The baseline (the file's) value of `component` on the instance's object
/// at `object`: what an override is compared with.
pub fn baseline_value(world: &World, root: Entity, object: &str, component: &str) -> Option<String> {
    world.get::<PrefabBaseline>(root)?.objects.iter().find(|(p, _, _)| p == object)?.2.get(component).cloned()
}

/// Component `type_path` of `e` as RON, as the overrides store it (None when
/// `e` doesn't have it).
pub fn component_ron(world: &World, e: Entity, type_path: &str) -> Option<String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let reg = registry.read();
    let t = reg.get_with_type_path(type_path)?.type_id();
    to_ron(world, &reg, e, t).map(|(_, v)| v)
}

/// Bring back an object of the prefab deleted from this instance (`path`, as
/// the instance's `removed` list names it). Returns whether it was deleted.
pub fn restore_removed(world: &mut World, root: Entity, path: &str) -> bool {
    let Some(mut o) = world.get_mut::<PrefabOverrides>(root) else { return false };
    let before = o.removed.len();
    o.removed.retain(|r| r != path);
    if o.removed.len() == before {
        return false;
    }
    apply(world, root);
    true
}

/// Property `field` (a reflect path) of a `component` value written as RON.
pub fn property_ron(world: &World, component: &str, text: &str, field: &str) -> Option<String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let reg = registry.read();
    properties::property(world, &reg, component, text, &properties::normalize_field(field))
}

/// Set property `field` of component `type_path` on `e` from RON (as a
/// property override is applied).
pub fn set_property_ron(world: &mut World, e: Entity, type_path: &str, field: &str, value: &str) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let field = properties::normalize_field(field);
    let text = {
        let reg = registry.read();
        let t = reg.get_with_type_path(type_path).ok_or_else(|| format!("unknown component {type_path}"))?.type_id();
        let (_, text) = to_ron(world, &reg, e, t).ok_or_else(|| format!("the object has no {type_path}"))?;
        properties::patch(world, &reg, type_path, &text, &[(field.as_str(), value)]).ok_or_else(|| format!("{type_path}{field} can't be set"))?
    };
    write_component(world, e, type_path, &text)
}

/// The objects of an instance with their paths below it ("Lamp/Bulb"), in
/// the order the overrides name them; nested instances are objects, their
/// own children are not. Works on any entity whose children are a prefab
/// file's objects (also a file loaded into a scratch world).
pub fn object_paths(world: &World, root: Entity) -> Vec<(String, Entity)> {
    objects(world, root)
}

/// Set component `type_path` of `e` from its RON text (empty = remove it),
/// as overrides are written.
pub fn set_component_ron(world: &mut World, e: Entity, type_path: &str, value: &str) -> Result<(), String> {
    write_component(world, e, type_path, value)
}

/// The objects now are what the prefab gives (after writing the instance into
/// the prefab file): take them as the baseline and clear the overrides.
pub fn rebase(world: &mut World, root: Entity) {
    // Added objects were written into the prefab: they are its objects now.
    // (Not those under a nested instance's objects: that is another file.)
    for e in added_of(world, root) {
        let path = world.get::<PrefabAttach>(e).map(|a| a.path.clone()).unwrap_or_default();
        if path.is_empty() || object_at(world, root, &path).is_some() {
            world.entity_mut(e).remove::<(PrefabAttach, PrefabAttachPending)>();
        }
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
    if world.get::<PrefabBaseline>(root).is_none() {
        return;
    }
    let mut parents = attach_parents(world, root);
    let content = content_root(world, root);
    parents.insert(content, String::new());
    let mut want: Vec<(Entity, String)> = Vec::new();
    for (&parent, path) in &parents {
        // Nested instances and models own their children.
        if parent != content && is_instance_root(world, parent) {
            continue;
        }
        let Some(children) = world.get::<Children>(parent) else { continue };
        for c in children.iter() {
            if parents.contains_key(&c)
                || world.get::<EditorOnly>(c).is_some()
                || world.get::<Transform>(c).is_none()
                // (Waiting for its instance to spawn: it is put back by its path.)
                || world.get::<PrefabAttachPending>(c).is_some()
            {
                continue;
            }
            want.push((c, path.clone()));
        }
    }
    if content != root {
        // A model: an object put on the model object itself goes under its
        // scene root (where the Hierarchy shows it), keeping its place.
        let loose: Vec<Entity> = world
            .get::<Children>(root)
            .map(|c| {
                c.iter()
                    .filter(|c| {
                        *c != content
                            && world.get::<EditorOnly>(*c).is_none()
                            && world.get::<Transform>(*c).is_some()
                            && world.get::<PrefabAttachPending>(*c).is_none()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let scene = world.get::<Transform>(content).copied().unwrap_or_default();
        for c in loose {
            let local = world.get::<Transform>(c).copied().unwrap_or_default();
            let moved = GlobalTransform::from(local).reparented_to(&GlobalTransform::from(scene));
            world.entity_mut(c).insert((ChildOf(content), moved));
            want.push((c, String::new()));
        }
    } else {
        // Like Unity: an object put on an instance whose prefab has one root
        // object goes under that object (the Hierarchy shows them as one),
        // through nested instances shown the same way (a variant's base).
        let tops: Vec<(String, Entity)> = baseline_tops(world, root);
        if let [(top_path, top)] = &tops[..] {
            let (mut top_path, mut top) = (top_path.clone(), *top);
            while is_instance_root(world, top)
                && has_spawned(world, top)
                && let [(inner_path, inner)] = &baseline_tops(world, top)[..]
            {
                top_path = format!("{top_path}/{inner_path}");
                top = *inner;
            }
            for (e, path) in want.iter_mut() {
                if path.is_empty() {
                    world.entity_mut(*e).insert(ChildOf(top));
                    *path = top_path.clone();
                }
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

/// The objects an object can be added under, with their paths: the
/// instance's own, and those of the instances nested in it (a variant's
/// base, a prefab placed in the prefab), through their path
/// ("Lamp Variant/Lamp/Bulb"): a nested instance is not saved in the scene,
/// so what is put under its objects belongs to this one.
fn attach_parents(world: &World, root: Entity) -> HashMap<Entity, String> {
    let mut parents: HashMap<Entity, String> = HashMap::new();
    let Some(b) = world.get::<PrefabBaseline>(root) else { return parents };
    let mut nested: Vec<(String, Entity)> = Vec::new();
    for (p, e, _) in &b.objects {
        if world.get_entity(*e).is_err() {
            continue;
        }
        if is_instance_root(world, *e) {
            nested.push((p.clone(), *e));
        }
        parents.insert(*e, p.clone());
    }
    while let Some((prefix, n)) = nested.pop() {
        let Some(nb) = world.get::<PrefabBaseline>(n) else { continue };
        for (p, e, _) in &nb.objects {
            if world.get_entity(*e).is_err() || parents.contains_key(e) {
                continue;
            }
            let full = format!("{prefix}/{p}");
            if is_instance_root(world, *e) {
                nested.push((full.clone(), *e));
            }
            parents.insert(*e, full);
        }
    }
    parents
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
    let (root, path) = part_of(world, object)?;
    let mut list: Vec<String> = Vec::new();
    for x in own_entries(world, root).into_iter().filter(|x| x.object == path) {
        if !list.contains(&x.component) {
            list.push(x.component);
        }
    }
    Some((root, list))
}

/// The overrides made on `object` (inside an instance), one per property
/// (or whole component): the instance, its path there, and the entries.
pub fn object_entries(world: &World, object: Entity) -> Option<(Entity, String, Vec<PrefabOverride>)> {
    let (root, path) = part_of(world, object)?;
    let list = own_entries(world, root).into_iter().filter(|x| x.object == path).collect();
    Some((root, path, list))
}

/// An instance's own overrides (not those its file gave it, see
/// [`inherited_overrides`]): what its Overrides list shows.
pub fn own_overrides(world: &World, root: Entity) -> Vec<PrefabOverride> {
    own_entries(world, root)
}

/// An instance's overrides made here: without those its file gave it (a
/// variant's own overrides, seen from an instance of the variant; see
/// [`inherited_overrides`]).
fn own_entries(world: &World, root: Entity) -> Vec<PrefabOverride> {
    let Some(o) = world.get::<PrefabOverrides>(root) else { return Vec::new() };
    let inherited = inherited_overrides(world, root).map(|i| i.entries).unwrap_or_default();
    o.entries.iter().filter(|x| !inherited.contains(x)).cloned().collect()
}

/// The instance (prefab instance or model) whose file spawned `object`, and
/// the object's path in it ("Armature/Hips"). None for anything else
/// (including objects added to an instance). An object a file attached to
/// an instance nested in it (a variant's added object) is a part of the
/// outer instance, further up.
pub fn part_of(world: &World, object: Entity) -> Option<(Entity, String)> {
    let mut cur = world.get::<ChildOf>(object).map(|c| c.parent());
    while let Some(root) = cur {
        if let Some(b) = world.get::<PrefabBaseline>(root)
            && let Some((path, _, _)) = b.objects.iter().find(|(_, e, _)| *e == object)
        {
            return Some((root, path.clone()));
        }
        cur = world.get::<ChildOf>(root).map(|c| c.parent());
    }
    None
}

/// The part of an instance at `path` ("Armature/Hips"), as spawned.
pub fn part_at(world: &World, root: Entity, path: &str) -> Option<Entity> {
    world.get::<PrefabBaseline>(root)?.objects.iter().find(|(p, e, _)| p == path && world.get_entity(*e).is_ok()).map(|(_, e, _)| *e)
}

/// The overrides of `object` (inside an instance) as (component type path,
/// removed): what its Inspector marks and reverts.
pub fn object_overrides(world: &World, object: Entity) -> Vec<(String, bool)> {
    let Some((root, path)) = part_of(world, object) else { return Vec::new() };
    let mut out: Vec<(String, bool)> = Vec::new();
    for x in own_entries(world, root).into_iter().filter(|x| x.object == path) {
        if !out.iter().any(|(c, _)| *c == x.component) {
            out.push((x.component, x.field.is_empty() && x.value.is_empty()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_debounce_matches_bevys_spawner() {
        use bevy::world_serialization::DynamicWorld;
        let mut assets = Assets::<DynamicWorld>::default();
        let id = assets.add(DynamicWorld::default()).id();
        let modified = AssetEvent::Modified { id };
        let mut d = ReloadDebounce::<DynamicWorld>::default();
        // Just added (spawned from the new file): its first Modified is ignored.
        assert!(!d.event(&AssetEvent::Added { id }));
        assert!(!d.event(&modified));
        d.age();
        // Within the next runs each event resets the wait.
        assert!(!d.event(&modified));
        for _ in 0..3 {
            d.age();
        }
        assert!(!d.event(&modified), "an entry lives until it is older than 2");
        for _ in 0..4 {
            d.age();
        }
        assert!(d.event(&modified), "quiet for a few runs: Bevy respawns");
        assert!(!d.event(&modified), "a second save in the same run doesn't");
    }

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

    // --- Model instances -------------------------------------------------

    use bevy::ecs::system::RunSystemOnce;

    use crate::components::Rotator;
    use crate::scene::{SceneComponentInfo, SceneComponentRegistry};

    fn name_path() -> &'static str {
        <Name as bevy::reflect::TypePath>::type_path()
    }

    fn rotator_path() -> &'static str {
        <Rotator as bevy::reflect::TypePath>::type_path()
    }

    /// A world that saves Name, Transform, Visibility, Rotator and the overrides.
    fn model_world() -> World {
        let mut world = World::new();
        let registry = AppTypeRegistry::default();
        {
            let mut r = registry.write();
            r.register::<Name>();
            r.register::<Transform>();
            r.register::<Visibility>();
            r.register::<Rotator>();
            r.register::<GltfModel>();
            r.register::<PrefabOverrides>();
            r.register::<PrefabAttach>();
        }
        world.insert_resource(registry);
        let mut scene = SceneComponentRegistry::default();
        let mut add = |type_id: std::any::TypeId, type_path: &str| {
            scene.entries.push(SceneComponentInfo {
                type_id,
                type_path: type_path.to_string(),
                name: type_path.rsplit("::").next().unwrap_or(type_path).to_string(),
                category: "Test".into(),
                addable: true,
            });
        };
        add(std::any::TypeId::of::<Name>(), name_path());
        add(std::any::TypeId::of::<Transform>(), transform_path());
        add(std::any::TypeId::of::<Visibility>(), <Visibility as bevy::reflect::TypePath>::type_path());
        add(std::any::TypeId::of::<Rotator>(), rotator_path());
        add(std::any::TypeId::of::<GltfModel>(), <GltfModel as bevy::reflect::TypePath>::type_path());
        add(std::any::TypeId::of::<PrefabOverrides>(), <PrefabOverrides as bevy::reflect::TypePath>::type_path());
        world.insert_resource(scene);
        world
    }

    /// What Bevy's spawner makes of a model file: the scene's own root
    /// ("Scene0") under the object, the file's nodes under it. Returns
    /// (scene root, Armature, Hips).
    fn spawn_model_scene(world: &mut World, model: Entity) -> (Entity, Entity, Entity) {
        let scene = world.spawn((ModelSceneRoot, Name::new("Scene0"), Transform::default(), Visibility::default(), ChildOf(model))).id();
        let arm = world
            .spawn((Name::new("Armature"), ModelNodeName("Armature".into()), Transform::default(), Visibility::default(), ChildOf(scene)))
            .id();
        let hips = world
            .spawn((Name::new("Hips"), ModelNodeName("Hips".into()), Transform::from_xyz(0.0, 1.0, 0.0), Visibility::default(), ChildOf(arm)))
            .id();
        (scene, arm, hips)
    }

    /// The model spawned: what `on_instance_ready` and `Last` do.
    fn spawned(world: &mut World, model: Entity) {
        world.entity_mut(model).insert(PrefabSpawned);
        world.run_system_once(prefab_override_system).unwrap();
    }

    fn entries(world: &World, model: Entity) -> Vec<(String, String)> {
        world
            .get::<PrefabOverrides>(model)
            .map(|o| o.entries.iter().map(|x| (x.object.clone(), x.component.clone())).collect())
            .unwrap_or_default()
    }

    #[test]
    fn model_paths_skip_the_scene_root() {
        let mut world = model_world();
        let model = world.spawn((Name::new("Wolf"), GltfModel { path: "wolf.glb".into(), scene: 0 })).id();
        let (scene, arm, hips) = spawn_model_scene(&mut world, model);
        assert_eq!(content_root(&world, model), scene);
        assert_eq!(objects(&world, model), vec![("Armature".to_string(), arm), ("Armature/Hips".to_string(), hips)]);
        // As the editor shows it: no "Scene0" level.
        assert_eq!(shown_children(&world, model), vec![arm]);
        assert_eq!(shown_parent(&world, arm), Some(model));
        assert_eq!(shown_parent(&world, hips), Some(arm));
        spawned(&mut world, model);
        assert_eq!(part_of(&world, hips), Some((model, "Armature/Hips".to_string())));
        assert_eq!(part_of(&world, scene), None, "the scene root is not a part");
        assert_eq!(part_of(&world, model), None);
    }

    #[test]
    fn model_overrides_are_saved_and_come_back_after_a_respawn() {
        let mut world = model_world();
        let model = world.spawn((Name::new("Wolf"), GltfModel { path: "wolf.glb".into(), scene: 0 })).id();
        let (scene, arm, hips) = spawn_model_scene(&mut world, model);
        spawned(&mut world, model);
        assert!(entries(&world, model).is_empty(), "a fresh model has no overrides");

        // The owner's case: rename a node; also a component added to a part.
        world.entity_mut(hips).insert(Name::new("HipsRenamed"));
        world.entity_mut(arm).insert(Rotator::default());
        refresh(&mut world);
        let mut want = vec![("Armature".to_string(), rotator_path().to_string()), ("Armature/Hips".to_string(), name_path().to_string())];
        want.sort();
        assert_eq!(entries(&world, model), want);

        // Saved with the model object in the scene file.
        let text = crate::scene::serialize_entities(&world, &[model]).unwrap();
        assert!(text.contains("PrefabOverrides") && text.contains("Armature/Hips") && text.contains("HipsRenamed"), "{text}");
        // The component itself reads back the same.
        let saved = world.get::<PrefabOverrides>(model).unwrap().clone();
        let ron_text = {
            let registry = world.resource::<AppTypeRegistry>().read();
            ron::to_string(&TypedReflectSerializer::new(&saved, &registry)).unwrap()
        };
        let back = {
            let registry = world.resource::<AppTypeRegistry>().read();
            let reg = registry.get(std::any::TypeId::of::<PrefabOverrides>()).unwrap();
            let mut de = ron::de::Deserializer::from_str(&ron_text).unwrap();
            let v = TypedReflectDeserializer::new(reg, &registry).deserialize(&mut de).unwrap();
            <PrefabOverrides as bevy::reflect::FromReflect>::from_reflect(v.as_partial_reflect()).unwrap()
        };
        assert_eq!(back, saved);

        // Respawn (Stop, reimport): new entities with the file's names; the
        // overrides are applied again.
        world.entity_mut(scene).despawn();
        let (_, arm2, hips2) = spawn_model_scene(&mut world, model);
        spawned(&mut world, model);
        assert_eq!(world.get::<Name>(hips2).map(|n| n.as_str()), Some("HipsRenamed"));
        assert!(world.get::<Rotator>(arm2).is_some(), "the added component is back");
        assert_eq!(world.get::<ModelNodeName>(hips2).map(|n| n.0.as_str()), Some("Hips"), "the file's name stays known");
        refresh(&mut world);
        assert_eq!(entries(&world, model), want, "nothing new after the respawn");

        // Revert one component: back to the file's name; the other stays.
        assert!(revert_component(&mut world, model, "Armature/Hips", name_path()));
        assert_eq!(world.get::<Name>(hips2).map(|n| n.as_str()), Some("Hips"));
        refresh(&mut world);
        assert_eq!(entries(&world, model), vec![("Armature".to_string(), rotator_path().to_string())]);
        // Reverting the added component removes it.
        assert!(revert_component(&mut world, model, "Armature", rotator_path()));
        assert!(world.get::<Rotator>(arm2).is_none());
        assert!(!revert_component(&mut world, model, "Armature", rotator_path()), "nothing left to revert");
    }

    #[test]
    fn objects_put_on_a_model_go_under_its_scene_root() {
        let mut world = model_world();
        let model = world.spawn((Name::new("Wolf"), GltfModel { path: "wolf.glb".into(), scene: 0 })).id();
        let (scene, _, _) = spawn_model_scene(&mut world, model);
        world.entity_mut(scene).insert(Transform::from_xyz(0.0, 2.0, 0.0));
        spawned(&mut world, model);
        let added = world.spawn((Name::new("Sword"), Transform::from_xyz(1.0, 2.0, 0.0), ChildOf(model))).id();
        refresh(&mut world);
        assert_eq!(world.get::<ChildOf>(added).map(|c| c.parent()), Some(scene));
        assert_eq!(world.get::<PrefabAttach>(added), Some(&PrefabAttach { instance: model, path: String::new() }));
        // Same place in the world: (1, 2, 0) under the model = (1, 0, 0) under the scene root at y 2.
        assert!(world.get::<Transform>(added).unwrap().translation.abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-5));
        assert!(entries(&world, model).is_empty(), "an added object is not a component override");
    }

    // --- Nested instances (prefab variants) --------------------------------

    fn entry(object: &str, component: &str, value: &str) -> PrefabOverride {
        PrefabOverride { object: object.into(), component: component.into(), field: String::new(), value: value.into() }
    }

    #[test]
    fn delta_and_merge_round_trip() {
        let base = PrefabOverrides {
            entries: vec![entry("Lamp/Bulb", "Name", "\"Red\""), entry("Lamp", "Rotator", "(speed: 1.0)")],
            removed: vec!["Lamp/Shade".into()],
        };
        let mut now = PrefabOverrides {
            entries: vec![entry("Lamp/Bulb", "Name", "\"Green\""), entry("Lamp/Bulb", "Visibility", "Hidden")],
            removed: vec!["Lamp/Stand".into()],
        };
        now.entries.sort();
        let delta = overrides_delta(&base, &now);
        // Changed and new entries, the dropped one marked, deletions both ways.
        assert!(delta.entries.contains(&entry("Lamp/Bulb", "Name", "\"Green\"")));
        assert!(delta.entries.contains(&entry("Lamp/Bulb", "Visibility", "Hidden")));
        assert!(delta.entries.contains(&entry("Lamp", "Rotator", NOT_OVERRIDDEN)));
        assert_eq!(delta.removed, vec!["!Lamp/Shade".to_string(), "Lamp/Stand".to_string()]);
        let mut sorted = now.clone();
        sorted.removed.sort();
        assert_eq!(overrides_merge(&base, &delta), sorted, "merging the delta gives the value back");
        assert!(overrides_delta(&base, &base).is_empty(), "no difference, no delta");
        // The file's overrides change later: the delta still applies on top.
        let mut base2 = base.clone();
        base2.entries.push(entry("Lamp", "Name", "\"Lamp V2\""));
        base2.entries.sort();
        let merged = overrides_merge(&base2, &delta);
        assert!(merged.entries.contains(&entry("Lamp", "Name", "\"Lamp V2\"")), "the file's new override arrives");
        assert!(merged.entries.contains(&entry("Lamp/Bulb", "Name", "\"Green\"")), "the instance's own stays");
        assert!(!merged.entries.iter().any(|e| e.component == "Rotator"), "the dropped one stays dropped");
    }

    /// [`model_world`] that also saves `Prefab`.
    fn variant_world() -> World {
        let mut world = model_world();
        world.resource::<AppTypeRegistry>().write().register::<Prefab>();
        world.resource_mut::<SceneComponentRegistry>().entries.push(SceneComponentInfo {
            type_id: std::any::TypeId::of::<Prefab>(),
            type_path: <Prefab as bevy::reflect::TypePath>::type_path().to_string(),
            name: "Prefab".into(),
            category: "Test".into(),
            addable: true,
        });
        world
    }

    /// The RON the overrides store for a `Name`.
    fn name_ron(world: &mut World, name: &str) -> String {
        let tmp = world.spawn((Name::new(name.to_string()), Transform::default())).id();
        let types = component_types(world);
        let registry = world.resource::<AppTypeRegistry>().clone();
        let v = values(world, &registry.read(), &types, tmp).remove(name_path()).unwrap();
        world.entity_mut(tmp).despawn();
        v
    }

    fn visibility_path() -> &'static str {
        <Visibility as bevy::reflect::TypePath>::type_path()
    }

    /// What the base prefab's file spawns under an instance of it: Lamp > Bulb.
    fn spawn_lamp(world: &mut World, under: Entity) -> (Entity, Entity) {
        let lamp = world.spawn((Name::new("Lamp"), Transform::default(), Visibility::default(), ChildOf(under))).id();
        let bulb = world.spawn((Name::new("Bulb"), Transform::default(), Visibility::default(), ChildOf(lamp))).id();
        (lamp, bulb)
    }

    #[test]
    fn a_variant_instance_keeps_its_own_overrides_when_the_variant_changes() {
        let mut world = variant_world();
        let red = name_ron(&mut world, "Red");
        let lamp_v2 = name_ron(&mut world, "Lamp V2");
        // A scene instance of a variant: the variant file's root is an
        // instance of the base with the variant's overrides (the bulb is red).
        let variant = PrefabOverrides { entries: vec![entry("Lamp/Bulb", name_path(), &red)], removed: Vec::new() };
        let outer = world.spawn((Name::new("Lamp Variant"), Prefab { path: "prefabs/lamp_variant.scn.ron".into() })).id();
        let inner = world.spawn((Name::new("Lamp Variant"), Prefab { path: "prefabs/lamp.scn.ron".into() }, variant.clone(), ChildOf(outer))).id();
        spawned(&mut world, outer);
        let (_, bulb) = spawn_lamp(&mut world, inner);
        spawned(&mut world, inner);
        assert_eq!(world.get::<Name>(bulb).map(|n| n.as_str()), Some("Red"), "base, then the variant's overrides");
        assert!(object_overrides(&world, bulb).is_empty(), "the variant's override is not one of this instance's");
        assert!(!revert_component(&mut world, inner, "Lamp/Bulb", name_path()), "nothing of this instance's to revert");

        // The instance's own edit: the outer instance stores only that (a delta).
        world.entity_mut(bulb).insert(Visibility::Hidden);
        refresh(&mut world);
        assert_eq!(world.get::<PrefabOverrides>(inner).unwrap().entries.len(), 2, "the variant's and the instance's");
        let outer_entries = world.get::<PrefabOverrides>(outer).unwrap().entries.clone();
        assert_eq!(outer_entries.len(), 1);
        let delta = {
            let registry = world.resource::<AppTypeRegistry>().read();
            parse_overrides(&registry, &outer_entries[0].value).unwrap()
        };
        assert_eq!(delta.entries.iter().map(|e| e.component.as_str()).collect::<Vec<_>>(), vec![visibility_path()]);
        assert_eq!(object_overrides(&world, bulb), vec![(visibility_path().to_string(), false)]);

        // The variant file changes (it renames the lamp too) and the instance
        // spawns again: the variant's change arrives, the instance's edit stays.
        world.entity_mut(inner).despawn();
        let mut variant2 = variant.clone();
        variant2.entries.push(entry("Lamp", name_path(), &lamp_v2));
        variant2.entries.sort();
        let inner = world.spawn((Name::new("Lamp Variant"), Prefab { path: "prefabs/lamp.scn.ron".into() }, variant2, ChildOf(outer))).id();
        spawned(&mut world, outer);
        let (lamp, bulb) = spawn_lamp(&mut world, inner);
        spawned(&mut world, inner);
        assert_eq!(world.get::<Name>(lamp).map(|n| n.as_str()), Some("Lamp V2"), "the variant's new override");
        assert_eq!(world.get::<Name>(bulb).map(|n| n.as_str()), Some("Red"));
        assert_eq!(world.get::<Visibility>(bulb), Some(&Visibility::Hidden), "the instance's own override");

        // Revert in the instance: back to the variant's value, not the base's.
        world.entity_mut(bulb).insert(Name::new("Green"));
        refresh(&mut world);
        assert!(revert_component(&mut world, inner, "Lamp/Bulb", name_path()));
        assert_eq!(world.get::<Name>(bulb).map(|n| n.as_str()), Some("Red"));
        assert!(revert_component(&mut world, inner, "Lamp/Bulb", visibility_path()));
        assert_eq!(world.get::<Visibility>(bulb), Some(&Visibility::Inherited));
        refresh(&mut world);
        assert!(world.get::<PrefabOverrides>(outer).is_none_or(|o| o.entries.is_empty()), "nothing of the instance's left");

        // The base file changes (its bulb moves up) and its objects spawn
        // again: the base's change arrives, the variant's overrides stay.
        world.entity_mut(lamp).despawn();
        let lamp = world.spawn((Name::new("Lamp"), Transform::default(), Visibility::default(), ChildOf(inner))).id();
        let bulb = world.spawn((Name::new("Bulb"), Transform::from_xyz(0.0, 1.0, 0.0), Visibility::default(), ChildOf(lamp))).id();
        spawned(&mut world, inner);
        assert_eq!(world.get::<Transform>(bulb).map(|t| t.translation.y), Some(1.0), "the base's new value");
        assert_eq!(world.get::<Name>(bulb).map(|n| n.as_str()), Some("Red"), "the variant's override stays");
        assert_eq!(world.get::<Name>(lamp).map(|n| n.as_str()), Some("Lamp V2"));
    }

    fn fields_of(world: &World, root: Entity) -> Vec<(String, String)> {
        world
            .get::<PrefabOverrides>(root)
            .map(|o| o.entries.iter().map(|x| (x.object.clone(), x.field.clone())).collect())
            .unwrap_or_default()
    }

    /// The RON the overrides store for a Transform.
    fn transform_ron(world: &mut World, t: Transform) -> String {
        let tmp = world.spawn(t).id();
        let types = component_types(world);
        let registry = world.resource::<AppTypeRegistry>().clone();
        let v = values(world, &registry.read(), &types, tmp).remove(transform_path()).unwrap();
        world.entity_mut(tmp).despawn();
        v
    }

    #[test]
    fn a_changed_field_is_its_own_override() {
        let mut world = model_world();
        let model = world.spawn((Name::new("Wolf"), GltfModel { path: "wolf.glb".into(), scene: 0 })).id();
        let (scene, _, hips) = spawn_model_scene(&mut world, model);
        spawned(&mut world, model);
        let base = *world.get::<Transform>(hips).unwrap();

        // Move and scale the hips: two properties, not the whole Transform.
        world.entity_mut(hips).insert(Transform::from_xyz(0.0, 3.0, 0.0).with_scale(Vec3::splat(2.0)));
        refresh(&mut world);
        let hips_path = "Armature/Hips".to_string();
        assert_eq!(fields_of(&world, model), vec![(hips_path.clone(), ".scale".to_string()), (hips_path.clone(), ".translation".to_string())]);
        assert_eq!(object_overrides(&world, hips), vec![(transform_path().to_string(), false)], "one component in the Inspector's list");

        // An older scene stored the whole component: it loads as it was saved
        // and the next refresh splits it into its properties.
        world.entity_mut(hips).insert(base);
        refresh(&mut world);
        assert!(fields_of(&world, model).is_empty());
        let whole = transform_ron(&mut world, Transform::from_xyz(0.0, 3.0, 0.0).with_scale(Vec3::splat(2.0)));
        world.entity_mut(model).insert(PrefabOverrides { entries: vec![entry("Armature/Hips", transform_path(), &whole)], removed: Vec::new() });
        // (Refresh applies stored overrides the objects don't match yet, then compares.)
        refresh(&mut world);
        assert_eq!(world.get::<Transform>(hips).unwrap().translation.y, 3.0, "a whole stored component applies");
        assert_eq!(fields_of(&world, model).len(), 2, "split on refresh: {:?}", fields_of(&world, model));

        // The model file changes the hips' rotation and the model spawns
        // again: the new rotation arrives, the instance's two properties stay.
        let turned = Quat::from_rotation_y(1.0);
        world.entity_mut(scene).despawn();
        let scene = world.spawn((ModelSceneRoot, Name::new("Scene0"), Transform::default(), Visibility::default(), ChildOf(model))).id();
        let arm = world.spawn((Name::new("Armature"), Transform::default(), Visibility::default(), ChildOf(scene))).id();
        let hips = world
            .spawn((Name::new("Hips"), Transform::from_xyz(0.0, 1.0, 0.0).with_rotation(turned), Visibility::default(), ChildOf(arm)))
            .id();
        spawned(&mut world, model);
        let t = *world.get::<Transform>(hips).unwrap();
        assert!(t.rotation.abs_diff_eq(turned, 1e-5), "the file's new rotation");
        assert_eq!((t.translation.y, t.scale.x), (3.0, 2.0), "the instance's properties");

        // Revert one property: the other stays.
        assert!(revert_property(&mut world, model, "Armature/Hips", transform_path(), "scale"));
        let t = *world.get::<Transform>(hips).unwrap();
        assert_eq!((t.translation.y, t.scale.x), (3.0, 1.0));
        refresh(&mut world);
        assert_eq!(fields_of(&world, model), vec![(hips_path.clone(), ".translation".to_string())]);
        assert!(!revert_property(&mut world, model, "Armature/Hips", transform_path(), "scale"), "nothing left to revert there");

        // Apply one property: it is the file's now, the override goes.
        rebase_property(&mut world, model, "Armature/Hips", transform_path(), ".translation");
        refresh(&mut world);
        assert!(fields_of(&world, model).is_empty());
        let file = baseline_value(&world, model, "Armature/Hips", transform_path()).unwrap();
        assert_eq!(property_ron(&world, transform_path(), &file, "translation"), property_ron(&world, transform_path(), &whole, "translation"));
    }

    /// A scene instance of a variant whose file adds "Sword" under the
    /// base's Lamp/Bulb: (outer, variant root, sword, lamp, bulb).
    fn spawn_variant_with_sword(world: &mut World) -> (Entity, Entity, Entity, Entity, Entity) {
        let outer = world.spawn((Name::new("Lamp Variant"), Prefab { path: "prefabs/lamp_variant.scn.ron".into() }, Transform::default())).id();
        // What the spawner makes of the variant file: its two roots under the instance.
        let inner = world
            .spawn((Name::new("Lamp Variant"), Prefab { path: "prefabs/lamp.scn.ron".into() }, Transform::default(), ChildOf(outer)))
            .id();
        let sword = world
            .spawn((Name::new("Sword"), Transform::default(), PrefabAttach { instance: inner, path: "Lamp/Bulb".into() }, ChildOf(outer)))
            .id();
        spawned(world, outer);
        let (lamp, bulb) = spawn_lamp(world, inner);
        spawned(world, inner);
        (outer, inner, sword, lamp, bulb)
    }

    #[test]
    fn a_variants_added_object_goes_under_the_base_and_is_part_of_the_instance() {
        let mut world = variant_world();
        let (outer, inner, sword, _, bulb) = spawn_variant_with_sword(&mut world);
        assert_eq!(world.get::<ChildOf>(sword).map(|c| c.parent()), Some(bulb), "under the base's bulb");
        assert!(world.get::<PrefabAttachPending>(sword).is_none());
        let sword_path = "Lamp Variant/Lamp/Bulb/+Sword".to_string();
        assert_eq!(part_of(&world, sword), Some((outer, sword_path.clone())), "a part of the variant instance");

        // Edited in the scene: an override of the outer instance.
        world.entity_mut(sword).insert(Transform::from_xyz(0.0, 0.5, 0.0));
        // An object put under the base's bulb in the scene: the outer instance's added object.
        let gem = world.spawn((Name::new("Gem"), Transform::default(), ChildOf(bulb))).id();
        refresh(&mut world);
        assert_eq!(fields_of(&world, outer), vec![(sword_path.clone(), ".translation".to_string())]);
        assert_eq!(
            world.get::<PrefabAttach>(gem),
            Some(&PrefabAttach { instance: outer, path: "Lamp Variant/Lamp/Bulb".into() }),
            "claimed by the instance saved in the scene, not the nested one"
        );

        // The base file changes (its bulb moves up) and the base respawns:
        // the sword and the gem go back under the new bulb. (A real instance
        // has a `DynamicWorldRoot`, which marks it respawning.)
        world.entity_mut(inner).insert(PrefabRespawning);
        detach_added(&mut world, inner);
        assert_eq!(world.get::<ChildOf>(gem).map(|c| c.parent()), Some(outer), "the gem waits on its instance");
        let lamp = world.get::<Children>(inner).unwrap().iter().find(|c| world.get::<Name>(*c).is_some_and(|n| n.as_str() == "Lamp")).unwrap();
        world.entity_mut(lamp).despawn();
        let lamp = world.spawn((Name::new("Lamp"), Transform::default(), Visibility::default(), ChildOf(inner))).id();
        let bulb = world.spawn((Name::new("Bulb"), Transform::from_xyz(0.0, 1.0, 0.0), Visibility::default(), ChildOf(lamp))).id();
        world.run_system_once(prefab_override_system).unwrap();
        assert!(world.get::<ChildOf>(gem).is_some_and(|c| c.parent() == outer), "waits while the base respawns");
        spawned(&mut world, inner);
        assert_eq!(world.get::<ChildOf>(sword).map(|c| c.parent()), Some(bulb));
        assert_eq!(world.get::<ChildOf>(gem).map(|c| c.parent()), Some(bulb));
        assert_eq!(world.get::<Transform>(sword).unwrap().translation.y, 0.5, "the sword's override stays");

        // The scene loads again: the gem comes from the scene file (no parent),
        // the variant's objects from its file.
        world.entity_mut(gem).remove::<ChildOf>();
        let saved = world.get::<PrefabOverrides>(outer).cloned().unwrap();
        world.entity_mut(outer).despawn();
        let (outer, _, sword, _, bulb) = spawn_variant_with_sword(&mut world);
        world.entity_mut(outer).insert(saved);
        world.entity_mut(gem).insert(PrefabAttach { instance: outer, path: "Lamp Variant/Lamp/Bulb".into() });
        world.run_system_once(prefab_override_system).unwrap();
        world.run_system_once(prefab_override_system).unwrap();
        assert_eq!(world.get::<ChildOf>(gem).map(|c| c.parent()), Some(bulb), "the gem is back under the bulb");
        assert_eq!(world.get::<Transform>(sword).unwrap().translation.y, 0.5, "the sword's override is applied");
    }

    #[test]
    fn applying_into_the_outer_prefab_moves_the_override_into_its_file() {
        let mut world = variant_world();
        let (outer, inner, _, _, bulb) = spawn_variant_with_sword(&mut world);
        world.entity_mut(bulb).insert(Visibility::Hidden);
        refresh(&mut world);
        assert_eq!(object_overrides(&world, bulb), vec![(visibility_path().to_string(), false)]);
        let entry = world.get::<PrefabOverrides>(inner).unwrap().entries[0].clone();
        assert_eq!((entry.object.as_str(), entry.component.as_str()), ("Lamp/Bulb", visibility_path()));
        // Unity's "Apply as Override in Prefab 'Lamp Variant'": the variant file's
        // root now has it (written by the editor), so the instance has nothing left.
        rebase_nested_override(&mut world, outer, "Lamp Variant", &entry);
        refresh(&mut world);
        assert!(world.get::<PrefabOverrides>(outer).is_none_or(|o| o.entries.is_empty()), "no delta left in the scene instance");
        assert!(object_overrides(&world, bulb).is_empty(), "the variant's override now, not the instance's");
        assert_eq!(world.get::<Visibility>(bulb), Some(&Visibility::Hidden));
    }

    #[test]
    fn a_playing_preview_is_not_an_override() {
        let mut world = model_world();
        let model = world.spawn((Name::new("Wolf"), GltfModel { path: "wolf.glb".into(), scene: 0 })).id();
        let (_, arm, hips) = spawn_model_scene(&mut world, model);
        world.entity_mut(arm).insert(bevy::animation::AnimationPlayer::default());
        world.entity_mut(hips).insert(bevy::animation::AnimatedBy(arm));
        spawned(&mut world, model);
        // An edit before the preview is an override.
        world.entity_mut(hips).insert(Transform::from_xyz(0.0, 3.0, 0.0));
        refresh(&mut world);
        let edited = world.get::<PrefabOverrides>(model).unwrap().entries.clone();
        assert_eq!(edited.len(), 1);
        // The preview plays and poses the bone: the override stays as it was.
        world
            .get_mut::<bevy::animation::AnimationPlayer>(arm)
            .unwrap()
            .play(bevy::animation::graph::AnimationNodeIndex::new(0));
        assert!(is_driven(&world, hips));
        world.entity_mut(hips).insert(Transform::from_xyz(0.5, 1.7, 0.2));
        refresh(&mut world);
        assert_eq!(world.get::<PrefabOverrides>(model).unwrap().entries, edited);
        // A part the animation doesn't drive still records edits.
        world.entity_mut(arm).insert(Transform::from_xyz(4.0, 0.0, 0.0));
        refresh(&mut world);
        assert_eq!(world.get::<PrefabOverrides>(model).unwrap().entries.len(), 2);
    }
}
