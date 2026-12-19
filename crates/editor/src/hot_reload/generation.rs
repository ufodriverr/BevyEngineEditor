//! A built game library in the running editor's world: loading one
//! ([`load`]) and taking it out again ([`unload`]).
//!
//! **Loading.** The library's `add(&mut App)` runs the game's plugins. A
//! plugin needs an `App`, and the running one belongs to the window's event
//! loop, so a temporary `App` is given the editor's world for the call (what
//! Bevy itself does to call `Plugin::finish`). Around it, everything the
//! plugins could add to is noted, and the difference afterwards is the
//! generation: its systems and sets per schedule, its new schedules
//! (`OnEnter(MyState::Menu)`…), resources, reflected types, entities
//! (observers, and the world its start-up systems build), its entries in the
//! engine's registries and its messages. The start-up schedules, which ran
//! long ago, are emptied and run again for the game alone.
//!
//! **Unloading** takes all of that out again, its systems out of the
//! engine's schedules included (each also carries a run condition on the
//! live generation, for the one that can't be taken out). The library itself
//! stays in the process for good: the world still holds its functions and
//! data in places nobody can list (component drop functions, hooks, interned
//! labels, `&'static str`s).
//!
//! **Identities.** A library whose build id differs from every earlier
//! one's shares no type with them (`build.rs`): its components are new
//! component ids, and the old types' registrations are kept out of the type
//! registry. One with the *same* id as an earlier library has the very same
//! types (`signature.rs`): it takes over the component ids, with the layout,
//! drop functions and hooks the first one registered, which is exactly why
//! a change to any of those is a new id. Only the library loaded right
//! after it can take a library's identity over; an id that was left behind
//! is retired for this run of the editor ([`Loaded::retired`]).
//!
//! **System sets.** Bevy 0.19.1 can't take a system set out of a schedule
//! and add the same set again later (its key stays behind in a private
//! map, `SystemSets::ids`, and the schedule panics on it). So a set that
//! may come back is emptied and kept: the game's named sets and, when the
//! next library has the same identity, the sets of its systems. Their
//! run conditions are dropped ([`DropSetConditions`]); their ordering
//! among sets stays, which the same identity implies is what the new code
//! asks for again (a function that calls `configure_sets` is part of the
//! identity). The sets that can't come back (a tuple of systems, the sets
//! of a retired identity's systems) are taken out over the next frames
//! ([`collect_garbage`]): Bevy rebuilds the schedule for each.
//!
//! Not covered: what the game's plugins set up in the render app (custom
//! render passes) is not loaded, with a warning; hooks or required
//! components a plugin registers on the *engine's* component types stay.

use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

use bevy::app::{MainScheduleOrder, PluginsState};
use bevy::ecs::change_detection::Tick;
use bevy::ecs::component::ComponentId;
use bevy::ecs::entity::EntityHashSet;
use bevy::ecs::message::MessageRegistry;
use bevy::ecs::schedule::graph::DiGraph;
use bevy::ecs::schedule::{
    ConditionWithAccess, FlattenedDependencies, InternedScheduleLabel, NodeId, ScheduleBuildError, ScheduleBuildPass,
    ScheduleCleanupPolicy, ScheduleGraph, ScheduleLabel, SystemKey, SystemSetKey,
};
use bevy::platform::hash::FixedHasher;
use indexmap::IndexSet;
use bevy::prelude::*;
use bevy::reflect::TypeRegistry;
use bevy::state::state::StateTransition;
use editor_runtime::EditorOnly;
use editor_runtime::game_code::{GameResources, GameSpawned, LoadingGameLibrary, RegistryBackup};

/// The generation whose systems may run (0: none). Every system of a loaded
/// library carries a run condition on it.
#[derive(Resource, Clone, Default)]
pub struct LiveGeneration(pub Arc<AtomicU32>);

/// What one loaded library added to the world.
pub struct Generation {
    pub number: u32,
    pub build_id: String,
    /// The game's crates (`my_game`): their types are the generation's.
    crates: Vec<String>,
    /// When cargo wrote the library's file (a build that is this file
    /// again is not loaded again).
    pub library_time: SystemTime,
    new_schedules: Vec<InternedScheduleLabel>,
    systems: HashMap<InternedScheduleLabel, Vec<SystemKey>>,
    sets: HashMap<InternedScheduleLabel, Vec<SystemSetKey>>,
    /// Run conditions it put on sets that were there before it
    /// ([`adopt_conditions`]): per set, the conditions' addresses.
    conditions: HashMap<InternedScheduleLabel, Vec<(SystemSetKey, Vec<usize>)>>,
    resources: Vec<ComponentId>,
    entities: Vec<Entity>,
    types: Vec<TypeId>,
    registries: Option<RegistryBackup>,
    /// The messages its plugins registered (updated by [`update_messages`]).
    messages: MessageRegistry,
    /// Schedules it put into the frame's order ([`ScheduleOrder`]).
    ordered: Vec<InternedScheduleLabel>,
    /// Schedules it put into the fixed time step's order.
    fixed_ordered: Vec<InternedScheduleLabel>,
    pub counts: Counts,
}

/// For the Console line and `editor.info`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    pub systems: usize,
    pub resources: usize,
    pub types: usize,
    pub objects: usize,
}

/// The loaded generation and what earlier ones left behind.
#[derive(Resource, Default)]
pub struct Loaded {
    pub current: Option<Generation>,
    /// Loaded so far (the next generation's number is one more).
    pub count: u32,
    /// Component ids from here on were registered since the first library
    /// was loaded: the game's are among them.
    first_component: Option<usize>,
    /// Reflected types of unloaded generations, per build id: Bevy's
    /// automatic type registration lists them again with every library that
    /// loads, and only the ones of the same identity are its own.
    dead_types: HashMap<String, HashSet<TypeId>>,
    /// System sets the game's code brought into the engine's schedules and
    /// that stay there, empty between two libraries ([`remove_systems`]).
    sets: HashMap<InternedScheduleLabel, Vec<SystemSetKey>>,
    /// Empty system sets of unloaded libraries that can go ([`collect_garbage`]).
    garbage: Vec<(InternedScheduleLabel, SystemSetKey)>,
    /// The build ids of unloaded libraries that the next one did not take
    /// over: none of them may be loaded again (`build::Request::retired`).
    pub retired: HashSet<String>,
}

/// A game library in the process, checked: its plugins can be built ([`load`]).
pub struct Entry {
    add: fn(&mut App),
    /// The functions it registered by attribute as it came into the process
    /// (`editor_runtime::scripts`): its own, among those of earlier libraries.
    scripts: Vec<usize>,
}

/// Bring the library at `path` into the process and check that it is the
/// build `build_id` for this editor. Nothing of the world is touched: a
/// library that fails here leaves the loaded code as it is.
pub fn open(path: &Path, build_id: &str) -> Result<Entry, String> {
    let (entry, reported) = open_library(path)?;
    if reported.as_deref() != Some(build_id) {
        return Err(format!("{} is not the build the editor asked for (it reports {reported:?}, expected {build_id:?})", path.display()));
    }
    Ok(entry)
}

#[cfg(feature = "hot_reload")]
fn open_library(path: &Path) -> Result<(Entry, Option<String>), String> {
    use editor_runtime::game_code::{abi_token, lib_symbols};
    use libloading::{Library, Symbol};
    let missing = |what: &str| {
        format!("{} has no `{what}`: the game's lib.rs needs `editor_runtime::export_game!(YourPlugin);`", path.display())
    };
    let scripts_before: HashSet<usize> = editor_runtime::scripts::registrations().into_iter().collect();
    // SAFETY: loading a library runs its initializers; this one was built by
    // the cargo run that just finished, from the project's own code.
    let library = unsafe { Library::new(path) }.map_err(|e| format!("could not load {}: {e}", path.display()))?;
    let scripts = editor_runtime::scripts::registrations().into_iter().filter(|r| !scripts_before.contains(r)).collect();
    // Never unloaded (module docs).
    let library: &'static Library = Box::leak(Box::new(library));
    // SAFETY: `export_game!` declares these with exactly these signatures.
    // The token function is `extern "C"` and takes nothing, so it is safe to
    // call whatever the library was built against; the others are only
    // called when it agrees with the editor's own.
    unsafe {
        let abi: Symbol<extern "C" fn() -> u64> = library.get(lib_symbols::ABI).map_err(|_| missing("bevy_editor_game_abi_v1"))?;
        if abi() != abi_token() {
            return Err(
                "the game's library was built against another build of the engine than this editor (cargo chose other \
                 features or another target folder): start the editor from the same workspace, e.g. `cargo run --bin bevy-editor`"
                    .into(),
            );
        }
        let build_id: Symbol<fn() -> Option<&'static str>> =
            library.get(lib_symbols::BUILD_ID).map_err(|_| missing("bevy_editor_game_build_id_v1"))?;
        let add: Symbol<fn(&mut App)> = library.get(lib_symbols::ADD).map_err(|_| missing("bevy_editor_game_add_v1"))?;
        Ok((Entry { add: *add, scripts }, build_id().map(str::to_string)))
    }
}

#[cfg(not(feature = "hot_reload"))]
fn open_library(_path: &Path) -> Result<(Entry, Option<String>), String> {
    Err("this editor was built without hot reload".into())
}

/// Systems and sets of every schedule (the ones still in their graphs: new
/// ones are, until their schedule runs).
/// Per set: how many run conditions its graph holds.
type ScheduleContents = HashMap<InternedScheduleLabel, (HashSet<SystemKey>, HashMap<SystemSetKey, usize>)>;

fn schedule_contents(world: &World) -> ScheduleContents {
    let Some(schedules) = world.get_resource::<Schedules>() else { return default() };
    schedules
        .iter()
        .map(|(_, schedule)| {
            let graph = schedule.graph();
            let systems = graph.systems.iter().map(|(k, ..)| k).collect();
            let sets = graph.system_sets.iter().map(|(k, _, conditions)| (k, conditions.len())).collect();
            (schedule.label(), (systems, sets))
        })
        .collect()
}

fn resource_ids(world: &mut World) -> HashSet<ComponentId> {
    world.iter_resources().map(|(info, _)| info.id()).collect()
}

fn all_entities(world: &World) -> EntityHashSet {
    world.archetypes().iter().flat_map(|a| a.entities().iter().map(|e| e.id())).collect()
}

fn registered_types(world: &World) -> HashSet<TypeId> {
    world.resource::<AppTypeRegistry>().read().iter().map(|r| r.type_id()).collect()
}

/// Whether a type's name names a type of `krate` (`my_game::Hp`, also
/// inside `State<my_game::Level>`), and not `other_my_game::…` or a module
/// of that name in another crate.
pub fn mentions_crate(type_name: &str, krate: &str) -> bool {
    let needle = format!("{krate}::");
    let mut from = 0;
    while let Some(at) = type_name[from..].find(&needle) {
        let at = from + at;
        let before = type_name[..at].chars().next_back();
        if !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':') {
            return true;
        }
        from = at + needle.len();
    }
    false
}

/// The editor's copy of Bevy's [`MainScheduleOrder`].
///
/// Bevy's `Main` schedule takes that resource out of the world while it runs
/// a frame's schedules, which is when a library is loaded: without it
/// `add_game_plugins` could not tell the per-frame schedules (whose new
/// systems wait for Play) from the rest, and nobody would know the start-up
/// schedules. [`load`] lends the world this copy for as long as it runs.
#[derive(Resource, Default, Clone, Debug)]
pub struct ScheduleOrder {
    labels: Vec<InternedScheduleLabel>,
    startup: Vec<InternedScheduleLabel>,
    /// A library changed the copy (a schedule of its own in the frame's
    /// order, or one that left with it): Bevy's resource gets it.
    changed: bool,
}

/// In `Main`, before Bevy runs the frame's schedules: the copy follows
/// Bevy's order, or Bevy's follows what a library's load or unload changed.
pub fn sync_schedule_order(mut order: ResMut<MainScheduleOrder>, mut copy: ResMut<ScheduleOrder>) {
    if copy.changed {
        copy.changed = false;
        order.labels.clone_from(&copy.labels);
        order.startup_labels.clone_from(&copy.startup);
    } else if order.labels != copy.labels || order.startup_labels != copy.startup {
        copy.labels.clone_from(&order.labels);
        copy.startup.clone_from(&order.startup_labels);
    }
}

/// Put the copy where Bevy's resource is missing. Returns whether it did.
fn lend_schedule_order(world: &mut World) -> bool {
    if world.contains_resource::<MainScheduleOrder>() {
        return false;
    }
    let Some(copy) = world.get_resource::<ScheduleOrder>() else { return false };
    let order = MainScheduleOrder { labels: copy.labels.clone(), startup_labels: copy.startup.clone() };
    world.insert_resource(order);
    true
}

/// Take back what [`lend_schedule_order`] lent (Bevy puts its own back when
/// the frame ends). What the loaded library added to it is the generation's.
fn take_back_schedule_order(world: &mut World) {
    let Some(lent) = world.remove_resource::<MainScheduleOrder>() else { return };
    let Some(copy) = world.get_resource::<ScheduleOrder>() else { return };
    let added: Vec<InternedScheduleLabel> =
        lent.labels.iter().chain(&lent.startup_labels).filter(|l| !copy.labels.contains(l) && !copy.startup.contains(l)).copied().collect();
    if added.is_empty() {
        return;
    }
    // A library that failed to load is gone by now, with its schedules.
    let mut loaded = world.resource_mut::<Loaded>();
    let Some(generation) = loaded.current.as_mut() else { return };
    generation.ordered = added;
    let mut copy = world.resource_mut::<ScheduleOrder>();
    copy.labels = lent.labels;
    copy.startup = lent.startup_labels;
    copy.changed = true;
}

/// The start-up schedules (not `StateTransition`).
fn startup_labels(world: &World) -> Vec<InternedScheduleLabel> {
    let transitions = StateTransition.intern();
    world
        .get_resource::<MainScheduleOrder>()
        .map(|order| order.startup_labels.iter().copied().filter(|l| *l != transitions).collect())
        .unwrap_or_default()
}

/// The start-up schedules ran when the editor opened; a library loaded now
/// adds its own to them, and they run for it alone.
fn empty_startup_schedules(world: &mut World) {
    let labels = startup_labels(world);
    let mut schedules = world.resource_mut::<Schedules>();
    for label in labels {
        schedules.insert(Schedule::new(label));
    }
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".into())
}

/// The names of well-known plugins the editor's app was built with.
///
/// A library's plugins are built on a stand-in `App` around the editor's
/// world ([`build_plugins`]), which has no plugins of its own: a game that
/// asks `app.is_plugin_added::<StatesPlugin>()` gets "no" (`init_state`
/// warns about just that), and one that adds a plugin when it is missing
/// would add the engine's a second time. Bevy has no list of an app's
/// plugins, so the ones the game's player has too (Bevy's default plugins)
/// are asked for by type when the editor starts
/// ([`remember_engine_plugins`]) and the stand-in gets a plugin of the same
/// name for each: the question is answered as in the built game, and adding
/// one of them again fails with Bevy's own "plugin was already added".
/// Plugins only the editor has (egui, the frame-time diagnostics) are left
/// out: a game may add its own, as it does in its player.
#[derive(Resource, Default, Clone)]
pub struct EnginePlugins(Vec<&'static str>);

/// Call from the editor plugin's `finish`, when every plugin is added.
pub fn remember_engine_plugins(app: &mut App) {
    macro_rules! added {
        ($($plugin:ty),* $(,)?) => {
            [$((app.is_plugin_added::<$plugin>(), core::any::type_name::<$plugin>())),*]
        };
    }
    let known = added![
        bevy::state::app::StatesPlugin,
        bevy::app::TaskPoolPlugin,
        bevy::time::TimePlugin,
        bevy::transform::TransformPlugin,
        bevy::diagnostic::DiagnosticsPlugin,
        bevy::diagnostic::FrameCountPlugin,
        bevy::input::InputPlugin,
        bevy::window::WindowPlugin,
        bevy::asset::AssetPlugin,
        bevy::scene::ScenePlugin,
        bevy::render::RenderPlugin,
        bevy::image::ImagePlugin,
        bevy::core_pipeline::CorePipelinePlugin,
        bevy::sprite::SpritePlugin,
        bevy::text::TextPlugin,
        bevy::ui::UiPlugin,
        bevy::pbr::PbrPlugin,
        bevy::gltf::GltfPlugin,
        bevy::audio::AudioPlugin,
        bevy::animation::AnimationPlugin,
        bevy::gizmos::GizmoPlugin,
        bevy::picking::PickingPlugin,
        bevy::picking::InteractionPlugin,
    ];
    let names = known.into_iter().filter(|(added, _)| *added).map(|(_, name)| name).collect();
    app.insert_resource(EnginePlugins(names));
}

/// A plugin that does nothing, under the name of one the editor has.
struct AlreadyAdded(&'static str);

impl Plugin for AlreadyAdded {
    fn build(&self, _app: &mut App) {}

    fn name(&self) -> &str {
        self.0
    }
}

/// Run the game's plugins on the editor's world (module docs). Returns
/// whether they set anything up in the render app.
fn build_plugins(world: &mut World, add: fn(&mut App)) -> Result<bool, String> {
    let mut app = App::empty();
    // The editor's app has these plugins; the stand-in says so too.
    for name in world.get_resource::<EnginePlugins>().map(|p| p.0.clone()).unwrap_or_default() {
        app.add_plugins(AlreadyAdded(name));
    }
    // Where a plugin's render setup lands instead of in the real render app.
    app.insert_sub_app(bevy::render::RenderApp, bevy::app::SubApp::new());
    let render_before = render_setup(&mut app);
    std::mem::swap(app.world_mut(), world);
    let built = catch_unwind(AssertUnwindSafe(|| {
        add(&mut app);
        // Plugins that wait for something (`Plugin::ready`).
        let waiting_since = Instant::now();
        while app.plugins_state() == PluginsState::Adding && waiting_since.elapsed() < Duration::from_secs(5) {
            bevy::tasks::tick_global_task_pools_on_main_thread();
            std::thread::sleep(Duration::from_millis(1));
        }
        app.finish();
        app.cleanup();
    }));
    std::mem::swap(app.world_mut(), world);
    let render = render_setup(&mut app) != render_before;
    built.map(|()| render).map_err(|p| format!("the game's plugins panicked while they were built: {}", panic_text(p)))
}

/// (resources, systems) of the stand-in render app.
fn render_setup(app: &mut App) -> (usize, usize) {
    let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) else { return (0, 0) };
    let world = render.world_mut();
    let systems = world.get_resource::<Schedules>().map(|s| s.iter().map(|(_, s)| s.graph().systems.len()).sum()).unwrap_or(0);
    (world.iter_resources().count(), systems)
}

/// Run a schedule the way `World::run_schedule` does, but keep the schedule
/// when a system of the game panics (the engine's systems are in it too).
fn run_schedule_guarded(world: &mut World, label: InternedScheduleLabel) -> Result<(), String> {
    let Some(mut schedule) = world.get_resource_mut::<Schedules>().and_then(|mut s| s.remove(label)) else {
        return Ok(());
    };
    let result = catch_unwind(AssertUnwindSafe(|| schedule.run(world)));
    world.resource_mut::<Schedules>().insert(schedule);
    result.map_err(|p| format!("the game's start-up code panicked in {label:?}: {}", panic_text(p)))
}

/// Load the library at `path` as the live generation. On an error nothing
/// of it is left in the world (the library file stays loaded, unused).
pub fn load(
    world: &mut World,
    entry: Entry,
    build_id: &str,
    crates: Vec<String>,
    library_time: SystemTime,
) -> Result<Counts, String> {
    world.init_resource::<Loaded>();
    world.init_resource::<LiveGeneration>();
    let lent = lend_schedule_order(world);
    let result = load_with_order(world, entry, build_id, crates, library_time);
    if lent {
        take_back_schedule_order(world);
    }
    result
}

/// [`load`] in a world that has Bevy's `MainScheduleOrder`.
fn load_with_order(
    world: &mut World,
    entry: Entry,
    build_id: &str,
    crates: Vec<String>,
    library_time: SystemTime,
) -> Result<Counts, String> {
    let number = {
        let mut loaded = world.resource_mut::<Loaded>();
        loaded.count += 1;
        loaded.count
    };

    // What is there before.
    let resources_before = resource_ids(world);
    let entities_before = all_entities(world);
    let types_before = registered_types(world);
    let components_now = world.components().len();
    world.resource_mut::<Loaded>().first_component.get_or_insert(components_now);
    let registries = RegistryBackup::take(world);
    // The game's messages go into a registry of their own, which leaves with it.
    let engine_messages = world.remove_resource::<MessageRegistry>();
    let should_update = engine_messages.as_ref().map(|r| r.should_update);
    let mut game_messages = MessageRegistry::default();
    game_messages.should_update = should_update.unwrap_or_default();
    world.insert_resource(game_messages);

    // The types the library's own code derives `Reflect` for register
    // themselves; older libraries' types come along again and go right back.
    #[cfg(feature = "hot_reload")]
    world.resource::<AppTypeRegistry>().write().register_derived_types();
    let dead: HashSet<TypeId> = world
        .resource::<Loaded>()
        .dead_types
        .iter()
        .filter(|(id, _)| id.as_str() != build_id)
        .flat_map(|(_, types)| types.iter().copied())
        .collect();
    forget_types(world, &dead);

    empty_startup_schedules(world);
    let schedules_before = schedule_contents(world);
    let fixed_order = |world: &World| world.get_resource::<bevy::app::FixedMainScheduleOrder>().map(|o| o.labels.clone()).unwrap_or_default();
    let fixed_before = fixed_order(world);
    world.remove_resource::<GameResources>();
    world.insert_resource(LoadingGameLibrary { scripts: entry.scripts.clone(), registry: editor_runtime::scripts::registry_mark() });
    let built = build_plugins(world, entry.add);
    world.remove_resource::<LoadingGameLibrary>();

    // What is new is the generation's. Its systems run only while it is live.
    let live = world.resource::<LiveGeneration>().0.clone();
    let mut generation = Generation {
        number,
        build_id: build_id.to_string(),
        crates,
        library_time,
        new_schedules: Vec::new(),
        systems: HashMap::new(),
        sets: HashMap::new(),
        conditions: HashMap::new(),
        resources: Vec::new(),
        entities: Vec::new(),
        types: Vec::new(),
        registries: Some(registries),
        messages: MessageRegistry::default(),
        ordered: Vec::new(),
        fixed_ordered: Vec::new(),
        counts: Counts::default(),
    };
    generation.fixed_ordered = fixed_order(world).into_iter().filter(|l| !fixed_before.contains(l)).collect();
    let claimed = claim_schedules(world, &schedules_before, number, &live);
    generation.counts.systems = claimed.count;
    generation.new_schedules = claimed.new_schedules;
    generation.systems = claimed.systems;
    generation.sets = claimed.sets;
    generation.conditions = adopt_conditions(world, claimed.conditioned);
    live.store(number, Ordering::Relaxed);

    // The game's start-up, in the Game view's window where the editor covers
    // the schedule (game_screen).
    let mut result = built;
    if result.is_ok() {
        crate::game_screen::cover_game_schedules(world);
        // As Bevy starts an app: the first state is entered before `PreStartup`.
        let mut labels = vec![StateTransition.intern()];
        labels.extend(startup_labels(world));
        for label in labels {
            if let Err(e) = run_schedule_guarded(world, label) {
                result = Err(e);
                break;
            }
        }
    }
    // The start-up schedules have run and are not kept: nothing of the
    // library is left in them to take out later.
    for label in startup_labels(world) {
        generation.systems.remove(&label);
        generation.sets.remove(&label);
        generation.conditions.remove(&label);
    }
    empty_startup_schedules(world);

    // Everything else that is new.
    let types_now = registered_types(world);
    generation.types = types_now.difference(&types_before).copied().collect();
    // A resource lives on an entity of its own, which stays when the resource
    // is removed (and must not be despawned): those are not the game's objects.
    let new_entities: Vec<Entity> = all_entities(world)
        .difference(&entities_before)
        .copied()
        .filter(|e| world.get::<bevy::ecs::resource::IsResource>(*e).is_none())
        .collect();
    mark_game_spawned(world, &new_entities);
    generation.counts.objects = new_entities.iter().filter(|e| world.get::<GameSpawned>(**e).is_some()).count();
    generation.entities = new_entities;
    generation.resources = resource_ids(world).difference(&resources_before).copied().collect();
    generation.counts.resources = generation.resources.len();
    generation.counts.types = generation.types.len();
    if let Some(mut game_messages) = world.remove_resource::<MessageRegistry>() {
        if let Some(mut engine) = engine_messages {
            engine.should_update = game_messages.should_update;
            world.insert_resource(engine);
        }
        game_messages.should_update = default();
        generation.messages = game_messages;
    } else if let Some(engine) = engine_messages {
        world.insert_resource(engine);
    }

    let counts = generation.counts;
    world.resource_mut::<Loaded>().current = Some(generation);
    match result {
        Ok(render) => {
            if render {
                warn!(
                    "The game's plugins set up rendering in the render app (a custom render pass or material): that part is \
                     not loaded into the running editor. It works in the built game, and in an editor that links the game \
                     in (docs/GAME_CODE.md, \"Without hot reload\")."
                );
            }
            Ok(counts)
        }
        Err(e) => {
            unload(world, None);
            Err(e)
        }
    }
}

/// What a library's plugins added to the schedules.
#[derive(Default)]
struct Claimed {
    /// Its systems, new schedules' included.
    count: usize,
    new_schedules: Vec<InternedScheduleLabel>,
    systems: HashMap<InternedScheduleLabel, Vec<SystemKey>>,
    sets: HashMap<InternedScheduleLabel, Vec<SystemSetKey>>,
    /// Sets that were there before and got run conditions: (set, how many it had in the graph).
    conditioned: HashMap<InternedScheduleLabel, Vec<(SystemSetKey, usize)>>,
}

/// Compare the schedules with `before`: what is new is the generation's.
/// Its systems (in schedules that were there before) get a run condition on
/// the live generation being `number`.
fn claim_schedules(world: &mut World, before: &ScheduleContents, number: u32, live: &Arc<AtomicU32>) -> Claimed {
    let mut claimed = Claimed::default();
    let mut schedules = world.resource_mut::<Schedules>();
    let labels: Vec<InternedScheduleLabel> = schedules.iter().map(|(_, s)| s.label()).collect();
    for label in labels {
        let Some(schedule) = schedules.get_mut(label) else { continue };
        let Some((systems_before, sets_before)) = before.get(&label) else {
            claimed.count += schedule.graph().systems.len();
            claimed.new_schedules.push(label);
            continue;
        };
        let graph = schedule.graph_mut();
        let systems: Vec<SystemKey> = graph.systems.iter().map(|(k, ..)| k).filter(|k| !systems_before.contains(k)).collect();
        let sets: Vec<SystemSetKey> = graph.system_sets.iter().map(|(k, ..)| k).filter(|k| !sets_before.contains_key(k)).collect();
        let conditioned: Vec<(SystemSetKey, usize)> = graph
            .system_sets
            .iter()
            .filter_map(|(k, _, conditions)| sets_before.get(&k).filter(|had| conditions.len() > **had).map(|had| (k, *had)))
            .collect();
        for key in &systems {
            if let Some(conditions) = graph.systems.get_conditions_mut(*key) {
                let live = live.clone();
                let alive = move || live.load(Ordering::Relaxed) == number;
                conditions.push(ConditionWithAccess::new(Box::new(IntoSystem::into_system(alive))));
            }
        }
        claimed.count += systems.len();
        if !systems.is_empty() {
            claimed.systems.insert(label, systems);
        }
        if !sets.is_empty() {
            claimed.sets.insert(label, sets);
        }
        if !conditioned.is_empty() {
            claimed.conditioned.insert(label, conditioned);
        }
    }
    claimed
}

fn condition_address(condition: &ConditionWithAccess) -> usize {
    std::ptr::from_ref(&*condition.condition).cast::<()>() as usize
}

/// Run conditions a library put on sets that were in a schedule before it
/// (`configure_sets(FixedPostUpdate, PhysicsSystems::StepSimulation.run_if(..))`).
///
/// Bevy keeps a built schedule's set conditions in the schedule itself and
/// writes them back over the graph's when it builds again, which would drop
/// what was just added. So they are taken out of the graph here and handed
/// to a build pass that puts them in at the right moment ([`AddSetConditions`]).
/// Returned: their addresses per set, by which [`unload`] finds them again.
fn adopt_conditions(
    world: &mut World,
    conditioned: HashMap<InternedScheduleLabel, Vec<(SystemSetKey, usize)>>,
) -> HashMap<InternedScheduleLabel, Vec<(SystemSetKey, Vec<usize>)>> {
    let mut adopted = HashMap::new();
    for (label, sets) in conditioned {
        let mut addresses = Vec::new();
        let _ = world.try_schedule_scope(label, |world, schedule| {
            // The new conditions are initialized where they are; then nothing
            // in the graph waits for them by position.
            schedule.graph_mut().system_sets.initialize(world);
            let mut taken = Vec::new();
            for (key, had) in sets {
                let Some(conditions) = schedule.graph_mut().system_sets.get_conditions_mut(key) else { continue };
                if conditions.len() <= had {
                    continue;
                }
                let new: Vec<ConditionWithAccess> = conditions.split_off(had);
                addresses.push((key, new.iter().map(condition_address).collect::<Vec<_>>()));
                taken.push((key, new));
            }
            schedule.add_build_pass(AddSetConditions(taken));
            schedule.configure_sets(BuildAgain);
            let _ = schedule.initialize(world);
            schedule.remove_build_pass::<AddSetConditions>();
        });
        if !addresses.is_empty() {
            adopted.insert(label, addresses);
        }
    }
    adopted
}

/// A one-time schedule build pass that adds run conditions to system sets
/// ([`adopt_conditions`]).
struct AddSetConditions(Vec<(SystemSetKey, Vec<ConditionWithAccess>)>);

impl std::fmt::Debug for AddSetConditions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AddSetConditions({} sets)", self.0.len())
    }
}

impl ScheduleBuildPass for AddSetConditions {
    type EdgeOptions = ();

    fn add_dependency(&mut self, _from: NodeId, _to: NodeId, _options: Option<&Self::EdgeOptions>) {}

    fn collapse_set(
        &mut self,
        _set: SystemSetKey,
        _systems: &IndexSet<SystemKey, FixedHasher>,
        _dependency_flattening: &DiGraph<NodeId>,
    ) -> impl Iterator<Item = (NodeId, NodeId)> {
        std::iter::empty()
    }

    fn build(
        &mut self,
        _world: &mut World,
        graph: &mut ScheduleGraph,
        _dependencies: FlattenedDependencies<'_>,
    ) -> Result<(), ScheduleBuildError> {
        for (key, new) in self.0.drain(..) {
            if let Some(conditions) = graph.system_sets.get_conditions_mut(key) {
                conditions.extend(new);
            }
        }
        Ok(())
    }
}

/// The game's start-up objects among `new`: what has a place in the world or
/// on screen, with everything under it (as `game_code::mark_game_spawned`).
fn mark_game_spawned(world: &mut World, new: &[Entity]) {
    let mut marked = EntityHashSet::default();
    for &root in new {
        let Ok(entity) = world.get_entity(root) else { continue };
        if !(entity.contains::<Transform>() || entity.contains::<Node>()) || entity.contains::<EditorOnly>() {
            continue;
        }
        let mut stack = vec![root];
        while let Some(e) = stack.pop() {
            if !marked.insert(e) {
                continue;
            }
            if let Some(children) = world.get::<Children>(e) {
                stack.extend(children.iter());
            }
        }
    }
    for e in marked {
        if let Ok(mut entity) = world.get_entity_mut(e) {
            entity.insert(GameSpawned);
        }
    }
}

/// Drop `dead` from the type registry (it has no "remove": the registry is
/// made again from the registrations that stay).
fn forget_types(world: &mut World, dead: &HashSet<TypeId>) {
    if dead.is_empty() {
        return;
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let mut registry = registry.write();
    if !registry.iter().any(|r| dead.contains(&r.type_id())) {
        return;
    }
    let mut kept = TypeRegistry::empty();
    for registration in registry.iter().filter(|r| !dead.contains(&r.type_id())) {
        kept.add_registration(registration.clone());
    }
    *registry = kept;
}

/// Take the loaded library's generation out of the world (module docs): the
/// scene's objects stay, without the game's components. `next`: the build
/// id of the library that is loaded right after, if one is.
pub fn unload(world: &mut World, next: Option<&str>) {
    let Some(mut generation) = world.get_resource_mut::<Loaded>().and_then(|mut l| l.current.take()) else { return };
    let taken_over = next == Some(generation.build_id.as_str());
    if !taken_over {
        world.resource_mut::<Loaded>().retired.insert(generation.build_id.clone());
    }
    // Its systems stop now.
    if let Some(live) = world.get_resource::<LiveGeneration>() {
        live.0.store(0, Ordering::Relaxed);
    }
    let is_game_name = |name: &str| generation.crates.iter().any(|c| mentions_crate(name, c));
    let first_component = world.resource::<Loaded>().first_component.unwrap_or(usize::MAX);

    // Its objects: what it spawned when it loaded, and the rest of its start-up world.
    let mut objects = std::mem::take(&mut generation.entities);
    objects.extend(world.query_filtered::<Entity, With<GameSpawned>>().iter(world));
    for e in objects {
        if let Ok(entity) = world.get_entity_mut(e)
            && !entity.contains::<bevy::ecs::resource::IsResource>()
        {
            entity.despawn();
        }
    }

    // Its resources: the ones its plugins added, and any of its types added since.
    let mut resources: HashSet<ComponentId> = generation.resources.iter().copied().collect();
    let late: Vec<ComponentId> = world
        .iter_resources()
        .filter(|(info, _)| info.id().index() >= first_component && is_game_name(&info.name().to_string()))
        .map(|(info, _)| info.id())
        .collect();
    resources.extend(late);
    for id in resources {
        world.remove_resource_by_id(id);
    }

    // Its components on the scene's objects.
    let components: Vec<ComponentId> = world
        .components()
        .iter_registered()
        .filter(|info| info.id().index() >= first_component && is_game_name(&info.name().to_string()))
        .map(|info| info.id())
        .collect();
    if !components.is_empty() {
        let holders: Vec<Entity> = world
            .archetypes()
            .iter()
            .filter(|a| components.iter().any(|c| a.contains(*c)))
            .flat_map(|a| a.entities().iter().map(|e| e.id()))
            .collect();
        for e in holders {
            let Ok(mut entity) = world.get_entity_mut(e) else { continue };
            for c in &components {
                if entity.contains_id(*c) {
                    entity.remove_by_id(*c);
                }
            }
        }
    }

    // Its schedules go whole; out of the engine's schedules go its systems.
    {
        let mut schedules = world.resource_mut::<Schedules>();
        for label in generation.new_schedules.drain(..) {
            schedules.remove(label);
        }
        let fixed = std::mem::take(&mut generation.fixed_ordered);
        if !fixed.is_empty() {
            drop(schedules);
            if let Some(mut order) = world.get_resource_mut::<bevy::app::FixedMainScheduleOrder>() {
                order.labels.retain(|l| !fixed.contains(l));
            }
            schedules = world.resource_mut::<Schedules>();
        }
        // Out of the frame's order too (in a lent order as well: a load that failed).
        let ordered = std::mem::take(&mut generation.ordered);
        if !ordered.is_empty() {
            drop(schedules);
            if let Some(mut copy) = world.get_resource_mut::<ScheduleOrder>() {
                copy.labels.retain(|l| !ordered.contains(l));
                copy.startup.retain(|l| !ordered.contains(l));
                copy.changed = true;
            }
            schedules = world.resource_mut::<Schedules>();
        }
        for label in [PostUpdate.intern(), Last.intern()] {
            if let Some(schedule) = schedules.get_mut(label) {
                schedule.remove_build_pass::<crate::game_screen::GameScreenPass>();
            }
        }
    }
    let mut sets = std::mem::take(&mut world.resource_mut::<Loaded>().sets);
    for (label, new) in generation.sets.drain() {
        sets.entry(label).or_default().extend(new);
    }
    let (kept, garbage) = remove_systems(
        world,
        sets,
        std::mem::take(&mut generation.systems),
        std::mem::take(&mut generation.conditions),
        &generation.crates,
        taken_over,
    );
    let mut loaded = world.resource_mut::<Loaded>();
    loaded.sets = kept;
    loaded.garbage.extend(garbage);

    // Its reflected types (and the engine's generic types over them).
    let registry = world.resource::<AppTypeRegistry>().clone();
    let dead: HashSet<TypeId> = {
        let registry = registry.read();
        generation
            .types
            .iter()
            .copied()
            .filter(|t| registry.get(*t).is_some_and(|r| is_game_name(r.type_info().type_path())))
            .collect()
    };
    forget_types(world, &dead);
    world.resource_mut::<Loaded>().dead_types.entry(generation.build_id.clone()).or_default().extend(dead);

    // Its entries in the engine's registries, and what the editor keeps about it.
    if let Some(registries) = generation.registries.take() {
        registries.restore(world);
    }
    world.remove_resource::<GameResources>();
    // (`generation.messages` is dropped here: its message types are gone.)
}

/// The interned system set behind a key of `schedule`'s graph.
fn interned_set(schedule: &Schedule, key: SystemSetKey) -> Option<bevy::ecs::schedule::InternedSystemSet> {
    let sets = &schedule.graph().system_sets;
    let set: &dyn SystemSet = sets.get(key)?;
    // SAFETY: the graph keeps its sets interned (`Interned(&'static dyn SystemSet)`)
    // and `get` hands out that very reference, which lives for the program.
    // Bevy (pinned to 0.19.1) offers no way from a key to the interned value.
    let interned = bevy::ecs::intern::Interned(unsafe { &*std::ptr::from_ref(set) });
    // Interned values compare by address: only the graph's own passes.
    (sets.get_key(interned) == Some(key)).then_some(interned)
}

/// `First`, before Bevy's own update: the live generation's messages age
/// like the engine's (a message is readable for two updates).
pub fn update_messages(world: &mut World, mut last_change_tick: Local<Tick>) {
    use bevy::ecs::message::ShouldUpdateMessages;
    // What Bevy's `message_update_condition` decides for its own registry.
    let runs = world.get_resource::<MessageRegistry>().is_some_and(|r| !matches!(r.should_update, ShouldUpdateMessages::Waiting));
    if runs && world.get_resource::<Loaded>().is_some_and(|l| l.current.is_some()) {
        world.resource_scope(|world, mut loaded: Mut<Loaded>| {
            if let Some(generation) = loaded.current.as_mut() {
                generation.messages.run_updates(world, *last_change_tick);
            }
        });
    }
    *last_change_tick = world.change_tick();
}

/// Whether a system set the game brought into a schedule can be removed
/// from it for good (module docs, "System sets"): an anonymous set (a tuple
/// of systems: never the same twice), or the set of one of the game's
/// systems when its identity is not coming back.
fn set_goes(set: &dyn SystemSet, crates: &[String], taken_over: bool) -> bool {
    if set.is_anonymous() {
        return true;
    }
    // `SystemTypeSet:my_game::spin`: the function's path after the prefix.
    let name = format!("{set:?}");
    let function = name.split_once(':').map_or(name.as_str(), |(_, path)| path);
    set.system_type().is_some() && !taken_over && crates.iter().any(|c| mentions_crate(function, c))
}

/// A one-time schedule build pass that drops the run conditions of system
/// sets. A built schedule holds its sets' conditions itself; they are in
/// the graph, where they can be reached, only while it is being built.
#[derive(Debug, Default)]
struct DropSetConditions {
    /// Sets that lose every condition.
    all: Vec<SystemSetKey>,
    /// Sets that lose the conditions at these addresses ([`adopt_conditions`]).
    some: Vec<(SystemSetKey, Vec<usize>)>,
}

impl ScheduleBuildPass for DropSetConditions {
    type EdgeOptions = ();

    fn add_dependency(&mut self, _from: NodeId, _to: NodeId, _options: Option<&Self::EdgeOptions>) {}

    fn collapse_set(
        &mut self,
        _set: SystemSetKey,
        _systems: &IndexSet<SystemKey, FixedHasher>,
        _dependency_flattening: &DiGraph<NodeId>,
    ) -> impl Iterator<Item = (NodeId, NodeId)> {
        std::iter::empty()
    }

    fn build(
        &mut self,
        _world: &mut World,
        graph: &mut ScheduleGraph,
        _dependencies: FlattenedDependencies<'_>,
    ) -> Result<(), ScheduleBuildError> {
        for key in self.all.drain(..) {
            if let Some(conditions) = graph.system_sets.get_conditions_mut(key) {
                conditions.clear();
            }
        }
        for (key, addresses) in self.some.drain(..) {
            if let Some(conditions) = graph.system_sets.get_conditions_mut(key) {
                conditions.retain(|c| !addresses.contains(&condition_address(c)));
            }
        }
        Ok(())
    }
}

/// An empty system set whose only use is to make a schedule build again.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
struct BuildAgain;

/// The sets that stay and the empty sets that can go, per schedule.
type SetsLeft = (HashMap<InternedScheduleLabel, Vec<SystemSetKey>>, Vec<(InternedScheduleLabel, SystemSetKey)>);

/// Take a generation's systems out of the engine's schedules.
///
/// Bevy removes systems by the set they are in and rebuilds the schedule
/// for every call (a few milliseconds), so the sets are taken largest
/// first: the tuple of an `add_systems` call or a named set covers many
/// systems at once. Sets that can go ([`set_goes`]) and are empty by then
/// are returned as garbage, the others (emptied, without their conditions)
/// as the sets that stay.
fn remove_systems(
    world: &mut World,
    mut sets: HashMap<InternedScheduleLabel, Vec<SystemSetKey>>,
    mut systems: HashMap<InternedScheduleLabel, Vec<SystemKey>>,
    mut conditions: HashMap<InternedScheduleLabel, Vec<(SystemSetKey, Vec<usize>)>>,
    crates: &[String],
    taken_over: bool,
) -> SetsLeft {
    let mut kept: HashMap<InternedScheduleLabel, Vec<SystemSetKey>> = HashMap::new();
    let mut garbage = Vec::new();
    let labels: HashSet<InternedScheduleLabel> = sets.keys().chain(systems.keys()).chain(conditions.keys()).copied().collect();
    for label in labels {
        let sets = sets.remove(&label).unwrap_or_default();
        let ours: HashSet<SystemKey> = systems.remove(&label).unwrap_or_default().into_iter().collect();
        let engine_conditions = conditions.remove(&label).unwrap_or_default();
        let mut stay = Vec::new();
        let scoped = world.try_schedule_scope(label, |world, schedule| {
            if schedule.initialize(world).is_err() {
                // A schedule that does not build can't be read: its sets stay as they are.
                stay.extend(sets.iter().copied());
                return;
            }
            // Each set with the generation's systems in it.
            let mut members: Vec<(SystemSetKey, bevy::ecs::schedule::InternedSystemSet, bool, Vec<SystemKey>)> = sets
                .iter()
                .filter_map(|&key| {
                    let set = interned_set(schedule, key)?;
                    let inside = schedule
                        .graph()
                        .systems_in_set(set)
                        .map(|all| all.iter().copied().filter(|k| ours.contains(k)).collect())
                        .unwrap_or_default();
                    Some((key, set, set_goes(&*set, crates, taken_over), inside))
                })
                .collect();
            let mut left = ours.clone();
            loop {
                let best = members
                    .iter()
                    .enumerate()
                    .map(|(i, (.., inside))| (i, inside.iter().filter(|k| left.contains(k)).count()))
                    .max_by_key(|(_, count)| *count);
                let Some((i, _)) = best.filter(|(_, count)| *count > 0) else { break };
                let (key, set, goes, inside) = members.swap_remove(i);
                // Without new edges between its neighbours: the old game's
                // ordering must not outlive it.
                let policy = if goes {
                    ScheduleCleanupPolicy::RemoveSetAndSystemsAllowBreakages
                } else {
                    ScheduleCleanupPolicy::RemoveSystemsOnlyAllowBreakages
                };
                let _ = schedule.remove_systems_in_set(set, world, policy);
                for k in inside {
                    left.remove(&k);
                }
                if !goes {
                    stay.push(key);
                }
            }
            for (key, _, goes, _) in members {
                if goes {
                    garbage.push((label, key));
                } else {
                    stay.push(key);
                }
            }
            // What is left of its systems: one whose own set the engine had
            // already (the same function added by both) is removed when it is
            // the only one in it now; otherwise it stays, never running.
            if !left.is_empty() && schedule.initialize(world).is_ok() {
                let own_sets: Vec<_> = schedule
                    .systems()
                    .map(|all| all.filter(|(k, _)| left.contains(k)).filter_map(|(_, s)| s.default_system_sets().into_iter().next()).collect())
                    .unwrap_or_default();
                for set in own_sets {
                    let _ = schedule.initialize(world);
                    if schedule.graph().systems_in_set(set).is_ok_and(|in_set| in_set.len() == 1) {
                        let _ = schedule.remove_systems_in_set(set, world, ScheduleCleanupPolicy::RemoveSystemsOnlyAllowBreakages);
                    }
                }
            }
            // The sets that stay lose the old code's run conditions, and so
            // do the engine's sets it put some on.
            if !stay.is_empty() || !engine_conditions.is_empty() {
                schedule.add_build_pass(DropSetConditions { all: stay.clone(), some: engine_conditions });
                // (Configuring a set, even an empty one that is there
                // already, makes the schedule build again: the pass runs.)
                schedule.configure_sets(BuildAgain);
                let _ = schedule.initialize(world);
                schedule.remove_build_pass::<DropSetConditions>();
            }
        });
        if scoped.is_err() {
            continue;
        }
        if !stay.is_empty() {
            kept.insert(label, stay);
        }
    }
    (kept, garbage)
}

/// EditorUpdate: take the empty system sets unloaded libraries left out of
/// the schedules, a few milliseconds per frame.
pub fn collect_garbage(world: &mut World) {
    const BUDGET: Duration = Duration::from_millis(3);
    if world.get_resource::<Loaded>().is_none_or(|l| l.garbage.is_empty()) {
        return;
    }
    let started = Instant::now();
    while started.elapsed() < BUDGET {
        let Some((label, key)) = world.resource_mut::<Loaded>().garbage.pop() else { break };
        let _ = world.try_schedule_scope(label, |world, schedule| {
            let Some(set) = interned_set(schedule, key) else { return };
            let _ = schedule.remove_systems_in_set(set, world, ScheduleCleanupPolicy::RemoveSetAndSystemsAllowBreakages);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
    struct Frame;

    #[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
    enum Sets {
        Engine,
        Game,
    }

    #[derive(Resource, Default)]
    struct Ran(Vec<&'static str>);

    #[derive(Resource, Default)]
    struct Allowed(bool);

    fn engine_system(mut ran: ResMut<Ran>) {
        ran.0.push("engine");
    }
    fn game_first(mut ran: ResMut<Ran>) {
        ran.0.push("first");
    }
    fn game_second(mut ran: ResMut<Ran>) {
        ran.0.push("second");
    }
    fn allowed(allowed: Res<Allowed>) -> bool {
        allowed.0
    }

    /// The systems that ran, by name (the engine's and the game's have no
    /// order between them; the game's two are chained).
    fn run(world: &mut World) -> Vec<&'static str> {
        world.run_schedule(Frame);
        let mut ran = std::mem::take(&mut world.resource_mut::<Ran>().0);
        let place = |name: &str| ran.iter().position(|r| *r == name);
        assert!(place("first") <= place("second"), "{ran:?}");
        ran.sort();
        ran
    }

    /// What a library's plugins would do, and `load`'s bookkeeping of it.
    fn add_game(world: &mut World, number: u32, live: &Arc<AtomicU32>) -> Generation {
        let before = schedule_contents(world);
        world.schedule_scope(Frame, |_, schedule| {
            schedule.add_systems((game_first, game_second).chain().in_set(Sets::Game));
            schedule.configure_sets(Sets::Game.run_if(allowed));
            // A condition on a set of the engine's.
            schedule.configure_sets(Sets::Engine.run_if(allowed));
        });
        let claimed = claim_schedules(world, &before, number, live);
        live.store(number, Ordering::Relaxed);
        let conditions = adopt_conditions(world, claimed.conditioned);
        Generation {
            number,
            build_id: "id".into(),
            crates: vec!["editor".into()],
            library_time: SystemTime::UNIX_EPOCH,
            new_schedules: claimed.new_schedules,
            systems: claimed.systems,
            sets: claimed.sets,
            conditions,
            ordered: Vec::new(),
            fixed_ordered: Vec::new(),
            resources: Vec::new(),
            entities: Vec::new(),
            types: Vec::new(),
            registries: None,
            messages: MessageRegistry::default(),
            counts: Counts { systems: claimed.count, ..default() },
        }
    }

    fn remove_game(world: &mut World, mut generation: Generation, kept: SetsLeft, taken_over: bool) -> SetsLeft {
        let mut sets = kept.0;
        for (label, new) in generation.sets.drain() {
            sets.entry(label).or_default().extend(new);
        }
        let (stay, mut garbage) = remove_systems(
            world,
            sets,
            std::mem::take(&mut generation.systems),
            std::mem::take(&mut generation.conditions),
            &generation.crates,
            taken_over,
        );
        garbage.extend(kept.1);
        (stay, garbage)
    }

    #[test]
    fn a_game_sees_the_editors_plugins() {
        use bevy::state::app::StatesPlugin;

        #[derive(Resource)]
        struct Saw(bool);

        fn asks(app: &mut App) {
            let saw = app.is_plugin_added::<StatesPlugin>() && !app.is_plugin_added::<bevy::time::TimePlugin>();
            app.insert_resource(Saw(saw));
        }
        fn adds_again(app: &mut App) {
            app.add_plugins(StatesPlugin);
        }

        // Only what the editor's app was built with is remembered.
        let mut editor = App::new();
        editor.add_plugins(StatesPlugin);
        remember_engine_plugins(&mut editor);
        let plugins = editor.world().resource::<EnginePlugins>().clone();
        assert_eq!(plugins.0, [core::any::type_name::<StatesPlugin>()]);

        let mut world = World::new();
        world.insert_resource(plugins);
        assert_eq!(build_plugins(&mut world, asks), Ok(false));
        assert!(world.resource::<Saw>().0);
        let err = build_plugins(&mut world, adds_again).unwrap_err();
        assert!(err.contains("already added"), "{err}");
    }

    #[test]
    fn a_games_systems_and_conditions_come_and_go() {
        let mut world = World::new();
        world.init_resource::<Ran>();
        world.init_resource::<Allowed>();
        let mut schedule = Schedule::new(Frame);
        schedule.add_systems(engine_system.in_set(Sets::Engine));
        world.add_schedule(schedule);
        assert_eq!(run(&mut world), ["engine"], "built once, as the editor's schedules are");
        let live = Arc::new(AtomicU32::new(0));

        // Loaded: the game's systems run in its order, under its conditions,
        // and so does the engine's set it put a condition on.
        let first = add_game(&mut world, 1, &live);
        assert_eq!(first.counts.systems, 2);
        assert!(first.conditions.contains_key(&Frame.intern()), "the condition on the engine's set is the game's");
        assert_eq!(run(&mut world), Vec::<&str>::new(), "not allowed yet");
        world.resource_mut::<Allowed>().0 = true;
        assert_eq!(run(&mut world), ["engine", "first", "second"]);

        // Unloaded, the next library has the same identity: only the
        // engine's system is left, without the game's condition.
        world.resource_mut::<Allowed>().0 = false;
        let kept = remove_game(&mut world, first, default(), true);
        assert_eq!(run(&mut world), ["engine"]);
        assert!(!kept.0.is_empty(), "the game's sets stay, empty");

        // The same code again (the sets Bevy could not take back): one copy
        // of each system and of each condition.
        let second = add_game(&mut world, 2, &live);
        assert_eq!(run(&mut world), Vec::<&str>::new());
        world.resource_mut::<Allowed>().0 = true;
        assert_eq!(run(&mut world), ["engine", "first", "second"]);

        // Unloaded for good: the sets of its systems go as garbage.
        world.resource_mut::<Allowed>().0 = false;
        let (stay, garbage) = remove_game(&mut world, second, kept, false);
        assert_eq!(run(&mut world), ["engine"]);
        assert!(!garbage.is_empty(), "the system-type sets of a retired identity");
        world.insert_resource(Loaded { sets: stay, garbage, ..default() });
        for _ in 0..50 {
            collect_garbage(&mut world);
        }
        assert!(world.resource::<Loaded>().garbage.is_empty());
        assert_eq!(run(&mut world), ["engine"]);
    }

    #[test]
    fn types_of_the_games_crates() {
        assert!(mentions_crate("my_game::Hp", "my_game"));
        assert!(mentions_crate("bevy_state::state::resources::State<my_game::Level>", "my_game"));
        assert!(mentions_crate("(my_game::A, f32)", "my_game"));
        assert!(mentions_crate("alloc::vec::Vec<&my_game::A>", "my_game"));
        assert!(!mentions_crate("other_my_game::Hp", "my_game"));
        assert!(!mentions_crate("engine::my_game::Hp", "my_game"), "a module of another crate");
        assert!(!mentions_crate("my_gamer::Hp", "my_game"));
        assert!(mentions_crate("other_my_game::W<my_game::Hp>", "my_game"));
    }
}
