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

/// The asset file shown in the Inspector when no object is selected (clicked
/// in the Assets panel), relative to the assets folder.
#[derive(Resource, Default)]
pub struct InspectedAsset(pub Option<String>);

#[derive(Default)]
pub struct InspectorState {
    /// Image shown in the asset Inspector: (path, handle, egui texture).
    preview: Option<(String, Handle<Image>, egui::TextureId)>,
    pub add_search: String,
    pub show_runtime: bool,
    /// Copy Component / Paste Component Values.
    pub clipboard: Option<crate::multi_edit::ComponentClipboard>,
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
        || t == TypeId::of::<editor_runtime::prefab_overrides::PrefabOverrides>()
        || t == TypeId::of::<editor_runtime::prefab_overrides::PrefabAttach>()
}

/// Short names of the overridden components of `object` (inside an instance).
fn overridden_names(world: &World, object: Entity) -> Vec<String> {
    editor_runtime::prefab_overrides::overrides_of(world, object)
        .map(|(_, list)| list.iter().map(|t| t.rsplit("::").next().unwrap_or(t).to_string()).collect())
        .unwrap_or_default()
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
        if let Some(rel) = world.resource::<InspectedAsset>().0.clone() {
            asset_inspector(ui, world, s, &rel);
            return;
        }
        ui.centered_and_justified(|ui| ui.weak("Nothing selected"));
        return;
    };
    if world.resource::<InspectedAsset>().0.is_some() {
        world.resource_mut::<InspectedAsset>().0 = None;
    }
    if world.get_entity(e).is_err() {
        let mut sel = selection.clone();
        sel.retain_alive(world);
        *world.resource_mut::<Selection>() = sel;
        return;
    }
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    // Other selected objects: edits of the primary one are copied to them.
    let others: Vec<Entity> =
        selection.entities.iter().copied().filter(|o| *o != e && world.get_entity(*o).is_ok()).collect();
    let mut targets = others.clone();
    targets.push(e);

    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("inspector_scroll").show(ui, |ui| {
        if !others.is_empty() {
            ui.label(egui::RichText::new(format!("{} objects selected", targets.len())).strong());
            ui.weak("Edits apply to all of them (only the changed field); only components they all have are shown.");
        }
        // Header: active + name.
        ui.horizontal(|ui| {
            if let Some(vis) = world.get::<Visibility>(e).copied() {
                let mut active = vis != Visibility::Hidden;
                if ui.checkbox(&mut active, "").on_hover_text("Active (visible)").changed() {
                    for &t in &targets {
                        if let Some(mut v) = world.get_mut::<Visibility>(t) {
                            *v = if active { Visibility::Inherited } else { Visibility::Hidden };
                        }
                    }
                    world.resource_mut::<History>().request_commit(if active { "Show" } else { "Hide" });
                }
            }
            if !others.is_empty() {
                let names: Vec<String> = targets.iter().rev().take(4).map(|t| ops::entity_label(world, *t)).collect();
                let more = if targets.len() > 4 { ", …" } else { "" };
                ui.weak(format!("{}{more}", names.join(", ")));
                return;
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
        // Part of a prefab instance / imported model: spawned from the asset,
        // so edits here are not saved (Unity would record overrides).
        if standalone
            && others.is_empty()
            && let Some((owner, path, is_prefab)) = crate::prefab_ops::owning_instance(world, e)
        {
            ui.horizontal_wrapped(|ui| {
                if is_prefab {
                    ui.colored_label(egui::Color32::from_rgb(120, 175, 255), format!("🔷 Part of the prefab {path}"))
                        .on_hover_text("Changes here are saved as overrides of this instance (Revert / Apply on the instance)");
                    let names = overridden_names(world, e);
                    if !names.is_empty() {
                        ui.label(egui::RichText::new(format!("overridden: {}", names.join(", "))).strong().color(egui::Color32::from_rgb(120, 175, 255)));
                    }
                } else {
                    ui.colored_label(egui::Color32::from_rgb(230, 190, 80), format!("⚠ Part of the model {path}: changes here are not saved."));
                }
                if ui.small_button("Select instance").clicked() {
                    world.resource_mut::<Selection>().set(owner);
                }
                if is_prefab && ui.small_button("Open prefab").on_hover_text("Edit the prefab file; every instance updates").clicked() {
                    s.queue(move |w| {
                        if let Some(file) = crate::prefab_ops::prefab_file(w, owner) {
                            super::request_open_scene(w, file);
                        }
                    });
                }
            });
        }
        ui.separator();

        // Transform.
        if world.get::<Transform>(e).is_some() && others.iter().all(|o| world.get::<Transform>(*o).is_some()) {
            egui::CollapsingHeader::new(egui::RichText::new("Transform").strong())
                .default_open(true)
                .id_salt(("transform", e))
                .show(ui, |ui| {
                    mixed_badge(ui, world, e, &others, Some(TypeId::of::<Transform>()));
                    let before = (!others.is_empty())
                        .then(|| crate::multi_edit::clone_component(world, e, TypeId::of::<Transform>()))
                        .flatten();
                    if transform_ui(ui, world, e) {
                        if !others.is_empty() {
                            crate::multi_edit::propagate(world, e, &others, TypeId::of::<Transform>(), before.as_deref());
                        }
                        world.resource_mut::<History>().request_commit("Transform");
                    }
                });
        }

        // Prefab instance banner (like Unity's blue prefab header).
        if standalone
            && others.is_empty()
            && let Some(path) = world.get::<editor_runtime::Prefab>(e).map(|p| p.path.clone())
        {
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
            let entries = world
                .get::<editor_runtime::prefab_overrides::PrefabOverrides>(e)
                .map(|o| o.entries.clone())
                .unwrap_or_default();
            if !entries.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    let list: Vec<String> = entries
                        .iter()
                        .map(|o| {
                            let c = o.component.rsplit("::").next().unwrap_or(&o.component);
                            if o.value.is_empty() { format!("{} − {c}", o.object) } else { format!("{} · {c}", o.object) }
                        })
                        .collect();
                    ui.label(egui::RichText::new(format!("{} override{}", entries.len(), if entries.len() == 1 { "" } else { "s" })).strong())
                        .on_hover_text(format!("Changed in this instance (saved with the scene):\n{}", list.join("\n")));
                    if ui.small_button("Revert").on_hover_text("Back to the prefab's values").clicked() {
                        s.queue(move |w| {
                            if let Err(err) = crate::prefab_ops::revert_overrides(w, e) {
                                crate::state::set_status(w, err);
                            }
                        });
                    }
                    if ui.small_button("Apply").on_hover_text("Write these changes into the prefab file: every instance gets them").clicked() {
                        s.queue(move |w| {
                            if let Err(err) = crate::prefab_ops::apply_overrides(w, e) {
                                crate::state::set_status(w, err);
                            }
                        });
                    }
                });
            }
            ui.separator();
        }

        let rows = components_of(world, e);
        let (primary_rows, runtime_rows): (Vec<&ComponentRow>, Vec<&ComponentRow>) = rows
            .iter()
            .filter(|r| !is_hidden_component(r.type_id))
            .filter(|r| others.iter().all(|o| world.get_entity(*o).is_ok_and(|er| er.contains_id(r.id))))
            .partition(|r| {
                if standalone {
                    r.scene || r.live
                } else {
                    !ops::is_engine_type(&r.name) || is_key_engine_component(&r.short)
                }
            });

        let mut remove: Option<TypeId> = None;
        for row in &primary_rows {
            component_card(ui, world, s, e, &others, row, true, &mut remove);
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
                        component_card(ui, world, s, e, &others, row, false, &mut remove);
                    }
                });
        }
        // A prefab with one root object: its components, under the instance's
        // (the Hierarchy shows the instance as that object, like Unity).
        if standalone
            && others.is_empty()
            && let Some(root) = crate::prefab_ops::merged_root(world, e)
        {
            ui.add_space(6.0);
            ui.separator();
            let path = world.get::<editor_runtime::Prefab>(e).map(|p| p.path.clone()).unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(egui::Color32::from_rgb(120, 175, 255), format!("🔷 From {path}")).on_hover_text(
                    "The prefab's root object. Changes here are saved as overrides of this instance; Open the prefab to change every instance.",
                );
                let names = overridden_names(world, root);
                if !names.is_empty() {
                    ui.label(egui::RichText::new(format!("overridden: {}", names.join(", "))).strong().color(egui::Color32::from_rgb(120, 175, 255)));
                }
            });
            let root_rows = components_of(world, root);
            let mut remove_root = None;
            for row in root_rows.iter().filter(|r| !is_hidden_component(r.type_id) && (r.scene || r.live)) {
                if row.type_id == Some(TypeId::of::<Transform>()) {
                    continue;
                }
                component_card(ui, world, s, root, &[], row, true, &mut remove_root);
            }
            if let Some(t) = remove_root {
                s.queue(move |w| {
                    if ops::remove_component(w, root, t).is_ok() {
                        crate::history::commit(w, "Remove Component");
                    }
                });
            }
        }
        if let Some(t) = remove {
            let targets = targets.clone();
            s.queue(move |w| {
                let removed = targets.iter().filter(|x| ops::remove_component(w, **x, t).is_ok()).count();
                if removed > 0 {
                    crate::history::commit(w, "Remove Component");
                }
            });
        }

        ui.add_space(10.0);
        ui.vertical_centered(|ui| {
            let r = ui.add_sized([220.0, 24.0], egui::Button::new("Add Component"));
            egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                add_component_popup(ui, world, s, e, &targets);
            });
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn component_card(
    ui: &mut egui::Ui,
    world: &mut World,
    s: &mut EditorUiState,
    e: Entity,
    others: &[Entity],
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
        let title = ui
            .add(egui::Label::new(title).sense(egui::Sense::click()))
            .on_hover_text(format!("{}\nRight-click: copy / paste / reset", row.name));
        title.context_menu(|ui| component_menu(ui, world, s, e, others, row, editable, remove));
        mixed_badge(ui, world, e, others, row.type_id.filter(|_| row.reflected));
        super::code::type_link(ui, world, &row.name);
        uses_button(ui, world, &row.name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if row.removable
                && editable
                && ui.small_button("✖").on_hover_text("Remove component").clicked()
                && let Some(t) = row.type_id
            {
                *remove = Some(t);
            }
            let menu = ui.small_button("⚙").on_hover_text("Copy, paste, reset…");
            egui::Popup::menu(&menu).show(|ui| component_menu(ui, world, s, e, others, row, editable, remove));
        });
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
        let before = (!others.is_empty()).then(|| crate::multi_edit::clone_component(world, e, t)).flatten();
        let changed = named_fields_ui(world, e, t, ui) | component_ui(world, e, t, ui);
        if changed {
            if !others.is_empty() {
                crate::multi_edit::propagate(world, e, others, t, before.as_deref());
            }
            world.resource_mut::<History>().request_commit(format!("Edit {}", row.short));
        }
        // A shared material: edit the file right here (like Unity's material
        // section at the bottom of a GameObject's Inspector).
        if t == TypeId::of::<editor_runtime::SharedMaterial>()
            && let Some(path) = world.get::<editor_runtime::SharedMaterial>(e).map(|m| m.path.trim().to_string())
            && !path.is_empty()
        {
            ui.separator();
            material_editor(ui, world, &path);
        }
    });
}

/// With several objects selected: which fields of this component differ
/// between them (the Inspector shows the primary object's values).
fn mixed_badge(ui: &mut egui::Ui, world: &World, e: Entity, others: &[Entity], t: Option<TypeId>) {
    let Some(t) = t.filter(|_| !others.is_empty()) else { return };
    let paths = crate::multi_edit::differing_paths(world, e, others, t);
    if paths.is_empty() {
        return;
    }
    let shown: Vec<&str> = paths.iter().take(12).map(String::as_str).collect();
    let more = if paths.len() > 12 { format!(" and {} more", paths.len() - 12) } else { String::new() };
    ui.colored_label(egui::Color32::from_rgb(230, 190, 80), format!("mixed: {}", paths.len())).on_hover_text(format!(
        "Differs between the selected objects: {}{more}\nThe fields show {}'s values; editing one sets it on all of them.",
        shown.join(", "),
        ops::entity_label(world, e)
    ));
}

/// "🔗": the functions in the indexed code that read, write or filter by this
/// type (from their signatures), each a link to its source.
pub fn uses_button(ui: &mut egui::Ui, world: &mut World, type_path: &str) {
    let Some(index) = super::code::index(world) else { return };
    let r = ui
        .small_button("🔗")
        .on_hover_text("Used by: the systems / functions that read, write or filter by this type (from the source code)");
    egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_min_width(420.0);
        let name = crate::type_uses::base_name(type_path);
        let uses = crate::type_uses::uses(world, &index, type_path);
        if uses.is_empty() {
            ui.weak(format!("No function or script in the indexed code uses {name}."));
            ui.weak("Indexed: the project, plus the folders passed with --source (or the attached game's crate).");
            return;
        }
        ui.label(egui::RichText::new(format!("{name} is used by {} function(s)", uses.len())).strong());
        let mut open = None;
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            egui::Grid::new(("type_uses", type_path)).num_columns(3).striped(true).show(ui, |ui| {
                for u in uses.iter().take(300) {
                    let color = match u.access {
                        crate::type_uses::Access::Write => egui::Color32::from_rgb(240, 160, 80),
                        crate::type_uses::Access::Read => egui::Color32::from_rgb(120, 180, 255),
                        crate::type_uses::Access::Filter => egui::Color32::from_gray(160),
                        crate::type_uses::Access::Creates => egui::Color32::from_rgb(130, 210, 130),
                    };
                    ui.colored_label(color, u.access.label());
                    let f = &index.files[u.file as usize];
                    if ui.link(&u.function).on_hover_text(format!("{}:{}\n{}", f.rel, u.line, u.snippet)).clicked() {
                        open = Some((f.path.clone(), u.line as usize));
                    }
                    ui.weak(format!("{}:{}", f.rel, u.line));
                    ui.end_row();
                }
            });
        });
        ui.weak("Found in signatures (&T, &mut T, With<T>, Res<T>…), constructions in bodies, and scripts' get / set calls.");
        if let Some((path, line)) = open {
            super::code::request_open(world, path, line);
            ui.close();
        }
    });
}

/// The fields of a material file. Edits apply to every object using it at once
/// and are written to the file when the user pauses.
fn material_editor(ui: &mut egui::Ui, world: &mut World, rel: &str) {
    let Some(mut spec) = crate::material_ops::current(world, rel) else {
        match crate::material_ops::load_error(world, rel) {
            Some(err) => {
                ui.colored_label(egui::Color32::from_rgb(230, 110, 110), err);
            }
            None => {
                ui.weak("Loading…");
            }
        }
        return;
    };
    let users = crate::material_ops::users(world, rel);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("🎨 {rel}")).strong())
            .on_hover_text("A shared material file: these values change every object that uses it");
        if !users.is_empty()
            && ui
                .small_button(format!("{} user{}", users.len(), if users.len() == 1 { "" } else { "s" }))
                .on_hover_text("Select every object in the scene that uses this material")
                .clicked()
        {
            world.resource_mut::<Selection>().entities = users.clone();
        }
    });
    let registry = world.resource::<AppTypeRegistry>().0.clone();
    let changed = {
        let registry = registry.read();
        ui.push_id(("material_file", rel), |ui| bevy_inspector_egui::reflect_inspector::ui_for_value(&mut spec, ui, &registry))
            .inner
    };
    if changed {
        crate::material_ops::edit(world, rel, spec);
    }
}

/// Inspector for an asset file clicked in the Assets panel.
fn asset_inspector(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    let Some(root) = world.resource::<EditorState>().mode.assets_dir() else { return };
    let path = root.join(rel);
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if !path.exists() {
        world.resource_mut::<InspectedAsset>().0 = None;
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("asset_inspector_scroll").show(ui, |ui| {
        ui.label(egui::RichText::new(format!("{} {name}", super::assets::file_icon(&name, false))).strong().size(15.0));
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        ui.weak(format!("{rel} · {} KB", size / 1024 + 1));
        ui.separator();
        let text_file = editor_runtime::material_asset::is_material_file(&name)
            || super::assets::is_script(&name)
            || editor_shaders::is_shader_file(&name)
            || name.ends_with(".ron")
            || name.ends_with(".json")
            || name.ends_with(".toml");
        if editor_runtime::material_asset::is_material_file(&name) {
            crate::asset_preview::preview_ui(ui, world, crate::asset_preview::PreviewKind::Material(rel.to_string()));
            ui.separator();
            material_editor(ui, world, rel);
            ui.add_space(6.0);
            if ui.button("Assign to selection").on_hover_text("Or drag the file onto an object").clicked() {
                let r = rel.to_string();
                s.queue(move |w| crate::material_ops::assign_to_selection(w, &r));
            }
        } else if super::assets::is_image(&name) {
            image_preview(ui, world, s, rel);
        } else if super::assets::is_script(&name) {
            ui.weak("A Rhai script. Drag it onto an object to attach it.");
        } else if editor_shaders::is_shader_file(&name) {
            crate::asset_preview::preview_ui(ui, world, crate::asset_preview::PreviewKind::Shader(rel.to_string()));
            ui.weak("A WGSL shader, shown with default parameters. Drag it onto an object to give it a ShaderMaterial using it.");
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if text_file && ui.button("Open in Code tab").clicked() {
                let p = path.clone();
                s.queue(move |w| super::code::request_open(w, p, 1));
            }
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(rel.to_string());
            }
            if ui.button("Show in file manager").clicked() {
                crate::project_ops::open_in_file_manager(path.parent().unwrap_or(&path));
            }
        });
    });
}

fn image_preview(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, rel: &str) {
    if s.inspector.preview.as_ref().is_none_or(|(p, _, _)| p != rel) {
        if let Some((_, old, _)) = s.inspector.preview.take() {
            world.resource_mut::<bevy_egui::EguiUserTextures>().remove_image(old.id());
        }
        let handle: Handle<Image> = world.resource::<AssetServer>().load(rel.to_string());
        let tex = world
            .resource_mut::<bevy_egui::EguiUserTextures>()
            .add_image(bevy_egui::EguiTextureHandle::Weak(handle.id()));
        s.inspector.preview = Some((rel.to_string(), handle, tex));
    }
    let Some((_, handle, tex)) = &s.inspector.preview else { return };
    let Some(size) = world.resource::<Assets<Image>>().get(handle).map(|i| i.size()) else {
        ui.weak("Loading…");
        return;
    };
    ui.weak(format!("{} × {} px", size.x, size.y));
    let w = ui.available_width().min(320.0);
    let h = w * size.y as f32 / size.x.max(1) as f32;
    ui.image((*tex, egui::vec2(w, h)));
}

/// The ⋮ / right-click menu of a component card (Unity's component context menu).
#[allow(clippy::too_many_arguments)]
fn component_menu(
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

/// Add a default component `t` to every target (one undo step).
fn queue_add(s: &mut EditorUiState, targets: &[Entity], t: TypeId, label: String) {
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

fn add_component_popup(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, targets: &[Entity]) {
    ui.set_min_width(260.0);
    let r = ui.add(egui::TextEdit::singleline(&mut s.inspector.add_search).hint_text("🔍 Search components"));
    r.request_focus();
    let search = s.inspector.add_search.to_lowercase();
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    let present: Vec<TypeId> = components_of(world, e).iter().filter_map(|r| r.type_id).collect();

    // Unity's "New script": create assets/scripts/<name>.rhai from the template and attach it.
    if standalone && ops::resolve_component_type(world, "Script").is_ok() {
        let name = s.inspector.add_search.trim().to_string();
        let label = if name.is_empty() { "📜 New script…".to_string() } else { format!("📜 New script \"{name}\"") };
        if ui
            .button(label)
            .on_hover_text("Create assets/scripts/<name>.rhai from the template, attach it and open it in the Code tab (type a name in the search box first)")
            .clicked()
        {
            let targets = targets.to_vec();
            let name = if name.is_empty() { "new_script".to_string() } else { name };
            s.queue(move |w| {
                let Some(dir) = w.resource::<EditorState>().mode.assets_dir().map(|d| d.join("scripts")) else { return };
                if let Some(path) = crate::project_ops::new_script_file(w, &dir, &name)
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
