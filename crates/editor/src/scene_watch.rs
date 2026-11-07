//! Reload the open scene when its file changes on disk (an LLM or a text editor
//! edited the `.scn.ron`, or git switched branches).
//!
//! With no unsaved edits the file is applied as an undoable step ("Reload from
//! disk"): entities that still exist keep their ids, so the selection and the
//! camera stay put. With unsaved edits the user is asked first.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bevy::prelude::*;

use crate::state::{EditorState, Selection, set_status};

/// Modification time + size of a file.
type Stamp = (SystemTime, u64);

/// What the editor last wrote or loaded for the open scene (its own writes
/// are not reloaded), and a reload waiting for a drag to end.
#[derive(Resource, Default)]
pub struct SceneWatch {
    path: Option<PathBuf>,
    stamp: Option<Stamp>,
    pending: bool,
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

/// The file watcher saw `paths` change (`file_watch.rs`, never while
/// playing): check the open scene if its file is among them (by name; the
/// check itself looks at the file).
pub fn files_changed(world: &mut World, paths: &[PathBuf]) {
    let Some(open) = world.resource::<EditorState>().scene_path.clone() else { return };
    if paths.iter().any(|p| p.file_name() == open.file_name()) {
        check(world);
    }
}

/// The open scene's file may have changed (the file watcher, Stop,
/// `editor.refresh`): apply it if it differs from the scene in the editor;
/// with unsaved edits, ask first.
pub fn check(world: &mut World) {
    let Some(path) = world.resource::<EditorState>().scene_path.clone() else { return };
    let Some(current) = stamp(&path) else { return };
    {
        let w = world.get_resource_or_insert_with(SceneWatch::default);
        // What the editor itself wrote or loaded: nothing new.
        if w.path.as_ref() == Some(&path) && w.stamp == Some(current) {
            return;
        }
    }
    // Not in the middle of a drag: when it ends ([`apply_pending`]).
    if world.resource::<ButtonInput<MouseButton>>().get_pressed().next().is_some() {
        world.resource_mut::<SceneWatch>().pending = true;
        return;
    }
    note_written(world, &path);
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    // Touched but identical to what is loaded: nothing to do.
    if crate::history::snapshot(world).ok().and_then(|s| editor_runtime::scene::file_text(world, &s).ok()).is_some_and(|t| t == text) {
        return;
    }
    if world.resource::<crate::history::History>().is_dirty() {
        crate::ui::request(world, crate::ui::UiRequest::SceneChangedOnDisk(path));
    } else if let Err(e) = reload_from_disk(world, &path) {
        set_status(world, format!("{} changed on disk but could not be loaded: {e}", path.display()));
    }
}

/// Run condition: a reload waits for a drag to end.
pub fn is_pending(watch: Option<Res<SceneWatch>>) -> bool {
    watch.is_some_and(|w| w.pending)
}

/// Last, while a reload waits: do it once the mouse is let go.
pub fn apply_pending(world: &mut World) {
    if world.resource::<ButtonInput<MouseButton>>().get_pressed().next().is_none() {
        world.resource_mut::<SceneWatch>().pending = false;
        check(world);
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
