//! Spline editing in the Scene view: add, move and delete knots, drag tangents (Unity's Spline tool).
//! (Stub: the spline agent fills this in.)

use bevy::prelude::*;
use bevy_egui::egui;

use super::SceneView;
use crate::ui::EditorUiState;

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView, spline: Entity) -> bool {
    let _ = (ui, world, s, view, spline);
    false
}
