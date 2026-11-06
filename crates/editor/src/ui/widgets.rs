//! Custom inspector widgets registered into bevy-inspector-egui.

use std::any::{Any, TypeId};

use bevy::prelude::*;
use bevy::reflect::PartialReflect;
use bevy_egui::egui;
use bevy_inspector_egui::inspector_egui_impls::InspectorEguiImpl;
use bevy_inspector_egui::reflect_inspector::{InspectorUi, ProjectorReflect};
use editor_runtime::{ParamValue, ScriptParams};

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

/// Script parameters: one row per `param("name", default)`, like Unity's
/// serialized fields (no add/remove: the script source decides the list).
fn params_ui(ui: &mut egui::Ui, params: &mut ScriptParams, id: egui::Id) -> bool {
    if params.0.is_empty() {
        ui.weak("none: declare one with param(\"speed\", 3.0) in the script");
        return false;
    }
    let mut changed = false;
    egui::Grid::new(id.with("script_params")).num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
        for p in &mut params.0 {
            ui.label(&p.name);
            changed |= match &mut p.value {
                ParamValue::Number(n) => ui.add(egui::DragValue::new(n).speed(0.05)).changed(),
                ParamValue::Bool(b) => ui.checkbox(b, "").changed(),
                ParamValue::Text(s) => text_edit(ui, s).changed(),
                ParamValue::Vec3(v) => {
                    ui.horizontal(|ui| {
                        let mut c = false;
                        for (label, a) in [("X", &mut v.x), ("Y", &mut v.y), ("Z", &mut v.z)] {
                            ui.label(label);
                            c |= ui.add(egui::DragValue::new(a).speed(0.05)).changed();
                        }
                        c
                    })
                    .inner
                }
            };
            ui.end_row();
        }
    });
    changed
}

fn params_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) -> bool {
    value.downcast_mut::<ScriptParams>().is_some_and(|p| params_ui(ui, p, id))
}

fn params_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) {
    if let Some(p) = value.downcast_ref::<ScriptParams>() {
        let mut copy = p.clone();
        ui.add_enabled_ui(false, |ui| params_ui(ui, &mut copy, id));
    }
}

fn params_many(
    ui: &mut egui::Ui,
    _: &dyn Any,
    _: egui::Id,
    _: InspectorUi<'_, '_>,
    _: &mut [&mut dyn PartialReflect],
    _: &dyn ProjectorReflect,
) -> bool {
    ui.weak("select one object to edit script parameters");
    false
}

/// Replace the default String widget and add the script-parameter widget.
/// Call after `DefaultInspectorConfigPlugin`.
pub fn register(app: &mut App) {
    let registry = app.world().resource::<AppTypeRegistry>().clone();
    let mut registry = registry.write();
    // Registered by the scripting plugin, if the app has it.
    if let Some(reg) = registry.get_mut(TypeId::of::<ScriptParams>()) {
        reg.insert(InspectorEguiImpl::new(params_mut, params_readonly, params_many));
    }
    match registry.get_mut(TypeId::of::<String>()) {
        Some(reg) => {
            reg.insert(InspectorEguiImpl::new(string_mut, string_readonly, string_many));
            debug!("custom String inspector widget registered");
        }
        None => warn!("String is not in the type registry; custom text widget not installed"),
    }
    number_ranges(&mut registry);
}

/// Slider-like ranges for runtime components whose fields have a valid range
/// (the runtime crate does not depend on the inspector, so they are added here).
fn number_ranges(registry: &mut bevy::reflect::TypeRegistry) {
    use bevy::reflect::TypeInfo;
    use bevy_inspector_egui::inspector_options::std_options::NumberOptions;
    use bevy_inspector_egui::inspector_options::{InspectorOptions, ReflectInspectorOptions, Target};

    type Ranges = &'static [(&'static str, f32, Option<f32>, f32)];
    // (field, min, max, drag speed)
    const MATERIAL: Ranges = &[
        ("metallic", 0.0, Some(1.0), 0.01),
        ("roughness", 0.0, Some(1.0), 0.01),
        ("emissive_strength", 0.0, None, 0.05),
    ];
    let types: [(TypeId, Ranges); 1] = [(TypeId::of::<editor_runtime::MaterialSpec>(), MATERIAL)];
    for (type_id, ranges) in types {
        let Some(reg) = registry.get_mut(type_id) else { continue };
        let TypeInfo::Struct(info) = reg.type_info() else { continue };
        let mut options = InspectorOptions::default();
        for &(field, min, max, speed) in ranges {
            let Some(index) = info.index_of(field) else { continue };
            let number = match max {
                Some(max) => NumberOptions::<f32>::between(min, max),
                None => NumberOptions::<f32>::at_least(min),
            };
            options.insert(Target::Field(index), number.with_speed(speed));
        }
        reg.insert(ReflectInspectorOptions(options));
    }
}
