//! A file from the Assets panel dropped onto the Inspector while it shows an
//! object (Unity): the component the file belongs to is added and given the
//! file, or the one the object has gets it (`project_ops::inspector_drop`
//! says which, `project_ops::drop_asset_on_inspector` does it). While the
//! file is dragged over the panel, its outline and a line at the bottom say
//! whether it takes the file and what the drop will do.

use bevy::prelude::*;
use bevy_egui::egui;

use crate::ui::EditorUiState;
use crate::state::Selection;
use crate::ui::assets::{AssetPayload, ScriptPayload};

/// The outline of a panel that takes the dragged file.
const ACCEPT: egui::Color32 = egui::Color32::from_rgb(90, 170, 255);
/// The outline of a panel that refuses it.
const REFUSE: egui::Color32 = egui::Color32::from_rgb(230, 110, 110);

/// After the Inspector drew (`panel`: its area): a file the pointer releases
/// over it goes onto the shown object, unless a field in it took the file
/// already (an object field drops it there).
pub(super) fn asset_drop(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, panel: egui::Rect) {
    if egui::DragAndDrop::has_payload_of_type::<ScriptPayload>(ui.ctx()) {
        script_drop(ui, world, s, panel);
        return;
    }
    let Some(file) = egui::DragAndDrop::payload::<AssetPayload>(ui.ctx()) else { return };
    let Some(target) = world.resource::<Selection>().primary().filter(|e| world.get_entity(*e).is_ok()) else { return };
    if !ui.rect_contains_pointer(panel) {
        return;
    }
    let plan = crate::project_ops::inspector_drop(world, target, &file.relative);
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        let rel = file.relative.clone();
        match plan {
            Ok(_) => s.queue(move |w| crate::project_ops::drop_asset_on_inspector(w, target, &rel)),
            Err(why) => s.queue(move |w| crate::state::set_status(w, why)),
        }
        return;
    }
    show_plan(ui, panel, plan);
}

/// A Rust script from the Assets panel's Scripts root over the Inspector:
/// dropped, the components its file defines are added to the shown object
/// (`script_files::add_script_components`); while dragged, the outline and
/// the bottom line say what the drop will do, or why it can't (no component
/// in the file, the code not compiled into this editor yet).
fn script_drop(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, panel: egui::Rect) {
    let Some(file) = egui::DragAndDrop::payload::<ScriptPayload>(ui.ctx()) else { return };
    let Some(target) = world.resource::<Selection>().primary().filter(|e| world.get_entity(*e).is_ok()) else { return };
    if !ui.rect_contains_pointer(panel) {
        return;
    }
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        let path = file.file.clone();
        // It says why in the status bar when nothing can be added.
        s.queue(move |w| crate::script_files::add_script_components(w, target, &path));
        return;
    }
    let plan = crate::script_files::script_drop(world, target, &file.file).map(|(what, _)| what);
    show_plan(ui, panel, plan);
}

/// The panel's outline and bottom line while a file is dragged over it.
fn show_plan(ui: &mut egui::Ui, panel: egui::Rect, plan: Result<String, String>) {
    let (color, text) = match &plan {
        Ok(what) => (ACCEPT, format!("Drop: {what}")),
        Err(why) => (REFUSE, format!("Can't drop here: {why}")),
    };
    let painter = ui.painter().with_clip_rect(panel);
    painter.rect_stroke(panel.shrink(1.0), 4.0, egui::Stroke::new(2.0f32, color), egui::StrokeKind::Inside);
    let galley = painter.layout(text, egui::FontId::proportional(12.0), color, (panel.width() - 16.0).max(40.0));
    let at = egui::pos2(panel.center().x - galley.size().x / 2.0, panel.bottom() - galley.size().y - 8.0);
    let back = egui::Rect::from_min_size(at, galley.size()).expand(4.0);
    painter.rect_filled(back, 3.0, egui::Color32::from_black_alpha(200));
    painter.galley(at, galley, color);
}
