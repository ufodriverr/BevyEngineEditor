//! Editor session: the editor camera and the last open scene are restored on
//! the next start (like Unity reopening where you left off). The panel layout
//! is not saved (egui_dock's serde feature would change Bevy's dependency
//! features and force a full Bevy rebuild).
//!
//! Standalone: `<project>/.editor/session.ron`. Attached: a file per game
//! working directory under the user config folder
//! (`%APPDATA%/BevyEditor/sessions/` on Windows, `~/.config/BevyEditor/` elsewhere),
//! so nothing is written into the game's folder.

use std::path::PathBuf;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::camera::EditorCamera;
use crate::state::{EditorMode, EditorState};

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Session {
    version: u32,
    camera: Option<CameraPose>,
    /// Scene file relative to the assets folder (standalone).
    scene: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
struct CameraPose {
    pivot: [f32; 3],
    distance: f32,
    yaw: f32,
    pitch: f32,
    fly_speed: f32,
}

/// What was restored at startup (used to skip the automatic "frame scene").
#[derive(Resource, Default)]
pub struct SessionState {
    pub restored_camera: bool,
    last_saved: String,
    last_check: f64,
}

pub fn session_path(state: &EditorState) -> Option<PathBuf> {
    match &state.mode {
        EditorMode::Standalone { project_dir, .. } => Some(project_dir.join(".editor").join("session.ron")),
        EditorMode::Attached => {
            let base = std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
            let cwd = std::env::current_dir().ok()?;
            let key: String = cwd
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '_' })
                .collect();
            Some(base.join("BevyEditor").join("sessions").join(format!("{key}.ron")))
        }
    }
}

fn load(state: &EditorState) -> Option<Session> {
    let text = std::fs::read_to_string(session_path(state)?).ok()?;
    match ron::from_str::<Session>(&text) {
        Ok(s) if s.version == VERSION => Some(s),
        Ok(_) => None,
        Err(e) => {
            warn!("ignoring unreadable editor session: {e}");
            None
        }
    }
}

/// The scene to open at startup instead of the project's startup scene.
pub fn last_scene(world: &World) -> Option<PathBuf> {
    let state = world.resource::<EditorState>();
    let rel = load(state)?.scene?;
    let EditorMode::Standalone { project_dir, .. } = &state.mode else { return None };
    let path = editor_runtime::project::assets_dir(project_dir).join(rel);
    path.exists().then_some(path)
}

/// PostStartup (after the editor camera exists): restore the camera.
pub fn restore_session(world: &mut World) {
    let Some(session) = load(world.resource::<EditorState>()) else { return };
    if let Some(pose) = session.camera {
        let mut q = world.query::<&mut EditorCamera>();
        for mut cam in q.iter_mut(world) {
            cam.pivot = Vec3::from_array(pose.pivot);
            cam.distance = pose.distance.max(0.05);
            cam.yaw = pose.yaw;
            cam.pitch = pose.pitch;
            cam.fly_speed = pose.fly_speed;
        }
        world.get_resource_or_insert_with(SessionState::default).restored_camera = true;
        crate::project_ops::cancel_pending_frame(world);
    }
}

fn snapshot(world: &mut World) -> Option<String> {
    let state = world.resource::<EditorState>();
    let scene = match (&state.mode, &state.scene_path) {
        (EditorMode::Standalone { project_dir, .. }, Some(p)) => p
            .strip_prefix(editor_runtime::project::assets_dir(project_dir))
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/")),
        _ => None,
    };
    let camera = world.query::<&EditorCamera>().iter(world).next().map(|c| CameraPose {
        pivot: c.pivot.to_array(),
        distance: c.distance,
        yaw: c.yaw,
        pitch: c.pitch,
        fly_speed: c.fly_speed,
    });
    let session = Session { version: VERSION, camera, scene };
    ron::ser::to_string_pretty(&session, ron::ser::PrettyConfig::default()).ok()
}

fn write(world: &mut World, force: bool) {
    let Some(text) = snapshot(world) else { return };
    let Some(path) = session_path(world.resource::<EditorState>()) else { return };
    let mut st = world.get_resource_or_insert_with(SessionState::default);
    if !force && st.last_saved == text {
        return;
    }
    st.last_saved = text.clone();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, text) {
        warn!("could not save editor session to {}: {e}", path.display());
    }
}

/// Last: save every few seconds when something changed, and on exit.
pub fn save_session(world: &mut World) {
    let exiting = !world.resource::<Messages<AppExit>>().is_empty();
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let due = {
        let st = world.get_resource_or_insert_with(SessionState::default);
        now - st.last_check > 5.0
    };
    if !(exiting || due) {
        return;
    }
    world.resource_mut::<SessionState>().last_check = now;
    write(world, exiting);
}
