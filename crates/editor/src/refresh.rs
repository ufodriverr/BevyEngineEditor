//! Re-read everything other programs may have changed: project.ron, the
//! open scene's file, the Code tab's file and the Assets listing.
//!
//! The editor normally knows from the OS which files changed
//! (`file_watch.rs`). While the game plays those changes wait and Stop calls
//! [`refresh`]; `editor.refresh` does it by hand (a folder the OS doesn't
//! report, such as some network drives).

use bevy::prelude::*;
use serde_json::{Value, json};

/// Re-read what other programs may have changed. Returns the project
/// settings that changed.
pub fn refresh(world: &mut World) -> Vec<&'static str> {
    crate::ui::request(world, crate::ui::UiRequest::Recheck);
    crate::scene_watch::check(world);
    crate::project_settings::reload_from_disk(world)
}

/// `editor.refresh`. Also imports FBX models whose GLB is missing or stale
/// (the watcher reimports them otherwise, also while playing).
pub fn m_refresh(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    crate::model_import::prepare_all(world);
    let changed = refresh(world);
    Ok(json!({ "project_settings_changed": changed }))
}
