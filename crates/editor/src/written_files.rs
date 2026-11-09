//! What the editor last wrote to an asset file it edits in place (Animator
//! Controllers, Avatar Masks).
//!
//! A save writes the file and puts the new value in the loaded asset at once.
//! The file watcher then reloads the file, but a reload that read the file
//! just *before* the save finishes after it (Bevy applies it in `PreUpdate`
//! and reports it in `PostUpdate`), and would bring the old content back
//! until the next reload: the Inspector, the Animator window or an API call
//! in between would see the edit gone. The editor knows what it wrote, so
//! reads prefer that ([`written`]), and when a reload of such a file is
//! reported the asset gets the written value back. A file changed, replaced
//! or deleted outside the editor (its modified time or size no longer the
//! ones after the write) no longer counts, and the reload wins, as in Unity.

use std::collections::HashMap;
use std::path::Path;
use std::time::SystemTime;

use bevy::asset::AssetEventSystems;
use bevy::prelude::*;

use crate::state::EditorState;

/// An asset file type the editor edits in place: the value a save puts in
/// the loaded asset.
pub trait EditedFile: Asset {
    type Value: Clone + PartialEq + Send + Sync + 'static;
    fn value(&self) -> &Self::Value;
    fn value_mut(&mut self) -> &mut Self::Value;
}

impl EditedFile for editor_runtime::animator::AnimatorControllerAsset {
    type Value = editor_runtime::animator::AnimatorController;
    fn value(&self) -> &Self::Value {
        &self.0
    }
    fn value_mut(&mut self) -> &mut Self::Value {
        &mut self.0
    }
}

impl EditedFile for editor_runtime::animator::AvatarMaskAsset {
    type Value = editor_runtime::animator::AvatarMask;
    fn value(&self) -> &Self::Value {
        &self.0
    }
    fn value_mut(&mut self) -> &mut Self::Value {
        &mut self.0
    }
}

struct Written<A: EditedFile> {
    value: A::Value,
    handle: Handle<A>,
    /// The file's modified time and size right after the write.
    stamp: (SystemTime, u64),
}

/// A file's modified time and size (None: it is gone).
fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// assets-relative path (forward slashes) -> what the editor wrote there last.
#[derive(Resource)]
pub struct WrittenFiles<A: EditedFile> {
    files: HashMap<String, Written<A>>,
}

impl<A: EditedFile> Default for WrittenFiles<A> {
    fn default() -> Self {
        Self { files: HashMap::new() }
    }
}

/// The editor just wrote `value` to the file `rel` (assets-relative), loaded as `handle`.
pub fn record<A: EditedFile>(world: &mut World, rel: &str, handle: Handle<A>, value: A::Value) {
    let Some(stamp) = world.resource::<EditorState>().mode.assets_dir().and_then(|root| stamp(&root.join(rel))) else { return };
    world.get_resource_or_insert_with(WrittenFiles::<A>::default).files.insert(rel.to_string(), Written { value, handle, stamp });
}

/// What the editor last wrote to `rel`, while the file is still as written.
pub fn written<A: EditedFile>(world: &World, rel: &str) -> Option<A::Value> {
    let w = world.get_resource::<WrittenFiles<A>>()?.files.get(rel)?;
    let root = world.resource::<EditorState>().mode.assets_dir()?;
    (stamp(&root.join(rel)) == Some(w.stamp)).then(|| w.value.clone())
}

pub fn plugin<A: EditedFile>(app: &mut App) {
    app.init_resource::<WrittenFiles<A>>().add_systems(PostUpdate, keep_written::<A>.after(AssetEventSystems));
}

/// A reload of a file the editor wrote was reported: if the file is still as
/// written, the asset gets the written value back (a reload that read the
/// file before the save); else it was changed outside the editor and the
/// record goes.
fn keep_written<A: EditedFile>(
    mut events: MessageReader<AssetEvent<A>>,
    mut written: ResMut<WrittenFiles<A>>,
    mut assets: ResMut<Assets<A>>,
    state: Res<EditorState>,
) {
    let reloaded: Vec<AssetId<A>> = events
        .read()
        .filter_map(|e| match e {
            AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } => Some(*id),
            _ => None,
        })
        .collect();
    if reloaded.is_empty() || written.files.is_empty() {
        return;
    }
    let Some(root) = state.mode.assets_dir() else { return };
    written.files.retain(|rel, w| {
        if !reloaded.contains(&w.handle.id()) {
            return true;
        }
        if stamp(&root.join(rel)) != Some(w.stamp) {
            return false;
        }
        // Only when it differs: setting it reports another change.
        if assets.get(&w.handle).is_some_and(|a| *a.value() != w.value)
            && let Some(mut a) = assets.get_mut(&w.handle)
        {
            *a.value_mut() = w.value.clone();
        }
        true
    });
}
