//! Inspector panel: name, active flag, transform and component cards.

use std::any::TypeId;

use bevy::ecs::component::ComponentId;
use bevy::ecs::world::CommandQueue;
use bevy::prelude::*;
use bevy_egui::egui;
use bevy_inspector_egui::reflect_inspector::{Context, InspectorUi};
use bevy_inspector_egui::restricted_world_view::{ReflectBorrow, RestrictedWorldView};
use editor_runtime::scene::SceneComponentRegistry;

use super::EditorUiState;
use crate::history::History;
use crate::ops;
use crate::state::{EditorState, Selection};

#[derive(Default)]
pub struct InspectorState {
    pub add_search: String,
    pub show_runtime: bool,
}

/// Components never shown as cards (handled specially or pure bookkeeping).
fn is_hidden_component(type_id: Option<TypeId>) -> bool {
    let Some(t) = type_id else { return false };
    t == TypeId::of::<Name>()
        || t == TypeId::of::<Transform>()
        || t == TypeId::of::<ChildOf>()
        || t == TypeId::of::<Children>()
        || t == TypeId::of::<Visibility>()
        || t == TypeId::of::<editor_runtime::EditorOnly>()
}

/// Attached mode: engine components worth showing up front (the rest go to
/// the collapsed "Engine internals" group).
fn is_key_engine_component(short: &str) -> bool {
    const KEY: &[&str] = &[
        "Camera", "Camera2d", "Camera3d", "Projection", "DirectionalLight", "PointLight", "SpotLight",
        "AmbientLight", "Mesh3d", "Mesh2d", "Sprite", "Text", "Text2d", "TextFont", "TextColor", "Node",
        "BackgroundColor", "Button", "ImageNode", "AudioPlayer", "PlaybackSettings", "WorldAssetRoot",
        "AnimationPlayer", "AnimationGraphHandle", "Window", "RenderLayers",
    ];
    KEY.contains(&short) || short.starts_with("MeshMaterial3d<") || short.starts_with("MeshMaterial2d<")
}

/// Edit one component through reflection. Returns true if it changed.
fn component_ui(world: &mut World, entity: Entity, component_type: TypeId, ui: &mut egui::Ui) -> bool {
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let registry = registry.read();
    let mut queue = CommandQueue::default();
    let mut changed = false;
    {
        let mut view = RestrictedWorldView::new(world);
        let (mut component_view, rest) = view.split_off_component((entity, component_type));
        let mut cx = Context { world: Some(rest), queue: Some(&mut queue) };
        match component_view.get_entity_component_reflect(entity, component_type, &registry) {
            Ok(ReflectBorrow::Mutable(mut value)) => {
                let mut env = InspectorUi::for_bevy(&registry, &mut cx);
                let id = egui::Id::new(("component", entity, component_type));
                changed = env.ui_for_reflect_with_options(
                    value.bypass_change_detection().as_partial_reflect_mut(),
                    ui,
                    id,
                    &(),
                );
                if changed {
                    value.set_changed();
                }
            }
            Ok(ReflectBorrow::Immutable(value)) => {
                let mut env = InspectorUi::for_bevy(&registry, &mut cx);
                env.ui_for_reflect_readonly_with_options(
                    value.as_partial_reflect(),
                    ui,
                    egui::Id::new(("component", entity, component_type)),
                    &(),
                );
            }
            Err(e) => {
                ui.weak(format!("{e:?}"));
            }
        }
    }
    queue.apply(world);
    changed
}

struct ComponentRow {
    id: ComponentId,
    type_id: Option<TypeId>,
    name: String,
    short: String,
    size: usize,
    reflected: bool,
    scene: bool,
    /// Live state worth showing up front (see `editor_runtime::ReflectLiveState`).
    live: bool,
    removable: bool,
}

fn components_of(world: &World, e: Entity) -> Vec<ComponentRow> {
    let Ok(er) = world.get_entity(e) else { return Vec::new() };
    let registry = world.resource::<AppTypeRegistry>().read();
    let scene_reg = world.resource::<SceneComponentRegistry>();
    let mut rows: Vec<ComponentRow> = er
        .archetype()
        .components()
        .iter()
        .filter_map(|&cid| {
            let info = world.components().get_info(cid)?;
            let type_id = info.type_id();
            let name = info.name().to_string();
            let reflected = type_id
                .and_then(|t| registry.get(t))
                .is_some_and(|r| r.data::<ReflectComponent>().is_some());
            let scene = type_id.is_some_and(|t| scene_reg.contains(t));
            let live = type_id
                .and_then(|t| registry.get(t))
                .is_some_and(|r| r.data::<editor_runtime::ReflectLiveState>().is_some());
            Some(ComponentRow {
                id: cid,
                type_id,
                short: ops::short_type_name(&name),
                name,
                size: info.layout().size(),
                reflected,
                scene,
                live,
                removable: reflected && !live,
            })
        })
        .collect();
    // The game's own components first, then the engine's; alphabetical inside each.
    rows.sort_by(|a, b| {
        (ops::is_engine_type(&a.name), &a.short).cmp(&(ops::is_engine_type(&b.name), &b.short))
    });
    rows
}

pub fn inspector_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let selection = world.resource::<Selection>().clone();
    let Some(e) = selection.primary() else {
        ui.centered_and_justified(|ui| ui.weak("Nothing selected"));
        return;
    };
    if world.get_entity(e).is_err() {
        let mut sel = selection.clone();
        sel.retain_alive(world);
        *world.resource_mut::<Selection>() = sel;
        return;
    }
    let standalone = world.resource::<EditorState>().mode.is_standalone();

    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("inspector_scroll").show(ui, |ui| {
        if selection.entities.len() > 1 {
            ui.weak(format!("{} objects selected (showing the last one)", selection.entities.len()));
        }
        // Header: active + name.
        ui.horizontal(|ui| {
            if let Some(vis) = world.get::<Visibility>(e).copied() {
                let mut active = vis != Visibility::Hidden;
                if ui.checkbox(&mut active, "").on_hover_text("Active (visible)").changed() {
                    if let Some(mut v) = world.get_mut::<Visibility>(e) {
                        *v = if active { Visibility::Inherited } else { Visibility::Hidden };
                    }
                    world.resource_mut::<History>().request_commit(if active { "Show" } else { "Hide" });
                }
            }
            let mut name = world.get::<Name>(e).map(|n| n.as_str().to_string()).unwrap_or_default();
            let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text(ops::entity_label(world, e)).desired_width(f32::INFINITY));
            if r.changed() {
                if name.is_empty() {
                    world.entity_mut(e).remove::<Name>();
                } else {
                    world.entity_mut(e).insert(Name::new(name));
                }
            }
            if r.lost_focus() {
                world.resource_mut::<History>().request_commit("Rename");
            }
        });
        ui.horizontal(|ui| {
            ui.weak(format!("Entity {}  (id {})", e, e.to_bits()));
            if let Some(p) = world.get::<ChildOf>(e).map(|c| c.parent()) {
                ui.weak(format!("· parent: {}", ops::entity_label(world, p)));
            }
        });
        ui.separator();

        // Transform.
        if world.get::<Transform>(e).is_some() {
            egui::CollapsingHeader::new(egui::RichText::new("Transform").strong())
                .default_open(true)
                .id_salt(("transform", e))
                .show(ui, |ui| {
                    if transform_ui(ui, world, e) {
                        world.resource_mut::<History>().request_commit("Transform");
                    }
                });
        }

        // Prefab instance banner (like Unity's blue prefab header).
        if standalone && let Some(path) = world.get::<editor_runtime::Prefab>(e).map(|p| p.path.clone()) {
            ui.horizontal(|ui| {
                ui.colored_label(egui::Color32::from_rgb(120, 175, 255), format!("🔷 Prefab: {path}"));
                if ui.small_button("Open").on_hover_text("Edit the prefab file; every instance updates").clicked() {
                    s.queue(move |w| {
                        if let Some(file) = crate::prefab_ops::prefab_file(w, e) {
                            super::request_open_scene(w, file);
                        }
                    });
                }
                if ui.small_button("Unpack").on_hover_text("Make its children ordinary objects of this scene").clicked() {
                    s.queue(move |w| {
                        if let Err(err) = crate::prefab_ops::unpack(w, e) {
                            crate::state::set_status(w, err);
                        }
                    });
                }
            });
            ui.separator();
        }

        let rows = components_of(world, e);
        let (primary_rows, runtime_rows): (Vec<&ComponentRow>, Vec<&ComponentRow>) = rows
            .iter()
            .filter(|r| !is_hidden_component(r.type_id))
            .partition(|r| {
                if standalone {
                    r.scene || r.live
                } else {
                    !ops::is_engine_type(&r.name) || is_key_engine_component(&r.short)
                }
            });

        let mut remove: Option<TypeId> = None;
        for row in &primary_rows {
            component_card(ui, world, e, row, true, &mut remove);
        }

        if !runtime_rows.is_empty() {
            ui.add_space(6.0);
            let (title, hint) = if standalone {
                ("Runtime components", "Generated by the engine from the components above; not saved.")
            } else {
                ("Engine internals", "Bevy bookkeeping (bounds, global transforms, visibility, render data…).")
            };
            egui::CollapsingHeader::new(egui::RichText::new(format!("{title} ({})", runtime_rows.len())).weak())
                .id_salt(("runtime", e))
                .default_open(false)
                .show(ui, |ui| {
                    ui.weak(hint);
                    for row in &runtime_rows {
                        component_card(ui, world, e, row, false, &mut remove);
                    }
                });
        }
        if let Some(t) = remove {
            s.queue(move |w| {
                if ops::remove_component(w, e, t).is_ok() {
                    crate::history::commit(w, "Remove Component");
                }
            });
        }

        ui.add_space(10.0);
        ui.vertical_centered(|ui| {
            let r = ui.add_sized([220.0, 24.0], egui::Button::new("Add Component"));
            egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                add_component_popup(ui, world, s, e);
            });
        });
    });
}

fn component_card(
    ui: &mut egui::Ui,
    world: &mut World,
    e: Entity,
    row: &ComponentRow,
    editable: bool,
    remove: &mut Option<TypeId>,
) {
    let id = egui::Id::new(("card", e, row.id.index()));
    let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, row.reflected && row.size > 0);
    let header_res = state.show_header(ui, |ui| {
        let mut title = egui::RichText::new(&row.short).strong();
        if !row.reflected {
            title = title.weak();
        }
        ui.label(title).on_hover_text(&row.name);
        super::code::type_link(ui, world, &row.name);
        if row.removable && editable {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("Remove component").clicked()
                    && let Some(t) = row.type_id
                {
                    *remove = Some(t);
                }
            });
        }
    });
    header_res.body(|ui| {
        if !row.reflected {
            ui.weak(if row.size == 0 {
                "Marker component (no data).".to_string()
            } else {
                format!("Not reflected ({} bytes). Add #[derive(Reflect)] + #[reflect(Component)] to edit it here.", row.size)
            });
            return;
        }
        if row.size == 0 {
            ui.weak("Marker component (no data).");
            return;
        }
        let Some(t) = row.type_id else { return };
        if row.live {
            live_state_ui(world, e, t, ui);
            return;
        }
        if named_fields_ui(world, e, t, ui) {
            world.resource_mut::<History>().request_commit(format!("Edit {}", row.short));
        }
        if component_ui(world, e, t, ui) {
            world.resource_mut::<History>().request_commit(format!("Edit {}", row.short));
        }
    });
}

enum FieldValue {
    Number(f32),
    Color(Color),
}

/// Friendly rows for components with `ReflectNamedFields` (e.g. a shader's
/// documented `params.x` = "speed"), above the full field list.
fn named_fields_ui(world: &mut World, e: Entity, component_type: TypeId, ui: &mut egui::Ui) -> bool {
    use bevy::reflect::GetPath;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let (fields, reflect) = {
        let registry = registry.read();
        let Some(reg) = registry.get(component_type) else { return false };
        let (Some(named), Some(reflect)) = (reg.data::<editor_runtime::ReflectNamedFields>(), reg.data::<ReflectComponent>())
        else {
            return false;
        };
        ((named.get)(world, e), reflect.clone())
    };
    if fields.is_empty() {
        return false;
    }
    // Current values.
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
        }
    }
    true
}

/// Live state (e.g. a running script's variables): read-only rows, multi-line
/// text shown as monospace, so values are easy to read while they change.
fn live_state_ui(world: &mut World, e: Entity, component_type: TypeId, ui: &mut egui::Ui) {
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
            if let Some(loc) = super::source_links::find_location(&text)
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
        && let Some(path) = super::source_links::resolve(world, &written)
    {
        super::code::request_open(world, path, line);
    }
}

/// (field name, value as text) of a reflected struct component.
fn live_state_rows(world: &World, e: Entity, component_type: TypeId) -> Vec<(String, String)> {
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

fn add_component_popup(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    ui.set_min_width(260.0);
    let r = ui.add(egui::TextEdit::singleline(&mut s.inspector.add_search).hint_text("🔍 Search components"));
    r.request_focus();
    let search = s.inspector.add_search.to_lowercase();
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    let present: Vec<TypeId> = components_of(world, e).iter().filter_map(|r| r.type_id).collect();

    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
        let scene_reg = world.resource::<SceneComponentRegistry>().clone();
        let mut categories: Vec<String> = scene_reg.entries.iter().filter(|e| e.addable).map(|e| e.category.clone()).collect();
        categories.dedup();
        categories.sort();
        categories.dedup();
        for cat in categories {
            let entries: Vec<_> = scene_reg
                .entries
                .iter()
                .filter(|en| en.addable && en.category == cat && !present.contains(&en.type_id))
                .filter(|en| search.is_empty() || en.name.to_lowercase().contains(&search))
                .collect();
            if entries.is_empty() {
                continue;
            }
            ui.label(egui::RichText::new(&cat).weak());
            for en in entries {
                if ui.button(&en.name).on_hover_text(&en.type_path).clicked() {
                    let t = en.type_id;
                    let name = en.name.clone();
                    s.queue(move |w| match ops::add_component_default(w, e, t) {
                        Ok(()) => crate::history::commit(w, &format!("Add {name}")),
                        Err(err) => crate::state::set_status(w, err),
                    });
                    s.inspector.add_search.clear();
                    ui.close();
                }
            }
        }
        // Every other reflected component with a Default (always in attached mode, on search otherwise).
        if !standalone || search.len() >= 2 {
            ui.separator();
            ui.label(egui::RichText::new("All reflected components").weak());
            let registry = world.resource::<AppTypeRegistry>().read();
            let mut others: Vec<(TypeId, String, String)> = registry
                .iter()
                .filter(|r| r.data::<ReflectComponent>().is_some() && r.data::<ReflectDefault>().is_some())
                .filter(|r| !scene_reg.contains(r.type_id()) && !present.contains(&r.type_id()))
                .map(|r| {
                    let t = r.type_info().type_path_table();
                    (r.type_id(), t.short_path().to_string(), t.path().to_string())
                })
                .filter(|(_, short, path)| {
                    search.is_empty() || short.to_lowercase().contains(&search) || path.to_lowercase().contains(&search)
                })
                .collect();
            drop(registry);
            others.sort_by(|a, b| a.1.cmp(&b.1));
            for (t, short, path) in others.into_iter().take(200) {
                if ui.button(&short).on_hover_text(&path).clicked() {
                    s.queue(move |w| match ops::add_component_default(w, e, t) {
                        Ok(()) => crate::history::commit(w, &format!("Add {short}")),
                        Err(err) => crate::state::set_status(w, err),
                    });
                    s.inspector.add_search.clear();
                    ui.close();
                }
            }
        }
    });
}

/// Unity-style transform editor (position / rotation in degrees / scale).
fn transform_ui(ui: &mut egui::Ui, world: &mut World, e: Entity) -> bool {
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

fn vec3_ui(ui: &mut egui::Ui, v: &mut Vec3, speed: f64) -> bool {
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
