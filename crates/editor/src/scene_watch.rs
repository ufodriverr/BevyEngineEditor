//! Reload the open scene when its file changes on disk (an LLM or a text editor
//! edited the `.scn.ron`, or git switched branches).
//!
//! With no unsaved edits the file is applied as an undoable step ("Reload from
//! disk"): entities that still exist keep their ids, so the selection and the
//! camera stay put. With unsaved edits the user is asked first.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bevy::prelude::*;
use editor_runtime::SimulationState;

use crate::state::{EditorState, Selection, set_status};

/// Modification time + size of a file.
type Stamp = (SystemTime, u64);

#[derive(Resource, Default)]
pub struct SceneWatch {
    path: Option<PathBuf>,
    stamp: Option<Stamp>,
    last_check: f64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Call after the editor itself wrote the scene file (so it isn't reloaded).
pub fn note_written(world: &mut World, path: &Path) {
    let mut w = world.get_resource_or_insert_with(SceneWatch::default);
    w.path = Some(path.to_path_buf());
    w.stamp = stamp(path);
}

/// Last (standalone): check the open scene file twice a second.
pub fn watch_scene_file(world: &mut World) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    {
        let mut w = world.get_resource_or_insert_with(SceneWatch::default);
        if now - w.last_check < 0.5 {
            return;
        }
        w.last_check = now;
    }
    let Some(path) = world.resource::<EditorState>().scene_path.clone() else {
        world.resource_mut::<SceneWatch>().path = None;
        return;
    };
    if world.resource::<SceneWatch>().path.as_ref() != Some(&path) {
        note_written(world, &path);
        return;
    }
    let Some(current) = stamp(&path) else { return };
    if world.resource::<SceneWatch>().stamp == Some(current) {
        return;
    }
    // Wait until editing (Play restores the scene on Stop) and no drag is in progress.
    let editing = *world.resource::<State<SimulationState>>().get() == SimulationState::Editing;
    let mouse_down = world.resource::<ButtonInput<MouseButton>>().get_pressed().next().is_some();
    if !editing || mouse_down {
        return;
    }
    world.resource_mut::<SceneWatch>().stamp = Some(current);
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    // Touched but identical to what is loaded: nothing to do.
    if crate::history::snapshot(world).ok().and_then(|s| editor_runtime::scene::file_text(world, &s).ok()).is_some_and(|t| t == text) {
        return;
    }
    if world.resource::<crate::history::History>().is_dirty() {
        world.resource_mut::<crate::ui::EditorUiState>().dialog = crate::ui::Dialog::SceneChangedOnDisk { path };
    } else if let Err(e) = reload_from_disk(world, &path) {
        set_status(world, format!("{} changed on disk but could not be loaded: {e}", path.display()));
    }
}

/// Apply the scene file as an undoable step.
pub fn reload_from_disk(world: &mut World, path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let selected_names: Vec<String> = world
        .resource::<Selection>()
        .entities
        .iter()
        .filter_map(|e| world.get::<Name>(*e).map(|n| n.to_string()))
        .collect();
    crate::history::apply_external(world, &text, "Reload from disk")?;
    note_written(world, path);
    // Entities re-created by the reload: select them again by name.
    if world.resource::<Selection>().entities.is_empty() && !selected_names.is_empty() {
        let mut q = world.query::<(Entity, &Name)>();
        let found: Vec<Entity> = q
            .iter(world)
            .filter(|(_, n)| selected_names.iter().any(|s| s == n.as_str()))
            .map(|(e, _)| e)
            .collect();
        world.resource_mut::<Selection>().entities = found;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    set_status(world, format!("Reloaded {name}: it changed on disk (Ctrl+Z undoes)"));
    Ok(())
}
