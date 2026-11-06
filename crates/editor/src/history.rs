//! Snapshot-based undo / redo.
//!
//! Every committed edit stores a full RON snapshot of the scene. Scenes are
//! small, so this is simple and robust: any change made by any tool (UI,
//! gizmo, remote API) is undoable without per-operation code.

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::scene::{restore_snapshot, save_scene_to_string};

use crate::state::{EditorState, Selection};

const MAX_HISTORY: usize = 200;

#[derive(Resource, Default)]
pub struct History {
    undo: Vec<(String, String)>,
    redo: Vec<(String, String)>,
    /// Snapshot of the scene as of the last commit.
    current: String,
    /// Snapshot at the last save/load (for the "unsaved changes" marker).
    saved: String,
    /// A commit was requested; done once no mouse button is held.
    pending: Option<String>,
}

impl History {
    pub fn request_commit(&mut self, label: impl Into<String>) {
        self.pending = Some(label.into());
    }

    pub fn is_dirty(&self) -> bool {
        self.current != self.saved
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|(l, _)| l.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|(l, _)| l.as_str())
    }

    pub fn undo_count(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_count(&self) -> usize {
        self.redo.len()
    }
}

fn editing(world: &World) -> bool {
    world.resource::<EditorState>().mode.is_standalone()
        && *world.resource::<State<SimulationState>>().get() == SimulationState::Editing
}

/// Forget history and mark the current scene as saved.
pub fn reset(world: &mut World) {
    let snap = save_scene_to_string(world).unwrap_or_default();
    let mut h = world.resource_mut::<History>();
    h.undo.clear();
    h.redo.clear();
    h.current = snap.clone();
    h.saved = snap;
    h.pending = None;
}

pub fn mark_saved(world: &mut World) {
    let snap = save_scene_to_string(world).unwrap_or_default();
    let mut h = world.resource_mut::<History>();
    h.current = snap.clone();
    h.saved = snap;
}

/// Take a snapshot now; pushes an undo step if the scene changed.
pub fn commit(world: &mut World, label: &str) {
    world.resource_mut::<History>().pending = None;
    if !editing(world) {
        return;
    }
    let snap = match save_scene_to_string(world) {
        Ok(s) => s,
        Err(e) => {
            warn!("undo snapshot failed: {e}");
            return;
        }
    };
    let mut h = world.resource_mut::<History>();
    if snap == h.current {
        return;
    }
    let prev = std::mem::replace(&mut h.current, snap);
    h.undo.push((label.to_string(), prev));
    if h.undo.len() > MAX_HISTORY {
        h.undo.remove(0);
    }
    h.redo.clear();
}

/// Exclusive system: perform a requested commit once the user let go of the mouse.
pub fn commit_pending(world: &mut World) {
    let Some(label) = world.resource::<History>().pending.clone() else { return };
    let mouse_down = world.resource::<ButtonInput<MouseButton>>().get_pressed().next().is_some();
    if mouse_down {
        return;
    }
    commit(world, &label);
}

fn apply_snapshot(world: &mut World, snapshot: &str) -> Result<(), String> {
    let map = restore_snapshot(world, snapshot)?;
    let mut sel = world.resource::<Selection>().clone();
    sel.entities = sel.entities.iter().filter_map(|e| map.get(e).copied()).collect();
    *world.resource_mut::<Selection>() = sel;
    Ok(())
}

/// Replace the scene with `text` (a scene file changed outside the editor) as
/// one undoable step, and mark the result as saved.
pub fn apply_external(world: &mut World, text: &str, label: &str) -> Result<(), String> {
    if !editing(world) {
        return Err("only while editing".into());
    }
    if world.resource::<History>().pending.is_some() {
        commit(world, "edit");
    }
    apply_snapshot(world, text)?;
    commit(world, label);
    mark_saved(world);
    Ok(())
}

pub fn undo(world: &mut World) -> Result<String, String> {
    if !editing(world) {
        return Err("undo is only available while editing".into());
    }
    // Flush an in-progress edit first so it can be undone.
    if world.resource::<History>().pending.is_some() {
        commit(world, "edit");
    }
    let Some((label, snap)) = world.resource_mut::<History>().undo.pop() else {
        return Err("nothing to undo".into());
    };
    let current = world.resource::<History>().current.clone();
    apply_snapshot(world, &snap)?;
    let mut h = world.resource_mut::<History>();
    h.redo.push((label.clone(), current));
    h.current = snap;
    Ok(label)
}

pub fn redo(world: &mut World) -> Result<String, String> {
    if !editing(world) {
        return Err("redo is only available while editing".into());
    }
    let Some((label, snap)) = world.resource_mut::<History>().redo.pop() else {
        return Err("nothing to redo".into());
    };
    let current = world.resource::<History>().current.clone();
    apply_snapshot(world, &snap)?;
    let mut h = world.resource_mut::<History>();
    h.undo.push((label.clone(), current));
    h.current = snap;
    Ok(label)
}
