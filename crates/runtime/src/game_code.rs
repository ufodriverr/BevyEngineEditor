//! A game's own Rust code inside the editor, like Unity's compiled scripts.
//!
//! A project's Rust code is a library crate that names its plugins once with
//! [`export_game!`](crate::export_game). The editor builds that crate as a
//! shared library, loads it, and loads it again when the code changes, without
//! restarting (`editor::hot_reload`, docs/GAME_CODE.md); the game's player
//! binary links the same crate statically. (An editor built without hot
//! reload links the game in too, with [`GameAppExt::add_game_plugins`] in the
//! game's own editor binary.) The game's code stays as written; the editor only:
//!
//! - runs the per-frame systems those plugins add (First … Last, the fixed
//!   schedules) **only while playing**, keeping the game's own ordering and
//!   sets: a run condition is attached to each new system after the plugins
//!   are built. Startup systems still run once, so the world the game builds
//!   shows up in the Scene view, ready to edit;
//! - registers the game's reflected component types as scene components
//!   (category "Game"): Inspector, Add Component, saved with scenes, and put
//!   back on Stop like every scene value. Runtime-only ones, marked
//!   `#[reflect(Component, LiveState)]` (state the game adds while playing),
//!   are not: the Inspector shows them read-only, never offers them in Add
//!   Component, and scenes never save them;
//! - marks the objects the game builds at start-up ([`GameSpawned`]); the
//!   editor copies them and the game's resources at Play and puts them back
//!   on Stop (`editor::game_state`, with each type's `Clone` or `Reflect`).
//!
//! A game can draw for the Scene view while editing too, like Unity's
//! `OnDrawGizmos`: systems added with [`GameAppExt::add_scene_gizmos`] are
//! not gated, and their [`SceneGizmos`] render only on the editor's camera
//! (the group is off in the player).
//!
//! In the standalone player the game simply runs (the player is always playing).
//!
//! Every Play starts the game's per-frame systems fresh, as if they had never
//! run ([`restart_game_systems`]): Bevy's own `Query<.., Added<T>>` is the
//! game's "Start", and sees every object at the first frame of each Play.
//! The game's scene components start it with their unsaved
//! (`#[reflect(ignore)]`) fields at their defaults ([`reset_private_fields`]).

use std::any::TypeId;
use std::collections::{HashMap, HashSet};

use bevy::app::{MainScheduleOrder, Plugins};
use bevy::camera::ScalingMode;
use bevy::ecs::change_detection::Tick;
use bevy::ecs::component::ComponentId;
use bevy::ecs::schedule::graph::DiGraph;
use bevy::ecs::schedule::{
    ConditionWithAccess, FlattenedDependencies, InternedScheduleLabel, NodeId, ScheduleBuildError, ScheduleBuildPass,
    ScheduleConfigs, ScheduleGraph, SystemKey, SystemSetKey,
};
use bevy::ecs::system::{ScheduleSystem, System};
use bevy::platform::hash::FixedHasher;
use bevy::prelude::*;
use indexmap::IndexSet;

use bevy::ui::IsDefaultUiCamera;

use crate::scene::{SceneComponentInfo, SceneComponentRegistry};
use crate::{EditorOnly, GameCamera, SimulationState};

/// Resources the game's plugins inserted, and its component types.
#[derive(Resource, Default, Clone, Debug)]
pub struct GameResources {
    /// Resource component ids, with their type when known.
    pub resources: Vec<(ComponentId, Option<TypeId>, String)>,
    /// The game's component types that became scene components.
    pub components: Vec<String>,
    /// Per-frame systems that only run while playing.
    pub gated_systems: usize,
    /// The systems the game's plugins added, per main-loop and start-up
    /// schedule (the editor gives them the game's screen, `editor::game_screen`).
    pub systems: HashMap<InternedScheduleLabel, Vec<SystemKey>>,
}

/// Where a game's Rust code lives, so the editor can rebuild it: Recompile
/// Game Code rebuilds the editor binary, Build Game the game's own player.
/// The game's editor binary inserts it (`engine::run_editor!`, or
/// [`game_crate!`](crate::game_crate) for a game in the engine's workspace).
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct GameCrate {
    /// The package's folder (its `Cargo.toml`; cargo runs here).
    pub manifest_dir: std::path::PathBuf,
    /// The binary of the editor with the game built in (this program).
    pub editor_bin: String,
    /// The game's own player binary (what Build Game packages).
    pub player_bin: Option<String>,
    /// How cargo builds it.
    pub kind: GameCrateKind,
}

/// The two ways a game's code is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameCrateKind {
    /// A project that is its own cargo package (`Cargo.toml` next to
    /// `project.ron`, see `project_code`): always `--release`, where the
    /// project's manifest keeps its own code quick to compile and the engine
    /// optimized, with the engine linked as dynamic libraries (the package's
    /// default `dynamic` feature) so a change links only the game's code.
    Project,
    /// A game inside the engine's own workspace (`games/*`): built through
    /// the whole workspace, which keeps Bevy's feature set, with the profile
    /// this editor was built with.
    EngineWorkspace { release: bool },
}

impl GameCrate {
    /// A project's own package (`engine::run_editor!` in its `src/bin/editor.rs`).
    pub fn project(manifest_dir: impl Into<std::path::PathBuf>, editor_bin: &str) -> Self {
        Self {
            manifest_dir: manifest_dir.into(),
            editor_bin: editor_bin.to_string(),
            player_bin: Some(crate::project_code::PLAYER_BIN.to_string()),
            kind: GameCrateKind::Project,
        }
    }

    /// cargo's arguments (after `cargo`) that build the editor with the game's code.
    pub fn editor_build_args(&self) -> Vec<String> {
        let mut args: Vec<String> = vec!["build".into()];
        match self.kind {
            GameCrateKind::Project => args.push("--release".into()),
            GameCrateKind::EngineWorkspace { release } => {
                args.push("--workspace".into());
                if release {
                    args.push("--release".into());
                }
            }
        }
        args.extend(["--bin".to_string(), self.editor_bin.clone()]);
        args
    }

    /// cargo's arguments that build the game's own player for Build Game. A
    /// project's player is the shipped game: its code fully optimized and
    /// the engine linked in (no `dynamic` feature), in one executable.
    pub fn player_build_args(&self, bin: &str) -> Vec<String> {
        let mut args: Vec<String> = vec!["build".into()];
        match self.kind {
            GameCrateKind::Project => {
                args.extend(["--release".to_string(), "--no-default-features".to_string()]);
                if let Some(package) = crate::project_code::package_name(&self.manifest_dir) {
                    args.extend(crate::project_code::shipping_profile_args(&package));
                }
            }
            GameCrateKind::EngineWorkspace { release } => {
                args.push("--workspace".into());
                if release {
                    args.push("--release".into());
                }
            }
        }
        args.extend(["--bin".to_string(), bin.to_string()]);
        args
    }
}

/// `editor_runtime::game_crate!("my-game-player")` in the editor binary of a game
/// inside the engine's workspace: this crate, this binary, the game's player
/// binary and this build's profile.
#[macro_export]
macro_rules! game_crate {
    ($player_bin:expr) => {
        $crate::game_code::GameCrate {
            manifest_dir: ::std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            editor_bin: env!("CARGO_BIN_NAME").to_string(),
            player_bin: Some($player_bin.to_string()),
            kind: $crate::game_code::GameCrateKind::EngineWorkspace { release: !cfg!(debug_assertions) },
        }
    };
}

/// The functions a game's shared library exports ([`export_game!`](crate::export_game)).
pub mod lib_symbols {
    /// `extern "C" fn() -> u64`: [`abi_token`](super::abi_token) as the library sees it.
    pub const ABI: &[u8] = b"bevy_editor_game_abi_v1\0";
    /// `fn() -> Option<&'static str>`: the build the library came from.
    pub const BUILD_ID: &[u8] = b"bevy_editor_game_build_id_v1\0";
    /// `fn(&mut App)`: add the game's plugins ([`GameAppExt::add_game_plugins`]).
    pub const ADD: &[u8] = b"bevy_editor_game_add_v1\0";
}

/// The environment variable the editor sets for the builds it starts: a
/// library reports its value ([`lib_symbols::BUILD_ID`]), so the editor knows
/// the file it loads is the build it asked for.
pub const BUILD_ID_ENV: &str = "BEVY_EDITOR_GAME_BUILD";

/// Which build of the engine this code was compiled against: the editor and
/// a game's library must agree before the editor hands the library its `App`
/// (two builds of Bevy in one process share no types). The ids of a few
/// engine types, which differ between builds with other versions or features.
#[inline(never)]
pub fn abi_token() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    TypeId::of::<App>().hash(&mut h);
    TypeId::of::<World>().hash(&mut h);
    TypeId::of::<Schedules>().hash(&mut h);
    TypeId::of::<GameResources>().hash(&mut h);
    TypeId::of::<SceneComponentRegistry>().hash(&mut h);
    (size_of::<App>(), size_of::<World>(), size_of::<GameResources>()).hash(&mut h);
    h.finish()
}

/// The engine's registries a game's plugins add entries to (scene
/// components, data asset types, Create menu items, shape editors, volume
/// pickers), as they were before a game library was loaded: unloading the
/// library puts them back, which drops the game's entries.
pub struct RegistryBackup(Vec<PutBack>);

/// Puts one registry back as it was.
type PutBack = Box<dyn FnOnce(&mut World) + Send + Sync>;

/// How to put `R` back as it is now (removed again, when it isn't there).
fn keep<R: Resource + Clone>(world: &World) -> PutBack {
    match world.get_resource::<R>().cloned() {
        Some(value) => Box::new(move |w| {
            w.insert_resource(value);
        }),
        None => Box::new(|w| {
            w.remove_resource::<R>();
        }),
    }
}

/// Registries of other engine crates that a game's plugins add entries to
/// ([`GameRegistryAppExt::register_game_registry`]): part of every
/// [`RegistryBackup`], like this crate's own.
#[derive(Resource, Default)]
pub struct GameRegistries(Vec<fn(&World) -> PutBack>);

pub trait GameRegistryAppExt {
    /// `R` is a registry that game code adds entries to (by name, by type):
    /// when the editor takes a game library out of the running app
    /// (`editor::hot_reload`), `R` goes back to what it was before that
    /// library was loaded. Without this the old library's entries would
    /// stay, pointing at code that was replaced.
    fn register_game_registry<R: Resource + Clone>(&mut self) -> &mut Self;
}

impl GameRegistryAppExt for App {
    fn register_game_registry<R: Resource + Clone>(&mut self) -> &mut Self {
        self.world_mut().get_resource_or_init::<GameRegistries>().0.push(keep::<R>);
        self
    }
}

impl RegistryBackup {
    pub fn take(world: &World) -> Self {
        let mut out = vec![
            keep::<SceneComponentRegistry>(world),
            keep::<crate::data_asset::DataAssetTypes>(world),
            keep::<crate::create_menu::CreateMenuItems>(world),
            keep::<crate::shape_edit::ShapeEditors>(world),
            keep::<crate::scene_pick::VolumePickers>(world),
        ];
        if let Some(others) = world.get_resource::<GameRegistries>() {
            out.extend(others.0.iter().map(|keep| keep(world)));
        }
        Self(out)
    }

    pub fn restore(self, world: &mut World) {
        for put_back in self.0 {
            put_back(world);
        }
    }
}

/// Present while the editor builds a loaded game library's plugins into the
/// running app (`editor::hot_reload`). The scene is open by then, so
/// [`GameAppExt::add_game_plugins`] leaves marking the game's start-up
/// objects ([`GameSpawned`]) to the editor, which knows what is new.
#[derive(Resource, Default)]
pub struct LoadingGameLibrary {
    /// The functions this library registered by attribute (`#[system]`…),
    /// by the addresses [`crate::scripts::registrations`] gives: the ones
    /// that came into the process with it. `register_scripts` adds these
    /// and not the ones of libraries loaded before.
    pub scripts: Vec<usize>,
    /// [`crate::scripts::registry_mark`] as the editor sees it. A library
    /// that shares the engine with the editor (the engine's dynamic
    /// libraries) sees the same one, and with it one list of registrations
    /// for every library; one that has its own copy of this crate (Bevy
    /// alone is shared) has a list of its own, with nothing to leave out.
    pub registry: usize,
}

/// This program shares the engine with the game libraries it loads: Bevy is
/// a shared library (`editor_app`'s `hot_reload` feature), or the whole
/// engine is the dynamic libraries of `crates/engine_dylib` (a project's own
/// editor). Only then may the editor load a project's code as a library
/// (`editor::hot_reload`): a library with an engine of its own inside would
/// share no schedule label and no global with this program.
///
/// Inserted by the program, not decided by a cargo feature: cargo gives a
/// crate every feature some crate of the same build asks for, so "the
/// loading code is compiled in" says nothing about how this program is linked.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct SharesEngine;

/// In a project's own editor (`engine::run_editor!` with the engine as
/// dynamic libraries): the project's code is not linked into this program;
/// the editor builds the project's library, loads it and loads it again when
/// the code changes (`editor::hot_reload`).
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct LoadsProjectCode;

/// `editor_runtime::export_game!(MyGamePlugin);` in a game's `lib.rs` names
/// the plugins that are the game (several, or a tuple, work too):
///
/// ```ignore
/// pub struct MyGamePlugin;
/// impl Plugin for MyGamePlugin { /* ... */ }
/// editor_runtime::export_game!(MyGamePlugin);
/// ```
///
/// It makes `my_game::add_game(app)`, which the game's player binary calls,
/// and the three functions the editor looks up when it loads the crate as a
/// shared library (`crate-type = ["rlib", "cdylib"]` in the crate's
/// `Cargo.toml`). See docs/GAME_CODE.md.
#[macro_export]
macro_rules! export_game {
    ($($plugin:expr),+ $(,)?) => {
        /// Add this game's plugins the editor's way
        /// (`editor_runtime::GameAppExt::add_game_plugins`): the player and
        /// the editor both start the game with this.
        pub fn add_game(app: &mut $crate::game_code::__export::App) {
            use $crate::game_code::GameAppExt as _;
            app.add_game_plugins(($($plugin,)+));
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub extern "C" fn bevy_editor_game_abi_v1() -> u64 {
            $crate::game_code::abi_token()
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub fn bevy_editor_game_build_id_v1() -> Option<&'static str> {
            option_env!("BEVY_EDITOR_GAME_BUILD")
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub fn bevy_editor_game_add_v1(app: &mut $crate::game_code::__export::App) {
            add_game(app);
        }
    };
}

#[doc(hidden)]
pub mod __export {
    pub use bevy::app::App;
}

/// True while the game runs (also when there is no editor state at all).
pub fn game_is_running(state: Option<Res<State<SimulationState>>>) -> bool {
    state.is_none_or(|s| *s.get() == SimulationState::Playing)
}

// ---- Start: every Play runs the game's systems as if for the first time ----
//
// The game's per-frame systems are skipped while editing (their run
// condition), so they keep the change tick of their last run in the previous
// Play: on the next Play `Added<T>` / `Changed<T>` would only see what was
// added since then, not the scene that Stop put back. When Play starts
// (Editing -> Playing, not a resume from Paused), [`restart_game_systems`]
// asks each schedule holding game systems to rebuild; the schedule's
// [`RestartPass`] then sets those systems' last run to what a system that
// never ran has. Bevy offers no other way to reach a scheduled system: once a
// schedule is built its systems live in its private executable, and a build
// pass is the one place that gets them mutably (in the schedule's graph).
// The rebuild costs about what the schedule's first build did, once per Play.

/// The schedules holding the game's per-frame systems, and which of them
/// still have to restart those systems (see [`restart_game_systems`]).
#[derive(Resource, Default, Debug)]
pub struct GameSystemsRestart {
    /// Each has a [`RestartPass`] with its game systems.
    schedules: Vec<InternedScheduleLabel>,
    /// Asked to restart at their next build: set when Play starts, each
    /// schedule's pass takes its own.
    pending: HashSet<InternedScheduleLabel>,
}

/// An empty set, configured again on a schedule to make it rebuild (Bevy
/// rebuilds a schedule whose graph changed; this changes nothing else).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
struct RestartGameSystems;

/// `OnTransition { Editing -> Playing }`: the game's per-frame systems start
/// fresh, as if they never ran, so `Added<T>` and `Changed<T>` see every
/// object at their first run in this Play (the scene Stop put back, a scene
/// opened since, objects the game built at start-up), for any `T`. Objects
/// spawned while playing are added as usual; a scene switched to while
/// playing spawns new objects, which are added too. Resuming from Paused is
/// not a start (the systems keep their ticks).
pub fn restart_game_systems(world: &mut World) {
    let Some(labels) = world.get_resource::<GameSystemsRestart>().map(|r| r.schedules.clone()) else { return };
    let mut asked = HashSet::new();
    {
        let mut schedules = world.resource_mut::<Schedules>();
        for label in labels {
            // (A schedule that is running now is out of `Schedules`; none of
            // the game's frame schedules runs during a state transition.)
            if let Some(schedule) = schedules.get_mut(label) {
                schedule.configure_sets(RestartGameSystems);
                asked.insert(label);
            }
        }
    }
    world.resource_mut::<GameSystemsRestart>().pending = asked;
}

/// The last run of a system that never ran: Bevy's `System::initialize` sets
/// `MAX_CHANGE_AGE` ticks before now, so everything that exists counts as
/// added and changed at its first run.
fn never_run_tick(world: &mut World) -> Tick {
    Tick::new(world.change_tick().get().wrapping_sub(Tick::MAX.get()))
}

/// The schedule build pass that restarts the game's systems of one schedule
/// when [`GameSystemsRestart`] asks for it (see [`restart_game_systems`]).
#[derive(Debug)]
struct RestartPass {
    schedule: InternedScheduleLabel,
    game: Vec<SystemKey>,
}

impl ScheduleBuildPass for RestartPass {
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
        world: &mut World,
        graph: &mut ScheduleGraph,
        _dependencies: FlattenedDependencies<'_>,
    ) -> Result<(), ScheduleBuildError> {
        let asked = world.get_resource_mut::<GameSystemsRestart>().is_some_and(|mut r| r.pending.remove(&self.schedule));
        if !asked {
            return Ok(());
        }
        let never_run = never_run_tick(world);
        // While the schedule builds, its systems are in the graph.
        for key in &self.game {
            if let Some(system) = graph.systems.get_mut(*key) {
                system.set_last_run(never_run);
            }
        }
        Ok(())
    }
}

// ---- Private fields: every Play starts them at their default ----
//
// A field the scene doesn't save (`#[reflect(ignore)]`: a script's private
// run-time state, Unity's private field) is not part of what Stop puts back:
// Stop compares and re-applies the saved fields only. Without the reset below
// a timer or a score kept its value of the last Play.

/// `OnTransition { Editing -> Playing }`: every game component (the scene
/// components of the game's code) is made again from its saved fields, so
/// its `#[reflect(ignore)]` fields start each Play at the value `Default`
/// gives them (the component's own `Default` with `#[reflect(Default)]`,
/// else the field type's). The saved fields keep their values. Objects the
/// game's code built at start-up ([`GameSpawned`]) are left as that code made
/// them. A type that can't be made again is reported in the log.
pub fn reset_private_fields(world: &mut World) {
    let Some(type_paths) = world.get_resource::<GameResources>().map(|g| g.components.clone()) else { return };
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    for type_path in &type_paths {
        let Some(registration) = registry.get_with_type_path(type_path) else { continue };
        let Some(component) = registration.data::<ReflectComponent>() else { continue };
        // No id: no object ever had this component.
        let Some(id) = world.components().get_id(registration.type_id()) else { continue };
        let entities: Vec<Entity> =
            QueryBuilder::<Entity, Without<GameSpawned>>::new(world).with_id(id).build().iter(world).collect();
        let mut failed = false;
        for entity in entities {
            let Ok(mut entity) = world.get_entity_mut(entity) else { continue };
            let Some(live) = component.reflect(&entity) else { continue };
            match fresh_copy(registration, live) {
                Some(fresh) => {
                    if let Some(mut live) = component.reflect_mut(&mut entity) {
                        failed |= live.set(fresh).is_err();
                    }
                }
                None => failed = true,
            }
        }
        if failed {
            warn!(
                "{type_path}: can't be made again from its fields (it needs `Reflect`'s FromReflect, or \
                 `#[reflect(Default)]`), so its #[reflect(ignore)] fields keep the last Play's values"
            );
        }
    }
}

/// A new value of the component's type with `live`'s reflected fields; the
/// fields reflection doesn't see are at their default. `None`: the type has
/// neither a working `FromReflect` nor `#[reflect(Default)]`.
fn fresh_copy(registration: &bevy::reflect::TypeRegistration, live: &dyn Reflect) -> Option<Box<dyn Reflect>> {
    let from_fields =
        registration.data::<ReflectFromReflect>().and_then(|from| from.from_reflect(live.as_partial_reflect()));
    if from_fields.is_some() {
        return from_fields;
    }
    let mut fresh = registration.data::<ReflectDefault>()?.default();
    fresh.try_apply(live.as_partial_reflect()).ok()?;
    Some(fresh)
}

/// An object the game's code built at start-up (its world, camera, player…).
/// It is part of the editor's world like any other (Hierarchy, Inspector,
/// undo, put back on Stop), but it isn't saved into scene files and opening
/// another scene keeps it: the game's code makes it again on every run.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Default)]
pub struct GameSpawned;

/// After the game's Startup systems: mark what they spawned (the editor opens
/// its scene after this, so every object and UI node here is the game's),
/// with everything under it (text spans…).
pub fn mark_game_spawned(
    mut commands: Commands,
    roots: Query<Entity, (Or<(With<Transform>, With<Node>)>, Without<EditorOnly>, Without<GameSpawned>)>,
    children: Query<&Children>,
) {
    let mut marked = HashSet::new();
    for root in &roots {
        for e in std::iter::once(root).chain(children.iter_descendants(root)) {
            if marked.insert(e) {
                commands.entity(e).insert(GameSpawned);
            }
        }
    }
}

/// A 2D or 3D camera the game's code spawned (adopted as a [`GameCamera`]).
#[derive(Component, Debug, Default)]
pub struct GameOwnedCamera;

/// An adopted orthographic camera whose size depends on the window (Bevy's
/// 2D default of one unit per pixel, `Auto*`, `FixedHorizontal`): its
/// [`GameCamera::ortho_height`] is measured again when the game's screen size
/// changes (the aspect menu's resolution, a resized player window). An edit
/// in the Inspector holds until then.
#[derive(Component, Debug, Clone)]
pub struct WindowSizedCamera {
    mode: ScalingMode,
    scale: f32,
    measured: Vec2,
}

/// The game's own 2D and 3D cameras become game cameras: they render into the
/// Game view (full window in the player) and are switched on and off with it.
/// A 2D camera keeps showing the area the game's window would (see
/// [`GameCamera::from_camera`] and [`WindowSizedCamera`]). (Derived data, not
/// an edit: no undo step, the scene stays unmodified.)
#[allow(clippy::type_complexity)]
pub fn adopt_game_cameras(
    mut commands: Commands,
    new: Query<
        (Entity, &Camera, Option<&Projection>, Has<Camera2d>),
        (Or<(With<Camera3d>, With<Camera2d>)>, Without<GameCamera>, Without<EditorOnly>),
    >,
    screen: Option<Res<crate::project::GameScreenSize>>,
    resolution: Option<Res<crate::project::GameResolution>>,
    mut derived: ResMut<crate::DerivedDataChanges>,
) {
    let size = crate::project::game_screen_size(screen.as_deref(), resolution.as_deref());
    for (entity, cam, projection, two_d) in &new {
        derived.0 += 1;
        let gc = GameCamera { primary: true, ..GameCamera::from_camera(cam, projection, two_d, size) };
        let mut ec = commands.entity(entity);
        ec.insert((gc, GameOwnedCamera));
        let sized = match projection {
            Some(Projection::Orthographic(o)) => Some((o.scaling_mode, o.scale)),
            None if two_d => Some((ScalingMode::WindowSize, 1.0)),
            _ => None,
        };
        if let Some((mode, scale)) = sized
            && !matches!(mode, ScalingMode::FixedVertical { .. } | ScalingMode::Fixed { .. })
        {
            ec.insert(WindowSizedCamera { mode, scale, measured: size });
        }
    }
}

/// Window-sized game cameras measured again when the game's screen size
/// changed (see [`WindowSizedCamera`]).
pub fn remeasure_window_sized_cameras(
    screen: Option<Res<crate::project::GameScreenSize>>,
    resolution: Option<Res<crate::project::GameResolution>>,
    mut cameras: Query<(&mut GameCamera, &mut WindowSizedCamera)>,
    mut derived: ResMut<crate::DerivedDataChanges>,
) {
    let size = crate::project::game_screen_size(screen.as_deref(), resolution.as_deref());
    for (mut gc, mut sized) in &mut cameras {
        if sized.measured == size {
            continue;
        }
        sized.measured = size;
        let height = crate::components::visible_height(&sized.mode, size) * sized.scale;
        if gc.ortho_height != height {
            gc.ortho_height = height;
            derived.0 += 1;
        }
    }
}

/// While set, the game's UI is drawn on this camera instead of a game
/// camera: the Scene view's UI overlay (the editor sets it while editing in
/// the Scene view with its UI toggle on, and clears it otherwise).
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct UiPreviewCamera(pub Option<Entity>);

/// Where the game's window starts in the window that shows it, physical
/// pixels: the editor's Game view corner (the editor keeps it while the
/// game runs in the Game view). Pointer events (`Pointer<Press>`,
/// `Pointer<Drag>`…) carry positions in the game's window, as in a built
/// game, while the cameras' viewports stay in the real window during
/// picking: UI code that measures a pointer against a camera's viewport
/// subtracts this first (zero, or absent, in a built game).
#[derive(Resource, Default, Clone, Copy, PartialEq, Debug)]
pub struct GameWindowOrigin(pub Vec2);

/// The editor's camera for [`UiPreviewCamera`].
#[derive(Component, Default)]
pub struct UiPreviewView;

/// The game's UI goes to the primary game camera (the game's own one first),
/// so it lives inside the Game view and is hidden with it; or to the Scene
/// view's UI camera while that is on ([`UiPreviewCamera`]).
pub fn route_game_ui(
    mut commands: Commands,
    preview: Option<Res<UiPreviewCamera>>,
    cams: Query<(Entity, Option<&GameCamera>, Has<GameOwnedCamera>, Has<IsDefaultUiCamera>), Or<(With<GameCamera>, With<UiPreviewView>)>>,
) {
    let target = preview.and_then(|p| p.0).or_else(|| {
        cams.iter()
            .filter(|(_, gc, ..)| gc.is_some_and(|g| g.primary))
            .max_by_key(|(e, _, owned, _)| (*owned, std::cmp::Reverse(e.index())))
            .map(|(e, ..)| e)
    });
    for (e, _, _, is_default) in &cams {
        if Some(e) == target && !is_default {
            commands.entity(e).insert(IsDefaultUiCamera);
        } else if Some(e) != target && is_default {
            commands.entity(e).remove::<IsDefaultUiCamera>();
        }
    }
}

/// The main-loop schedules whose game systems wait for Play. Not
/// `StateTransition`: a game's states (`init_state`) must make their first
/// entry at start-up like `Startup` does, so a world built in
/// `OnEnter(MyState::Default)` shows up while editing too; nothing changes
/// the state again before Play, since the systems that would are gated.
fn frame_schedules(app: &App) -> Vec<InternedScheduleLabel> {
    let mut labels: Vec<InternedScheduleLabel> = Vec::new();
    if let Some(order) = app.world().get_resource::<MainScheduleOrder>() {
        labels.extend(order.labels.iter().copied());
    }
    if let Some(order) = app.world().get_resource::<bevy::app::FixedMainScheduleOrder>() {
        labels.extend(order.labels.iter().copied());
    }
    let transitions = bevy::ecs::schedule::ScheduleLabel::intern(&bevy::state::state::StateTransition);
    labels.retain(|l| *l != transitions);
    labels
}

/// The start-up schedules (`PreStartup`, `Startup`, `PostStartup`; not
/// `StateTransition`, see [`frame_schedules`]). Not gated: they run once.
fn startup_schedules(app: &App) -> Vec<InternedScheduleLabel> {
    let transitions = bevy::ecs::schedule::ScheduleLabel::intern(&bevy::state::state::StateTransition);
    app.world()
        .get_resource::<MainScheduleOrder>()
        .map(|order| order.startup_labels.iter().copied().filter(|l| *l != transitions).collect())
        .unwrap_or_default()
}

fn system_keys(app: &App, label: InternedScheduleLabel) -> HashSet<SystemKey> {
    app.world()
        .get_resource::<Schedules>()
        .and_then(|s| s.get(label))
        .map(|s| s.graph().systems.iter().map(|(k, _, _)| k).collect())
        .unwrap_or_default()
}

fn resource_ids(app: &mut App) -> HashSet<ComponentId> {
    app.world_mut().iter_resources().map(|(info, _)| info.id()).collect()
}

/// A type of the engine, the editor or the standard library (by its crate),
/// rather than of a game. Bevy registers every reflected type at start-up, so
/// the game's types are told apart by crate, not by when they appear.
pub fn is_engine_or_editor_type(type_path: &str) -> bool {
    let krate = type_path.split("::").next().unwrap_or(type_path);
    is_editor_type(type_path)
        || krate.starts_with("bevy")
        || krate.starts_with("avian")
        || ["core", "std", "alloc", "glam", "smallvec", "egui", "transform_gizmo_egui", "uuid"].contains(&krate)
}

/// A type of the editor's own crates (not the engine's, not a game's).
pub fn is_editor_type(type_path: &str) -> bool {
    let krate = type_path.split("::").next().unwrap_or(type_path);
    krate == "editor" || krate.starts_with("editor_") || krate == "game_plugins" || krate == "player" || krate == "engine" || krate.starts_with("engine_")
}

pub trait GameAppExt {
    /// Add a game's plugins the editor way: their per-frame systems run only
    /// while playing, their reflected components become scene components and
    /// their resources are restored on Stop (see the module docs).
    fn add_game_plugins<M>(&mut self, plugins: impl Plugins<M>) -> &mut Self;

    /// Systems that draw [`SceneGizmos`] (Unity's `OnDrawGizmos`): they run in
    /// `Update` while editing too, also when a game plugin adds them inside
    /// [`GameAppExt::add_game_plugins`]. Only the editor shows the group.
    fn add_scene_gizmos<M>(&mut self, systems: impl IntoScheduleConfigs<ScheduleSystem, M>) -> &mut Self;
}

/// Gizmos a game draws for the editor's Scene view (see
/// [`GameAppExt::add_scene_gizmos`]): the editor turns the group on for its
/// own camera; it stays off in the player and the Game view.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct SceneGizmos;

/// Register [`SceneGizmos`] (off) unless it is. `add_game_plugins` does it
/// before building the game's plugins: registering a gizmo group adds Bevy's
/// systems that draw it, and inside the plugins they would wait for Play.
fn init_scene_gizmos(app: &mut App) {
    let registered = app
        .world()
        .get_resource::<GizmoConfigStore>()
        .is_some_and(|s| s.get_config_dyn(&TypeId::of::<SceneGizmos>()).is_some());
    if !registered {
        app.insert_gizmo_config(SceneGizmos, GizmoConfig { enabled: false, ..default() });
    }
}

/// Scene-gizmo systems that game plugins add while `add_game_plugins` builds
/// them: they are added once the new per-frame systems are gated. (Non-send:
/// schedule configs aren't `Send`; this only lives while the app is built.)
#[derive(Default)]
struct PendingSceneGizmos(Vec<ScheduleConfigs<ScheduleSystem>>);

impl GameAppExt for App {
    fn add_scene_gizmos<M>(&mut self, systems: impl IntoScheduleConfigs<ScheduleSystem, M>) -> &mut Self {
        init_scene_gizmos(self);
        let systems = systems.into_configs();
        match self.world_mut().get_non_send_mut::<PendingSceneGizmos>() {
            Some(mut pending) => pending.0.push(systems),
            None => {
                self.add_systems(Update, systems);
            }
        }
        self
    }

    fn add_game_plugins<M>(&mut self, plugins: impl Plugins<M>) -> &mut Self {
        // Before the "systems before" snapshot: the group's own drawing
        // systems must not be gated with the game's.
        if self.world().contains_resource::<GizmoConfigStore>() {
            init_scene_gizmos(self);
        }
        let labels = frame_schedules(self);
        let startup = startup_schedules(self);
        let before: HashMap<InternedScheduleLabel, HashSet<SystemKey>> =
            labels.iter().chain(&startup).map(|l| (*l, system_keys(self, *l))).collect();
        let resources_before = resource_ids(self);

        self.insert_non_send(PendingSceneGizmos::default());
        self.add_plugins(plugins);

        // The game's systems per schedule; the per-frame ones run only while playing.
        let mut gated = 0;
        let mut added: HashMap<InternedScheduleLabel, Vec<SystemKey>> = HashMap::new();
        let mut schedules = self.world_mut().resource_mut::<Schedules>();
        for label in labels.iter().chain(&startup) {
            let Some(schedule) = schedules.get_mut(*label) else { continue };
            let old = before.get(label);
            let new: Vec<SystemKey> =
                schedule.graph().systems.iter().map(|(k, _, _)| k).filter(|k| old.is_none_or(|o| !o.contains(k))).collect();
            if labels.contains(label) {
                for key in &new {
                    if let Some(conditions) = schedule.graph_mut().systems.get_conditions_mut(*key) {
                        conditions.push(ConditionWithAccess::new(Box::new(IntoSystem::into_system(game_is_running))));
                        gated += 1;
                    }
                }
            }
            if !new.is_empty() {
                added.insert(*label, new);
            }
        }

        // The game's resources.
        let mut game = self.world().get_resource::<GameResources>().cloned().unwrap_or_default();
        game.gated_systems += gated;
        for (label, keys) in added {
            game.systems.entry(label).or_default().extend(keys);
        }
        let new_resources: Vec<(ComponentId, Option<TypeId>, String)> = self
            .world_mut()
            .iter_resources()
            .filter(|(info, _)| !resources_before.contains(&info.id()))
            .map(|(info, _)| (info.id(), info.type_id(), info.name().to_string()))
            .collect();
        game.resources.extend(new_resources);

        // The game's reflected components: scene components ("Game"), except
        // the runtime-only ones (LiveState).
        let new_components: Vec<(TypeId, String, String)> = {
            let registry = self.world().resource::<AppTypeRegistry>().read();
            registry
                .iter()
                .filter(|r| r.data::<ReflectComponent>().is_some() && !is_engine_or_editor_type(r.type_info().type_path()))
                .filter(|r| r.data::<crate::components::ReflectLiveState>().is_none())
                .map(|r| (r.type_id(), r.type_info().type_path().to_string(), r.type_info().type_path_table().short_path().to_string()))
                .collect()
        };
        self.init_resource::<SceneComponentRegistry>();
        let mut reg = self.world_mut().resource_mut::<SceneComponentRegistry>();
        for (type_id, type_path, name) in new_components {
            if !reg.contains(type_id) {
                game.components.push(type_path.clone());
                reg.entries.push(SceneComponentInfo { type_id, type_path, name, category: "Game".into(), addable: true });
            }
        }
        // Scene gizmos the plugins asked for: added after the gating, so they
        // also run while editing.
        if let Some(pending) = self.world_mut().remove_non_send::<PendingSceneGizmos>() {
            for systems in pending.0 {
                self.add_systems(Update, systems);
            }
        }
        // Start: each Play restarts the game's per-frame systems (see
        // `restart_game_systems`): one pass per schedule, with all of its
        // game systems (adding the pass again replaces the earlier one).
        // After the game's resources were listed: this one is the editor's.
        let first_game = !self.world().contains_resource::<GameSystemsRestart>();
        let mut restart = self.world_mut().remove_resource::<GameSystemsRestart>().unwrap_or_default();
        {
            let mut schedules = self.world_mut().resource_mut::<Schedules>();
            for label in &labels {
                let Some(keys) = game.systems.get(label) else { continue };
                let Some(schedule) = schedules.get_mut(*label) else { continue };
                schedule.add_build_pass(RestartPass { schedule: *label, game: keys.clone() });
                if !restart.schedules.contains(label) {
                    restart.schedules.push(*label);
                }
            }
        }
        self.insert_resource(restart);
        if first_game {
            self.add_systems(
                OnTransition { exited: SimulationState::Editing, entered: SimulationState::Playing },
                (reset_private_fields, restart_game_systems, crate::script_guard::play_started),
            );
        }
        // (A library loaded into the running editor: the scene is open, and
        // the editor marks what is new itself.)
        if !self.world().contains_resource::<LoadingGameLibrary>() {
            self.add_systems(PostStartup, mark_game_spawned);
        }
        if gated > 0 {
            info!("game code: {gated} per-frame systems run only while playing; {} resources, {} components", game.resources.len(), game.components.len());
        }
        self.insert_resource(game);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::ReflectLiveState;

    /// A game's 2D camera (one unit per pixel) shows the area of the game's
    /// current screen: the project's window, then the aspect menu's size; an
    /// edit holds until the size changes again.
    #[test]
    fn window_sized_cameras_follow_the_screen() {
        use crate::project::{GameResolution, GameScreenSize};
        let mut world = World::new();
        world.insert_resource(GameResolution(UVec2::new(1280, 720)));
        world.init_resource::<crate::DerivedDataChanges>();
        let cam = world.spawn(Camera2d).id();
        let fixed = world
            .spawn((
                Camera2d,
                Projection::Orthographic(OrthographicProjection {
                    scaling_mode: ScalingMode::FixedVertical { viewport_height: 20.0 },
                    ..OrthographicProjection::default_2d()
                }),
            ))
            .id();
        let mut frame = Schedule::default();
        frame.add_systems((adopt_game_cameras, remeasure_window_sized_cameras).chain());
        let height = |world: &World, e: Entity| world.get::<GameCamera>(e).unwrap().ortho_height;
        frame.run(&mut world);
        assert_eq!(height(&world, cam), 720.0, "the project's window");
        assert!(world.get::<WindowSizedCamera>(fixed).is_none(), "a fixed height doesn't depend on the window");
        world.insert_resource(GameScreenSize(Vec2::new(1920.0, 1080.0)));
        frame.run(&mut world);
        assert_eq!(height(&world, cam), 1080.0, "the aspect menu's 1920x1080");
        assert_eq!(height(&world, fixed), 20.0);
        world.get_mut::<GameCamera>(cam).unwrap().ortho_height = 500.0;
        frame.run(&mut world);
        assert_eq!(height(&world, cam), 500.0, "an Inspector edit holds");
        world.insert_resource(GameScreenSize(Vec2::new(800.0, 600.0)));
        frame.run(&mut world);
        assert_eq!(height(&world, cam), 600.0, "until the screen changes");
    }

    #[derive(Resource, Default)]
    struct Counter(u32);

    // A game's types: their paths must not start with an engine or editor
    // crate's name (these live in editor_runtime's tests).
    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    #[type_path = "my_game"]
    struct Hp(i32);

    /// What the game adds while playing (runtime only).
    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default, LiveState)]
    #[type_path = "my_game"]
    struct Status(i32);

    struct MyGame;
    impl Plugin for MyGame {
        fn build(&self, app: &mut App) {
            app.init_resource::<Counter>()
                .register_type::<Hp>()
                .register_type::<Status>()
                .add_systems(Update, |mut c: ResMut<Counter>| c.0 += 1)
                .add_systems(Startup, |mut c: ResMut<Counter>| c.0 += 100);
        }
    }

    #[derive(Resource, Default)]
    struct Drawn(u32);

    struct GizmoGame;
    impl Plugin for GizmoGame {
        fn build(&self, app: &mut App) {
            app.init_resource::<Drawn>().add_scene_gizmos(|mut d: ResMut<Drawn>| d.0 += 1);
        }
    }

    #[test]
    fn scene_gizmos_run_while_editing() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .insert_state(SimulationState::Editing)
            .init_resource::<SceneComponentRegistry>()
            .add_game_plugins(GizmoGame);
        app.update();
        app.update();
        assert_eq!(app.world().resource::<Drawn>().0, 2, "not gated");
        let store = app.world().resource::<GizmoConfigStore>();
        assert!(!store.config::<SceneGizmos>().0.enabled, "off until the editor turns it on");
    }

    #[derive(States, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
    enum Level {
        #[default]
        Running,
        Over,
    }

    #[derive(Component)]
    struct Board;

    struct StateGame;
    impl Plugin for StateGame {
        fn build(&self, app: &mut App) {
            app.init_state::<Level>()
                .add_systems(OnEnter(Level::Running), |mut commands: Commands| {
                    commands.spawn(Board);
                })
                .add_systems(Update, |mut next: ResMut<NextState<Level>>| next.set(Level::Over));
        }
    }

    #[test]
    fn default_state_enters_while_editing() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .insert_state(SimulationState::Editing)
            .init_resource::<SceneComponentRegistry>()
            .add_game_plugins(StateGame);
        app.update();
        app.update();
        let boards = app.world_mut().query::<&Board>().iter(app.world()).count();
        assert_eq!(boards, 1, "OnEnter(default) built its world while editing");
        assert_eq!(*app.world().resource::<State<Level>>().get(), Level::Running, "Update (which changes it) waited");
    }

    #[test]
    fn game_systems_wait_for_play() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .insert_state(SimulationState::Editing)
            .init_resource::<SceneComponentRegistry>()
            .add_game_plugins(MyGame);
        app.update();
        app.update();
        assert_eq!(app.world().resource::<Counter>().0, 100, "Startup ran, Update waited while editing");
        app.world_mut().resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
        app.update();
        app.update();
        assert!(app.world().resource::<Counter>().0 >= 101, "Update runs while playing");
        let game = app.world().resource::<GameResources>();
        assert!(game.resources.iter().any(|(_, _, n)| n.ends_with("Counter")));
        assert!(game.gated_systems >= 1);
        let scene = app.world().resource::<SceneComponentRegistry>();
        assert!(scene.contains(TypeId::of::<Hp>()), "a game component is saved with scenes");
        assert!(!scene.contains(TypeId::of::<Status>()), "a runtime-only one is not");
    }

    /// A game component (not reflected: `Added` works for any component).
    #[derive(Component)]
    struct Crate;

    /// Each entity an `Added<Crate>` / `Added<Name>` system saw, once per sighting.
    #[derive(Resource, Default)]
    struct Seen {
        crates: Vec<Entity>,
        names: Vec<Entity>,
    }

    struct StartGame;
    impl Plugin for StartGame {
        fn build(&self, app: &mut App) {
            app.init_resource::<Seen>()
                .add_systems(Update, |q: Query<Entity, Added<Crate>>, mut seen: ResMut<Seen>| seen.crates.extend(q.iter()))
                // An engine type: Bevy's `Name`.
                .add_systems(Update, |q: Query<Entity, Added<Name>>, mut seen: ResMut<Seen>| seen.names.extend(q.iter()));
        }
    }

    fn switch_to(app: &mut App, state: SimulationState) {
        app.world_mut().resource_mut::<NextState<SimulationState>>().set(state);
        app.update();
    }

    /// How often the game's `Added<Crate>` and `Added<Name>` systems saw `e`.
    fn sightings(app: &App, e: Entity) -> (usize, usize) {
        let seen = app.world().resource::<Seen>();
        (seen.crates.iter().filter(|s| **s == e).count(), seen.names.iter().filter(|s| **s == e).count())
    }

    /// Start: `Added<T>` sees every object at the first frame of each Play
    /// (also the second Play after a Stop, when nothing was re-added), once
    /// per object per Play; an object spawned while playing once; a resume
    /// from Paused is not a start.
    #[test]
    fn added_sees_every_object_at_each_play() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .insert_state(SimulationState::Editing)
            .init_resource::<SceneComponentRegistry>()
            .add_game_plugins(StartGame);
        let a = app.world_mut().spawn((Crate, Name::new("a"))).id();
        let b = app.world_mut().spawn((Crate, Name::new("b"))).id();
        app.update();
        app.update();
        assert_eq!(sightings(&app, a), (0, 0), "the game's systems wait while editing");

        // Play 1: the scene's objects, once.
        switch_to(&mut app, SimulationState::Playing);
        assert_eq!(sightings(&app, a), (1, 1));
        assert_eq!(sightings(&app, b), (1, 1));
        app.update();
        assert_eq!(sightings(&app, a), (1, 1), "only at the first frame");
        // Spawned while playing: once, the frame after.
        let c = app.world_mut().spawn((Crate, Name::new("c"))).id();
        app.update();
        app.update();
        assert_eq!(sightings(&app, c), (1, 1));
        assert_eq!(sightings(&app, a), (1, 1));

        // Pause and resume: not a start.
        switch_to(&mut app, SimulationState::Paused);
        switch_to(&mut app, SimulationState::Playing);
        app.update();
        assert_eq!(sightings(&app, a), (1, 1), "a resume doesn't restart");

        // Stop, edit a little, Play 2: every object again, once.
        switch_to(&mut app, SimulationState::Editing);
        app.update();
        switch_to(&mut app, SimulationState::Playing);
        app.update();
        for e in [a, b, c] {
            assert_eq!(sightings(&app, e), (2, 2), "second Play");
        }

        // Play 3, with an object added while editing.
        switch_to(&mut app, SimulationState::Editing);
        let d = app.world_mut().spawn((Crate, Name::new("d"))).id();
        app.update();
        switch_to(&mut app, SimulationState::Playing);
        app.update();
        assert_eq!(sightings(&app, a), (3, 3));
        assert_eq!(sightings(&app, d), (1, 1));
        let restart = app.world().resource::<GameSystemsRestart>();
        assert_eq!(restart.schedules, vec![bevy::ecs::schedule::ScheduleLabel::intern(&Update)]);
        assert!(restart.pending.is_empty(), "the pass took the request");
    }

    /// A script's component: one saved field, two private ones.
    #[derive(Component, Reflect)]
    #[reflect(Component, Default)]
    #[type_path = "my_game"]
    struct Door {
        speed: f32,
        #[reflect(ignore)]
        opened: u32,
        #[reflect(ignore)]
        lives: u32,
    }

    impl Default for Door {
        fn default() -> Self {
            Self { speed: 1.0, opened: 0, lives: 3 }
        }
    }

    struct DoorGame;
    impl Plugin for DoorGame {
        fn build(&self, app: &mut App) {
            app.register_type::<Door>().add_systems(Update, |mut doors: Query<&mut Door>| {
                for mut door in &mut doors {
                    door.opened += 1;
                    door.lives -= 1;
                }
            });
        }
    }

    /// Private (`#[reflect(ignore)]`) fields start every Play at the
    /// component's `Default`; saved fields and what the game built at
    /// start-up are left alone; a resume from Paused resets nothing.
    #[test]
    fn private_fields_start_fresh_at_each_play() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .insert_state(SimulationState::Editing)
            .init_resource::<SceneComponentRegistry>()
            .add_game_plugins(DoorGame);
        // Start-up first: the scene's objects come after it.
        app.update();
        let door = app.world_mut().spawn((Door { speed: 5.0, ..default() }, Transform::default())).id();
        let built = app.world_mut().spawn((Door { speed: 2.0, opened: 40, lives: 9 }, GameSpawned)).id();
        let read = |app: &App, e: Entity| {
            let d = app.world().get::<Door>(e).unwrap();
            (d.speed, d.opened, d.lives)
        };

        // Play 1: one frame at the transition, one more.
        switch_to(&mut app, SimulationState::Playing);
        app.update();
        assert_eq!(read(&app, door), (5.0, 2, 1));
        switch_to(&mut app, SimulationState::Paused);
        switch_to(&mut app, SimulationState::Playing);
        assert_eq!(read(&app, door), (5.0, 3, 0), "a resume keeps the run-time state");

        // Stop, Play 2: the private fields are the defaults again, the saved one stays.
        switch_to(&mut app, SimulationState::Editing);
        assert_eq!(read(&app, door), (5.0, 3, 0), "Stop itself doesn't touch them");
        switch_to(&mut app, SimulationState::Playing);
        assert_eq!(read(&app, door), (5.0, 1, 2), "reset to (0, 3), then the first frame");
        let (speed, opened, _) = read(&app, built);
        assert_eq!((speed, opened), (2.0, 44), "what the game's code built keeps its own state");
    }

    #[test]
    fn game_types_are_told_apart_by_crate() {
        assert!(is_engine_or_editor_type("bevy_transform::components::transform::Transform"));
        assert!(is_engine_or_editor_type("avian3d::dynamics::rigid_body::RigidBody"));
        assert!(is_engine_or_editor_type("editor_runtime::components::MaterialSpec"));
        assert!(is_engine_or_editor_type("editor::state::EditorState"));
        assert!(!is_engine_or_editor_type("ck_game::creatures::Creature"));
        assert!(!is_engine_or_editor_type("attach_demo::Enemy"));
        assert!(!is_engine_or_editor_type("editorial_game::Page"), "only the editor's own crates");
    }
}
