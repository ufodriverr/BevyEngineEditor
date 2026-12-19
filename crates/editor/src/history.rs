//! Snapshot-based undo / redo.
//!
//! Every committed edit stores a RON snapshot of the scene, so any change made
//! by any tool (UI, gizmo, remote API) is undoable without per-operation code.
//! Snapshots stay cheap on big scenes: [`SnapshotCache`] re-serializes only the
//! entities that changed since the last one, a [`Snapshot`] shares the text of
//! unchanged entities with the one before (so a step costs what changed), and
//! undo / redo re-apply only the entities that differ (see
//! `editor_runtime::snapshot`).
//! Set `BEVY_EDITOR_VERIFY_SNAPSHOTS=1` to check every snapshot against a full
//! serialization (slow; for debugging).

use bevy::prelude::*;
use editor_runtime::SimulationState;
use editor_runtime::scene::{restore_snapshot, save_scene_to_string};
use editor_runtime::snapshot::{self as snap, Snapshot, SnapshotCache};

use crate::state::{EditorState, Selection};

const MAX_HISTORY: usize = 200;

/// One undo step.
enum Step {
    /// The scene before (on the undo stack) or after (redo) the edit.
    Scene { label: String, snapshot: Snapshot },
    /// An asset file edited from the editor (a material): its text before and
    /// after, relative to assets/. Undo writes `before`, redo `after`.
    File { label: String, rel: String, before: String, after: String },
    /// Data kept outside the scene and its text files (a terrain's heights):
    /// the step puts it back itself.
    Action { label: String, action: Box<dyn UndoAction> },
}

/// An undo step that restores its own data (see [`push_action`]).
pub trait UndoAction: Send + Sync + 'static {
    /// Put the data back as it was before the edit.
    fn undo(&self, world: &mut World) -> Result<(), String>;
    /// Make the edit again.
    fn redo(&self, world: &mut World) -> Result<(), String>;
}

impl Step {
    fn label(&self) -> &str {
        match self {
            Step::Scene { label, .. } | Step::File { label, .. } | Step::Action { label, .. } => label,
        }
    }
}

#[derive(Resource, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Snapshot of the scene as of the last commit.
    current: Snapshot,
    /// Snapshot at the last save/load (for the "unsaved changes" marker).
    saved: Snapshot,
    /// A commit was requested; done once no mouse button is held.
    pending: Option<String>,
    /// `current != saved`, kept up to date (comparing whole scenes every frame is slow).
    dirty: bool,
    cache: SnapshotCache,
}

impl History {
    pub fn request_commit(&mut self, label: impl Into<String>) {
        self.pending = Some(label.into());
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn update_dirty(&mut self) {
        self.dirty = self.current != self.saved;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(Step::label)
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(Step::label)
    }

    pub fn undo_count(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_count(&self) -> usize {
        self.redo.len()
    }

    /// Bytes of scene text the undo / redo steps hold beyond the current
    /// snapshot (shared pieces counted once).
    pub fn memory_bytes(&self) -> usize {
        // Newest first on each stack, so neighbours follow each other.
        let scenes = self.undo.iter().rev().chain(self.redo.iter().rev()).filter_map(|s| match s {
            Step::Scene { snapshot, .. } => Some(snapshot),
            Step::File { .. } | Step::Action { .. } => None,
        });
        snap::held_bytes(scenes, &self.current)
    }
}

fn editing(world: &World) -> bool {
    world.resource::<EditorState>().mode.is_standalone()
        && *world.resource::<State<SimulationState>>().get() == SimulationState::Editing
}

/// The scene's snapshot, re-serializing only what changed since the last one.
pub fn snapshot(world: &mut World) -> Result<Snapshot, String> {
    // Edits inside prefab instances become their overrides first.
    editor_runtime::prefab_overrides::refresh(world);
    let mut cache = std::mem::take(&mut world.resource_mut::<History>().cache);
    let result = snap::snapshot(world, &mut cache);
    world.resource_mut::<History>().cache = cache;
    let snapshot = result?;
    if std::env::var_os("BEVY_EDITOR_VERIFY_SNAPSHOTS").is_some() {
        let full = save_scene_to_string(world)?;
        let text = snapshot.text();
        if full != text {
            error!("snapshot cache mismatch ({} vs {} bytes); using the full snapshot", text.len(), full.len());
            world.resource_mut::<History>().cache.clear();
            return Ok(Snapshot::from_text(&full));
        }
    }
    Ok(snapshot)
}

/// The next snapshot serializes every object again: the types behind the
/// scene's components were replaced (the game's code was loaded again), which
/// no change tick shows.
pub fn forget_cache(world: &mut World) {
    world.resource_mut::<History>().cache.clear();
}

/// Forget history and mark the current scene as saved.
pub fn reset(world: &mut World) {
    world.resource_mut::<History>().cache.clear();
    let snap = snapshot(world).unwrap_or_default();
    let mut h = world.resource_mut::<History>();
    h.undo.clear();
    h.redo.clear();
    h.current = snap.clone();
    h.saved = snap;
    h.pending = None;
    h.update_dirty();
}

pub fn mark_saved(world: &mut World) {
    let snap = snapshot(world).unwrap_or_default();
    mark_saved_as(world, snap);
}

/// Mark `snap` (the scene as just written to its file) as the saved state.
pub fn mark_saved_as(world: &mut World, snap: Snapshot) {
    let mut h = world.resource_mut::<History>();
    h.current = snap.clone();
    h.saved = snap;
    h.update_dirty();
}

/// Take a snapshot now; pushes an undo step if the scene changed. While the
/// Animation window previews a clip, the step is made without the preview's
/// values (and, recording, the change becomes keys: `anim_preview::commit`).
pub fn commit(world: &mut World, label: &str) {
    crate::anim_preview::commit(world, label, commit_scene);
}

fn commit_scene(world: &mut World, label: &str) {
    world.resource_mut::<History>().pending = None;
    if !editing(world) {
        return;
    }
    let snap = match snapshot(world) {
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
    if std::env::var_os("BEVY_EDITOR_DEBUG_HISTORY").is_some() {
        log_first_change(label, &h.current.text(), &snap.text());
    }
    let prev = std::mem::replace(&mut h.current, snap);
    h.push(Step::Scene { label: label.to_string(), snapshot: prev });
    h.update_dirty();
    drop(h);
    // Prefab Mode with Auto Save: the prefab file follows the edit.
    crate::prefab_mode::after_commit(world);
}

/// `BEVY_EDITOR_DEBUG_HISTORY=1`: log where the scene text of a new undo
/// step first differs (for "why is the scene modified?").
fn log_first_change(label: &str, before: &str, after: &str) {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let at = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    let from = at.saturating_sub(4);
    info!(
        "undo step '{label}': first change at line {at}\n--- before\n{}\n--- after\n{}",
        a[from..(at + 4).min(a.len())].join("\n"),
        b[from..(at + 4).min(b.len())].join("\n")
    );
}

impl History {
    fn push(&mut self, step: Step) {
        self.undo.push(step);
        if self.undo.len() > MAX_HISTORY {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
}

/// Record an asset file the editor just wrote (`before` -> `after`) as an
/// undo step, in order with the scene edits.
pub fn push_file_step(world: &mut World, label: &str, rel: &str, before: String, after: String) {
    world.resource_mut::<History>().push(Step::File { label: label.to_string(), rel: rel.to_string(), before, after });
}

/// Record an edit of data outside the scene (a terrain stroke) as one undo
/// step, after any scene edit still waiting for its commit.
pub fn push_action(world: &mut World, label: &str, action: Box<dyn UndoAction>) {
    if world.resource::<History>().pending.is_some() {
        commit(world, "edit");
    }
    world.resource_mut::<History>().push(Step::Action { label: label.to_string(), action });
}

/// Write an asset file for undo / redo and show the change at once.
fn write_asset_file(world: &mut World, rel: &str, text: &str) -> Result<(), String> {
    let root = crate::project_ops::assets_dir(world)?;
    std::fs::write(root.join(rel), text).map_err(|e| format!("could not write {rel}: {e}"))?;
    crate::material_ops::file_restored(world, rel, text);
    crate::animator_ops::file_restored(world, rel, text);
    crate::mixer_ops::file_restored(world, rel, text);
    crate::anim_clip_ops::file_restored(world, rel, text);
    Ok(())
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

/// Last: fold data that systems derived from files (script parameter lists
/// filled from `param(..)` declarations, see `DerivedDataChanges`) into the
/// current state without an undo step. A clean scene stays clean, so opening a
/// scene, or Play then Stop, does not mark it modified.
pub fn absorb_derived_changes(world: &mut World, mut seen: Local<u64>) {
    let Some(count) = world.get_resource::<editor_runtime::DerivedDataChanges>().map(|c| c.0) else { return };
    if count == *seen {
        return;
    }
    // A user edit in progress: its own commit will include the derived data.
    if !editing(world) || world.resource::<History>().pending.is_some() {
        *seen = count;
        return;
    }
    *seen = count;
    rebase(world);
}

/// The live scene becomes the current state without an undo step, and an
/// unmodified scene stays unmodified: derived data was filled in, or Stop
/// re-created objects the game despawned (the same scene, with new ids).
pub fn rebase(world: &mut World) {
    crate::anim_preview::around(world, rebase_scene);
}

fn rebase_scene(world: &mut World) {
    let Ok(snap) = snapshot(world) else { return };
    let mut h = world.resource_mut::<History>();
    if snap == h.current {
        return;
    }
    let was_clean = !h.dirty;
    h.current = snap.clone();
    if was_clean {
        h.saved = snap;
    }
    h.update_dirty();
}

/// Make the scene equal to a snapshot: only the entities that differ when that
/// is enough, else the whole scene. Returns snapshot ids -> live entities.
pub fn restore(world: &mut World, snapshot: &str) -> Result<bevy::ecs::entity::EntityHashMap<Entity>, String> {
    let mut cache = std::mem::take(&mut world.resource_mut::<History>().cache);
    let partial = snap::restore_changed(world, snapshot, &mut cache);
    world.resource_mut::<History>().cache = cache;
    match partial? {
        Some(map) => Ok(map),
        None => restore_snapshot(world, snapshot),
    }
}

/// Restore `snap`; returns the scene's snapshot afterwards (the same, unless
/// re-created entities got new ids).
fn apply_snapshot(world: &mut World, snap: &Snapshot) -> Result<Snapshot, String> {
    let map = restore(world, &snap.text())?;
    let mut sel = world.resource::<Selection>().clone();
    sel.entities = sel.entities.iter().filter_map(|e| map.get(e).copied()).collect();
    *world.resource_mut::<Selection>() = sel;
    if map.iter().any(|(a, b)| a != b) { snapshot(world) } else { Ok(snap.clone()) }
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
    apply_snapshot(world, &Snapshot::from_text(text))?;
    commit(world, label);
    mark_saved(world);
    Ok(())
}

/// Undo the last step (a clip being previewed is taken off the scene first
/// and sampled again after).
pub fn undo(world: &mut World) -> Result<String, String> {
    crate::anim_preview::around(world, undo_step)
}

fn undo_step(world: &mut World) -> Result<String, String> {
    if !editing(world) {
        return Err("undo is only available while editing".into());
    }
    // Flush an in-progress edit first so it can be undone.
    if world.resource::<History>().pending.is_some() {
        commit(world, "edit");
    }
    crate::material_ops::flush_now(world);
    crate::animator_ops::flush_now(world);
    crate::mixer_ops::flush_now(world);
    let Some(step) = world.resource_mut::<History>().undo.pop() else {
        return Err("nothing to undo".into());
    };
    let (label, snap) = match step {
        Step::Scene { label, snapshot } => (label, snapshot),
        Step::File { label, rel, before, after } => {
            write_asset_file(world, &rel, &before)?;
            let out = label.clone();
            world.resource_mut::<History>().redo.push(Step::File { label, rel, before, after });
            return Ok(out);
        }
        Step::Action { label, action } => {
            let result = action.undo(world);
            let out = label.clone();
            world.resource_mut::<History>().redo.push(Step::Action { label, action });
            return result.map(|_| out);
        }
    };
    let current = world.resource::<History>().current.clone();
    let back_to_saved = world.resource::<History>().saved == snap;
    let now = apply_snapshot(world, &snap)?;
    let mut h = world.resource_mut::<History>();
    h.redo.push(Step::Scene { label: label.clone(), snapshot: current });
    // Re-created objects get new ids, so the text can differ from the saved
    // snapshot although the scene is the saved one (undoing a delete).
    if back_to_saved {
        h.saved = now.clone();
    }
    h.current = now;
    h.update_dirty();
    drop(h);
    crate::prefab_mode::after_commit(world);
    Ok(label)
}

pub fn redo(world: &mut World) -> Result<String, String> {
    crate::anim_preview::around(world, redo_step)
}

fn redo_step(world: &mut World) -> Result<String, String> {
    if !editing(world) {
        return Err("redo is only available while editing".into());
    }
    let Some(step) = world.resource_mut::<History>().redo.pop() else {
        return Err("nothing to redo".into());
    };
    let (label, snap) = match step {
        Step::Scene { label, snapshot } => (label, snapshot),
        Step::File { label, rel, before, after } => {
            write_asset_file(world, &rel, &after)?;
            let out = label.clone();
            world.resource_mut::<History>().undo.push(Step::File { label, rel, before, after });
            return Ok(out);
        }
        Step::Action { label, action } => {
            let result = action.redo(world);
            let out = label.clone();
            world.resource_mut::<History>().undo.push(Step::Action { label, action });
            return result.map(|_| out);
        }
    };
    let current = world.resource::<History>().current.clone();
    let back_to_saved = world.resource::<History>().saved == snap;
    let now = apply_snapshot(world, &snap)?;
    let mut h = world.resource_mut::<History>();
    h.undo.push(Step::Scene { label: label.clone(), snapshot: current });
    if back_to_saved {
        h.saved = now.clone();
    }
    h.current = now;
    h.update_dirty();
    drop(h);
    crate::prefab_mode::after_commit(world);
    Ok(label)
}
