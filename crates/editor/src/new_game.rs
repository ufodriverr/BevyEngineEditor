//! `bevy-editor --new-game <name>` and `editor.new_game`: a new
//! project with Rust game code in the engine's workspace (`games/<name>`),
//! ready for the editor to load and reload (docs/GAME_CODE.md).
//!
//! The workspace's members are `games/*/crates/*`, so the new crate builds
//! with the editor and shares its compiled Bevy.

use std::path::{Path, PathBuf};

/// The engine's source folder this editor was built from.
pub fn engine_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Canonical for the messages, but not a `\\?\` path: cargo and the
    // editor's own paths would stop comparing equal on Windows.
    match root.canonicalize() {
        Ok(path) if !cfg!(windows) => path,
        _ => root,
    }
}

/// `My Game`, `my-game` or `my_game` as a crate name (`my_game`).
pub fn crate_name(name: &str) -> Result<String, String> {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if (c == ' ' || c == '-' || c == '_') && !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        } else if !(c == ' ' || c == '-' || c == '_') {
            return Err(format!("'{name}': a game's name is letters, digits, spaces, '-' and '_'"));
        }
    }
    let out = out.trim_end_matches('_').to_string();
    if !out.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Err(format!("'{name}': a game's name starts with a letter"));
    }
    // Names cargo or Rust would not take as a crate.
    const TAKEN: [&str; 12] = ["test", "core", "std", "alloc", "bevy", "editor", "player", "self", "super", "crate", "main", "build"];
    if TAKEN.contains(&out.as_str()) {
        return Err(format!("'{out}' can't be a crate's name: pick another"));
    }
    Ok(out)
}

/// `my_game` -> `MyGame`.
fn type_name(crate_name: &str) -> String {
    crate_name
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map(|first| first.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
        })
        .collect()
}

/// `my_game` -> `My Game`.
fn title(crate_name: &str) -> String {
    let name = type_name(crate_name);
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if i > 0 && c.is_ascii_uppercase() {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Create `games/<name>` under `engine_root` and return the project's folder.
pub fn create(engine_root: &Path, name: &str) -> Result<PathBuf, String> {
    let krate = crate_name(name)?;
    if !engine_root.join("Cargo.toml").is_file() || !engine_root.join("crates").is_dir() {
        return Err(format!(
            "{} is not the engine's source folder (this editor was built there): a game with Rust code lives in its games/ folder",
            engine_root.display()
        ));
    }
    let project = engine_root.join("games").join(&krate);
    if project.exists() {
        return Err(format!("{} exists already", project.display()));
    }
    // A package or binary of the same name anywhere in the workspace would break every build.
    let taken = workspace_names(engine_root);
    if taken.contains(&krate) {
        return Err(format!("the workspace has a package or binary named '{krate}' already: pick another name"));
    }
    let crate_dir = project.join("crates").join(&krate);
    let write = |path: PathBuf, text: String| -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    editor_runtime::project::create_project(&project, &title(&krate))?;
    // Not the crate's own name with dashes: on Windows the library and a
    // program of the same name would write the same debug file (`my_game.pdb`).
    let bin = format!("{}-player", krate.replace('_', "-"));
    let plugin = format!("{}Plugin", type_name(&krate));
    write(crate_dir.join("Cargo.toml"), manifest(&krate, &bin, &title(&krate)))?;
    write(crate_dir.join("src/lib.rs"), lib_rs(&krate, &plugin, &title(&krate)))?;
    write(crate_dir.join("src/bin/player.rs"), player_rs(&krate, &title(&krate)))?;
    write(project.join("README.md"), readme(&krate, &bin, &title(&krate)))?;
    write(project.join("AGENTS.md"), agents_md(&krate, &title(&krate)))?;
    Ok(project)
}

/// The names of the workspace's packages and binaries (`crates/*`,
/// `games/*/crates/*`), with `-` as `_`.
fn workspace_names(engine_root: &Path) -> std::collections::HashSet<String> {
    let mut manifests: Vec<PathBuf> = Vec::new();
    let crates_in = |dir: PathBuf| -> Vec<PathBuf> {
        std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path().join("Cargo.toml")).collect()).unwrap_or_default()
    };
    manifests.extend(crates_in(engine_root.join("crates")));
    for game in std::fs::read_dir(engine_root.join("games")).into_iter().flatten().flatten() {
        manifests.extend(crates_in(game.path().join("crates")));
    }
    let mut names = std::collections::HashSet::new();
    for manifest in manifests {
        let Ok(text) = std::fs::read_to_string(&manifest) else { continue };
        for line in text.lines() {
            // `name = "x"` of [package], [lib] and [[bin]].
            if let Some(value) = line.trim().strip_prefix("name").map(str::trim_start).and_then(|l| l.strip_prefix('=')) {
                names.insert(value.trim().trim_matches('"').replace('-', "_"));
            }
        }
    }
    names
}

fn manifest(krate: &str, bin: &str, title: &str) -> String {
    format!(
        r#"[package]
name = "{krate}"
description = "{title}: a game made with the Bevy Engine Editor."
version = "0.1.0"
edition = "2024"
publish = false

[lib]
path = "src/lib.rs"
# cdylib: the editor loads the game's code from this library and loads it again
# when the code changes (docs/GAME_CODE.md); rlib: the player links it in.
crate-type = ["rlib", "cdylib"]

# The game on its own (what Build Game packages).
[[bin]]
name = "{bin}"
path = "src/bin/player.rs"

[dependencies]
bevy = {{ workspace = true, features = ["default"] }}
editor_runtime = {{ workspace = true }}
player = {{ path = "../../../../crates/player" }}
# The engine's own components, when the game's code names them:
# editor_physics = {{ workspace = true }}    # CharacterController3d, raycasts, avian3d
# editor_gameplay = {{ workspace = true }}   # ThirdPersonCamera, HUD, Lifetime, sounds
"#
    )
}

fn lib_rs(krate: &str, plugin: &str, title: &str) -> String {
    format!(
        r#"//! {title}: the game's Rust code.
//!
//! The editor loads this crate as a library and loads it again when a file
//! here changes (docs/GAME_CODE.md): save, wait a few seconds, and the
//! running editor has the new code. Systems run while the game plays.

use bevy::prelude::*;

/// Turns its object around the Y axis. Add it to an object in the Inspector
/// (Add Component, category Game) and press Play.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Spinner {{
    /// Turns per second.
    pub speed: f32,
}}

impl Default for Spinner {{
    fn default() -> Self {{
        Self {{ speed: 0.25 }}
    }}
}}

fn spin(time: Res<Time>, mut spinners: Query<(&Spinner, &mut Transform)>) {{
    for (spinner, mut transform) in &mut spinners {{
        transform.rotate_y(spinner.speed * std::f32::consts::TAU * time.delta_secs());
    }}
}}

/// Everything the game adds to the app.
pub struct {plugin};

impl Plugin for {plugin} {{
    fn build(&self, app: &mut App) {{
        app.add_systems(Update, spin);
    }}
}}

// The game: what the editor loads and the player runs (`{krate}::add_game`).
editor_runtime::export_game!({plugin});
"#
    )
}

fn player_rs(krate: &str, title: &str) -> String {
    format!(
        r#"//! {title} without the editor (the packaged game). Next to a `project.ron`
//! it plays that project; otherwise this project's folder.

fn main() {{
    let packaged = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("project.ron").exists())).unwrap_or(false);
    let project = (!packaged).then(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    player::run(project, {krate}::add_game);
}}
"#
    )
}

fn readme(krate: &str, bin: &str, title: &str) -> String {
    format!(
        r#"# {title}

A game project of the Bevy Engine Editor.

```
cargo run --bin bevy-editor -- --project games/{krate}    # the editor, with this project
cargo run --bin {bin}                                      # the game on its own
```

- `assets/`: scenes, models, textures, scripts and sounds (the editor's Assets tab).
- `crates/{krate}/src/lib.rs`: the game's Rust code. Recompile (Ctrl+R) in the
  editor builds it and loads it into the running editor; see `docs/GAME_CODE.md`
  in the engine's folder.
- `project.ron`: the project's name, start-up scene and window.
"#
    )
}

fn agents_md(krate: &str, title: &str) -> String {
    format!(
        r#"# {title}: notes for coding agents

A game project of the Bevy Engine Editor. The engine's own notes are in `AGENTS.md` at the repository's root
(build rules, how code reloads, how to drive the editor); read them first.

- The game's Rust code is `crates/{krate}/src/`. With the editor open on this project
  (`cargo run --bin bevy-editor -- --project games/{krate}`), save your edits and call the MCP tool
  `editor_recompile`: the editor builds the code and loads it in place, and the tool answers `loaded`, or
  `failed` with rustc's errors. (A person presses Recompile, Ctrl+R; with Preferences > Auto Recompile on,
  every save builds by itself.)
- Give the person things to edit: components with `#[derive(Component, Reflect)]` and `#[reflect(Component)]`
  show in the Inspector and are saved in scenes (`assets/scenes/`). Prefer objects in the scene with such
  components over spawning the world in code.
- Scenes, objects and components can be made through the editor's API (`editor.spawn`, `editor.add_component`,
  `editor.set_component`, `editor.save_scene`); look at the result with `editor.screenshot`.
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(crate_name("My Game").unwrap(), "my_game");
        assert_eq!(crate_name("space-shooter_2").unwrap(), "space_shooter_2");
        assert_eq!(crate_name("  Tower  Defense ").unwrap(), "tower_defense");
        for bad in ["", "2fast", "a/b", "../x", "test", "bevy", "ünï"] {
            assert!(crate_name(bad).is_err(), "{bad}");
        }
        assert_eq!(type_name("space_shooter_2"), "SpaceShooter2");
        assert_eq!(title("my_game"), "My Game");
    }

    #[test]
    fn a_new_game_has_what_the_editor_loads() {
        let root = std::env::temp_dir().join(format!("bevy_editor_new_game_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("crates")).unwrap();
        assert!(create(&root, "My Game").unwrap_err().contains("not the engine's source folder"));
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();

        let project = create(&root, "My Game").unwrap();
        assert_eq!(project, root.join("games/my_game"));
        assert!(project.join("project.ron").is_file());
        assert!(project.join("assets/scenes").is_dir());
        assert!(project.join("README.md").is_file() && project.join("AGENTS.md").is_file());
        let manifest = std::fs::read_to_string(project.join("crates/my_game/Cargo.toml")).unwrap();
        assert!(manifest.contains("name = \"my_game\"") && manifest.contains("crate-type = [\"rlib\", \"cdylib\"]"));
        assert!(manifest.contains("name = \"my-game-player\""), "the player binary");
        let lib = std::fs::read_to_string(project.join("crates/my_game/src/lib.rs")).unwrap();
        assert!(lib.contains("pub struct MyGamePlugin;") && lib.contains("editor_runtime::export_game!(MyGamePlugin);"));
        let player = std::fs::read_to_string(project.join("crates/my_game/src/bin/player.rs")).unwrap();
        assert!(player.contains("player::run(project, my_game::add_game);"));
        assert!(!lib.contains("{{") && !manifest.contains("{{") && !player.contains("{{"), "no template braces left");

        assert!(create(&root, "my-game").unwrap_err().contains("exists already"));
        // A name another package of the workspace has (as a package or a binary).
        std::fs::create_dir_all(root.join("crates/player")).unwrap();
        std::fs::write(root.join("crates/player/Cargo.toml"), "[package]\nname = \"player\"\n[[bin]]\nname = \"bevy-player\"\n").unwrap();
        assert!(create(&root, "Bevy Player").unwrap_err().contains("named 'bevy_player' already"));
        assert!(create(&root, "My Game 2").is_ok());
        assert!(workspace_names(&root).contains("my_game_2"), "the new game's own names count from now on");
        let _ = std::fs::remove_dir_all(&root);
    }
}
