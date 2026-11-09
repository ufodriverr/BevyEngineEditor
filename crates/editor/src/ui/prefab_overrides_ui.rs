//! Unity's prefab override UI: the instance header's Overrides dropdown
//! (every changed property, component, added and deleted object, each with
//! the prefab's value next to the instance's and its own Apply / Revert,
//! plus Apply All / Revert All) and, inside a component's card, its
//! overridden properties in bold blue (right-click: "Apply to Prefab
//! '<name>'", "Apply as Override in Prefab '<outer>'" for a nested prefab's
//! part, Revert). The work is in `prefab_ops` / `prefab_variants`.
//!
//! Unity marks each overridden field's own label; the Inspector draws a
//! component's fields with the reflection UI, which has no per-field hook,
//! so the overridden ones are listed above the fields instead.

use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;
use crate::prefab_ops::{OverrideRow, RowKind};
use crate::prefab_variants::ApplyTarget;
use crate::state::{Selection, set_status};

/// Unity's blue of instance overrides.
const BLUE: egui::Color32 = egui::Color32::from_rgb(120, 175, 255);
/// The "+" of an added object.
pub const ADDED_GREEN: egui::Color32 = egui::Color32::from_rgb(130, 210, 130);
/// Values longer than this show shortened in the list (whole on hover).
const SHORT: usize = 48;

fn short_type(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

fn shorten(text: &str) -> String {
    if text.chars().count() <= SHORT {
        return text.to_string();
    }
    let mut s: String = text.chars().take(SHORT).collect();
    s.push_str("...");
    s
}

/// What a row is called in the list ("Transform.translation").
fn row_name(row: &OverrideRow) -> String {
    let short = short_type(&row.component);
    match row.kind {
        RowKind::Property => format!("{short}.{}", row.field.trim_start_matches('.')),
        RowKind::Component => short.to_string(),
        RowKind::AddedComponent => format!("{short} (added)"),
        RowKind::RemovedComponent => format!("{short} (removed)"),
    }
}

/// The prefab's value next to the instance's (Unity's diff view).
fn diff_ui(ui: &mut egui::Ui, prefab: Option<&str>, instance: Option<&str>) {
    egui::Grid::new("override_diff").num_columns(2).show(ui, |ui| {
        ui.label(egui::RichText::new("Prefab").strong());
        match prefab {
            Some(v) => ui.monospace(v),
            None => ui.weak("(not in the prefab)"),
        };
        ui.end_row();
        ui.label(egui::RichText::new("Override").strong().color(BLUE));
        match instance.filter(|v| !v.is_empty()) {
            Some(v) => ui.monospace(v),
            None => ui.weak("(removed here)"),
        };
        ui.end_row();
    });
}

/// The Apply choices for an override of `object`'s `component` (one
/// property, or the whole component's overrides with `field` None): one
/// button, or a menu when a nested prefab's part can go to two files.
fn apply_buttons(ui: &mut egui::Ui, world: &World, s: &mut EditorUiState, object: Entity, component: &str, field: Option<&str>) {
    let targets = crate::prefab_variants::apply_targets(world, object);
    let queue = |s: &mut EditorUiState, target: ApplyTarget| {
        let (component, field) = (component.to_string(), field.map(str::to_string));
        s.queue(move |w| {
            if let Err(err) = crate::prefab_variants::apply_override(w, object, &component, field.as_deref(), target) {
                set_status(w, err);
            }
        });
    };
    match targets.as_slice() {
        [] => {}
        [(target, file, label)] => {
            if ui.small_button("Apply").on_hover_text(format!("{label}: write it into {file}; every instance gets it")).clicked() {
                queue(s, *target);
            }
        }
        many => {
            ui.menu_button("Apply", |ui| {
                for (target, file, label) in many {
                    if ui.button(label.as_str()).on_hover_text(format!("Write it into {file}")).clicked() {
                        queue(s, *target);
                        ui.close();
                    }
                }
            });
        }
    }
}

/// The same choices as menu items (a right-click menu).
fn apply_items(ui: &mut egui::Ui, world: &World, s: &mut EditorUiState, object: Entity, component: &str, field: Option<&str>) {
    for (target, file, label) in crate::prefab_variants::apply_targets(world, object) {
        if ui.button(label).on_hover_text(format!("Write it into {file}; every instance of it gets it")).clicked() {
            let (component, field) = (component.to_string(), field.map(str::to_string));
            s.queue(move |w| {
                if let Err(err) = crate::prefab_variants::apply_override(w, object, &component, field.as_deref(), target) {
                    set_status(w, err);
                }
            });
            ui.close();
        }
    }
}

fn revert_row(s: &mut EditorUiState, object: Entity, component: String, field: Option<String>) {
    s.queue(move |w| {
        let result = match &field {
            Some(f) => crate::prefab_ops::revert_property_override(w, object, &component, f),
            None => crate::prefab_ops::revert_component_override(w, object, &component),
        };
        if let Err(err) = result {
            set_status(w, err);
        }
    });
}

// ---- the instance header's Overrides dropdown ----------------------------------

/// Unity's "Overrides" dropdown on a prefab instance's header.
pub fn overrides_dropdown(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, instance: Entity) {
    let n = crate::prefab_ops::override_count(world, instance).unwrap_or(0);
    let text = if n == 0 { "Overrides".to_string() } else { format!("Overrides ({n})") };
    let mut button = egui::RichText::new(text);
    if n > 0 {
        button = button.color(BLUE);
    }
    let r = ui.add(egui::Button::new(button).small()).on_hover_text("What this instance changes in its prefab, each with Apply / Revert (Unity's Overrides)");
    egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_min_width(440.0);
        overrides_list(ui, world, s, instance);
    });
}

/// The dropdown's contents (also usable elsewhere): grouped by object.
pub fn overrides_list(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, instance: Entity) {
    let rows = crate::prefab_ops::override_rows(world, instance);
    let removed = world.get::<editor_runtime::prefab_overrides::PrefabOverrides>(instance).map(|o| o.removed.clone()).unwrap_or_default();
    let added = crate::prefab_ops::added_objects(world, instance);
    let is_prefab = world.get::<editor_runtime::Prefab>(instance).is_some();
    ui.label(egui::RichText::new("Review, Revert or Apply Overrides").strong());
    if rows.is_empty() && removed.is_empty() && added.is_empty() {
        ui.weak("No overrides: the instance is as its prefab.");
        return;
    }
    ui.horizontal(|ui| {
        if ui.button("Revert All").on_hover_text("Everything back to the prefab: added objects go, deleted ones return").clicked() {
            s.queue(move |w| {
                if let Err(err) = crate::prefab_ops::revert_overrides(w, instance) {
                    set_status(w, err);
                }
            });
            ui.close();
        }
        if is_prefab
            && ui.button("Apply All").on_hover_text("Write the whole instance into its prefab file: every instance gets the changes").clicked()
        {
            s.queue(move |w| {
                if let Err(err) = crate::prefab_ops::apply_overrides(w, instance) {
                    set_status(w, err);
                }
            });
            ui.close();
        }
    });
    ui.separator();
    egui::ScrollArea::vertical().max_height(380.0).id_salt(("overrides_list", instance)).show(ui, |ui| {
        let mut last: Option<String> = None;
        for (i, row) in rows.iter().enumerate() {
            if last.as_deref() != Some(row.object.as_str()) {
                let r = ui.add(egui::Label::new(egui::RichText::new(&row.object).strong()).sense(egui::Sense::click()));
                if let Some(e) = row.entity
                    && r.on_hover_text("Click: select this object").clicked()
                {
                    world.resource_mut::<Selection>().set(e);
                }
                last = Some(row.object.clone());
            }
            ui.push_id(("override_row", i), |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    let r = ui.label(egui::RichText::new(row_name(row)).color(BLUE));
                    r.on_hover_ui(|ui| diff_ui(ui, row.prefab_value.as_deref(), Some(row.value.as_str())));
                    if row.kind == RowKind::Property || row.kind == RowKind::Component {
                        let before = row.prefab_value.as_deref().map(shorten).unwrap_or_default();
                        ui.weak(format!("{before} -> {}", shorten(&row.value)));
                    }
                    let Some(object) = row.entity else { return };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let field = (row.kind == RowKind::Property).then_some(row.field.as_str());
                        if ui.small_button("Revert").on_hover_text("Back to the prefab's value").clicked() {
                            revert_row(s, object, row.component.clone(), field.map(str::to_string));
                        }
                        apply_buttons(ui, world, s, object, &row.component, field);
                    });
                });
            });
        }
        if !removed.is_empty() {
            ui.label(egui::RichText::new("Deleted objects").strong());
        }
        for path in &removed {
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.label(egui::RichText::new(format!("{path} (deleted)")).color(BLUE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Revert").on_hover_text("Bring the prefab's object back").clicked() {
                        let path = path.clone();
                        s.queue(move |w| {
                            if let Err(err) = crate::prefab_ops::restore_removed_object(w, instance, &path) {
                                set_status(w, err);
                            }
                        });
                    }
                });
            });
        }
        if !added.is_empty() {
            ui.label(egui::RichText::new("Added objects").strong());
        }
        for (e, under) in &added {
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.colored_label(ADDED_GREEN, "+");
                let name = crate::ops::entity_label(world, *e);
                let shown = if under.is_empty() { name } else { format!("{name} (under {under})") };
                if ui.add(egui::Label::new(shown).sense(egui::Sense::click())).on_hover_text("Click: select it").clicked() {
                    world.resource_mut::<Selection>().set(*e);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Revert").on_hover_text("Remove the added object").clicked() {
                        let e = *e;
                        s.queue(move |w| {
                            crate::ops::delete_entities(w, &[e]);
                            crate::history::commit(w, "Revert Added Object");
                        });
                    }
                });
            });
        }
    });
}

// ---- inside a component's card -------------------------------------------------------

/// Above a component's fields: the properties of it this instance part
/// overrides, in bold blue; hover shows the prefab's value, right-click
/// applies or reverts one.
pub fn property_rows(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, type_path: &str) {
    let Some((root, path, entries)) = editor_runtime::prefab_overrides::object_entries(world, e) else { return };
    let props: Vec<_> = entries.into_iter().filter(|x| x.component == type_path && !x.field.is_empty()).collect();
    if props.is_empty() {
        return;
    }
    let base = editor_runtime::prefab_overrides::baseline_value(world, root, &path, type_path);
    ui.horizontal_wrapped(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(3.0, 14.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 0.0, BLUE);
        ui.weak("Overridden:");
        for x in &props {
            let prefab = base.as_ref().and_then(|b| editor_runtime::prefab_overrides::property_ron(world, type_path, b, &x.field));
            let name = x.field.trim_start_matches('.');
            let r = ui
                .add(egui::Label::new(egui::RichText::new(name).strong().color(BLUE)).sense(egui::Sense::click()))
                .on_hover_ui(|ui| {
                    diff_ui(ui, prefab.as_deref(), Some(x.value.as_str()));
                    ui.weak("Right-click: Apply / Revert");
                });
            r.context_menu(|ui| {
                apply_items(ui, world, s, e, type_path, Some(x.field.as_str()));
                if ui.button("Revert").on_hover_text("Back to the prefab's value").clicked() {
                    revert_row(s, e, type_path.to_string(), Some(x.field.clone()));
                    ui.close();
                }
            });
        }
    });
}

/// The right-click items for a whole overridden component (its card title).
pub fn component_menu_items(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, type_path: &str) {
    if editor_runtime::prefab_overrides::object_overrides(world, e).iter().all(|(c, _)| c != type_path) {
        return;
    }
    ui.separator();
    apply_items(ui, world, s, e, type_path, None);
    if ui.button("Revert").on_hover_text("The whole component back to the prefab's value").clicked() {
        revert_row(s, e, type_path.to_string(), None);
        ui.close();
    }
}
