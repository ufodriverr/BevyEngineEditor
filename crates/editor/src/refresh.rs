//! Files other programs may have changed, re-read at moments that mean
//! something (Unity's Auto Refresh), not on a timer:
//!
//! - the editor window gets focus back (the user was in another program);
//! - Stop (focus that came back during Play waits until then, as Unity
//!   doesn't refresh while playing);
//! - `editor.refresh` (an LLM that wrote a file with its own tools).
//!
//! What is re-read: `project.ron` and the file open in the Code tab. A file
//! the editor saves itself is adopted where it saves it. Assets loaded through
//! Bevy (models, textures, prefabs, shaders) reload through Bevy's file
//! watcher, which the OS notifies.

use bevy::prelude::*;
use bevy::window::WindowFocused;
use editor_runtime::SimulationState;
use serde_json::{Value, json};

/// Re-read what other programs may have changed. Returns the project
/// settings that changed.
pub fn refresh(world: &mut World) -> Vec<&'static str> {
    crate::ui::request(world, crate::ui::UiRequest::RecheckOpenFile);
    crate::project_settings::reload_from_disk(world)
}

/// The editor window got focus back: refresh, unless the game is running
/// (then Stop does it).
pub fn refresh_on_focus(mut focus: MessageReader<WindowFocused>, sim: Option<Res<State<SimulationState>>>, mut commands: Commands) {
    let regained = focus.read().any(|f| f.focused);
    let playing = sim.is_some_and(|s| *s.get() != SimulationState::Editing);
    if regained && !playing {
        commands.queue(|world: &mut World| {
            refresh(world);
        });
    }
}

/// `editor.refresh`.
pub fn m_refresh(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    let changed = refresh(world);
    Ok(json!({ "project_settings_changed": changed }))
}
