//! Custom inspector widgets registered into bevy-inspector-egui.

use std::any::{Any, TypeId};

use bevy::prelude::*;
use bevy::reflect::PartialReflect;
use bevy_egui::egui;
use bevy_inspector_egui::inspector_egui_impls::InspectorEguiImpl;
use bevy_inspector_egui::reflect_inspector::{InspectorUi, ProjectorReflect};

/// Text fields inside inspector grids otherwise shrink to the column width of
/// the previous frame and never grow (paths showed as "mode", "prefal"…).
const MIN_TEXT_WIDTH: f32 = 180.0;

fn text_edit(ui: &mut egui::Ui, s: &mut String) -> egui::Response {
    let width = ui.available_width().max(MIN_TEXT_WIDTH);
    let edit = if s.contains('\n') { egui::TextEdit::multiline(s) } else { egui::TextEdit::singleline(s) };
    ui.add(edit.min_size(egui::vec2(MIN_TEXT_WIDTH, 0.0)).desired_width(width))
}

fn string_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, _: egui::Id, _: InspectorUi<'_, '_>) -> bool {
    match value.downcast_mut::<String>() {
        Some(s) => text_edit(ui, s).changed(),
        None => false,
    }
}

fn string_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, _: egui::Id, _: InspectorUi<'_, '_>) {
    if let Some(s) = value.downcast_ref::<String>() {
        let mut copy = s.clone();
        ui.add_enabled_ui(false, |ui| text_edit(ui, &mut copy));
    }
}

fn string_many(
    ui: &mut egui::Ui,
    _: &dyn Any,
    _: egui::Id,
    _: InspectorUi<'_, '_>,
    values: &mut [&mut dyn PartialReflect],
    projector: &dyn ProjectorReflect,
) -> bool {
    let Some(first) = values.first_mut() else { return false };
    let Some(mut text) = projector(*first).try_downcast_ref::<String>().cloned() else { return false };
    if !text_edit(ui, &mut text).changed() {
        return false;
    }
    for v in values.iter_mut() {
        if let Some(s) = projector(*v).try_downcast_mut::<String>() {
            *s = text.clone();
        }
    }
    true
}

/// Replace the default String widget. Call after `DefaultInspectorConfigPlugin`.
pub fn register(app: &mut App) {
    let registry = app.world().resource::<AppTypeRegistry>().clone();
    let mut registry = registry.write();
    match registry.get_mut(TypeId::of::<String>()) {
        Some(reg) => {
            reg.insert(InspectorEguiImpl::new(string_mut, string_readonly, string_many));
            debug!("custom String inspector widget registered");
        }
        None => warn!("String is not in the type registry; custom text widget not installed"),
    }
}
