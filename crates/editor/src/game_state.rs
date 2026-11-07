//! Play / Stop for a ported game's own state (see `editor_runtime::game_code`).
//!
//! The scene snapshot ([`crate::history`]) puts back scene components. A Rust
//! game keeps its state in its own components and resources, which usually
//! aren't reflected. So at Play every object the game built at start-up
//! ([`GameSpawned`]) and every game resource is copied into a backup entity
//! with Bevy's [`EntityCloner`], which copies each type with its `Clone` (or
//! its reflection). Stop copies back only what changed while playing, fills
//! in the objects the scene restore re-created, despawns the UI, sounds and
//! other game objects spawned while playing, and removes the resources the
//! game inserted. Types with neither `Clone` nor `Reflect` keep their
//! play-time values; the ones that changed are returned (and listed in the
//! Console) so the game can derive `Clone` on them.
//!
//! What is copied: every component of the game's own types, and the engine's
//! components that are plain values: those registered as reflected
//! components (`Transform`, `Visibility`, `Mesh3d`, `Text`, `Node`…) and, of
//! the physics, only a body's motion (`Position`, `Rotation`, velocities).
//! The rest is the engine's bookkeeping: avian's collider-tree keys, island
//! links and body/collider relationships, render links, other relationships.
//! A copy of those would share engine-side storage with the original (avian
//! frees the original's collider slot when the copy goes), so they stay out.
//! Objects the game despawned while playing come back with their game
//! components and plain values, but without their physics body and collider
//! (avian's `Collider` is not reflected and its body hooks can't be copied).
//!
//! Backups carry Bevy's [`Disabled`] and [`PlayBackup`], which is a
//! disabling component too, so no query (game, editor or engine) sees them:
//! some of Bevy's systems reach `Disabled` entities on purpose (state-scoped
//! despawns use `Allow<Disabled>`, and despawned the backup of a splash
//! screen marked `DespawnOnExit`), but nothing outside this module names
//! `PlayBackup`. Bevy keeps one entity per resource, so a resource's copy can't
//! sit on another entity as the same resource: its backup carries an
//! [`IsResource`] for a placeholder component of its own, which keeps Bevy's
//! one-resource check out of the way.

use std::collections::{BTreeMap, HashMap, HashSet};

use bevy::ecs::change_detection::Tick;
use bevy::ecs::component::{ComponentDescriptor, ComponentId};
use bevy::ecs::entity::{EntityCloner, EntityHashMap, EntityHashSet};
use bevy::ecs::entity_disabling::Disabled;
use bevy::ecs::resource::IsResource;
use bevy::prelude::*;
use bevy::reflect::{ReflectMut, ReflectRef};
use editor_runtime::EditorOnly;
use editor_runtime::game_code::{GameResources, GameSpawned, is_editor_type, is_engine_or_editor_type};

/// A backup copy made at Play. A disabling component (see the module docs):
/// only queries that name it see backups.
#[derive(Component)]
struct PlayBackup;

/// Make [`PlayBackup`] a disabling component. At app build: a query takes
/// the default filters when it is first used, so systems that already ran
/// before the first Play would still see backups.
pub fn register_backup_filter(world: &mut World) {
    let id = world.register_component::<PlayBackup>();
    let registered = world
        .get_resource::<bevy::ecs::entity_disabling::DefaultQueryFilters>()
        .is_some_and(|f| f.disabling_ids().any(|d| d == id));
    if !registered {
        world.register_disabling_component::<PlayBackup>();
    }
}

/// The placeholder resource of a resource's backup (one id per resource).
#[derive(Component)]
struct BackupSlot;

#[derive(Resource, Default)]
struct BackupSlots(HashMap<ComponentId, ComponentId>);

struct ObjectCopy {
    original: Entity,
    backup: Entity,
    /// The components it had at Play (what else it has at Stop was added while playing).
    had: Vec<ComponentId>,
    /// Components that have neither Clone nor Reflect.
    uncopied: Vec<ComponentId>,
    parent: Option<Entity>,
}

struct ResourceCopy {
    id: ComponentId,
    /// `None`: the type has neither Clone nor Reflect.
    backup: Option<Entity>,
}

/// The game's state at Play.
pub struct GameBackup {
    tick: Tick,
    /// Components that aren't copied (see the module docs).
    deny: HashSet<ComponentId>,
    objects: Vec<ObjectCopy>,
    resources: Vec<ResourceCopy>,
    /// Every entity at Play (the others at Stop were spawned while playing).
    existing: EntityHashSet,
}

/// Game types Stop could not put back: they changed while playing but have
/// neither `Clone` nor `Reflect`. (Short type name, how many objects.)
pub type NotReset = Vec<(String, usize)>;

/// A game's own type, or one of Bevy's state types over a game's state type:
/// the `State<MyState>` / `NextState<MyState>` resources (Stop puts the
/// game's state back) and the state-scoped markers (`DespawnOnExit`,
/// `DisableOnEnter`, `EnableWhen`…). A start-up object restored on Stop
/// must keep its `DespawnOnExit(MyState::Splash)`, or the next Play leaves
/// it on screen (game_menu's splash logo stayed over the menu).
fn is_game_type(type_path: &str) -> bool {
    const STATE_TYPES: [&str; 3] =
        ["bevy_state::state::resources::State<", "bevy_state::state::resources::NextState<", "bevy_state::state_scoped::"];
    let state_arg = |prefix: &str| {
        let rest = type_path.strip_prefix(prefix)?;
        Some(rest.split_once('<').map_or(rest, |(_, arg)| arg))
    };
    !is_engine_or_editor_type(type_path)
        || STATE_TYPES.iter().any(|p| state_arg(p).is_some_and(|arg| !is_engine_or_editor_type(arg)))
}

/// Copy the game's state (`None` without game code).
pub fn save(world: &mut World) -> Option<GameBackup> {
    world.get_resource::<GameResources>()?;
    Some(save_with(world, is_game_type))
}

/// Put the game's state back after the scene restore, which re-created
/// despawned scene objects as `scene_map` says (old id -> live entity).
pub fn restore(world: &mut World, backup: GameBackup, scene_map: &EntityHashMap<Entity>) -> NotReset {
    restore_with(world, backup, scene_map, is_game_type)
}

fn save_with(world: &mut World, is_game: fn(&str) -> bool) -> GameBackup {
    let tick = world.change_tick();
    // Everything from here on is newer than `tick`.
    world.increment_change_tick();
    let deny = not_copied(world, is_game);
    let existing: EntityHashSet = world.query::<Entity>().iter(world).collect();
    let originals: Vec<Entity> = world.query_filtered::<Entity, With<GameSpawned>>().iter(world).collect();
    let mut cloner = {
        let mut builder = EntityCloner::build_opt_out(world);
        builder.without_required_by_components(|b| {
            b.deny_by_ids(deny.iter().copied());
        });
        builder.finish()
    };
    let mut objects = Vec::with_capacity(originals.len());
    for original in originals {
        let backup = world.spawn((Disabled, PlayBackup)).id();
        cloner.clone_entity(world, original, backup);
        let had = component_ids(world, original);
        let copied: HashSet<ComponentId> = component_ids(world, backup).into_iter().collect();
        let uncopied = had.iter().copied().filter(|c| !copied.contains(c) && !deny.contains(c)).collect();
        let parent = world.get::<ChildOf>(original).map(ChildOf::parent);
        objects.push(ObjectCopy { original, backup, had, uncopied, parent });
    }
    let mut resources = Vec::new();
    for (id, entity) in game_resources(world, is_game) {
        let slot = backup_slot(world, id);
        let backup = world.spawn((Disabled, PlayBackup, IsResource::new(slot))).id();
        copy_resource(world, entity, backup, id);
        let copied = world.entity(backup).contains_id(id);
        if !copied {
            drop_resource_backup(world, backup);
        }
        resources.push(ResourceCopy { id, backup: copied.then_some(backup) });
    }
    GameBackup { tick, deny, objects, resources, existing }
}

fn restore_with(
    world: &mut World,
    backup: GameBackup,
    scene_map: &EntityHashMap<Entity>,
    is_game: fn(&str) -> bool,
) -> NotReset {
    let GameBackup { tick, deny, objects, resources, existing } = backup;
    let now = world.change_tick();
    let skip = never_copied(world);
    let changed = |world: &World, e: Entity, c: ComponentId| {
        world.get_entity(e).ok().and_then(|e| e.get_change_ticks_by_id(c)).is_some_and(|t| t.is_changed(tick, now))
    };
    let mut names = TypeNames::default();
    let mut not_reset: BTreeMap<String, usize> = BTreeMap::new();

    // Where each object lives now: the same entity, the one the scene restore
    // re-created, or (UI and other non-scene objects the game despawned) a new one.
    let mut live: EntityHashMap<Entity> = EntityHashMap::default();
    for o in &objects {
        let e = scene_map
            .get(&o.original)
            .copied()
            .filter(|e| world.get_entity(*e).is_ok())
            .or_else(|| world.get_entity(o.original).is_ok().then_some(o.original))
            .unwrap_or_else(|| world.spawn_empty().id());
        live.insert(o.original, e);
    }
    // The scene restore puts scene objects under their parents; the others go back under theirs.
    for o in objects.iter().filter(|o| !scene_map.contains_key(&o.original)) {
        let e = live[&o.original];
        let want = o.parent.map(|p| live.get(&p).copied().unwrap_or(p)).filter(|p| world.get_entity(*p).is_ok());
        if world.get::<ChildOf>(e).map(ChildOf::parent) != want {
            match want {
                Some(p) => world.entity_mut(e).insert(ChildOf(p)),
                None => world.entity_mut(e).remove::<ChildOf>(),
            };
        }
    }
    // The copies refer to the originals: map those to where they live now.
    let mut mapper: EntityHashMap<Entity> = live.iter().filter(|(a, b)| a != b).map(|(a, b)| (*a, *b)).collect();
    for o in &objects {
        mapper.insert(o.backup, live[&o.original]);
    }
    for o in &objects {
        let e = live[&o.original];
        let had: HashSet<ComponentId> = o.had.iter().copied().collect();
        let added: Vec<ComponentId> =
            component_ids(world, e).into_iter().filter(|c| !had.contains(c) && !skip.contains(c)).collect();
        if !added.is_empty() {
            let mut entity = world.entity_mut(e);
            for c in added {
                entity.remove_by_id(c);
            }
        }
        // Only what was copied (a backup also holds the defaults its components
        // require, such as avian's placeholder tree key).
        let back: Vec<ComponentId> = component_ids(world, o.backup)
            .into_iter()
            .filter(|c| !deny.contains(c) && (!world.entity(e).contains_id(*c) || changed(world, e, *c)))
            .collect();
        if !back.is_empty() {
            let mut builder = EntityCloner::build_opt_in(world);
            builder.without_required_components(|b| {
                b.allow_by_ids(back);
            });
            builder.finish().clone_entity_mapped(world, o.backup, &mut mapper);
        }
        for c in &o.uncopied {
            if changed(world, e, *c) && is_game(names.path(world, *c)) {
                *not_reset.entry(names.short(world, *c)).or_default() += 1;
            }
        }
    }
    for o in &objects {
        if let Ok(b) = world.get_entity_mut(o.backup) {
            b.despawn();
        }
    }

    // Resources: put back what changed, re-insert what was removed, remove what was inserted.
    let live_resources: HashMap<ComponentId, Entity> = world.resource_entities().iter().collect();
    for r in &resources {
        match (r.backup, live_resources.get(&r.id).copied()) {
            (Some(b), Some(e)) if changed(world, e, r.id) => copy_resource(world, b, e, r.id),
            (Some(b), None) => {
                let e = world.spawn_empty().id();
                copy_resource(world, b, e, r.id);
            }
            (None, Some(e)) if changed(world, e, r.id) => {
                *not_reset.entry(names.short(world, r.id)).or_default() += 1;
            }
            _ => {}
        }
        if let Some(b) = r.backup {
            drop_resource_backup(world, b);
        }
    }
    let saved: HashSet<ComponentId> = resources.iter().map(|r| r.id).collect();
    for (id, _) in game_resources(world, is_game) {
        if !saved.contains(&id) {
            world.remove_resource_by_id(id);
        }
    }

    // What the game spawned while playing outside the scene (UI, sounds,
    // markers): the scene restore already removed the scene objects.
    let node = world.components().component_id::<Node>();
    let audio = world.components().component_id::<AudioPlayer>();
    let keep: HashSet<ComponentId> = [
        world.components().component_id::<EditorOnly>(),
        world.components().component_id::<IsResource>(),
        world.components().component_id::<PlayBackup>(),
    ]
    .into_iter()
    .flatten()
    .collect();
    // (Not the objects put back above: re-created ones have new ids too.)
    let restored: EntityHashSet = live.values().copied().collect();
    let spawned: Vec<Entity> =
        world.query::<Entity>().iter(world).filter(|e| !existing.contains(e) && !restored.contains(e)).collect();
    for e in spawned {
        let ids = component_ids(world, e);
        if ids.is_empty() || ids.iter().any(|c| keep.contains(c)) {
            continue;
        }
        let ui_or_sound = ids.iter().any(|c| Some(*c) == node || Some(*c) == audio);
        let game = ids.iter().any(|c| is_game(names.path(world, *c)));
        let editor = ids.iter().any(|c| {
            let path = names.path(world, *c);
            is_editor_type(path) && !is_game(path)
        });
        if (game || ui_or_sound)
            && !editor
            && let Ok(entity) = world.get_entity_mut(e)
        {
            entity.despawn();
        }
    }
    // Objects that came back with new ids: point the game's references at them.
    let mut moved: EntityHashMap<Entity> = scene_map.iter().filter(|(old, new)| old != new).map(|(o, n)| (*o, *n)).collect();
    moved.extend(live.iter().filter(|(old, new)| old != new).map(|(o, n)| (*o, *n)));
    remap_game_references(world, &moved, is_game);
    not_reset.into_iter().collect()
}

/// Stop re-created objects the game despawned, with new ids: the game's
/// reflected components and resources that hold their old ids (a resource
/// remembering the player's `Entity`, a map keyed by entity) get the new ones.
fn remap_game_references(world: &mut World, moved: &EntityHashMap<Entity>, is_game: fn(&str) -> bool) {
    if moved.is_empty() {
        return;
    }
    // (No registry, nothing is reflected: a bare test world.)
    let Some(registry) = world.get_resource::<AppTypeRegistry>().cloned() else { return };
    let registry = registry.read();
    // Resources are components of resource entities: one pass covers both.
    let entities: Vec<Entity> = world.query::<Entity>().iter(world).collect();
    for e in entities {
        for c in component_ids(world, e) {
            let Some(info) = world.components().get_info(c) else { continue };
            if !is_game(&info.name().to_string()) {
                continue;
            }
            let Some(rc) = info.type_id().and_then(|t| registry.get_type_data::<ReflectComponent>(t)) else { continue };
            // Look first, so unaffected components aren't marked changed.
            if !rc.reflect(world.entity(e)).is_some_and(|v| refers_to_moved(v.as_partial_reflect(), moved)) {
                continue;
            }
            if let Some(mut v) = rc.reflect_mut(world.entity_mut(e)) {
                remap_entities(v.as_partial_reflect_mut(), moved);
            }
        }
    }
}

/// `value` holds an entity that `moved` maps elsewhere (reflection walk).
fn refers_to_moved(value: &dyn PartialReflect, moved: &EntityHashMap<Entity>) -> bool {
    if let Some(e) = value.try_downcast_ref::<Entity>() {
        return moved.contains_key(e);
    }
    match value.reflect_ref() {
        ReflectRef::Struct(s) => s.iter_fields().any(|(_, f)| refers_to_moved(f, moved)),
        ReflectRef::TupleStruct(s) => s.iter_fields().any(|f| refers_to_moved(f, moved)),
        ReflectRef::Tuple(t) => t.iter_fields().any(|f| refers_to_moved(f, moved)),
        ReflectRef::List(l) => l.iter().any(|f| refers_to_moved(f, moved)),
        ReflectRef::Array(a) => a.iter().any(|f| refers_to_moved(f, moved)),
        ReflectRef::Enum(e) => e.iter_fields().any(|f| refers_to_moved(f.value(), moved)),
        ReflectRef::Map(m) => m.iter().any(|(k, v)| refers_to_moved(k, moved) || refers_to_moved(v, moved)),
        _ => false,
    }
}

/// Replace the entities in `value` that `moved` maps elsewhere: in fields,
/// tuples, lists, arrays, enum variants, and map keys and values.
fn remap_entities(value: &mut dyn PartialReflect, moved: &EntityHashMap<Entity>) {
    if let Some(e) = value.try_downcast_mut::<Entity>() {
        if let Some(new) = moved.get(e) {
            *e = *new;
        }
        return;
    }
    match value.reflect_mut() {
        ReflectMut::Struct(s) => (0..s.field_len()).for_each(|i| s.field_at_mut(i).into_iter().for_each(|f| remap_entities(f, moved))),
        ReflectMut::TupleStruct(s) => (0..s.field_len()).for_each(|i| s.field_mut(i).into_iter().for_each(|f| remap_entities(f, moved))),
        ReflectMut::Tuple(t) => (0..t.field_len()).for_each(|i| t.field_mut(i).into_iter().for_each(|f| remap_entities(f, moved))),
        ReflectMut::List(l) => (0..l.len()).for_each(|i| l.get_mut(i).into_iter().for_each(|f| remap_entities(f, moved))),
        ReflectMut::Array(a) => (0..a.len()).for_each(|i| a.get_mut(i).into_iter().for_each(|f| remap_entities(f, moved))),
        ReflectMut::Enum(e) => (0..e.field_len()).for_each(|i| e.field_at_mut(i).into_iter().for_each(|f| remap_entities(f, moved))),
        // Keys can't change in place: take the entries out and put them back.
        ReflectMut::Map(m) => {
            for (mut k, mut v) in m.drain() {
                remap_entities(k.as_mut(), moved);
                remap_entities(v.as_mut(), moved);
                m.insert_boxed(k, v);
            }
        }
        _ => {}
    }
}

/// The physics components that are a body's state rather than avian's
/// bookkeeping (see the module docs).
const PHYSICS_STATE: [&str; 4] = ["Position", "Rotation", "LinearVelocity", "AngularVelocity"];

/// Components that aren't copied: [`never_copied`], the physics engine's
/// components other than [`PHYSICS_STATE`], and the other engine components
/// that aren't registered as reflected components (see the module docs).
fn not_copied(world: &mut World, is_game: fn(&str) -> bool) -> HashSet<ComponentId> {
    let mut deny = never_copied(world);
    let registry = world.get_resource::<AppTypeRegistry>().cloned();
    let registry = registry.as_ref().map(|r| r.read());
    for info in world.components().iter_registered() {
        let path = info.name().to_string();
        if deny.contains(&info.id()) || is_game(&path) {
            continue;
        }
        let copied = if path.starts_with("avian") {
            PHYSICS_STATE.contains(&info.name().shortname().to_string().as_str())
        } else {
            info.type_id().zip(registry.as_ref()).is_some_and(|(t, r)| r.get_type_data::<ReflectComponent>(t).is_some())
        };
        if !copied {
            deny.insert(info.id());
        }
    }
    deny
}

/// Components never copied: relationships (the scene restore and the parent
/// list above own the hierarchy; a copied `ChildOf` would add the backup to
/// its parent's children) and the backups' own markers.
fn never_copied(world: &mut World) -> HashSet<ComponentId> {
    let mut ids: HashSet<ComponentId> = world
        .components()
        .iter_registered()
        .filter(|info| info.relationship_accessor().is_some())
        .map(|info| info.id())
        .collect();
    ids.insert(world.register_component::<Disabled>());
    ids.insert(world.register_component::<PlayBackup>());
    ids.insert(world.register_component::<IsResource>());
    ids
}

fn component_ids(world: &World, e: Entity) -> Vec<ComponentId> {
    world.get_entity(e).map(|e| e.archetype().components().iter().copied().collect()).unwrap_or_default()
}

fn game_resources(world: &World, is_game: fn(&str) -> bool) -> Vec<(ComponentId, Entity)> {
    world
        .resource_entities()
        .iter()
        .filter(|(id, _)| world.components().get_info(*id).is_some_and(|info| is_game(&info.name().to_string())))
        .collect()
}

fn backup_slot(world: &mut World, resource: ComponentId) -> ComponentId {
    if let Some(id) = world.get_resource::<BackupSlots>().and_then(|s| s.0.get(&resource).copied()) {
        return id;
    }
    let id = world.register_component_with_descriptor(ComponentDescriptor::new::<BackupSlot>());
    world.get_resource_or_init::<BackupSlots>().0.insert(resource, id);
    id
}

/// Copy a resource's value between its entity and its backup. The target
/// keeps (or, when new, gets from the resource type) its own `IsResource`.
fn copy_resource(world: &mut World, from: Entity, to: Entity, id: ComponentId) {
    let mut builder = EntityCloner::build_opt_in(world);
    builder.without_required_components(|b| {
        b.allow_by_ids(id);
    });
    builder.finish().clone_entity(world, from, to);
}

fn drop_resource_backup(world: &mut World, backup: Entity) {
    // Without its `IsResource` first: Bevy warns when a resource entity is despawned.
    if let Ok(mut entity) = world.get_entity_mut(backup) {
        entity.remove::<IsResource>();
    }
    world.flush();
    if let Ok(entity) = world.get_entity_mut(backup) {
        entity.despawn();
    }
}

/// Type names by component id, looked up once.
#[derive(Default)]
struct TypeNames(HashMap<ComponentId, String>);

impl TypeNames {
    fn path(&mut self, world: &World, id: ComponentId) -> &str {
        self.0
            .entry(id)
            .or_insert_with(|| world.components().get_info(id).map(|i| i.name().to_string()).unwrap_or_default())
    }

    fn short(&mut self, world: &World, id: ComponentId) -> String {
        world.components().get_info(id).map(|i| i.name().shortname().to_string()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::query::Allow;

    /// Bevy's state-scoped despawn reaches `Disabled` entities; a backup of an
    /// object marked `DespawnOnExit` must survive the state change it is
    /// scoped to (the original goes, the backup puts it back on Stop).
    #[test]
    fn backups_survive_state_scoped_despawns() {
        #[derive(States, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
        enum Screen {
            #[default]
            Splash,
            Menu,
        }
        let mut app = App::new();
        register_backup_filter(app.world_mut());
        app.add_plugins(bevy::state::app::StatesPlugin).init_state::<Screen>();
        let splash = app.world_mut().spawn((GameSpawned, DespawnOnExit(Screen::Splash))).id();
        app.update();
        let backup = save_with(app.world_mut(), |p| p.contains("DespawnOnExit"));
        let copy = backup.objects[0].backup;
        assert!(app.world().entity(copy).contains::<DespawnOnExit<Screen>>(), "the marker is copied");
        app.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Menu);
        app.update();
        assert!(app.world().get_entity(splash).is_err(), "the splash goes when its state ends");
        assert!(app.world().get_entity(copy).is_ok(), "its backup stays");
    }

    #[test]
    fn state_types_over_a_game_state_are_game_data() {
        assert!(is_game_type("my_game::Player"));
        assert!(is_game_type("bevy_state::state::resources::State<my_game::GameState>"));
        assert!(is_game_type("bevy_state::state::resources::NextState<my_game::menu::MenuState>"));
        assert!(is_game_type("bevy_state::state_scoped::DespawnOnExit<my_game::GameState>"));
        assert!(is_game_type("bevy_state::state_scoped::DisableOnEnter<my_game::GameState>"));
        assert!(!is_game_type("bevy_state::state_scoped::DespawnOnExit<editor_runtime::SimulationState>"));
        assert!(!is_game_type("bevy_state::state::resources::State<editor_runtime::SimulationState>"));
        assert!(!is_game_type("bevy_transform::components::transform::Transform"));
    }

    #[derive(Reflect, Default)]
    struct Holder {
        player: Option<Entity>,
        by_entity: std::collections::HashMap<Entity, u32>,
        list: Vec<(u8, Entity)>,
    }

    #[test]
    fn entity_references_follow_re_created_objects() {
        let mut world = World::new();
        let old = world.spawn_empty().id();
        let new = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let moved: EntityHashMap<Entity> = [(old, new)].into_iter().collect();
        let mut h = Holder { player: Some(old), by_entity: [(old, 7), (other, 1)].into_iter().collect(), list: vec![(1, old), (2, other)] };
        assert!(refers_to_moved(&h, &moved));
        remap_entities(&mut h, &moved);
        assert_eq!(h.player, Some(new));
        assert_eq!(h.by_entity.get(&new), Some(&7));
        assert_eq!(h.by_entity.get(&other), Some(&1));
        assert!(!h.by_entity.contains_key(&old));
        assert_eq!(h.list, vec![(1, new), (2, other)]);
        assert!(!refers_to_moved(&h, &moved));
    }

    #[derive(Component, Clone, PartialEq, Debug)]
    struct Hp(i32);

    /// Neither Clone nor Reflect.
    #[derive(Component, Debug)]
    struct Rig(i32);

    #[derive(Resource, Clone)]
    struct Score(u32);

    #[derive(Resource)]
    struct Log(u32);

    #[derive(Resource, Clone)]
    struct Battle;

    fn is_test_type(type_path: &str) -> bool {
        type_path.contains("game_state::tests::")
    }

    #[test]
    fn stop_puts_back_the_game_state() {
        let mut world = World::new();
        world.insert_resource(Score(1));
        world.insert_resource(Log(1));
        let player = world.spawn((GameSpawned, Hp(10), Rig(1))).id();
        let tree = world.spawn((GameSpawned, Hp(5))).id();
        world.spawn((GameSpawned, Hp(1), ChildOf(tree)));
        let backup = save_with(&mut world, is_test_type);
        assert_eq!(world.resource::<Score>().0, 1, "the resource stays where it was");

        // Playing.
        world.increment_change_tick();
        world.get_mut::<Hp>(player).unwrap().0 = 3;
        world.get_mut::<Rig>(player).unwrap().0 = 2;
        world.entity_mut(player).insert(Name::new("added while playing"));
        world.resource_mut::<Score>().0 = 50;
        world.resource_mut::<Log>().0 = 9;
        world.insert_resource(Battle);
        world.despawn(tree);
        let popup = world.spawn(Hp(0)).id();
        world.increment_change_tick();

        let not_reset = restore_with(&mut world, backup, &EntityHashMap::default(), is_test_type);
        assert_eq!(world.get::<Hp>(player), Some(&Hp(10)));
        assert!(world.get::<Name>(player).is_none(), "components added while playing go");
        assert_eq!(world.resource::<Score>().0, 1);
        assert!(world.get_resource::<Battle>().is_none(), "resources inserted while playing go");
        assert!(world.get_entity(popup).is_err(), "game objects spawned while playing go");
        let mut q = world.query::<(Entity, &Hp, Option<&ChildOf>)>();
        let hps: Vec<(Entity, i32, Option<Entity>)> = q.iter(&world).map(|(e, hp, c)| (e, hp.0, c.map(ChildOf::parent))).collect();
        let new_tree = hps.iter().find(|h| h.1 == 5).expect("the despawned tree is back").0;
        assert!(hps.iter().any(|h| h.1 == 1 && h.2 == Some(new_tree)), "with its child under it: {hps:?}");
        assert_eq!(not_reset, vec![("Log".to_string(), 1), ("Rig".to_string(), 1)]);
        let mut backups = world.query_filtered::<(), (With<PlayBackup>, Allow<Disabled>, Allow<PlayBackup>)>();
        assert_eq!(backups.iter(&world).count(), 0, "no backups left");
        // The resource registry is intact: placeholders are gone, resources work.
        assert_eq!(world.resource::<Log>().0, 9);
        world.insert_resource(Score(7));
        assert_eq!(world.resource::<Score>().0, 7);
    }

    #[test]
    fn unchanged_objects_are_not_touched() {
        let mut world = World::new();
        let tree = world.spawn((GameSpawned, Hp(5))).id();
        let backup = save_with(&mut world, is_test_type);
        world.increment_change_tick();
        let before = world.entity(tree).get_change_ticks::<Hp>().unwrap().changed;
        restore_with(&mut world, backup, &EntityHashMap::default(), is_test_type);
        assert_eq!(world.entity(tree).get_change_ticks::<Hp>().unwrap().changed, before);
    }
}
