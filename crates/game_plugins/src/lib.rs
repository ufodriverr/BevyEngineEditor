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
    /// Scripts reload when their file changes (the editor); a built game
    /// reads each once.
    pub hot_reload_scripts: bool,
}

impl PluginGroup for GamePlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(editor_runtime::RuntimePlugin)
            .add(editor_scripting::ScriptingPlugin { assets_dir: self.assets_dir.clone(), hot_reload: self.hot_reload_scripts })
            .add(editor_shaders::ShadersPlugin)
            .add(editor_gameplay::GameplayPlugin { assets_dir: self.assets_dir.clone() })
            .add(editor_game_ui::GameUiPlugin)
            .add(UiScripts)
            .add(editor_physics::PhysicsPlugin)
            .add(PhysicsScripts)
    }
}

/// A broken joint tells the scripts on its object: `on_joint_break(force)`
/// (Unity's OnJointBreak). The physics crate doesn't know about scripts.
struct PhysicsScripts;

impl Plugin for PhysicsScripts {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            joint_breaks_to_scripts.after(editor_physics::PhysicsSetupSystems::Apply).before(editor_scripting::RunScripts),
        );
    }
}

fn joint_breaks_to_scripts(
    mut broke: MessageReader<editor_physics::JointBroke>,
    mut calls: MessageWriter<editor_scripting::ScriptCall>,
) {
    for b in broke.read() {
        calls.write(editor_scripting::ScriptCall {
            entity: b.entity,
            function: "on_joint_break".into(),
            args: vec![serde_json::json!(b.force)],
        });
    }
}

/// UI controls call scripts: their own object's `on_click()` /
/// `on_value_changed(value)`, and the functions their event lists name.
/// (The UI crate doesn't know about scripts; this joins the two.)
struct UiScripts;

impl Plugin for UiScripts {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            ui_events_to_scripts.after(editor_game_ui::GameUiSystems::Events).before(editor_scripting::RunScripts),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn ui_events_to_scripts(
    mut events: MessageReader<editor_game_ui::UiEvent>,
    mut listed: MessageReader<editor_game_ui::UiCall>,
    mut calls: MessageWriter<editor_scripting::ScriptCall>,
    callbacks: Res<editor_game_ui::UiCallbacks>,
    scripted: Query<(), With<editor_scripting::Script>>,
    names: Query<&Name>,
    reported: Local<editor_runtime::report::ReportOnce>,
) {
    use editor_game_ui::{UiEvent, UiValue};
    use editor_runtime::report::object_label;
    // Functions the controls' event lists name (On Click, On Value Changed).
    for c in listed.read() {
        // A name neither a Rust #[ui_callback] (run by the UI crate) nor
        // the target's Rhai script takes is a mistake: said once.
        let label = |e: Entity| object_label(e, names.get(e).ok());
        if let Some(why) = callbacks.unknown_call(&c.function, &label(c.control), &label(c.entity), scripted.contains(c.entity)) {
            reported.error(why);
        }
        let args = match &c.value {
            Some(UiValue::Bool(b)) => vec![serde_json::json!(b)],
            Some(UiValue::Number(n)) => vec![serde_json::json!(n)],
            Some(UiValue::Text(t)) => vec![serde_json::json!(t)],
            Some(UiValue::Int(i)) => vec![serde_json::json!(i)],
            None => vec![],
        };
        calls.write(editor_scripting::ScriptCall { entity: c.entity, function: c.function.clone(), args });
    }
    for ev in events.read() {
        let (entity, function, args) = match ev {
            UiEvent::Clicked { entity } => (*entity, "on_click", vec![]),
            UiEvent::Toggled { entity, is_on } => (*entity, "on_value_changed", vec![serde_json::json!(is_on)]),
            UiEvent::ValueChanged { entity, value } => (*entity, "on_value_changed", vec![serde_json::json!(value)]),
            UiEvent::TextChanged { entity, text } => (*entity, "on_value_changed", vec![serde_json::json!(text)]),
            UiEvent::EndEdit { entity, text } => (*entity, "on_end_edit", vec![serde_json::json!(text)]),
            UiEvent::OptionChosen { entity, index } => (*entity, "on_value_changed", vec![serde_json::json!(index)]),
        };
        calls.write(editor_scripting::ScriptCall { entity, function: function.into(), args });
    }
}
