//! The standalone Bevy Engine Editor as a library: `bevy-editor` calls
//! [`run`] with no game code and opens any project. A project's own Rust
//! code is loaded from its library and reloaded when it changes
//! (`editor::hot_reload`, the `hot_reload` feature, on by default); a game's
//! own editor binary ([`game_editor!`]) is the same editor with its project
//! as the default, and links the game in when hot reload is off.
//!
//! Usage: `bevy-editor [--project <dir>] [--source <dir>]... [--port <n>] [--no-remote] [--background | --hidden]
//! [--hub] [--hub-new] [--hub-screenshot <png>] [--no-hub] [--new-project <dir> [--template <id>] [--name <name>]]`
//!
//! `bevy-editor --new-game <name>` makes a new project with Rust game code in
//! the engine's `games/` folder ([`new_game`]) and opens it.
//!
//! `--background`: open without taking focus and stay behind other windows
//! (automated runs: the LLM drives it through `editor.*`, including the
//! synthetic `editor.ui_*` input).
//! `--hidden`: the same with no window on screen and no taskbar button at
//! all (automated runs on a computer someone is using); it still renders,
//! so `editor.screenshot` works.
//! `--source` adds a folder (e.g. another Bevy game) to the Code tab's index.
//! Without `--project` the stock editor shows the Project Hub
//! (`editor::project_hub`): pick a project or make a new one. `--hub` shows
//! it in any case, `--hub-new` on its New Project form, and
//! `--hub-screenshot <png>` saves a picture of it and quits (tests). With
//! `--background`, `--hidden` or `--no-hub` (the MCP server's launch) and no
//! hub flag, it opens the bundled `sample_project` as before.
//! `--new-project <dir>` makes a project there from a template (`--template
//! third_person`; default `empty`) and opens it: New Project without the hub.

use std::path::PathBuf;

use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::window::{WindowLevel, WindowResolution};
use bevy::winit::{UpdateMode, WinitSettings};
use editor::EditorPlugin;
use editor::project_hub::{HubOptions, ProjectHubPlugin};

/// Run the stock editor (`bevy-editor`): no game code built in. On a project
/// with Rust code it builds that code and continues as the project's own
/// editor binary (see `editor::game_build`).
pub fn run_stock() {
    run_with(None, true, |_| {});
}

pub use editor::new_game;

#[doc(hidden)]
pub use editor_runtime as __editor_runtime;

/// The `main` of a game's own editor binary:
///
/// ```ignore
/// fn main() {
///     let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
///     editor_app::game_editor!(project, my_game::add_game, "my-game-player");
/// }
/// ```
///
/// `my_game::add_game` is what `editor_runtime::export_game!` made, `"my-game-player"`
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
    run_with(default_project, false, game);
}

fn run_with(default_project: Option<PathBuf>, stock: bool, game: impl FnOnce(&mut App)) {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    // Automated runs: don't take focus, stay behind the user's windows
    // (`--hidden`: don't show a window at all).
    let hidden = args.iter().any(|a| a == "--hidden");
    let background = hidden || args.iter().any(|a| a == "--background");

    let options = args.get(1..).unwrap_or(&[]);
    // `--new-project <dir> [--template <id>] [--name <name>]`: make the
    // project, then this program starts again on it.
    if stock && options.iter().any(|a| a == editor::project_hub::NEW_PROJECT_FLAG) {
        match editor::project_hub::new_project_from_args(options) {
            Ok((dir, pid)) => println!("Created the project {}; its editor starts (pid {pid})", dir.display()),
            Err(e) => eprintln!("could not create the project: {e}"),
        }
        return;
    }
    // The stock editor without a project: the Project Hub. (A project's own
    // editor never shows it: it has that project's code built in.)
    if stock && editor::project_hub::should_show_hub(options, background) {
        run_hub(options, hidden, background);
        return;
    }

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
    // The stock editor on a project with Rust code: the project's own editor
    // (this one with the code built in) takes over when it has been built.
    if stock && editor::game_build::hand_over_to_project_editor(&project_dir) {
        return;
    }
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
    // This program is the launcher: File > Open Project… starts it again as the hub.
    if stock {
        app.insert_resource(editor::project_hub::StockEditor);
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
                        visible: !hidden,
                        skip_taskbar: hidden,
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
    // Linked against Bevy as a shared library: a game's library can share it (`editor::hot_reload`).
    #[cfg(feature = "hot_reload")]
    app.insert_resource(editor_runtime::game_code::SharesEngine);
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

/// The Project Hub: its own small app with one window and egui (no project
/// folder, no editor, no remote API). Opening a project starts this program
/// again with `--project <dir>` and ends this one (`editor::project_hub`).
/// `args` are the arguments without the program.
fn run_hub(args: &[String], hidden: bool, background: bool) {
    let options =
        HubOptions::from_args(args, background, Some(editor_runtime::project::absolute(&default_project_dir())));
    // `--hub-screenshot` counts frames, so it draws continuously; otherwise
    // the hub draws on input, and four times a second for the folder picker's answer.
    let wait = std::time::Duration::from_millis(250);
    let winit = if options.screenshot.is_some() {
        WinitSettings { focused_mode: UpdateMode::Continuous, unfocused_mode: UpdateMode::Continuous }
    } else {
        WinitSettings { focused_mode: UpdateMode::reactive(wait), unfocused_mode: UpdateMode::reactive_low_power(wait) }
    };
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    // The hub loads no assets: no project folder to watch.
                    watch_for_changes_override: Some(false),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Bevy Editor: Projects".into(),
                        resolution: WindowResolution::new(960, 600),
                        focused: !background,
                        visible: !hidden,
                        skip_taskbar: hidden,
                        window_level: if background { WindowLevel::AlwaysOnBottom } else { WindowLevel::Normal },
                        ..default()
                    }),
                    ..default()
                })
                .set(LogPlugin {
                    filter: "wgpu=error,naga=warn,bevy_render=warn,bevy_app=warn,offset_allocator=warn,egui::context=error"
                        .into(),
                    ..default()
                }),
        )
        .insert_resource(winit)
        .add_plugins(ProjectHubPlugin(options))
        .run();
}

/// `sample_project` next to the current directory, else the one in the editor repository.
fn default_project_dir() -> PathBuf {
    let cwd = PathBuf::from("sample_project");
    if cwd.join(editor_runtime::project::PROJECT_FILE).exists() {
        return cwd;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../sample_project")
}
