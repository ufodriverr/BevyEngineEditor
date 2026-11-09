//! Field editors: named shader params, live state rows, the transform editor.

use super::*;

pub(super) enum FieldValue {
    Number(f32),
    Color(Color),
    /// A path (a shader's texture): an object field when the field is marked
    /// with an `AssetField`.
    Text(String),
}

/// Friendly rows for components with `ReflectNamedFields` (e.g. a shader's
/// documented `params.x` = "speed"), above the full field list.
pub(super) fn named_fields_ui(world: &mut World, e: Entity, component_type: TypeId, ui: &mut egui::Ui) -> bool {
    use bevy::reflect::GetPath;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let (fields, reflect, asset_fields) = {
        let registry = registry.read();
        let Some(reg) = registry.get(component_type) else { return false };
        let (Some(named), Some(reflect)) = (reg.data::<editor_runtime::ReflectNamedFields>(), reg.data::<ReflectComponent>())
        else {
            return false;
        };
        ((named.get)(world, e), reflect.clone(), editor_runtime::AssetField::fields_of(reg.type_info()))
    };
    if fields.is_empty() {
        return false;
    }
    // Current values. (A path into a list the component doesn't have yet,
    // e.g. a ShaderMaterial's `property_block[3].x`, shows nothing.)
    let values: Vec<Vec<(String, FieldValue)>> = {
        let Some(value) = reflect.reflect(world.entity(e)) else { return false };
        fields
            .iter()
            .map(|f| {
                f.paths
                    .iter()
                    .filter_map(|p| {
                        let v = value.reflect_path(p.as_str()).ok()?;
                        if let Some(x) = v.try_downcast_ref::<f32>() {
                            Some((p.clone(), FieldValue::Number(*x)))
                        } else if let Some(s) = v.try_downcast_ref::<String>() {
                            Some((p.clone(), FieldValue::Text(s.clone())))
                        } else {
                            v.try_downcast_ref::<Color>().map(|c| (p.clone(), FieldValue::Color(*c)))
                        }
                    })
                    .collect()
            })
            .collect()
    };
    let mut writes: Vec<(String, FieldValue)> = Vec::new();
    ui.label(egui::RichText::new("Properties").weak().small());
    egui::Grid::new(("named_fields", e, component_type)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
        for (field, vals) in fields.iter().zip(values) {
            ui.label(&field.label).on_hover_text(&field.hint);
            ui.horizontal(|ui| {
                for (path, v) in vals {
                    match v {
                        FieldValue::Number(mut x) => {
                            if ui.add(egui::DragValue::new(&mut x).speed(0.01)).on_hover_text(&path).changed() {
                                writes.push((path, FieldValue::Number(x)));
                            }
                        }
                        FieldValue::Color(c) => {
                            let s = c.to_srgba();
                            let mut rgba = [s.red, s.green, s.blue, s.alpha];
                            if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
                                writes.push((path, FieldValue::Color(Color::srgba(rgba[0], rgba[1], rgba[2], rgba[3]))));
                            }
                        }
                        FieldValue::Text(mut text) => {
                            let id = egui::Id::new(("named_field", e, component_type, path.as_str()));
                            let kind = asset_fields.iter().find(|(_, name, _)| *name == path.as_str()).map(|(_, _, k)| *k);
                            let changed = match kind {
                                Some(kind) => crate::ui::object_field::path_field(ui, &mut text, kind, id),
                                None => ui.text_edit_singleline(&mut text).changed(),
                            };
                            if changed {
                                writes.push((path, FieldValue::Text(text)));
                            }
                        }
                    }
                }
            });
            ui.end_row();
        }
    });
    ui.separator();
    if writes.is_empty() {
        return false;
    }
    let mut ec = world.entity_mut(e);
    let Some(mut value) = reflect.reflect_mut(&mut ec) else { return false };
    for (path, v) in writes {
        let Ok(slot) = value.reflect_path_mut(path.as_str()) else { continue };
        match v {
            FieldValue::Number(x) => {
                if let Some(s) = slot.try_downcast_mut::<f32>() {
                    *s = x;
                }
            }
            FieldValue::Color(c) => {
                if let Some(s) = slot.try_downcast_mut::<Color>() {
                    *s = c;
                }
            }
            FieldValue::Text(t) => {
                if let Some(s) = slot.try_downcast_mut::<String>() {
                    *s = t;
                }
            }
        }
    }
    true
}

/// Live state (e.g. a running script's variables): read-only rows, multi-line
/// text shown as monospace, so values are easy to read while they change.
pub(super) fn live_state_ui(world: &mut World, e: Entity, component_type: TypeId, ui: &mut egui::Ui) {
    let rows = live_state_rows(world, e, component_type);
    let mut open: Option<(String, usize)> = None;
    for (name, text) in rows {
        ui.horizontal_top(|ui| {
            ui.add_sized([110.0, 0.0], egui::Label::new(egui::RichText::new(&name).weak()));
            if text.is_empty() {
                ui.weak("-");
                return;
            }
            // Errors that name a file and line link to the Code tab.
            if let Some(loc) = crate::ui::source_links::find_location(&text)
                && ui.small_button("📄").on_hover_text(format!("Open {} at line {}", loc.0, loc.1)).clicked()
            {
                open = Some(loc);
            }
            let mut rich = egui::RichText::new(text).monospace();
            if name.contains("error") {
                rich = rich.color(egui::Color32::from_rgb(255, 120, 110));
            }
            ui.add(egui::Label::new(rich).wrap());
        });
    }
    if let Some((written, line)) = open
        && let Some(path) = crate::ui::source_links::resolve(world, &written)
    {
        crate::ui::code::request_open(world, path, line);
    }
}

/// (field name, value as text) of a reflected struct component.
pub(super) fn live_state_rows(world: &World, e: Entity, component_type: TypeId) -> Vec<(String, String)> {
    use bevy::reflect::ReflectRef;
    let registry = world.resource::<AppTypeRegistry>().read();
    let Some(reflect) = registry.get(component_type).and_then(|r| r.data::<ReflectComponent>()) else { return Vec::new() };
    let Ok(er) = world.get_entity(e) else { return Vec::new() };
    let Some(value) = reflect.reflect(er) else { return Vec::new() };
    let ReflectRef::Struct(s) = value.reflect_ref() else {
        return vec![(String::new(), format!("{value:?}"))];
    };
    (0..s.field_len())
        .filter_map(|i| {
            let (name, field) = (s.name_at(i)?, s.field_at(i)?);
            let text = if let Some(t) = field.try_downcast_ref::<String>() {
                t.clone()
            } else if let Some(f) = field.try_downcast_ref::<f32>() {
                format!("{f:.3}")
            } else if let Some(f) = field.try_downcast_ref::<f64>() {
                format!("{f:.3}")
            } else {
                format!("{field:?}")
            };
            Some((name.to_string(), text))
        })
        .collect()
}

/// Unity-style transform editor (position / rotation in degrees / scale).
pub(super) fn transform_ui(ui: &mut egui::Ui, world: &mut World, e: Entity) -> bool {
    let Some(mut t) = world.get::<Transform>(e).copied() else { return false };
    let (ry, rx, rz) = t.rotation.to_euler(EulerRot::YXZ);
    let mut euler = Vec3::new(rx.to_degrees(), ry.to_degrees(), rz.to_degrees());
    // Keep the euler angles the user typed stable across frames.
    let id = egui::Id::new(("euler", e));
    if let Some((q, stored)) = ui.ctx().data(|d| d.get_temp::<(Quat, Vec3)>(id))
        && q.abs_diff_eq(t.rotation, 1e-5)
    {
        euler = stored;
    }
    let mut changed = false;
    egui::Grid::new(("transform_grid", e)).num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
        ui.label("Position");
        changed |= vec3_ui(ui, &mut t.translation, 0.05);
        ui.end_row();
        ui.label("Rotation");
        let before = euler;
        if vec3_ui(ui, &mut euler, 0.5) {
            changed = true;
            let _ = before;
            t.rotation = Quat::from_euler(
                EulerRot::YXZ,
                euler.y.to_radians(),
                euler.x.to_radians(),
                euler.z.to_radians(),
            );
        }
        ui.end_row();
        ui.label("Scale");
        changed |= vec3_ui(ui, &mut t.scale, 0.02);
        ui.end_row();
    });
    ui.ctx().data_mut(|d| d.insert_temp(id, (t.rotation, euler)));
    if changed && let Some(mut target) = world.get_mut::<Transform>(e) {
        *target = t;
    }
    changed
}

pub(super) fn vec3_ui(ui: &mut egui::Ui, v: &mut Vec3, speed: f64) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        for (label, value, color) in [
            ("X", &mut v.x, egui::Color32::from_rgb(200, 80, 80)),
            ("Y", &mut v.y, egui::Color32::from_rgb(90, 180, 90)),
            ("Z", &mut v.z, egui::Color32::from_rgb(80, 120, 210)),
        ] {
            ui.label(egui::RichText::new(label).color(color));
            changed |= ui
                .add(egui::DragValue::new(value).speed(speed).max_decimals(3).min_decimals(2))
                .changed();
        }
    });
    changed
}
