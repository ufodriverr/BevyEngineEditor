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
            .add(editor_physics::PhysicsPlugin)
    }
}
