//! Shared runtime for the Bevy Engine Editor.
//!
//! Contains the scene authoring components, the systems that turn them into
//! renderable Bevy components, scene file IO, the simulation state and the
//! built-in behaviours. Used by both the editor and the standalone player, and
//! usable from any Bevy 0.19 game that wants to load editor scenes:
//!
//! ```ignore
//! app.add_plugins(editor_runtime::RuntimePlugin)
//!    .add_systems(Startup, |world: &mut World| {
//!        editor_runtime::scene::load_scene_file(world, "assets/scenes/main.scn.ron".as_ref()).unwrap();
//!    });
//! ```

pub mod animator;
pub mod asset_field;
pub mod audio_mixer;
pub mod camera_rig;
pub mod create_menu;
pub mod csg;
pub mod curves;
pub mod data_asset;
pub mod effects;
pub mod ui_rect;
pub mod components;
pub mod game_code;
pub mod hitbox;
pub mod ik;
pub mod input_actions;
pub mod instantiate;
pub mod lighting;
pub mod material_asset;
pub mod model_materials;
pub mod named_fields;
pub mod navmesh;
pub mod particles;
pub mod physics_debug;
pub mod physics_material;
pub mod physics_query;
pub mod game_screen_param;
pub mod play;
pub mod player_prefs;
pub mod prefab_overrides;
pub mod pro_mesh;
pub mod project;
pub mod project_code;
pub mod project_templates;
pub mod property_clip;
pub mod quality;
pub mod reflect_json;
pub mod report;
pub mod retarget;
pub mod screen;
pub mod script_lint;
pub mod scene;
pub mod scene_format;
pub mod scene_objects;
pub mod scene_pick;
pub mod scatter;
pub mod shape_edit;
pub mod scene_switch;
pub mod script_api;
pub mod script_guard;
pub mod scripts;
pub mod script_debug;
pub mod script_params;
pub mod snapshot;
pub mod spline;
pub mod sync;
pub mod terrain;
pub mod texture_import;

use bevy::prelude::*;

pub use asset_field::AssetField;
pub use data_asset::{DataAssetAppExt, DataRef};
pub use components::*;
pub use game_code::GameAppExt;
pub use material_asset::{MaterialAsset, SharedMaterial};
pub use named_fields::{NamedField, NamedFields, ReflectNamedFields};
pub use script_params::{ParamValue, ScriptParam, ScriptParams};
pub use play::SimulationState;
pub use scene::{SceneAppExt, SceneComponentRegistry};
pub use sync::{DerivedDataChanges, GameCamerasActive};

pub mod prelude {
    pub use crate::RuntimePlugin;
    pub use crate::components::*;
    pub use crate::play::SimulationState;
    pub use crate::scene::{SceneAppExt, SceneComponentRegistry};
}

/// System sets of the runtime, for ordering game systems relative to them.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum RuntimeSystems {
    /// Authoring components → render components.
    Sync,
    /// Built-in behaviours (Play mode only).
    Behaviours,
}

pub struct RuntimePlugin;

impl Plugin for RuntimePlugin {
    fn build(&self, app: &mut App) {
        use play::*;
        use sync::*;

        // Before any system's queries are initialized.
        register_hidden_from_game(app.world_mut());

        if !app.is_plugin_added::<bevy::state::app::StatesPlugin>() {
            app.add_plugins(bevy::state::app::StatesPlugin);
        }
        app.init_state::<SimulationState>()
            // Also registers State<SimulationState> / NextState<..> so their values are readable remotely.
            .register_type_mutable_state::<SimulationState>()
            .init_resource::<SceneComponentRegistry>()
            .init_resource::<scene::RootOrder>()
            .init_resource::<scene_switch::SceneSwitch>()
            .init_resource::<PrimitiveMeshCache>()
            .init_asset::<material_asset::MaterialAsset>()
            .init_asset_loader::<material_asset::MaterialAssetLoader>()
            .init_asset::<physics_material::PhysicsMaterialAsset>()
            .init_asset_loader::<physics_material::PhysicsMaterialLoader>()
            .register_type::<physics_material::PhysicsMaterial>()
            .register_type::<physics_material::Combine>()
            // Texture Import Settings: images whose `.meta` file names this loader.
            .init_asset_loader::<texture_import::TextureImportLoader>()
            // Animator Controllers (`*.animator.ron`) and what scripts send the Animator.
            .init_asset::<animator::AnimatorControllerAsset>()
            .init_asset_loader::<animator::AnimatorControllerLoader>()
            .register_type::<animator::AnimatorController>()
            .register_type::<animator::AnimatorLive>()
            .add_message::<animator::AnimatorRequest>()
            // Avatar Masks (`*.mask.ron`, an Animator layer's bones) and fired animation events.
            .init_asset::<animator::AvatarMaskAsset>()
            .init_asset_loader::<animator::AvatarMaskLoader>()
            .add_message::<animator::AnimationEventFired>()
            // Other models' clips retargeted onto a model (ModelAnimation, Animator, the editor's preview).
            .init_resource::<retarget::RetargetCache>()
            .add_message::<retarget::RetargetRequest>()
            .add_message::<retarget::RetargetDone>()
            .add_message::<retarget::RigSettingsChanged>()
            .add_systems(PostUpdate, retarget::process_retarget_requests)
            // A reloaded image (Texture Import Settings applied) re-cuts the sprite sheets using it.
            .add_systems(PostUpdate, texture_import::refresh_sprite_sheets.before(RuntimeSystems::Sync))
            .init_resource::<material_asset::SharedMaterialCache>()
            .init_resource::<GameCamerasActive>()
            .init_resource::<DerivedDataChanges>()
            // The game asks for fullscreen; the player switches its window, the editor maximizes the Game view.
            .add_message::<screen::FullscreenRequest>();

        // Bevy built-ins that are saved in scenes.
        app.register_hidden_scene_component::<Name>("Core")
            .register_hidden_scene_component::<Transform>("Core")
            .register_hidden_scene_component::<ChildOf>("Core")
            .register_scene_component::<Visibility>("Core")
            .register_scene_component::<DirectionalLight>("Light")
            .register_scene_component::<PointLight>("Light")
            .register_scene_component::<SpotLight>("Light");

        reflect_json::register_serde_gaps(app);

        // Editor authoring components.
        app.register_type::<EditorOnly>()
            .register_type::<EditorView>()
            .register_type::<UsesCustomMaterial>()
            .register_scene_component::<MeshPrimitive>("Rendering")
            .register_scene_component::<MaterialSpec>("Rendering")
            .register_scene_component::<SharedMaterial>("Rendering")
            .register_scene_component::<GltfModel>("Rendering")
            .register_scene_component::<MeshAsset>("Rendering")
            .register_scene_component::<ImportedData>("Imported")
            .register_scene_component::<Prefab>("Scene")
            .register_hidden_scene_component::<prefab_overrides::PrefabOverrides>("Scene")
            .register_hidden_scene_component::<prefab_overrides::PrefabAttach>("Scene")
            .register_scene_component::<GameCamera>("Rendering")
            .register_scene_component::<SpriteRenderer>("Rendering")
            .register_scene_component::<Environment>("Scene")
            .register_scene_component::<Rotator>("Behaviour")
            .register_scene_component::<Oscillator>("Behaviour")
            .register_scene_component::<Mover>("Behaviour")
            .register_scene_component::<KeyboardController>("Behaviour")
            .register_scene_component::<Tag>("Behaviour")
            .register_scene_component::<FollowTarget>("Behaviour");

        // The Scatter brush's mark on the objects it painted (editor's Window > Scatter Brush).
        app.register_hidden_scene_component::<scatter::ScatterInstance>("Scene");

        // Scene files read the forgiving way (scene_format.rs): components of
        // unknown types kept and saved back, prefabs too; data asset files.
        app.register_hidden_scene_component::<scene_format::MissingComponents>("Scene")
            .init_asset_loader::<scene_format::LenientWorldLoader>();
        data_asset::build(app);

        app.configure_sets(
            Update,
            RuntimeSystems::Behaviours.run_if(in_state(SimulationState::Playing)),
        );
        input_actions::build(app);
        // Splines and what follows them (Unity's Splines package).
        spline::build(app);
        // Terrain: data files, chunked meshes, edits (terrain.rs).
        terrain::build(app);
        player_prefs::build(app);
        // Audio Mixers (`*.mixer.ron`, Unity's AudioMixer): groups, snapshots, exposed parameters.
        audio_mixer::build(app);
        // ProBuilder meshes: ProShape -> ProMesh -> Mesh3d.
        pro_mesh::build(app);
        // NavMesh surfaces, modifiers, agents and the loaded meshes (navmesh/).
        navmesh::build(app);
        // Animation Rigging: IK constraints after the animation, before propagation.
        ik::build(app);
        // Line and trail renderers; instantiate from code and object pools.
        effects::build(app);
        // Particle systems (Unity's Particle System): particles/.
        particles::build(app);
        // Sky, ambient and reflections from the Environment; reflection probes (lighting/).
        lighting::build(app);
        app.register_scene_component::<lighting::probe::ReflectionProbe>("Rendering");
        {
            use create_menu::{CreateMenuAppExt, CreateMenuItem};
            app.add_create_menu_item(CreateMenuItem {
                menu: "Light",
                label: "Reflection Probe",
                kind: "reflection_probe",
                spawn: lighting::probe::spawn_reflection_probe,
            });
        }
        // Property clips (`*.anim.ron`, the Animation window's) and the Animation component.
        property_clip::build(app);
        instantiate::build(app);
        app.configure_sets(PostUpdate, RuntimeSystems::Sync.before(bevy::camera::visibility::VisibilitySystems::CalculateBounds));

        app.add_systems(
            PostUpdate,
            (
                sync_primitives,
                sync_mesh_assets,
                sync_materials,
                sync_sprites,
                material_asset::sync_shared_materials,
                sync_models,
                sync_prefabs,
                sync_game_cameras,
                sync_environment,
                quality::apply_quality_settings,
            )
                .chain()
                .in_set(RuntimeSystems::Sync),
        )
        .init_resource::<sync::ChildLinkOrder>()
        .add_observer(sync::record_child_link)
        .add_systems(PostUpdate, repair_child_links.before(bevy::transform::TransformSystems::Propagate))
        .add_systems(PreUpdate, play::apply_time_settings)
        .add_systems(Last, play::limit_frame_rate)
        // Prefab overrides: baseline on spawn, re-applied when they change.
        .add_observer(prefab_overrides::on_instance_ready)
        // Models whose material slots use material files (`<model>.materials.ron`).
        .init_resource::<model_materials::MaterialRemapCache>()
        .add_observer(model_materials::on_instance_ready)
        .add_systems(Last, prefab_overrides::prefab_override_system)
        .add_systems(
            bevy::app::SpawnScene,
            prefab_overrides::protect_added_on_reload.before(bevy::app::SceneSpawnerSystems::WorldInstanceSpawn),
        )
        // Camera activity must change before PostUpdate (see update_game_camera_activity).
        .add_systems(Update, update_game_camera_activity.in_set(RuntimeSystems::Sync))
        // A ported game's own cameras and UI (only with game code, see game_code.rs).
        .add_systems(
            PostUpdate,
            (game_code::adopt_game_cameras, game_code::remeasure_window_sized_cameras, game_code::route_game_ui)
                .chain()
                .before(sync_game_cameras)
                .run_if(resource_exists::<game_code::GameResources>),
        )
        .add_systems(
            Update,
            (
                run_rotators,
                (record_oscillator_origins, run_oscillators).chain(),
                run_movers,
                run_keyboard_controllers,
                run_follow_targets,
            )
                .in_set(RuntimeSystems::Behaviours),
        )
        .add_systems(OnEnter(SimulationState::Playing), unpause_virtual_time)
        .add_systems(OnEnter(SimulationState::Paused), pause_virtual_time_on_pause)
        .add_systems(OnEnter(SimulationState::Editing), (clear_oscillator_origins, unpause_virtual_time, scene_switch::reset_scene_switch))
        // `load_scene` from scripts: the new scene replaces the old one at the start of a frame.
        .add_systems(PreUpdate, scene_switch::apply_scene_switch.run_if(not(in_state(SimulationState::Editing))));
        // Game code's Play lifecycle: seconds played, the build list for
        // `SceneSwitch::load_index`, references to scene objects.
        play::build_play_time(app);
        play::build_start_schedule(app);
        scene_switch::build(app);
    }
}
