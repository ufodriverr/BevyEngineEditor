//! Standalone player: runs a project's startup scene without the editor.
//! `bevy-player` calls [`run`] with no game code; a project with its own Rust
//! code builds its own player binary that passes its plugins.
//!
//! Usage: `bevy-player [--project <dir>] [--scene <path relative to assets>] [--remote [port]] [--background | --hidden]`
//! Without `--project` it looks for `project.ron` next to the executable, then
//! in the current directory.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::window::WindowResolution;
use editor_runtime::project::{self, ProjectConfig};
use editor_runtime::SimulationState;

#[derive(Resource)]
struct StartupScene(PathBuf);

/// Run the player. `default_project` is used without `--project`; `game` adds
/// the project's Rust code (`app.add_game_plugins(MyGamePlugin)`).
pub fn run(default_project: Option<PathBuf>, game: impl FnOnce(&mut App)) {
    // A panic inside a script function is reported by its guard and the game goes on.
    editor_runtime::script_guard::install_panic_hook();
    let args: Vec<String> = std::env::args().collect();
    let arg_value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();

    let project_dir = arg_value("--project").map(PathBuf::from).or(default_project).unwrap_or_else(|| {
        let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf()));
        match exe_dir {
            Some(d) if d.join(project::PROJECT_FILE).exists() => d,
            _ => PathBuf::from("."),
        }
    });
    let project_dir = project::absolute(&project_dir);
    let config: ProjectConfig = project::load_project(&project_dir);
    let scene_rel = arg_value("--scene").unwrap_or_else(|| config.startup_scene.clone());
    let assets = project::assets_dir(&project_dir);
    // `--background`: an unfocused window behind the others (automated checks
    // of a packaged game, like the editor's flag), so it never takes the
    // keyboard or a cursor lock from the person at the computer.
    // `--hidden`: the same with no window on screen at all (it still renders).
    let hidden = args.iter().any(|a| a == "--hidden");
    let background = hidden || args.iter().any(|a| a == "--background");

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(AssetPlugin {
                file_path: assets.to_string_lossy().to_string(),
                // Per-asset `.meta` files (copied by Build) carry the Texture
                // Import Settings, as in the editor (editor_runtime::texture_import).
                meta_check: bevy::asset::AssetMetaCheck::Always,
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: config.name.clone(),
                    resolution: WindowResolution::new(config.window_width, config.window_height),
                    transparent: config.transparent_window,
                    present_mode: if config.vsync {
                        bevy::window::PresentMode::AutoVsync
                    } else {
                        bevy::window::PresentMode::AutoNoVsync
                    },
                    #[cfg(target_os = "macos")]
                    composite_alpha_mode: if config.transparent_window {
                        bevy::window::CompositeAlphaMode::PostMultiplied
                    } else {
                        default()
                    },
                    focused: !background,
                    visible: !hidden,
                    skip_taskbar: hidden,
                    window_level: if background { bevy::window::WindowLevel::AlwaysOnBottom } else { default() },
                    ..default()
                }),
                ..default()
            }),
    )
    .add_plugins(game_plugins::GamePlugins { assets_dir: assets.clone(), hot_reload_scripts: false })
    .insert_resource(StartupScene(assets.join(&scene_rel)))
    .insert_resource(editor_runtime::project::GameResolution::from(&config))
    .insert_resource(editor_runtime::project::GameSettings::from(&config))
    // Player prefs in the user's data folder (Unity's PlayerPrefs location).
    .insert_resource(
        editor_runtime::player_prefs::user_prefs_path(&config.name)
            .map(editor_runtime::player_prefs::PlayerPrefs::load)
            .unwrap_or_default(),
    )
    .add_systems(First, track_screen_size)
    // The game asked for fullscreen or a window (Rhai's set_fullscreen, game code's FullscreenRequest).
    .add_systems(PostUpdate, apply_fullscreen_requests)
    .insert_resource(editor_runtime::scene_switch::SceneSwitch::with_current(&scene_rel))
    .insert_state(SimulationState::Playing)
    // After the game's own Startup built its world and that world was marked
    // `GameSpawned` (like the editor): loading a scene clears scene objects,
    // and it took the game's player and world with it.
    .add_systems(
        PostStartup,
        (load_startup_scene, add_fallback_camera).chain().after(editor_runtime::game_code::mark_game_spawned),
    );
    game(&mut app);

    if let Some(i) = args.iter().position(|a| a == "--remote") {
        let port = args.get(i + 1).and_then(|p| p.parse::<u16>().ok()).unwrap_or(15703);
        app.add_plugins((
            bevy::remote::RemotePlugin::default(),
            bevy::remote::http::RemoteHttpPlugin::default().with_port(port),
        ));
    }
    app.run();
}

/// The game's window is the player's: window-sized game cameras follow it
/// when it is resized.
fn track_screen_size(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    current: Option<Res<project::GameScreenSize>>,
    mut commands: Commands,
) {
    let Ok(window) = windows.single() else { return };
    let size = Vec2::new(window.width(), window.height());
    if size.min_element() >= 1.0 && current.is_none_or(|c| c.0 != size) {
        commands.insert_resource(project::GameScreenSize(size));
    }
}

/// [`FullscreenRequest`](editor_runtime::screen::FullscreenRequest)s: the
/// player's window goes fullscreen or back to a window (the last request
/// of the frame wins). The editor answers the same request with the Game view.
fn apply_fullscreen_requests(
    mut requests: MessageReader<editor_runtime::screen::FullscreenRequest>,
    mut windows: Query<&mut Window, With<bevy::window::PrimaryWindow>>,
) {
    let Some(last) = requests.read().last().copied() else { return };
    for mut window in &mut windows {
        window.mode = last.window_mode();
    }
}

fn load_startup_scene(world: &mut World) {
    let path = world.resource::<StartupScene>().0.clone();
    match editor_runtime::scene::load_scene_file(world, &path) {
        Ok(entities) => info!("loaded scene {} ({} entities)", path.display(), entities.len()),
        Err(e) => error!("could not load scene: {e}"),
    }
}

/// A camera so something renders when neither the scene nor the game's code made one.
fn add_fallback_camera(world: &mut World) {
    // A scene's camera is a `GameCamera` here: its `Camera` is added by the
    // runtime's sync in the first frame. (Asking for `Camera` alone found
    // none and gave every built game a second, default camera.)
    let mut q = world.query_filtered::<(), Or<(With<Camera>, With<editor_runtime::GameCamera>)>>();
    if q.iter(world).next().is_none() {
        warn!("scene has no GameCamera; adding a default one");
        world.spawn((
            Name::new("Default Camera"),
            editor_runtime::GameCamera::default(),
            Transform::from_xyz(0.0, 5.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
    }
}
