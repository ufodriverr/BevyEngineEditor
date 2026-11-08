//! The Scatter brush in the Scene view: paint prefabs and models onto surfaces with random scale / rotation, erase with Shift (Unity's Prefab Brush / Polybrush scatter).
//! (Stub: the scatter agent fills this in.)

use bevy::prelude::*;
use bevy_egui::egui;

use super::SceneView;
use crate::ui::EditorUiState;

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView) -> bool {
    let _ = (ui, world, s, view);
    false
}
