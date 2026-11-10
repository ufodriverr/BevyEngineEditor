//! A project's Rust scripts as files, like Unity's C# scripts in the Project
//! window: which file defines a game component (the Inspector's script
//! button), the components a file defines (a script dropped on an object adds
//! them), Add to lib.rs and Delete for the Assets panel's Scripts root, and
//! `editor.scripts`.
//!
//! The files and `mod` lines themselves are `editor_runtime::project_code`'s;
//! this module adds what needs the running editor (its component types, the
//! code index, where the game code stands).

use std::any::TypeId;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use editor_runtime::game_code::is_engine_or_editor_type;
use editor_runtime::project::absolute;
use editor_runtime::project_code;
use editor_runtime::scene::SceneComponentRegistry;
use serde_json::{Value, json};

use crate::game_build::{CodeState, GameCode};
use crate::state::{EditorState, set_status};

/// The file that defines type `type_path`: the code index's answer, else the
/// game crate's own module file (`my_game::door::Door` → `src/door.rs`), else
/// the crate folders `type_source` knows. `None` when unknown.
pub fn source_file(world: &mut World, type_path: &str) -> Option<PathBuf> {
    if let Some(index) = crate::ui::code::index(world)
        && let Some(sym) = crate::ui::code::lookup_type(&index, type_path)
    {
        return Some(index.file(sym).path.clone());
    }
    if let Some(game) = crate::game_build::target(world)
        && let Some(package) = project_code::package_name(&game.manifest_dir)
        && let Some(file) = project_code::file_of_type(&game.manifest_dir, &package, type_path)
    {
        return Some(file);
    }
    world.get_resource_mut::<crate::type_source::TypeSources>().and_then(|mut s| s.locate(type_path)).map(|(file, _)| file)
}

/// The type's short name: `my_game::door::Door<f32>` → `Door`.
fn short_name(type_path: &str) -> &str {
    let base = type_path.split('<').next().unwrap_or(type_path).trim();
    base.rsplit("::").next().unwrap_or(base)
}

/// The 1-based line that defines `type_path` in `file` (1 when not found).
pub fn definition_line(file: &Path, type_path: &str) -> usize {
    crate::type_source::definition_line(file, short_name(type_path)).unwrap_or(1)
}

/// The script of a game component (not an engine or editor type), for the
/// Inspector's script button: its file, when known.
pub fn script_of_component(world: &mut World, type_path: &str) -> Option<PathBuf> {
    if is_engine_or_editor_type(type_path) {
        return None;
    }
    source_file(world, type_path)
}

/// Open the script that defines `type_path` in the external code editor at
/// the type's line (the Inspector's script button). Returns the status line.
pub fn open_script_of(world: &mut World, type_path: &str) -> String {
    match script_of_component(world, type_path) {
        Some(file) => crate::ui::code::open_in_external_editor(&file, definition_line(&file, type_path)),
        None => format!("The source of {} was not found", short_name(type_path)),
    }
}

/// The game's component types an object can get (Add Component > Game):
/// scene components that are not the engine's or the editor's.
fn game_components(world: &World) -> Vec<(TypeId, String)> {
    world
        .get_resource::<SceneComponentRegistry>()
        .map(|r| {
            r.entries
                .iter()
                .filter(|e| e.addable && !is_engine_or_editor_type(&e.type_path))
                .map(|e| (e.type_id, e.type_path.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// The game components `file` defines: (type id, type path).
pub fn components_in_file(world: &mut World, file: &Path) -> Vec<(TypeId, String)> {
    let want = absolute(file);
    game_components(world)
        .into_iter()
        .filter(|(_, path)| source_file(world, path).is_some_and(|f| absolute(&f) == want))
        .collect()
}

/// Why a script's components can't be put on objects now, from where the
/// game code stands (Unity refuses to add scripts while they don't compile);
/// `None` when this editor runs the code on disk.
fn code_not_ready(world: &World) -> Option<&'static str> {
    let state = world.get_resource::<GameCode>().map(|c| c.state().clone()).unwrap_or_default();
    match state {
        // (Checking: the start-up check; this editor's code is what it runs.)
        CodeState::UpToDate | CodeState::Checking => None,
        CodeState::NoCode => Some("this editor runs no game code (Create > Rust Script gives the project its code)"),
        CodeState::Changed => Some("the game code changed since this editor was built: it compiles when Play stops (or Ctrl+R)"),
        CodeState::Compiling => Some("the game code is compiling: drop it again when the editor has reloaded with it"),
        CodeState::Compiled => Some("new game code is compiled: the editor reloads first (give its window the focus)"),
        CodeState::Failed { .. } => Some("the game code doesn't compile: fix the errors in the Console first"),
    }
}

fn file_name(file: &Path) -> String {
    file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| file.display().to_string())
}

/// What dropping script `file` on `target` does ("Add Door"), with the
/// components it adds; or why it can't (shown while the file is dragged over
/// the Inspector, and in the status bar on the drop).
pub fn script_drop(world: &mut World, target: Entity, file: &Path) -> Result<(String, Vec<(TypeId, String)>), String> {
    let name = file_name(file);
    if let Some(why) = code_not_ready(world) {
        return Err(format!("{name}: {why}"));
    }
    let found = components_in_file(world, file);
    if found.is_empty() {
        return Err(format!(
            "{name} defines no component to add: a script's component is #[derive(Component, Reflect)] with #[reflect(Component, Default)]"
        ));
    }
    let missing: Vec<(TypeId, String)> = {
        let w: &World = world;
        found.iter().filter(|(t, _)| !w.get_entity(target).is_ok_and(|e| e.contains_type_id(*t))).cloned().collect()
    };
    if missing.is_empty() {
        let names: Vec<&str> = found.iter().map(|(_, p)| short_name(p)).collect();
        return Err(format!("{} has {} already", crate::ops::entity_label(world, target), names.join(", ")));
    }
    let what = format!("Add {}", missing.iter().map(|(_, p)| short_name(p)).collect::<Vec<_>>().join(", "));
    Ok((what, missing))
}

/// A script dropped on an object (Inspector, Hierarchy row, Scene view): the
/// components its file defines are added with their defaults (one undo
/// step), or the status bar says why not.
pub fn add_script_components(world: &mut World, target: Entity, file: &Path) {
    if world.get_entity(target).is_err() {
        return;
    }
    let add = match script_drop(world, target, file) {
        Ok((_, add)) => add,
        Err(why) => {
            set_status(world, why);
            return;
        }
    };
    let (mut added, mut errors) = (Vec::new(), Vec::new());
    for (t, path) in &add {
        match crate::ops::add_component_default(world, target, *t) {
            Ok(()) => added.push(short_name(path).to_string()),
            Err(e) => errors.push(e),
        }
    }
    if !added.is_empty() {
        crate::history::commit(world, &format!("Add {}", added.join(", ")));
    }
    let label = crate::ops::entity_label(world, target);
    let msg = match (added.is_empty(), errors.first()) {
        (false, None) => format!("Added {} to {label}", added.join(", ")),
        (false, Some(e)) => format!("Added {} to {label}; not added: {e}", added.join(", ")),
        (true, Some(e)) => format!("Could not add {}'s components to {label}: {e}", file_name(file)),
        (true, None) => format!("Nothing to add from {}", file_name(file)),
    };
    set_status(world, msg);
}

fn project_dir(world: &World) -> Result<PathBuf, String> {
    world.resource::<EditorState>().mode.project_dir().cloned().ok_or_else(|| "no project is open".to_string())
}

/// `file` relative to the project, with forward slashes (`src/door.rs`).
pub fn project_relative(project_dir: &Path, file: &Path) -> String {
    let file = absolute(file);
    file.strip_prefix(absolute(project_dir)).unwrap_or(&file).to_string_lossy().replace('\\', "/")
}

/// Assets > Scripts > Add to lib.rs: the `mod` line for a file directly in
/// `src/` that `lib.rs` doesn't declare (cargo then compiles it). Returns the
/// status line.
pub fn declare_script(world: &World, file: &Path) -> Result<String, String> {
    let project = project_dir(world)?;
    let src = absolute(&project.join("src"));
    let rel = project_relative(&project, file);
    if absolute(file).parent() != Some(src.as_path()) {
        return Err(format!("{rel} is not directly in src/: its `mod` line goes into its parent module's file"));
    }
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    if project_code::module_name_for(&stem).as_deref() != Some(stem.as_str()) {
        return Err(format!("'{stem}' can't be a Rust module name: rename the file (lower case, '_' between words)"));
    }
    let lib = src.join("lib.rs");
    let text = std::fs::read_to_string(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    match project_code::with_module(&text, &stem) {
        Some(new) => {
            std::fs::write(&lib, new).map_err(|e| format!("{}: {e}", lib.display()))?;
            Ok(format!("Added `mod {stem};` to src/lib.rs: the game code compiles with {rel} now"))
        }
        None => Ok(format!("src/lib.rs declares {stem} already")),
    }
}

/// Assets > Scripts > Delete (after the confirmation): its `mod` line goes,
/// the file moves to `.editor/deleted/` (`project_code::delete_script`).
/// Returns the status line.
pub fn delete_script(world: &World, file: &Path) -> Result<String, String> {
    let project = project_dir(world)?;
    let rel = project_relative(&project, file);
    let dst = project_code::delete_script(&project, file)?;
    Ok(format!("Deleted {rel} (kept in {}); the game code compiles without it", project_relative(&project, &dst)))
}

/// `editor.scripts`: the project's Rust scripts and what they define, and the
/// Assets panel's Scripts root as last drawn. `show` switches the panel to
/// the Scripts root (true, at `folder` under src/) or back to the assets.
pub fn m_scripts(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let project = crate::remote::require_project(world)?;
    if let Some(show) = crate::remote::p_bool(&params, "show") {
        let folder = crate::remote::p_str(&params, "folder").unwrap_or_default();
        let folder = folder.trim().replace('\\', "/");
        let folder = if folder == "src" { "" } else { folder.strip_prefix("src/").unwrap_or(&folder) };
        let folder = folder.trim_matches('/').to_string();
        if show && (folder.split('/').any(|c| c == "..") || !project.join("src").join(&folder).is_dir()) {
            return Err(format!("'{folder}' is not a folder under src/"));
        }
        crate::ui::assets::scripts::show_root(world, show, PathBuf::from(folder));
    }
    let undeclared = project_code::undeclared_scripts(&project);
    let mut files = Vec::new();
    for file in project_code::script_files(&project) {
        let components: Vec<String> = components_in_file(world, &file).into_iter().map(|(_, p)| p).collect();
        files.push(json!({
            "file": file.display().to_string(),
            "rel": project_relative(&project, &file),
            "module": project_code::module_path_of(&project, &file),
            "declared": !undeclared.contains(&file),
            "components": components,
        }));
    }
    Ok(json!({
        "has_code": project_code::has_code(&project),
        "src": project.join("src").display().to_string(),
        "files": files,
        "panel": crate::ui::assets::scripts::panel_json(world),
        "game_code": crate::game_build::info(world),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names() {
        assert_eq!(short_name("my_game::door::Door"), "Door");
        assert_eq!(short_name("my_game::Health<f32>"), "Health");
        assert_eq!(short_name("Door"), "Door");
    }

    #[test]
    fn paths_relative_to_the_project() {
        let project = std::env::temp_dir().join("bevy_editor_script_files").join("game");
        assert_eq!(project_relative(&project, &project.join("src").join("door.rs")), "src/door.rs");
    }
}
