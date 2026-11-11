//! A component card's context menu (copy / paste / reset / remove) and the
//! Add Component popup.

use editor_runtime::game_code::{GameCrate, GameCrateKind};

use super::*;

/// The ⋮ / right-click menu of a component card (Unity's component context menu).
#[allow(clippy::too_many_arguments)]
pub(super) fn component_menu(
    ui: &mut egui::Ui,
    world: &mut World,
    s: &mut EditorUiState,
    e: Entity,
    others: &[Entity],
    row: &ComponentRow,
    editable: bool,
    remove: &mut Option<TypeId>,
) {
    use crate::multi_edit::{self, ComponentClipboard};
    ui.set_min_width(200.0);
    let mut targets = others.to_vec();
    targets.push(e);
    let Some(t) = row.type_id.filter(|_| row.reflected) else {
        if ui.button("Copy type path").clicked() {
            ui.ctx().copy_text(row.name.clone());
            ui.close();
        }
        return;
    };
    if ui.button("Copy Component").on_hover_text("Also copies its values as RON text").clicked() {
        match ComponentClipboard::copy(world, e, t, &row.short) {
            Some(clip) => {
                if let Some(ron) = multi_edit::to_ron(world, clip.value.as_partial_reflect()) {
                    ui.ctx().copy_text(ron);
                }
                crate::state::set_status(world, format!("Copied {}", row.short));
                s.inspector.clipboard = Some(clip);
            }
            None => crate::state::set_status(world, format!("{} cannot be copied (not clonable through reflection)", row.short)),
        }
        ui.close();
    }
    let writable = editable && !row.live;
    let clip = s.inspector.clipboard.as_ref();
    let same_type = clip.is_some_and(|c| c.type_id == t);
    let paste_label = match clip {
        Some(c) if !same_type => format!("Paste Component Values (clipboard has {})", c.short),
        _ => "Paste Component Values".to_string(),
    };
    if ui.add_enabled(writable && same_type, egui::Button::new(paste_label)).clicked()
        && let Some(value) = clip.and_then(|c| c.value.reflect_clone().ok())
    {
        let label = format!("Paste {} Values", row.short);
        let targets = targets.clone();
        s.queue(move |w| {
            if multi_edit::paste_values(w, &targets, t, value.as_partial_reflect()) > 0 {
                crate::history::commit(w, &label);
            }
        });
        ui.close();
    }
    let clip = s.inspector.clipboard.as_ref();
    let missing = clip.is_some_and(|c| {
        targets.iter().any(|x| world.get_entity(*x).is_ok_and(|er| !er.contains_type_id(c.type_id)))
    });
    let new_label = match clip {
        Some(c) => format!("Paste Component As New ({})", c.short),
        None => "Paste Component As New".to_string(),
    };
    if ui.add_enabled(editable && missing, egui::Button::new(new_label)).clicked()
        && let Some(c) = clip
        && let Ok(value) = c.value.reflect_clone()
    {
        let (ct, label) = (c.type_id, format!("Paste {}", c.short));
        let targets = targets.clone();
        s.queue(move |w| {
            if multi_edit::paste_new(w, &targets, ct, value.as_partial_reflect()) > 0 {
                crate::history::commit(w, &label);
            }
        });
        ui.close();
    }
    if ui
        .add_enabled(writable && multi_edit::has_default(world, t), egui::Button::new("Reset"))
        .on_hover_text("Back to the component's default values")
        .clicked()
    {
        let label = format!("Reset {}", row.short);
        let targets = targets.clone();
        s.queue(move |w| {
            if multi_edit::reset(w, &targets, t) > 0 {
                crate::history::commit(w, &label);
            }
        });
        ui.close();
    }
    if t == TypeId::of::<editor_runtime::MaterialSpec>()
        && ui
            .add_enabled(writable, egui::Button::new("Save as material asset"))
            .on_hover_text("Write assets/materials/<name>.material.ron and use it on the selected objects, so they share it")
            .clicked()
    {
        let targets = targets.clone();
        s.queue(move |w| {
            if let Some(rel) = crate::material_ops::extract_material(w, e, &targets) {
                crate::state::set_status(w, format!("Saved {rel}; the selected objects now share it"));
            }
        });
        ui.close();
    }
    presets_menu(ui, world, s, e, &targets, t, &row.short, writable);
    ui.separator();
    if ui.add_enabled(row.removable && editable, egui::Button::new("Remove Component")).clicked() {
        *remove = Some(t);
        ui.close();
    }
    if ui.button("Copy type path").on_hover_text(&row.name).clicked() {
        ui.ctx().copy_text(row.name.clone());
        ui.close();
    }
}

/// Presets (Unity's Presets): save this component's values as an asset, or
/// apply a saved one to every selected object that has it.
#[allow(clippy::too_many_arguments)]
fn presets_menu(
    ui: &mut egui::Ui,
    world: &mut World,
    s: &mut EditorUiState,
    e: Entity,
    targets: &[Entity],
    t: TypeId,
    short: &str,
    writable: bool,
) {
    ui.menu_button("Presets", |ui| {
        if ui
            .button("Save as Preset")
            .on_hover_text(format!("Write assets/presets/{short}.preset.ron with these values"))
            .clicked()
        {
            s.queue(move |w| {
                let status = match crate::presets::save_preset(w, e, t, None) {
                    Ok(rel) => format!("Saved preset {rel}"),
                    Err(err) => format!("Could not save the preset: {err}"),
                };
                crate::state::set_status(w, status);
            });
            ui.close();
        }
        let presets = crate::presets::presets_for(world, t);
        if presets.is_empty() {
            ui.weak(format!("No {short} presets in the project yet"));
        } else {
            ui.separator();
        }
        for rel in presets {
            let name = rel.rsplit('/').next().unwrap_or(&rel).trim_end_matches(".preset.ron").to_string();
            if ui.add_enabled(writable, egui::Button::new(format!("Apply {name}"))).on_hover_text(&rel).clicked() {
                let targets = targets.to_vec();
                s.queue(move |w| {
                    let status = match crate::presets::apply_preset(w, &targets, &rel) {
                        Ok((n, short)) => format!("Applied {rel} to {n} {short}"),
                        Err(err) => err,
                    };
                    crate::state::set_status(w, status);
                });
                ui.close();
            }
        }
    });
}

/// Add a default component `t` to every target (one undo step).
pub(super) fn queue_add(s: &mut EditorUiState, targets: &[Entity], t: TypeId, label: String) {
    let targets = targets.to_vec();
    s.queue(move |w| {
        let mut added = 0;
        let mut error = None;
        for &x in &targets {
            match ops::add_component_default(w, x, t) {
                Ok(()) => added += 1,
                Err(err) => error = Some(err),
            }
        }
        if added > 0 {
            crate::history::commit(w, &label);
        }
        if let Some(err) = error {
            crate::state::set_status(w, err);
        }
    });
}

/// The label of a New script entry: `📜 New Rust script "Spin"`, or with `…`
/// while the search box (the script's name) is empty.
pub(super) fn new_script_label(kind: &str, name: &str) -> String {
    if name.is_empty() { format!("📜 New {kind} script…") } else { format!("📜 New {kind} script \"{name}\"") }
}

pub(super) fn add_component_popup(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, targets: &[Entity]) {
    ui.set_min_width(260.0);
    let r = ui.add(egui::TextEdit::singleline(&mut s.inspector.add_search).hint_text("🔍 Search components"));
    r.request_focus();
    let search = s.inspector.add_search.to_lowercase();
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    let present: Vec<TypeId> = components_of(world, e).iter().filter_map(|r| r.type_id).collect();

    // Unity's "New script", one entry per kind of script: Rust first (the
    // project's code), then Rhai. The search box's text is the name.
    if standalone {
        let name = s.inspector.add_search.trim().to_string();
        let file_name = if name.is_empty() { "new_script".to_string() } else { name.clone() };
        // A game whose code is a crate of the engine's workspace gets its files by hand.
        let workspace_crate = world.get_resource::<GameCrate>().is_some_and(|game| game.kind != GameCrateKind::Project);
        let rust = ui
            .add_enabled(!workspace_crate, egui::Button::new(new_script_label("Rust", &name)))
            .on_hover_text(
                "Create src/<name>.rs with a component and the system that drives it, put the component on this object and open the file in \
                 the Code tab. The editor compiles it and reloads (type a name in the search box first)",
            )
            .on_disabled_hover_text("This game's code is a crate of the engine's workspace: add the file there by hand");
        if rust.clicked() {
            let (targets, file_name) = (targets.to_vec(), file_name.clone());
            s.queue(move |w| crate::ui::assets::scripts::create_and_add(w, &file_name, &targets));
            s.inspector.add_search.clear();
            ui.close();
        }
        if ops::resolve_component_type(world, "Script").is_ok()
            && ui
                .button(new_script_label("Rhai", &name))
                .on_hover_text("Create assets/scripts/<name>.rhai from the template, attach it and open it in the Code tab (type a name in the search box first)")
                .clicked()
        {
            let targets = targets.to_vec();
            s.queue(move |w| {
                let Some(dir) = w.resource::<EditorState>().mode.assets_dir().map(|d| d.join("scripts")) else { return };
                if let Some(path) = crate::project_ops::new_script_file(w, &dir, &file_name)
                    && let Some(rel) = crate::project_ops::assets_relative(w, &path)
                {
                    crate::project_ops::attach_script(w, &targets, &rel);
                }
            });
            s.inspector.add_search.clear();
            ui.close();
        }
        ui.separator();
    }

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
                    queue_add(s, targets, t, format!("Add {name}"));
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
                // Runtime-only state (LiveState) is the game's to add while playing.
                .filter(|r| r.data::<editor_runtime::ReflectLiveState>().is_none())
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
                    queue_add(s, targets, t, format!("Add {short}"));
                    s.inspector.add_search.clear();
                    ui.close();
                }
            }
        }
    });
}
