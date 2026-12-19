//! Bevy Engine Editor: a Unity-like editor for Bevy 0.19.
//!
//! Two ways to use it:
//! * **Standalone** (`bevy-editor` binary): edit scenes of a project folder,
//!   press Play to run them, build a standalone game.
//! * **Attached**: add [`EditorPlugin::attached`] to any Bevy 0.19 game to
//!   inspect it live in a second window (hierarchy, inspector, systems,
//!   resources, free camera, pause/step).
//!
//! In both modes the editor serves a JSON-RPC API (Bevy Remote Protocol plus
//! `editor.*` methods) so an LLM can drive it. See `docs/LLM_CONTROL.md`.

pub mod anim_clip_ops;
pub mod anim_preview;
pub mod animator_graph;
pub mod animator_ops;
pub mod asset_import;
pub mod camera;
pub mod camera_preview;
pub mod crash_log;
pub mod data_asset_ops;
pub mod external_editor;
pub mod helpers;
pub mod game_build;
pub mod hot_reload;
pub mod new_game;
pub mod game_screen;
pub mod game_state;
pub mod history;
pub mod hitbox_ops;
pub mod ik_editor;
pub mod import;
pub mod input_debug;
pub mod lighting_ops;
pub mod log_capture;
pub mod material_ops;
pub mod mesh_boolean;
pub mod mixer_ops;
pub mod build_deps;
pub mod model_extract;
pub mod model_import;
pub mod multi_edit;
pub mod navmesh_ops;
pub mod ops;
pub mod particle_gizmos;
pub mod particle_preview;
pub mod picking;
pub mod pointer_capture;
pub mod playmode;
pub mod prefab_mode;
pub mod prefab_ops;
pub mod prefab_variants;
pub mod presets;
pub mod recorder;
pub mod profiler;
pub mod project_hub;
pub mod project_ops;
pub mod project_settings;
pub mod promesh_ops;
pub mod asset_ops;
pub mod ui_layout;
pub mod file_watch;
pub mod refresh;
pub mod rig_ops;
pub mod remote;
pub mod remote_code;
pub mod remote_ui;
pub mod remote_core;
pub mod remote_world;
pub mod scene_queries;
pub mod physics_query_debug;
pub mod scene_watch;
pub mod code_errors;
pub mod render_errors;
pub mod session;
pub mod shadergraph_ops;
pub mod spline_ops;
pub mod system_profiler;
pub mod terrain_ops;
pub mod asset_preview;
pub mod model_preview;
pub mod quick_search;
pub mod script_debugger;
pub mod script_files;
pub mod synthetic_input;
pub mod ui_tree;
pub mod code_map;
pub mod thumbnails;
pub mod texture_preview;
pub mod texture_settings;
pub mod type_source;
pub mod type_uses;
pub mod source_index;
pub mod state;
pub mod ui;
pub mod written_files;

use std::path::PathBuf;

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{CameraOutputMode, CameraUpdateSystems, RenderTarget};
use bevy::prelude::*;
use bevy::render::render_resource::BlendState;
use bevy::window::{WindowCloseRequested, WindowRef, WindowResolution};
use bevy_egui::{EguiGlobalSettings, EguiPlugin, EguiPostUpdateSet, EguiPrimaryContextPass, PrimaryEguiContext};
use editor_runtime::{GameCamerasActive, RuntimePlugin};

pub use state::{EditorMode, EditorState, Selection};

/// `bevy-editor --background`: the window opens without taking focus, stays
/// behind other windows and its position is neither restored nor saved; for
/// automated runs (LLM, UI tests with `editor.ui_*` synthetic input) while
/// someone uses the PC.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct BackgroundWindow;

/// The window that hosts the editor UI (`None` = the primary window).
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct EditorWindow(pub Option<Entity>);

/// Attached mode only: draw the editor inside the game's own window instead of
/// opening a second one. On Windows a second window halves the frame rate
/// (each window's redraw is paced by the compositor), so overlay keeps the
/// game at full speed.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct EditorOverlay(pub bool);

/// Default port of the remote (LLM) API.
pub const DEFAULT_PORT: u16 = bevy::remote::http::DEFAULT_PORT;

pub struct EditorPlugin {
    pub mode: EditorMode,
    /// Port for the remote API; `None` disables it.
    pub remote_port: Option<u16>,
    /// Extra source folders for the Code tab / source index. Attached mode: when
    /// empty, the game's cargo workspace is found from `CARGO_MANIFEST_DIR` (set by
    /// `cargo run`) or the current directory. Standalone: added to the project folder.
    pub source_dirs: Vec<PathBuf>,
    /// Attached mode: draw the editor over the game's window (see [`EditorOverlay`]).
    pub overlay: bool,
}

impl EditorPlugin {
    /// Standalone editor for a project folder (with `project.ron` and `assets/`).
    pub fn standalone(project_dir: impl Into<PathBuf>) -> Self {
        let project_dir = editor_runtime::project::absolute(&project_dir.into());
        let config = editor_runtime::project::load_project(&project_dir);
        Self {
            mode: EditorMode::Standalone { project_dir, config },
            remote_port: Some(DEFAULT_PORT),
            source_dirs: Vec::new(),
            overlay: false,
        }
    }

    /// Attach to a running game: the editor opens in its own window.
    pub fn attached() -> Self {
        Self { mode: EditorMode::Attached, remote_port: Some(DEFAULT_PORT), source_dirs: Vec::new(), overlay: false }
    }

    /// Attached mode: show the editor inside the game's window (full frame rate)
    /// instead of a second window. Hide the panels with Ctrl+Shift+E to play.
    pub fn overlay(mut self) -> Self {
        self.overlay = true;
        self
    }

    /// Index this folder in the Code tab (e.g. `env!("CARGO_MANIFEST_DIR")` of the game crate,
    /// so it also works when the game is not started through `cargo run`).
    pub fn with_source_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.source_dirs.push(dir.into());
        self
    }

    /// `Some(attached())` only when `--editor` is on the command line or `BEVY_EDITOR=1`
    /// is set, so automated / hidden runs of a game stay untouched.
    /// `--editor=overlay` (or `BEVY_EDITOR=overlay`) draws it inside the game window.
    pub fn attached_if_requested() -> Option<Self> {
        let arg = std::env::args().find(|a| a == "--editor" || a.starts_with("--editor="));
        let env = std::env::var("BEVY_EDITOR").ok().filter(|v| v != "0" && !v.is_empty());
        if arg.is_none() && env.is_none() {
            return None;
        }
        let overlay = arg.as_deref() == Some("--editor=overlay") || env.as_deref() == Some("overlay");
        // `BEVY_EDITOR_PORT` moves the LLM API off the default port (e.g. next to a standalone editor).
        let port = std::env::var("BEVY_EDITOR_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
        let plugin = Self::attached().with_port(Some(port));
        Some(if overlay { plugin.overlay() } else { plugin })
    }

    pub fn with_port(mut self, port: Option<u16>) -> Self {
        self.remote_port = port;
        self
    }
}

impl Plugin for EditorPlugin {
    fn build(&self, app: &mut App) {
        let standalone = self.mode.is_standalone();
        // Before any system builds its queries (see game_state).
        game_state::register_backup_filter(app.world_mut());

        // egui: we place the primary context ourselves (on a dedicated UI camera).
        app.insert_resource(EguiGlobalSettings { auto_create_primary_context: false, ..default() });
        if !app.is_plugin_added::<EguiPlugin>() {
            app.add_plugins(EguiPlugin::default());
        }
        if !app.is_plugin_added::<bevy_inspector_egui::DefaultInspectorConfigPlugin>() {
            app.add_plugins(bevy_inspector_egui::DefaultInspectorConfigPlugin);
        }
        if !app.is_plugin_added::<RuntimePlugin>() {
            app.add_plugins(RuntimePlugin);
        }
        // What a game's 2D camera (one unit per pixel) shows in the Game view.
        if let EditorMode::Standalone { config, .. } = &self.mode {
            app.insert_resource(editor_runtime::project::GameResolution::from(config));
            app.insert_resource(editor_runtime::project::GameSettings::from(config));
        }
        // The editor's player prefs, apart from a built game's (Unity keeps them apart too).
        if let EditorMode::Standalone { project_dir, .. } = &self.mode {
            let path = project_dir.join(".editor").join("player_prefs.ron");
            app.insert_resource(editor_runtime::player_prefs::PlayerPrefs::load(path));
        }
        if !app.is_plugin_added::<bevy::diagnostic::FrameTimeDiagnosticsPlugin>() {
            app.add_plugins(bevy::diagnostic::FrameTimeDiagnosticsPlugin::default());
        }
        if !app.is_plugin_added::<bevy::diagnostic::SystemInformationDiagnosticsPlugin>() {
            app.add_plugins(bevy::diagnostic::SystemInformationDiagnosticsPlugin);
        }
        // CPU/GPU time per render pass for the Profiler (GPU timestamps on Vulkan/DX12).
        if !app.is_plugin_added::<bevy::render::diagnostic::RenderDiagnosticsPlugin>() {
            app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
        }
        if let Some(port) = self.remote_port {
            // Bevy's HTTP server only logs (or silently fails) when the port is taken,
            // and requests would then reach whatever else listens there.
            let mut port_in_use = !remote::port_available(port);
            let takes_over = [game_build::RESTARTED_ENV, game_build::SWITCHED_ENV].iter().any(|v| std::env::var_os(v).is_some());
            if port_in_use && takes_over {
                // Restarted by Recompile Game Code or Open Project: the old editor is still closing.
                for _ in 0..50 {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    if remote::port_available(port) {
                        port_in_use = false;
                        break;
                    }
                }
            }
            if port_in_use {
                let msg = format!(
                    "remote API port {port} is already in use (another editor or game?). LLM/remote control of THIS \
                     editor will not work; requests to http://127.0.0.1:{port} reach the other process. Start with \
                     --port <n> to pick a free port."
                );
                warn!("{msg}");
                eprintln!("bevy-editor: {msg}");
            }
            app.add_plugins((remote::remote_plugin(), bevy::remote::http::RemoteHttpPlugin::default().with_port(port)));
            app.insert_resource(remote::RemoteInfo { port, port_in_use });
        }

        let source_roots = match &self.mode {
            // The project, `--source` folders and project.ron's `source_dirs` (an imported game's code).
            EditorMode::Standalone { project_dir, config } => {
                app.insert_resource(project_settings::ExtraSourceRoots(self.source_dirs.clone()));
                project_settings::index_roots(project_dir, &self.source_dirs, config)
            }
            EditorMode::Attached => source_index::attached_roots(&self.source_dirs),
        };
        app.insert_resource(source_index::SourceIndexer::start(source_roots))
            .init_resource::<ui::code::CodeNavRequest>()
            .init_resource::<type_source::TypeSources>()
            .init_resource::<system_profiler::SystemTimes>()
            .init_resource::<session::TrackedWindow>()
            .init_resource::<material_ops::MaterialEdits>()
            .init_resource::<animator_ops::AnimatorEdits>()
            .add_plugins((
                written_files::plugin::<editor_runtime::animator::AnimatorControllerAsset>,
                written_files::plugin::<editor_runtime::animator::AvatarMaskAsset>,
            ))
            // An Animator Controller edit still being typed is written when the editor closes.
            .add_systems(Last, animator_ops::flush_now.run_if(on_message::<AppExit>).after(playmode::stop_on_game_exit))
            .init_resource::<model_import::FbxImports>()
            .init_resource::<log_capture::ConsolePrefs>()
            .add_systems(Last, log_capture::error_pause)
            // Before anything that reacts to AppExit: bevy_winit's despawn_windows
            // (after ExitSystems) drops every window on it and the app stops updating.
            .add_systems(
                Last,
                playmode::stop_on_game_exit
                    .before(bevy::window::ExitSystems)
                    .before(material_ops::flush_material_edits)
                    .before(session::save_session),
            )
            .init_resource::<ui::inspector::InspectedAsset>()
            .init_resource::<ui::animator_window::AnimatorWindow>()
            // Shader Graph files open in the editor (shadergraph_ops.rs, ui/shader_graph_window.rs).
            .add_plugins(shadergraph_ops::plugin)
            // Property clips and the Animation window's preview (anim_clip_ops.rs, anim_preview.rs, ui/animation_window.rs).
            .add_plugins(anim_clip_ops::plugin)
            .init_resource::<ui::shader_graph_window::ShaderGraphWindow>()
            // Audio Mixer files and the Audio Mixer window (mixer_ops.rs, ui/audio_mixer_window.rs).
            .add_plugins(mixer_ops::plugin)
            .add_systems(Last, material_ops::flush_material_edits)
            .init_schedule(game_screen::EditorUpdate)
            .add_systems(Startup, file_watch::setup)
            .add_systems(game_screen::EditorUpdate, (session::track_window, file_watch::dispatch))
            // Files dropped from the OS's file manager, Import New Asset (asset_import.rs).
            .init_resource::<asset_import::OsFileImport>()
            .add_systems(game_screen::EditorUpdate, asset_import::handle_os_files)
            .init_resource::<code_errors::CodeErrors>()
            .add_systems(game_screen::EditorUpdate, code_errors::collect)
            .insert_resource(render_errors::handler());
        if standalone {
            // Like Unity, the fixed loop (FixedUpdate and avian's physics sets) runs
            // only in Play: edit mode keeps virtual time running (shaders animate),
            // so it ran its five schedules about 3 times per frame at 20 FPS for
            // nothing. Paused already stops it (virtual time is paused). An attached
            // game keeps its own loop.
            app.configure_sets(
                RunFixedMainLoop,
                RunFixedMainLoopSystems::FixedMainLoop.run_if(not(in_state(editor_runtime::SimulationState::Editing))),
            );
        }

        app.insert_resource(EditorOverlay(self.overlay && !standalone));
        app.insert_resource(EditorState::new(self.mode.clone()))
            .insert_resource(GameCamerasActive(!standalone))
            .init_resource::<Selection>()
            .init_resource::<history::History>()
            .init_resource::<playmode::PlaySession>()
            .init_resource::<game_build::GameCode>()
            // The user's own preferences (External Script Editor, Auto Recompile), every project.
            .insert_resource(external_editor::Preferences::load())
            .add_systems(Startup, external_editor::apply_at_startup)
            .init_resource::<picking::PickRequest>()
            .init_resource::<editor_runtime::game_code::UiPreviewCamera>()
            .init_resource::<ui::EguiFocus>()
            .init_resource::<ui::world_panels::ScheduleInfo>()
            .init_resource::<EditorWindow>()
            .init_resource::<camera::EditorInput>()
            .insert_resource(ui::EditorUiState::new(standalone))
            .init_resource::<ui::UiRequests>()
            .register_type::<camera::EditorCamera>()
            .init_gizmo_group::<helpers::EditorGizmos>()
            .init_gizmo_group::<helpers::EditorOverlayGizmos>()
            .init_gizmo_group::<editor_runtime::game_code::SceneGizmos>();

        app.add_systems(Startup, (setup_editor, helpers::configure_gizmos, helpers::setup_grid, ui::object_field::install, ui::adopt_create_items));
        // The selected particle systems simulate in the Scene view (particle_preview.rs).
        particle_preview::build(app);
        if standalone {
            // After a ported game's Startup world is marked (game_code::mark_game_spawned).
            // FBX models are imported first: the scene points at their GLBs.
            app.add_systems(
                PostStartup,
                // A project's game code is loaded before its scene opens (hot_reload.rs).
                (
                    model_import::prepare_all,
                    hot_reload::startup,
                    load_startup_scene,
                    session::restore_session,
                    // The Project Hub's recent projects (not in automated runs).
                    project_hub::record_this_project,
                    game_build::restore_after_recompile,
                    game_build::check_on_start,
                )
                    .chain()
                    .after(editor_runtime::game_code::mark_game_spawned),
            );
            app.add_systems(game_screen::EditorUpdate, (game_build::poll_recompile, game_build::reload_on_focus));
            // Code that changed while playing compiles when Play stops.
            app.add_systems(OnEnter(editor_runtime::SimulationState::Editing), game_build::play_stopped);
            // The game's code, built and loaded while the editor runs.
            app.add_systems(game_screen::EditorUpdate, (hot_reload::update, hot_reload::generation::collect_garbage, game_build::poll_player_build).chain())
                .add_systems(First, hot_reload::generation::update_messages.before(bevy::ecs::message::MessageUpdateSystems))
                // Bevy hides its schedule order while a frame runs; a loading library needs it.
                .init_resource::<hot_reload::generation::ScheduleOrder>()
                .add_systems(bevy::app::Main, hot_reload::generation::sync_schedule_order.before(bevy::app::Main::run_main));
        } else {
            app.add_systems(PostStartup, session::restore_session);
        }
        // Before the game's input actions read the devices: they see input
        // only while the Game view has the focus.
        app.add_systems(
            PreUpdate,
            camera::capture_editor_input
                .after(bevy::input::InputSystems)
                .before(editor_runtime::input_actions::InputActionSystems),
        );
        app.add_systems(PostUpdate, camera::free_cursor_without_game_focus);
        // Replaces bevy_egui's capture for the editor's context (see the module).
        app.add_systems(PostUpdate, pointer_capture::capture_editor_pointer);
        // A game's pointer events in its own window's pixels (see the module).
        app.init_resource::<pointer_capture::MappedPointers>()
            .init_resource::<editor_runtime::game_code::GameWindowOrigin>()
            .add_systems(
                PreUpdate,
                (
                    pointer_capture::map_game_pointers
                        .after(bevy::picking::PickingSystems::Backend)
                        .before(bevy::picking::PickingSystems::Hover),
                    pointer_capture::restore_game_pointers.in_set(bevy::picking::PickingSystems::PostHover),
                ),
            );
        ui::build_hierarchy(app);
        // Prefab Mode: its state and the guard for spawns into put-away objects.
        prefab_mode::build(app);
        // NavMesh bakes, the Scene view overlay and agent paths.
        navmesh_ops::build(app);
        // Reflection probe bakes and their boxes in the Scene view (the Lighting window).
        lighting_ops::build(app);
        // Animation Rigging: the selected rig's chains, targets and foot rays.
        app.add_systems(game_screen::EditorUpdate, ik_editor::draw_ik_gizmos);
        // The UI as widgets for editor.ui_find (built only while the API is in use).
        app.init_resource::<ui_tree::UiTree>()
            .add_systems(game_screen::EditorUpdate, ui_tree::toggle_ui_tree)
            .add_systems(PostUpdate, ui_tree::capture_ui_tree.after(EguiPostUpdateSet::ProcessOutput));
        // API / UI-test input goes in before Bevy and egui read the frame's input.
        app.init_resource::<synthetic_input::SyntheticInput>().add_systems(
            PreUpdate,
            synthetic_input::feed_synthetic_input
                .before(bevy::input::InputSystems)
                .before(bevy_egui::EguiInputSet::InitReading),
        );
        // A game's bevy_ui buttons read the window cursor (not input events).
        app.add_systems(
            PreUpdate,
            synthetic_input::show_synthetic_cursor.after(bevy::input::InputSystems).before(bevy::ui::UiSystems::Focus),
        )
        .add_systems(PostUpdate, synthetic_input::restore_os_cursor);
        app.add_systems(
            game_screen::EditorUpdate,
            (
                (camera::apply_scene_mode, camera::editor_camera_controls).chain(),
                (camera::editor_camera_activity, camera::scene_view_background),
                camera_preview::preview_activity,
                asset_preview::update_asset_preview,
                model_preview::update_model_preview,
                (picking::process_pick, picking::process_volume_pick),
                (helpers::update_grid, helpers::draw_selection, helpers::draw_icons),
                // Every spline's curve; SplineAnimate's Inspector preview.
                (spline_ops::draw_splines, spline_ops::advance_spline_preview),
                handle_close_requests,
            ),
        )
        .add_systems(
            Last,
            (
                history::absorb_derived_changes.before(history::commit_pending),
                history::commit_pending,
                playmode::handle_step,
                project_ops::update_window_title,
                cleanup_selection,
                remote_core::cleanup_screenshot_jobs,
                recorder::recorder_frame,
                project_ops::apply_pending_frame_scene,
                session::save_session,
                (system_profiler::collect_system_times, system_profiler::full_speed_while_profiling).chain(),
                scene_watch::apply_pending.run_if(scene_watch::is_pending),
            ),
        )
        .add_systems(First, ui::world_panels::capture_schedules)
        .add_systems(Last, ui::world_panels::capture_schedules.after(history::commit_pending))
        .add_systems(EguiPrimaryContextPass, ui::editor_ui_system)
        // The Inspector's model preview: its spawned model gets the preview's render layer.
        .add_observer(model_preview::on_instance_ready)
        .add_systems(
            PostUpdate,
            (camera::update_viewports, camera::update_scene_ui_camera, camera_preview::update_preview_view)
                .after(EguiPostUpdateSet::EndPass)
                .before(CameraUpdateSystems),
        )
        .add_systems(
            PostUpdate,
            camera_preview::follow_preview_source.after(bevy::transform::TransformSystems::Propagate),
        );
    }

    fn finish(&self, app: &mut App) {
        // After every plugin added its schedules to the main order.
        profiler::install(app);
        // Inside the profiler's PreUpdate / Update phases.
        game_screen::install(app);
        ui::widgets::register(app);
        // What a game's plugins may ask about when they are loaded later.
        hot_reload::generation::remember_engine_plugins(app);
    }
}

fn setup_editor(
    mut commands: Commands,
    state: Res<EditorState>,
    overlay: Res<EditorOverlay>,
    mut editor_window: ResMut<EditorWindow>,
) {
    let window = if state.mode.is_standalone() || overlay.0 {
        None
    } else {
        let w = commands
            .spawn((
                Window {
                    title: "Bevy Editor (attached)".into(),
                    resolution: WindowResolution::new(1600, 900),
                    // The game window's vsync already paces the app; a second
                    // vsync'd window would halve the frame rate.
                    present_mode: bevy::window::PresentMode::AutoNoVsync,
                    ..default()
                },
                editor_runtime::EditorView,
                Name::new("Editor Window"),
            ))
            .id();
        Some(w)
    };
    editor_window.0 = window;

    // Full-window camera that only draws egui.
    let mut ui_cam = commands.spawn((
        Name::new("Editor UI Camera"),
        editor_runtime::EditorView,
        Camera2d,
        PrimaryEguiContext,
        // pointer_capture blocks the game's picking instead, leaving the playing
        // game its Game view.
        bevy_egui::EguiContextSettings { capture_pointer_input: false, ..default() },
        RenderLayers::none(),
        Camera {
            order: 1000,
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
    ));
    if let Some(w) = window {
        ui_cam.insert(RenderTarget::Window(WindowRef::Entity(w)));
    }
    camera::spawn_editor_camera(&mut commands, window);
    camera::spawn_scene_ui_camera(&mut commands, window);
    camera_preview::spawn_preview_camera(&mut commands, window);
}

fn load_startup_scene(world: &mut World) {
    let (path, project_dir) = {
        let st = world.resource::<EditorState>();
        match &st.mode {
            EditorMode::Standalone { project_dir, config } => {
                (editor_runtime::project::assets_dir(project_dir).join(&config.startup_scene), project_dir.clone())
            }
            EditorMode::Attached => return,
        }
    };
    // Reopen the scene of the last session, like Unity.
    let path = session::last_scene(world).unwrap_or(path);
    if path.exists() {
        if let Err(e) = project_ops::open_scene(world, &path) {
            error!("could not open startup scene {}: {e}", path.display());
            project_ops::new_scene(world);
        }
    } else {
        info!("no startup scene at {}; creating a default scene", path.display());
        let _ = editor_runtime::project::create_project(&project_dir, "New Project");
        project_ops::new_scene(world);
        world.resource_mut::<EditorState>().scene_path = Some(path);
    }
}

fn handle_close_requests(
    mut reader: MessageReader<WindowCloseRequested>,
    editor_window: Res<EditorWindow>,
    state: Res<EditorState>,
    mut ui: ResMut<ui::EditorUiState>,
) {
    for ev in reader.read() {
        if state.mode.is_standalone() && editor_window.0.is_none_or(|w| w == ev.window) {
            ui.queue(ui::request_exit);
        }
    }
}

fn cleanup_selection(world: &mut World) {
    let needs = world.resource::<Selection>().entities.iter().any(|e| world.get_entity(*e).is_err());
    if needs {
        let mut sel = world.resource::<Selection>().clone();
        sel.retain_alive(world);
        *world.resource_mut::<Selection>() = sel;
    }
}
