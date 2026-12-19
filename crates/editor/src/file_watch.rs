//! The editor knows which project files changed: the OS tells it (notify,
//! the watcher Bevy's asset hot reload uses too), instead of the editor
//! re-reading files and folders on a timer.
//!
//! One recursive watch on the project folder (project.ron, assets/, a game's
//! own code); build output, `.git` and the editor's own `.editor/` are left
//! out. Changes arrive debounced (200 ms) on a channel, and [`dispatch`]
//! hands them to what shows those files:
//! - project.ron: adopted (`project_settings::files_changed`);
//! - the open scene's file: reloaded, or asked about when it has unsaved
//!   edits (`scene_watch::files_changed`);
//! - the Code tab's open file and the Assets panel's listing
//!   (`UiRequest::FilesChanged`);
//! - FBX models, their sidecars and the textures they read: reimported
//!   (`model_import::files_changed`).
//!
//! While the game plays they wait: Stop re-reads all of them (`refresh.rs`).
//! Loaded assets (models, textures, prefabs, shaders) reload through Bevy's
//! own watcher.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use bevy::prelude::*;
use editor_runtime::SimulationState;
use notify_debouncer_full::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};

use crate::state::{EditorMode, EditorState};

/// The watch on the project folder and the changes it reported.
#[derive(Resource)]
pub struct FileWatch {
    _debouncer: Mutex<Debouncer<RecommendedWatcher, RecommendedCache>>,
    changes: Mutex<mpsc::Receiver<PathBuf>>,
}

/// Folders whose changes mean nothing to the editor (build output, git, the
/// editor's own session, the FBX import cache).
const IGNORED: [&str; 6] = [".git", ".editor", ".cache", "target", "target-physics", "build"];

fn ignored(path: &Path, root: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components().any(|c| matches!(c, Component::Normal(n) if IGNORED.iter().any(|i| n == *i)))
}

/// Watch `project_dir`. None (with a warning) when the OS refuses: then
/// files are re-read on Stop and on `editor.refresh` only.
pub fn start(project_dir: &Path) -> Option<FileWatch> {
    let (tx, rx) = mpsc::channel();
    let root = project_dir.to_path_buf();
    let handler = move |result: DebounceEventResult| {
        let Ok(events) = result else { return };
        for event in events {
            // Linux reports files being opened and read too: a compiler
            // reading the sources is not a change.
            if event.kind.is_access() {
                continue;
            }
            for path in &event.paths {
                if !ignored(path, &root) {
                    let _ = tx.send(path.clone());
                }
            }
        }
    };
    let fallback = "files other programs change are read on Stop and editor.refresh";
    let mut debouncer = match new_debouncer(Duration::from_millis(200), None, handler) {
        Ok(d) => d,
        Err(e) => {
            warn!("Could not watch the project folder ({e}): {fallback}");
            return None;
        }
    };
    if let Err(e) = debouncer.watch(project_dir, RecursiveMode::Recursive) {
        warn!("Could not watch {} ({e}): {fallback}", project_dir.display());
        return None;
    }
    Some(FileWatch { _debouncer: Mutex::new(debouncer), changes: Mutex::new(rx) })
}

/// Startup (standalone): watch the project folder.
pub fn setup(mut commands: Commands, state: Res<EditorState>) {
    if let EditorMode::Standalone { project_dir, .. } = &state.mode
        && let Some(watch) = start(project_dir)
    {
        commands.insert_resource(watch);
    }
}

/// EditorUpdate: hand what the OS reported to what shows those files (an
/// empty channel costs nothing; the OS, not a timer, fills it).
pub fn dispatch(world: &mut World) {
    let Some(watch) = world.get_resource::<FileWatch>() else { return };
    let mut changed: Vec<PathBuf> = watch.changes.lock().map(|rx| rx.try_iter().collect()).unwrap_or_default();
    if changed.is_empty() {
        return;
    }
    // Errors of saved files go now, also while playing.
    crate::code_errors::files_changed(world);
    // The project's Rust code: compiled now, or when Play stops.
    crate::game_build::files_changed(world, &changed);
    crate::quick_search::files_changed(world);
    crate::animator_ops::files_changed(world);
    crate::presets::files_changed(world, &changed);
    // Audio Mixers came, went or changed (also while playing: a new one is loaded).
    crate::mixer_ops::files_changed(world, &changed);
    // Changed FBX files reimport now, also while playing (Bevy's watcher
    // then reloads the GLB, as for any model).
    crate::model_import::files_changed(world, &changed);
    // The game's Rust sources: built in the background, also while playing
    // (the new code is loaded when Play stops).
    crate::hot_reload::files_changed(world, &changed);
    // While the game plays, Stop re-reads everything (refresh.rs).
    let playing = world.get_resource::<State<SimulationState>>().is_some_and(|s| *s.get() != SimulationState::Editing);
    if playing {
        return;
    }
    changed.sort();
    changed.dedup();
    crate::project_settings::files_changed(world, &changed);
    crate::scene_watch::files_changed(world, &changed);
    crate::ui::request(world, crate::ui::UiRequest::FilesChanged(changed));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_output_and_session_are_ignored() {
        let root = Path::new("C:/p");
        assert!(ignored(Path::new("C:/p/target/debug/x.rlib"), root));
        assert!(ignored(Path::new("C:/p/.editor/session.ron"), root));
        assert!(ignored(Path::new("C:/p/.git/index"), root));
        assert!(ignored(Path::new("C:/p/.cache/fbx/0123/model.glb.tmp"), root));
        assert!(!ignored(Path::new("C:/p/project.ron"), root));
        assert!(!ignored(Path::new("C:/p/assets/scripts/spinner.rhai"), root));
        // Only whole folder names count.
        assert!(!ignored(Path::new("C:/p/assets/targets/a.png"), root));
    }
}
