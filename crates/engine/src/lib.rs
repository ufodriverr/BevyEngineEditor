//! The engine as one dependency for a project's game code.
//!
//! A project is a normal cargo package (see `editor_runtime::project_code`):
//!
//! ```ignore
//! // src/spinner.rs: a script
//! use engine::prelude::*;
//!
//! #[derive(Component, Reflect, Default)]
//! #[reflect(Component, Default)]
//! pub struct Spinner {
//!     pub speed: f32,
//! }
//!
//! #[system(Update)]
//! fn spin(time: Res<Time>, mut spinners: Query<(&Spinner, &mut Transform)>) {
//!     for (spinner, mut transform) in &mut spinners {
//!         transform.rotate_y(spinner.speed * time.delta_secs());
//!     }
//! }
//! ```
//!
//! ```ignore
//! // src/lib.rs
//! use engine::prelude::*;
//! mod spinner;
//! pub fn plugin(_app: &mut App) {}
//!
//! // src/bin/editor.rs                      // src/bin/player.rs
//! fn main() {                               fn main() {
//!     engine::run_editor!(my_game::plugin);     engine::run_player!(my_game::plugin);
//! }                                         }
//! ```
//!
//! Game code is plain Bevy: `bevy::…` is the same crate the engine uses, and
//! the engine's own parts are here under short names ([`runtime`],
//! [`physics`], [`gameplay`], [`ui`], [`shaders`], [`avian3d`]).

// With the `dynamic` feature the whole engine comes from two dynamic
// libraries; this import is what makes rustc link them.
#[cfg(feature = "dynamic")]
#[allow(unused_imports)]
use engine_dylib as _;

pub use avian3d;
pub use bevy;
pub use editor_game_ui as ui;
pub use editor_gameplay as gameplay;
pub use editor_physics as physics;
pub use editor_runtime as runtime;
pub use editor_runtime::scripts;
pub use editor_shaders as shaders;
pub use engine_macros::{observer, scene_gizmos, system};
#[doc(hidden)]
pub use inventory;
/// Random numbers (`engine::rand::random::<f32>()`, `engine::rand::rng()`).
pub use rand;

/// What a script file imports: Bevy's prelude, the attributes, and the
/// engine's components that game code uses most. Everything else is one
/// path away (`engine::physics::…`, `engine::runtime::navmesh::…`).
pub mod prelude {
    pub use bevy::prelude::*;

    pub use crate::{observer, scene_gizmos, system};

    pub use editor_runtime::game_code::{GameAppExt, SceneGizmos, game_is_running};
    pub use editor_runtime::input_actions::InputActions;
    pub use editor_runtime::instantiate::{Instantiate, InstantiateCommandsExt, Instantiated, ObjectPool, ObjectPools};
    pub use editor_runtime::{AssetField, DataAssetAppExt, DataRef, ReflectLiveState, SimulationState};

    pub use editor_physics::{
        CharacterController3d, CharacterState, PhysicsQueries, QueryFilter, QueryHit, ThirdPersonCamera,
    };

    // Play lifecycle and scene access
    pub use editor_runtime::object_ref::ObjectRef;
    pub use editor_runtime::play::PlayTime;
    pub use editor_runtime::scene_objects::SceneObjects;
    pub use editor_runtime::scene_switch::SceneSwitch;

    // Physics and the screen
    pub use avian3d::prelude::{AngularVelocity, Forces, LinearVelocity, ReadRigidBodyForces, WriteRigidBodyForces};
    pub use editor_physics::{
        BodyCommandsExt, BodyPush, CollisionEnter, CollisionExit, Contact, ContactKind, ForceMode, PhysicsReady, TriggerEnter,
        TriggerExit, physics_ready,
    };
    pub use editor_runtime::game_screen_param::GameScreen;

    // Animator, UI, audio and input
    pub use editor_game_ui::{UiCallArgs, UiClicked, UiEndEdit, UiValue, UiValueChanged};
    pub use editor_gameplay::{AnimatorSystems, Animators, Hud, Particles, play_clip_at_point, play_sound};
    pub use editor_runtime::audio_mixer::{MAX_DB, MIN_DB, Mixer, db_to_gain, gain_to_db};
    pub use editor_runtime::input_actions::ButtonInputAxis;
    pub use editor_runtime::screen::FullscreenRequest;
    pub use engine_macros::ui_callback;
}

/// The editor with a project's code built in (`src/bin/editor.rs`).
pub mod editor {
    use bevy::app::Plugins;
    use editor_runtime::GameAppExt;
    use editor_runtime::game_code::GameCrate;

    /// Run the editor on the project in `game.manifest_dir` with its code:
    /// the project's `plugin`, then the functions its scripts registered by
    /// attribute. Use [`run_editor!`](crate::run_editor), which fills in `game`.
    pub fn run<M>(game: GameCrate, plugin: impl Plugins<M>) {
        let project = game.manifest_dir.clone();
        editor_app::run(Some(project), move |app| {
            app.add_game_plugins((plugin, editor_runtime::scripts::register_scripts)).insert_resource(game);
        });
    }
}

/// The game on its own (`src/bin/player.rs`).
pub mod player {
    use bevy::app::Plugins;
    use editor_runtime::GameAppExt;

    /// Run the game. Packaged (a `project.ron` next to the executable) it
    /// plays that folder; started from cargo, the project in `manifest_dir`.
    /// Use [`run_player!`](crate::run_player).
    pub fn run<M>(manifest_dir: &str, plugin: impl Plugins<M>) {
        let packaged = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(editor_runtime::project::PROJECT_FILE).exists()))
            .unwrap_or(false);
        let project = (!packaged).then(|| std::path::PathBuf::from(manifest_dir));
        ::player::run(project, move |app| {
            app.add_game_plugins((plugin, editor_runtime::scripts::register_scripts));
        });
    }
}

/// `engine::run_editor!(my_game::plugin)`: the whole `main` of a project's
/// `src/bin/editor.rs`. The plugin is the project's `pub fn plugin(app: &mut App)`
/// (or any Bevy plugin or tuple of plugins).
#[macro_export]
macro_rules! run_editor {
    ($plugin:expr) => {
        $crate::editor::run(
            $crate::runtime::game_code::GameCrate::project(env!("CARGO_MANIFEST_DIR"), env!("CARGO_BIN_NAME")),
            $plugin,
        )
    };
}

/// `engine::run_player!(my_game::plugin)`: the whole `main` of a project's
/// `src/bin/player.rs`.
#[macro_export]
macro_rules! run_player {
    ($plugin:expr) => {
        $crate::player::run(env!("CARGO_MANIFEST_DIR"), $plugin)
    };
}
