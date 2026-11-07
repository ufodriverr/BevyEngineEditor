//! All runtime feature plugins in one place.
//!
//! The editor app and the standalone player both add [`GamePlugins`], so a
//! scene behaves the same in Play mode and in a built game. Feature crates
//! (scripting, shaders, physics, gameplay…) are registered here, one line each.

use std::path::PathBuf;

use bevy::app::PluginGroupBuilder;
use bevy::prelude::*;

pub struct GamePlugins {
    /// The project's assets folder (scripts, shaders… are loaded from here).
    pub assets_dir: PathBuf,
}

impl PluginGroup for GamePlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(editor_runtime::RuntimePlugin)
            .add(editor_scripting::ScriptingPlugin { assets_dir: self.assets_dir.clone() })
            .add(editor_shaders::ShadersPlugin)
            .add(editor_gameplay::GameplayPlugin { assets_dir: self.assets_dir.clone() })
            .add(editor_game_ui::GameUiPlugin)
            .add(UiScripts)
            .add(editor_physics::PhysicsPlugin)
    }
}

/// UI controls call their object's script: a button `on_click()`, a toggle
/// `on_value_changed(is_on)`, a slider `on_value_changed(value)`. (The UI
/// crate doesn't know about scripts; this joins the two.)
struct UiScripts;

impl Plugin for UiScripts {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, ui_events_to_scripts.before(editor_scripting::RunScripts));
    }
}

fn ui_events_to_scripts(mut events: MessageReader<editor_game_ui::UiEvent>, mut calls: MessageWriter<editor_scripting::ScriptCall>) {
    use editor_game_ui::UiEvent;
    for ev in events.read() {
        let (entity, function, args) = match *ev {
            UiEvent::Clicked { entity } => (entity, "on_click", vec![]),
            UiEvent::Toggled { entity, is_on } => (entity, "on_value_changed", vec![serde_json::json!(is_on)]),
            UiEvent::ValueChanged { entity, value } => (entity, "on_value_changed", vec![serde_json::json!(value)]),
        };
        calls.write(editor_scripting::ScriptCall { entity, function: function.into(), args });
    }
}
