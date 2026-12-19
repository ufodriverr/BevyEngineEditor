//! The standalone Bevy Engine Editor as a library: `bevy-editor` calls
//! [`run`] with no game code and opens any project. A project's own Rust
//! code is loaded from its library and reloaded when it changes
//! (`editor::hot_reload`, the `hot_reload` feature, on by default); a game's
//! own editor binary ([`game_editor!`]) is the same editor with its project
//! as the default, and links the game in when hot reload is off.
//!
//! Usage: `bevy-editor [--project <dir>] [--source <dir>]... [--port <n>] [--no-remote] [--background]`
//!
//! `bevy-editor --new-game <name>` makes a new project with Rust game code in
//! the engine's `games/` folder ([`new_game`]) and opens it.
//!
//! `--background`: open without taking focus and stay behind other windows
//! (automated runs: the LLM drives it through `editor.*`, including the
//! synthetic `editor.ui_*` input).
//! `--source` adds a folder (e.g. another Bevy game) to the Code tab's index.
//! Without `--project` it opens the bundled `sample_project`.

use std::path::PathBuf;

use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::window::{WindowLevel, WindowResolution};
use bevy::winit::{UpdateMode, WinitSettings};
use editor::EditorPlugin;

pub use editor::new_game;

#[doc(hidden)]
pub use editor_runtime as __editor_runtime;

/// The `main` of a game's own editor binary:
///
/// ```ignore
/// fn main() {
///     let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
///     editor_app::game_editor!(project, my_game::add_game, "my-game");
/// }
/// ```
///
/// `my_game::add_game` is what `editor_runtime::export_game!` made, `"my-game"`
/// the game's player binary. With hot reload (the default) the editor loads
/// the game's code from its library, as `bevy-editor --project <folder>`
/// does, so the binary doesn't link the game. Without it the game is linked
/// in, and Recompile Game Code builds this binary again and restarts into it.
#[cfg(feature = "hot_reload")]
#[macro_export]
macro_rules! game_editor {
    ($project:expr, $add_game:path, $player_bin:expr) => {
        $crate::run(Some(::std::path::PathBuf::from($project)), |_| {})
    };
}

/// See the other definition (this one links the game in: hot reload is off).
#[cfg(not(feature = "hot_reload"))]
#[macro_export]
macro_rules! game_editor {
    ($project:expr, $add_game:path, $player_bin:expr) => {
        $crate::run(Some(::std::path::PathBuf::from($project)), |app| {
            $add_game(app);
            app.insert_resource($crate::__editor_runtime::game_crate!($player_bin));
        })
    };
}

/// Run the editor. `default_project` opens without `--project` (a game's own
/// editor binary passes its project folder); `game` adds Rust code that is
/// linked into this binary (see [`game_editor!`]).
pub fn run(default_project: Option<PathBuf>, game: impl FnOnce(&mut App)) {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();

    let new_game = value("--new-game").map(|name| match new_game::create(&new_game::engine_root(), &name) {
        Ok(dir) => {
            println!("Created {}", dir.display());
            dir
        }
        Err(e) => {
            eprintln!("--new-game: {e}");
            std::process::exit(2);
        }
    });
    let project_dir = new_game.or_else(|| value("--project").map(PathBuf::from)).or(default_project).unwrap_or_else(default_project_dir);
    let project_dir = editor_runtime::project::absolute(&project_dir);
    if !project_dir.join(editor_runtime::project::PROJECT_FILE).exists() {
        let name = project_dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "New Project".into());
        if let Err(e) = editor_runtime::project::create_project(&project_dir, &name) {
            eprintln!("could not create project at {}: {e}", project_dir.display());
        }
    }
    let port = if args.iter().any(|a| a == "--no-remote") {
        None
    } else {
        Some(value("--port").and_then(|p| p.parse().ok()).unwrap_or(editor::DEFAULT_PORT))
    };
    let assets = editor_runtime::project::assets_dir(&project_dir);
    // Automated runs: don't take focus, stay behind the user's windows.
    let background = args.iter().any(|a| a == "--background");

    // A crash leaves its report in the project's .editor/crash.log; the next
    // start announces it in the Console.
    editor::crash_log::install(&project_dir);

    let mut app = App::new();
    {
        let project_dir = project_dir.clone();
        app.add_systems(Startup, move || editor::crash_log::report_previous(&project_dir));
    }
    if background {
        app.insert_resource(editor::BackgroundWindow);
    }
    app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets.to_string_lossy().to_string(),
                    watch_for_changes_override: Some(true),
                    // Per-asset `.meta` files carry the Texture Import Settings
                    // (editor_runtime::texture_import); the player reads them too.
                    meta_check: bevy::asset::AssetMetaCheck::Always,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Bevy Editor".into(),
                        resolution: WindowResolution::new(1600, 900),
                        focused: !background,
                        window_level: if background { WindowLevel::AlwaysOnBottom } else { WindowLevel::Normal },
                        ..default()
                    }),
                    close_when_requested: false,
                    ..default()
                })
                .set(LogPlugin {
                    custom_layer: editor::log_capture::capture_layer,
                    // egui::context warns when a selection change moves a widget id between its two passes (harmless).
                    // bevy_asset's loader registry warns that the runtime's lenient scene loader shares
                    // `.scn.ron` with Bevy's own: intended, Bevy picks the last one registered (ours).
                    // (A glTF's external textures with Import Settings no longer meet Bevy's
                    // settings-type error: editor_runtime::texture_import::ImportedGltfTextures.)
                    filter: concat!(
                        "wgpu=error,naga=warn,bevy_render=warn,bevy_app=warn,offset_allocator=warn,",
                        "egui::context=error,bevy_asset::server::loaders=error"
                    )
                    .into(),
                    ..default()
                }),
        )
        // Full speed while focused; ~20 FPS in the background (still serves the LLM API).
        .insert_resource(WinitSettings {
            focused_mode: UpdateMode::Continuous,
            unfocused_mode: UpdateMode::reactive(std::time::Duration::from_millis(50)),
        })
        .add_plugins(game_plugins::GamePlugins { assets_dir: assets.clone(), hot_reload_scripts: true });
    // The project's own Rust code (a game's editor binary).
    game(&mut app);
    app.add_plugins({
            let mut plugin = EditorPlugin::standalone(project_dir).with_port(port);
            // `--source <dir>` (repeatable): browse other code in the Code tab.
            for (i, a) in args.iter().enumerate() {
                if a == "--source"
                    && let Some(dir) = args.get(i + 1)
                {
                    plugin = plugin.with_source_dir(editor_runtime::project::absolute(&PathBuf::from(dir)));
                }
            }
            plugin
        });
    app.run();
}

/// `sample_project` next to the current directory, else the one in the editor repository.
fn default_project_dir() -> PathBuf {
    let cwd = PathBuf::from("sample_project");
    if cwd.join(editor_runtime::project::PROJECT_FILE).exists() {
        return cwd;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../sample_project")
}
