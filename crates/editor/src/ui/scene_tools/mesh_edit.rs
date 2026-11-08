//! Mesh element editing in the Scene view: vertex / edge / face selection, move, extrude (Unity's ProBuilder).
//! (Stub: the mesh agent fills this in.)

use bevy::prelude::*;
use bevy_egui::egui;

use super::SceneView;
use crate::ui::EditorUiState;

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView, mesh: Entity) -> bool {
    let _ = (ui, world, s, view, mesh);
    false
}
