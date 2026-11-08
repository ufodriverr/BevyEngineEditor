//! The Terrain brush in the Scene view: raise / lower, set height, smooth, paint texture layers (Unity's Terrain tools).
//! (Stub: the terrain agent fills this in.)

use bevy::prelude::*;
use bevy_egui::egui;

use super::SceneView;
use crate::ui::EditorUiState;

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView, terrain: Entity) -> bool {
    let _ = (ui, world, s, view, terrain);
    false
}
