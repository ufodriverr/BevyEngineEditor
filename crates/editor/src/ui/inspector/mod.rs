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

mod rect_card;
mod animator_live;
pub(crate) mod animator_view;
mod asset_view;
mod data_asset_view;
mod drop_target;
mod missing_card;
mod model_view;
mod model_rig;
mod rigidbody_info;
mod texture_view;
mod add_component;
mod fields;
use asset_view::*;
use add_component::*;
use fields::*;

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
        || t == TypeId::of::<editor_runtime::ui_rect::RectTransform>()
        || t == TypeId::of::<ChildOf>()
        || t == TypeId::of::<Children>()
        || t == TypeId::of::<Visibility>()
        || t == TypeId::of::<editor_runtime::Tag>()
        || t == TypeId::of::<editor_runtime::EditorOnly>()
        || t == TypeId::of::<editor_runtime::prefab_overrides::PrefabOverrides>()
        || t == TypeId::of::<editor_runtime::prefab_overrides::PrefabAttach>()
        // Drawn as one warning card per kept component (missing_card.rs).
        || t == TypeId::of::<editor_runtime::scene_format::MissingComponents>()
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
    super::object_field::begin(ui.ctx(), world);
    let panel = ui.max_rect();
    inspector_body(ui, world, s);
    // What the object fields asked for (show, open, pick), with the whole world.
    super::object_field::process(ui.ctx(), world, s);
    // A file dropped on the panel (not on a field): its component (Unity).
    drop_target::asset_drop(ui, world, s, panel);
}

fn inspector_body(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let selection = world.resource::<Selection>().clone();
    let Some(e) = selection.primary() else {
        if let Some(rel) = world.resource::<InspectedAsset>().0.clone() {
            super::animator_window::clear_selection(world);
            asset_inspector(ui, world, s, &rel);
            return;
        }
        // A state or transition selected in the Animator window.
        if super::animator_window::inspector(ui, world) {
            return;
        }
        ui.centered_and_justified(|ui| ui.weak("Nothing selected"));
        return;
    };
    if world.resource::<InspectedAsset>().0.is_some() {
        world.resource_mut::<InspectedAsset>().0 = None;
    }
    super::animator_window::clear_selection(world);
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
        // Unity's Tag under the name (for every selected object).
        let tags = crate::project_settings::current(world)
            .map(|(_, c)| c.tags)
            .unwrap_or_else(|_| editor_runtime::project::default_tags());
        let tag_of = |world: &World, t: Entity| {
            world.get::<editor_runtime::Tag>(t).map(|t| t.0.clone()).unwrap_or_else(|| editor_runtime::UNTAGGED.to_string())
        };
        let current = tag_of(world, e);
        let same = targets.iter().all(|t| tag_of(world, *t) == current);
        let mut picked = None;
        let mut add_tag = false;
        ui.horizontal(|ui| {
            ui.label("Tag").on_hover_text("What scripts find this object by: find_with_tag(\"Player\"), this.tag");
            let shown = if same { current.clone() } else { "—".to_string() };
            egui::ComboBox::from_id_salt("inspector_tag").selected_text(shown).show_ui(ui, |ui| {
                for t in &tags {
                    if ui.selectable_label(same && *t == current, t).clicked() {
                        picked = Some(t.clone());
                    }
                }
                ui.separator();
                if ui.button("Add Tag…").clicked() {
                    add_tag = true;
                }
            });
        });
        if let Some(t) = picked {
            for &target in &targets {
                let mut ec = world.entity_mut(target);
                if t == editor_runtime::UNTAGGED {
                    ec.remove::<editor_runtime::Tag>();
                } else {
                    ec.insert(editor_runtime::Tag(t.clone()));
                }
            }
            world.resource_mut::<History>().request_commit("Set Tag");
        }
        if add_tag {
            super::project_settings_tab::open(s, world, Some(super::project_settings_tab::SettingsCategory::Tags));
        }
        ui.horizontal(|ui| {
            ui.weak(format!("Entity {}  (id {})", e, e.to_bits()));
            // (A model's top node: the model object, not its hidden scene root.)
            if let Some(p) = editor_runtime::prefab_overrides::shown_parent(world, e) {
                ui.weak(format!("· parent: {}", ops::entity_label(world, p)));
            }
        });
        // The object's shader or script has an error.
        if let Some(assets) = world.resource::<EditorState>().mode.assets_dir() {
            let shader = world.get::<editor_shaders::ShaderMaterial>(e).map(|m| m.shader.clone()).filter(|p| !p.is_empty());
            let script = crate::project_ops::script_path(world, e);
            for (path, note) in [(shader, "not drawn until it compiles"), (script, "the script")] {
                let Some(path) = path else { continue };
                let Some(err) = world.get_resource::<crate::code_errors::CodeErrors>().and_then(|x| x.by_file.get(&path)).cloned() else { continue };
                ui.label(egui::RichText::new(format!("{path} ({note}):")).small());
                code_error_line(ui, s, &assets.join(&path), &err);
            }
        }
        if standalone
            && others.is_empty()
            && let Some((owner, path, is_prefab)) = crate::prefab_ops::owning_instance(world, e)
        {
            // Spawned from the file (its changes are overrides), or an object
            // of this scene put under the instance.
            let part = editor_runtime::prefab_overrides::part_of(world, e).is_some();
            let (kind, icon) = if is_prefab { ("prefab", "🔷") } else { ("model", "📦") };
            let path = if is_prefab { path } else { crate::model_import::shown_model_path(world, &path) };
            let overrides = editor_runtime::prefab_overrides::object_overrides(world, e);
            ui.horizontal_wrapped(|ui| {
                let (text, hover) = if part {
                    (
                        format!("{icon} Part of the {kind} {path}"),
                        "Changes here are saved with the scene as overrides of this instance (blue bar) and come back \
                         whenever it spawns. Revert puts the file's value back.",
                    )
                } else {
                    (
                        format!("{icon} Added to the {kind} {path}"),
                        "An object of this scene under the instance: saved with the scene and put back here whenever the \
                         instance spawns.",
                    )
                };
                ui.colored_label(OVERRIDE_BLUE, text).on_hover_text(hover);
                if ui.small_button("Select instance").clicked() {
                    world.resource_mut::<Selection>().set(owner);
                }
                if is_prefab && ui.small_button("Open prefab").on_hover_text("Edit the prefab by itself in Prefab Mode; every instance updates").clicked() {
                    s.queue(move |w| {
                        if let Some(rel) = w.get::<editor_runtime::Prefab>(owner).map(|p| p.path.clone()) {
                            super::prefab_stage::open_from_ui(w, &rel);
                        }
                    });
                }
            });
            // This part's overrides, each with its own Revert (also those
            // without a card: Name, Visibility, Tag, a removed component).
            if !overrides.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Overridden:").strong().color(OVERRIDE_BLUE));
                    for (component, removed) in overrides {
                        let short = component.rsplit("::").next().unwrap_or(&component).to_string();
                        let label = if removed { format!("{short} (removed)") } else { short.clone() };
                        ui.label(egui::RichText::new(label).strong());
                        super::prefab_stage::apply_override_button(ui, world, s, e, &component);
                        revert_override_button(ui, s, e, component);
                    }
                });
            }
        }
        ui.separator();

        // Rect Transform (UI objects; instead of Transform, as in Unity).
        let rect = TypeId::of::<editor_runtime::ui_rect::RectTransform>();
        let is_ui = world.get::<editor_runtime::ui_rect::RectTransform>(e).is_some();
        if is_ui && others.iter().all(|o| world.get::<editor_runtime::ui_rect::RectTransform>(*o).is_some()) {
            let type_path = <editor_runtime::ui_rect::RectTransform as bevy::reflect::TypePath>::type_path();
            let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), egui::Id::new(("rect_transform", e)), true);
            state
                .show_header(ui, |ui| {
                    ui.label(egui::RichText::new("Rect Transform").strong());
                    mixed_badge(ui, world, e, &others, Some(rect));
                    super::code::type_link(ui, world, type_path);
                    uses_button(ui, world, type_path);
                })
                .body(|ui| {
                    let before = (!others.is_empty()).then(|| crate::multi_edit::clone_component(world, e, rect)).flatten();
                    if rect_card::rect_transform_ui(ui, world, e) {
                        if !others.is_empty() {
                            crate::multi_edit::propagate(world, e, &others, rect, before.as_deref());
                        }
                        world.resource_mut::<History>().request_commit("Rect Transform");
                    }
                });
        }

        // Transform.
        if !is_ui && world.get::<Transform>(e).is_some() && others.iter().all(|o| world.get::<Transform>(*o).is_some()) {
            // The same header as other components: 📄 (Bevy's source) and 🔗 (who uses it).
            let type_path = <Transform as bevy::reflect::TypePath>::type_path();
            let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), egui::Id::new(("transform", e)), true);
            let overridden = override_of(world, e, &others, Some(TypeId::of::<Transform>()));
            state
                .show_header(ui, |ui| {
                    if overridden.is_some() {
                        override_bar(ui);
                    }
                    ui.label(egui::RichText::new("Transform").strong());
                    if let Some(path) = overridden.clone() {
                        super::prefab_stage::apply_override_button(ui, world, s, e, &path);
                        revert_override_button(ui, s, e, path);
                    }
                    mixed_badge(ui, world, e, &others, Some(TypeId::of::<Transform>()));
                    super::code::type_link(ui, world, type_path);
                    uses_button(ui, world, type_path);
                })
                .body(|ui| {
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
                if ui.small_button("Open").on_hover_text("Edit the prefab by itself in Prefab Mode; every instance updates").clicked() {
                    let rel = path.clone();
                    s.queue(move |w| super::prefab_stage::open_from_ui(w, &rel));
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

        // Model instance banner: its overrides and Unity's "Revert All".
        if standalone
            && others.is_empty()
            && let Some(path) = world.get::<editor_runtime::GltfModel>(e).map(|m| m.path.clone())
            && !path.trim().is_empty()
        {
            let path = crate::model_import::shown_model_path(world, &path);
            let n = crate::prefab_ops::override_count(world, e).unwrap_or(0);
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(OVERRIDE_BLUE, format!("📦 Model instance: {path}")).on_hover_text(
                    "Its parts are spawned from the file. Changes to them (rename, move, hide, add or remove \
                     components, add objects under them) are saved with the scene as overrides.",
                );
                if n == 0 {
                    ui.weak("no overrides");
                    return;
                }
                let o = world.get::<editor_runtime::prefab_overrides::PrefabOverrides>(e);
                let mut list: Vec<String> = o
                    .map(|o| {
                        o.entries
                            .iter()
                            .map(|x| {
                                let c = x.component.rsplit("::").next().unwrap_or(&x.component);
                                if x.value.is_empty() { format!("{} − {c}", x.object) } else { format!("{} · {c}", x.object) }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                list.extend(o.map(|o| o.removed.iter().map(|r| format!("{r} (deleted)")).collect::<Vec<_>>()).unwrap_or_default());
                ui.label(egui::RichText::new(format!("{n} override{}", if n == 1 { "" } else { "s" })).strong().color(OVERRIDE_BLUE))
                    .on_hover_text(format!("Changed in this instance (saved with the scene):\n{}", list.join("\n")));
                if ui.small_button("Revert all overrides").on_hover_text("Every part back to the model file (added objects go)").clicked() {
                    s.queue(move |w| {
                        if let Err(err) = crate::prefab_ops::revert_overrides(w, e) {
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
            .filter(|r| others.iter().all(|o| world.get_entity(*o).is_ok_and(|er| er.contains_id(r.id))))
            .partition(|r| {
                if standalone {
                    r.scene || r.live
                } else {
                    !ops::is_engine_type(&r.name) || is_key_engine_component(&r.short)
                }
            });

        let mut remove: Option<TypeId> = None;
        // Components of types this program doesn't know, kept from the file (Unity's Missing Script).
        if others.is_empty() {
            missing_card::missing_cards(ui, world, s, e);
        }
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
            && let Some(root) = crate::prefab_variants::shown_root(world, e)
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
    let overridden = override_of(world, e, others, row.type_id);
    let header_res = state.show_header(ui, |ui| {
        if overridden.is_some() {
            override_bar(ui);
        }
        let mut title = egui::RichText::new(&row.short).strong();
        if !row.reflected {
            title = title.weak();
        }
        let title = ui
            .add(egui::Label::new(title).sense(egui::Sense::click()))
            .on_hover_text(format!("{}\nRight-click: copy / paste / reset", row.name));
        title.context_menu(|ui| component_menu(ui, world, s, e, others, row, editable, remove));
        if let Some(path) = overridden.clone() {
            super::prefab_stage::apply_override_button(ui, world, s, e, &path);
            revert_override_button(ui, s, e, path);
        }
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
            let menu = ui.small_button("☰").on_hover_text("Component menu: copy, paste, reset, presets…");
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
            // A running Animator: tables, like Unity's Animator window while playing.
            if t == TypeId::of::<editor_runtime::animator::AnimatorLive>() {
                animator_live::live_card(ui, world, e);
                return;
            }
            live_state_ui(world, e, t, ui);
            return;
        }
        // A ragdoll: its parts as a table (bone names, full paths on hover).
        if t == TypeId::of::<editor_runtime::hitbox::Ragdoll>() && others.is_empty() {
            if crate::hitbox_ops::ragdoll_card(ui, world, e, editable) {
                world.resource_mut::<History>().request_commit(format!("Edit {}", row.short));
            }
            return;
        }
        // Splines: the knot list and Edit Spline; SplineAnimate's preview.
        if super::scene_tools::spline::inspector_card(ui, world, s, e, t) {
            return;
        }
        // A LineRenderer: Edit Points in the Scene view, above its fields.
        if t == TypeId::of::<editor_runtime::effects::LineRenderer>() {
            super::scene_tools::line_points::inspector_button(ui, s, e);
        }
        // A ProBuilder mesh: counts, Edit Mesh, material slots, export (not its long arrays).
        if t == TypeId::of::<editor_runtime::pro_mesh::ProMesh>() {
            super::scene_tools::mesh_edit::inspector_card(ui, world, s, e);
            return;
        }
        // Unity's Edit Collider: Scene view dots for the component's shape.
        if let Some(editor) = world.get_resource::<editor_runtime::shape_edit::ShapeEditors>().and_then(|r| r.get(t)) {
            super::shape_handles::inspector_button(ui, world, s, e, t, editor);
        }
        // Unity's Terrain tools (raise / lower, set height, smooth, paint, settings).
        if t == TypeId::of::<editor_runtime::terrain::Terrain>() {
            super::scene_tools::terrain::inspector_ui(ui, world, s, e);
        }
        // A NavMeshSurface: Bake / Clear and what the bake made.
        if t == TypeId::of::<editor_runtime::navmesh::NavMeshSurface>() {
            crate::navmesh_ops::surface_card(ui, world, e);
        }
        // Animation Rigging: status and Auto buttons (they commit their own undo step).
        if editable {
            super::ik_fields::card_tools(ui, world, s, e, t);
        }
        let before = (!others.is_empty()).then(|| crate::multi_edit::clone_component(world, e, t)).flatten();
        // (A ShaderMaterial's shader before this edit: a newly picked Shader
        // Graph brings its property defaults.)
        let shaders_before: Vec<(Entity, Option<String>)> = if t == TypeId::of::<editor_shaders::ShaderMaterial>() {
            std::iter::once(e)
                .chain(others.iter().copied())
                .map(|x| (x, world.get::<editor_shaders::ShaderMaterial>(x).map(|m| m.shader.clone())))
                .collect()
        } else {
            Vec::new()
        };
        let changed = named_fields_ui(world, e, t, ui) | component_ui(world, e, t, ui);
        if changed {
            if !others.is_empty() {
                crate::multi_edit::propagate(world, e, others, t, before.as_deref());
            }
            for (x, shader) in &shaders_before {
                crate::shadergraph_ops::shader_switched(world, *x, shader.as_deref());
            }
            world.resource_mut::<History>().request_commit(format!("Edit {}", row.short));
        }
        // A RigidBody3d while playing: Unity's Info foldout and an Apply row (forces).
        if row.short == "RigidBody3d" && others.is_empty() {
            rigidbody_info::card(ui, world, e);
        }
        // A model: Create Hitboxes / Create Ragdoll (Unity's Ragdoll Wizard).
        if t == TypeId::of::<editor_runtime::GltfModel>() && editable && others.is_empty() {
            crate::hitbox_ops::model_card(ui, world, s, e);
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
        // An Animator: its controller as a graph (Unity's Animator window).
        if row.short == "Animator"
            && let Some(path) = crate::animator_ops::animator_controller_of(world, e).filter(|p| !p.is_empty())
            && ui.button("Open Animator").on_hover_text(format!("Edit {path} in the Animator window")).clicked()
        {
            super::animator_window::open(world, &path, Some(e));
        }
    });
}

/// Unity's blue of instance overrides.
const OVERRIDE_BLUE: egui::Color32 = egui::Color32::from_rgb(120, 175, 255);

/// The type path of component `t` when it is an override on `e` (a part of a
/// prefab instance or model; one object selected).
fn override_of(world: &World, e: Entity, others: &[Entity], t: Option<TypeId>) -> Option<String> {
    if !others.is_empty() {
        return None;
    }
    let path = world.resource::<AppTypeRegistry>().read().get(t?).map(|r| r.type_info().type_path().to_string())?;
    editor_runtime::prefab_overrides::object_overrides(world, e).iter().any(|(c, _)| *c == path).then_some(path)
}

/// The blue bar in front of an overridden component's title (Unity's).
fn override_bar(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(3.0, 14.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, OVERRIDE_BLUE);
}

/// "Revert" for one overridden component of a part (one undo step).
fn revert_override_button(ui: &mut egui::Ui, s: &mut EditorUiState, e: Entity, type_path: String) {
    if ui
        .small_button("Revert")
        .on_hover_text("Changed in this instance (saved with the scene as an override). Revert: back to the file's value.")
        .clicked()
    {
        s.queue(move |w| {
            if let Err(err) = crate::prefab_ops::revert_component_override(w, e, &type_path) {
                crate::state::set_status(w, err);
            }
        });
    }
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
        let all_refs = |ui: &mut egui::Ui, world: &mut World| {
            if ui
                .button(format!("🔍 Find all references to {name}"))
                .on_hover_text("Every place the name appears in the indexed code (constructors, use lines, tests too), listed in the Code tab")
                .clicked()
            {
                super::code::request_references(world, &name);
                ui.close();
            }
        };
        if uses.is_empty() {
            ui.weak(format!("No function or script in the indexed code uses {name}."));
            ui.weak("Indexed: the project, plus the folders passed with --source (or the attached game's crate).");
            all_refs(ui, world);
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
        all_refs(ui, world);
        if let Some((path, line)) = open {
            super::code::request_open(world, path, line);
            ui.close();
        }
    });
}

