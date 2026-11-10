//! Object fields, like Unity's: a field that names an asset file (marked with
//! `#[reflect(@AssetField::…)]`, see `editor_runtime::asset_field`) or an
//! entity shows the thing it points at — its icon, name and type, "None" or
//! "Missing" — instead of a bare path.
//!
//! - drag a file from the Assets panel (or an object from the Hierarchy)
//!   onto it; a wrong type is refused;
//! - click: show it (the file in the Assets panel, the object in the
//!   Hierarchy, highlighted for a moment, Unity's "ping");
//! - double-click: open it (a script or shader in the Code tab, a scene, a
//!   material or texture in the Inspector) or select the object;
//! - ☉: a picker with the project's matching files (Assets) or the scene's
//!   objects and the files the scene uses (Scene), with a search.
//!
//! bevy-inspector-egui draws the components; [`install`] gives each marked
//! field an option ([`ObjectFieldOptions`]) and replaces the `String` and
//! `Entity` drawers, which draw an object field when they get the option
//! (`Entity` always) and the usual text box otherwise. What a field asks
//! for (ping, open, picker) is collected and done after the Inspector drew
//! ([`process`]), where the whole world is available.
//!
//! A `DataRef<T>` (`editor_runtime::data_asset`) is drawn as one such field
//! that only takes data asset files holding a `T` (drops, the picker).

use std::any::{Any, TypeId};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use bevy::ptr::PtrMut;
use bevy::prelude::*;
use bevy::reflect::structs::Struct;
use bevy::reflect::{PartialReflect, ReflectFromPtr, ReflectMut, ReflectRef, TypeInfo, TypeRegistry};
use bevy_egui::egui;
use bevy_inspector_egui::inspector_egui_impls::InspectorEguiImpl;
use bevy_inspector_egui::inspector_options::{InspectorOptions, ReflectInspectorOptions, Target};
use bevy_inspector_egui::reflect_inspector::{InspectorUi, ProjectorReflect};
use bevy_inspector_egui::restricted_world_view::ReflectBorrow;
use editor_runtime::asset_field::InspectorLayout;
use editor_runtime::data_asset::ReflectDataRef;
use editor_runtime::{AssetField, EditorOnly};

use super::EditorUiState;
use super::assets::AssetPayload;

/// The inspector option a marked `String` field gets.
#[derive(Clone, Copy, Debug)]
pub struct ObjectFieldOptions(pub AssetField);

/// What a field points at, for a ping or a select.
#[derive(Clone, Debug)]
enum Target2 {
    File(String),
    Name(String),
    Entity(Entity),
}

/// What a field asked for this frame (done by [`process`]).
#[derive(Clone, Debug)]
enum Action {
    Ping(Target2),
    Open(Target2),
    /// `data_type`: only data assets of this type (a `DataRef<T>` field).
    Pick { field: egui::Id, kind: PickKind, current: String, data_type: Option<String> },
    /// A function dropdown opened: list the functions of `target`'s script
    /// (empty: the inspected object) into egui memory at `key`.
    ScriptFunctions { key: egui::Id, target: String },
}

/// What a function dropdown lists (read when it opens, dropped when it closes).
#[derive(Clone, Debug)]
enum FunctionList {
    /// Why there is nothing to pick.
    Note(String),
    /// The script and its functions: (name, "name(args)").
    Functions { script: String, names: Vec<(String, String)> },
}

#[derive(Clone, Default)]
struct Actions(Vec<Action>);

/// A picked value waiting for its field (keyed by the field's id).
#[derive(Clone, Debug, Default)]
enum Picked {
    #[default]
    Nothing,
    Text(String),
    Entity(Option<Entity>),
}

/// What a picker lists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickKind {
    Asset(AssetField),
    Entity,
}

/// Unity's object picker ("Select Script"): one at a time, for one field.
pub struct Picker {
    field: egui::Id,
    kind: PickKind,
    current: String,
    scene_tab: bool,
    search: String,
    focus: bool,
    /// Assets tab: matching files (relative paths).
    files: Option<Vec<String>>,
    /// Scene tab: (value, label, icon) — files the scene uses, or objects.
    scene: Option<Vec<(String, String, &'static str)>>,
    /// The entity being inspected when it opened (it closes when that changes).
    inspected: Option<Entity>,
    /// A `DataRef<T>` field: only data assets holding this type (`T`'s path).
    data_type: Option<String>,
}

const ROOT_ID: &str = "object_field_assets_root";
/// Imported FBX models: generated GLB → the FBX (set by [`begin`]).
const FBX_SOURCES_ID: &str = "object_field_fbx_sources";
/// The project's collision layers, for Layer fields (set by [`begin`]).
const LAYERS_ID: &str = "object_field_layers";
/// The project's navigation areas, for NavMesh area fields (set by [`begin`]).
const NAV_AREAS_ID: &str = "object_field_nav_areas";

fn actions_id() -> egui::Id {
    egui::Id::new("object_field_actions")
}

fn push(ui: &egui::Ui, action: Action) {
    ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Actions>(actions_id()).0.push(action));
}

// ---- installing -------------------------------------------------------------

/// Startup (after every plugin registered its types): give marked fields
/// their option, and replace the `String` / `Entity` drawers.
pub fn install(registry: Res<AppTypeRegistry>) {
    install_in(&mut registry.write());
}

pub fn install_in(registry: &mut TypeRegistry) {
    let marked: Vec<(TypeId, Vec<(usize, AssetField)>)> = registry
        .iter()
        .filter_map(|r| {
            let fields: Vec<(usize, AssetField)> = AssetField::fields_of(r.type_info())
                .into_iter()
                .filter(|(i, ..)| match r.type_info() {
                    bevy::reflect::TypeInfo::Struct(s) => s.field_at(*i).is_some_and(|f| f.type_id() == TypeId::of::<String>()),
                    _ => false,
                })
                .map(|(i, _, kind)| (i, kind))
                .collect();
            (!fields.is_empty()).then(|| (r.type_id(), fields))
        })
        .collect();
    for (type_id, fields) in marked {
        let Some(reg) = registry.get_mut(type_id) else { continue };
        let mut options = reg.data::<ReflectInspectorOptions>().map(|o| o.0.clone()).unwrap_or_else(InspectorOptions::new);
        for (i, kind) in fields {
            options.insert(Target::Field(i), ObjectFieldOptions(kind));
        }
        reg.insert(ReflectInspectorOptions(options));
    }
    // Event rows (InspectorLayout::EventAction).
    let rows: Vec<TypeId> = registry
        .iter()
        .filter(|r| match r.type_info() {
            TypeInfo::Struct(s) => s.custom_attributes().get::<InspectorLayout>() == Some(&InspectorLayout::EventAction),
            _ => false,
        })
        .map(|r| r.type_id())
        .collect();
    for t in rows {
        if let Some(reg) = registry.get_mut(t) {
            reg.insert(InspectorEguiImpl::new(event_row_mut, event_row_readonly, event_row_many));
        }
    }
    // DataRef<T>: one object field taking data assets of T.
    let refs: Vec<TypeId> = registry.iter().filter(|r| r.data::<ReflectDataRef>().is_some()).map(|r| r.type_id()).collect();
    for t in refs {
        if let Some(reg) = registry.get_mut(t) {
            reg.insert(InspectorEguiImpl::new(data_ref_mut, data_ref_readonly, data_ref_many));
        }
    }
    if let Some(reg) = registry.get_mut(TypeId::of::<String>()) {
        reg.insert(InspectorEguiImpl::new(string_mut, string_readonly, string_many));
    }
    // A reference to another object that may be empty: the same object field.
    registry.register::<Option<Entity>>();
    if let Some(reg) = registry.get_mut(TypeId::of::<Option<Entity>>()) {
        reg.insert(InspectorEguiImpl::new(option_entity_mut, option_entity_readonly, entity_many));
    }
    if let Some(reg) = registry.get_mut(TypeId::of::<Entity>()) {
        reg.insert(InspectorEguiImpl::new(entity_mut, entity_readonly, entity_many));
    }
}

// ---- drawing ----------------------------------------------------------------

fn string_mut(value: &mut dyn Any, ui: &mut egui::Ui, options: &dyn Any, id: egui::Id, env: InspectorUi<'_, '_>) -> bool {
    let value = value.downcast_mut::<String>().expect("a String");
    match options.downcast_ref::<ObjectFieldOptions>() {
        Some(o) if o.0 == AssetField::Layer => layer_field(ui, value, id),
        Some(o) if o.0 == AssetField::NavArea => nav_area_field(ui, value, id),
        // Outside an event row: the inspected object's script.
        Some(o) if o.0 == AssetField::ScriptFunction => function_field(ui, value, id, "", 160.0),
        Some(o) if o.0 == AssetField::AnimationClip => super::clip_field::reflected_field(ui, value, id),
        Some(o) if o.0 == AssetField::Bone => super::ik_fields::bone_field(ui, value, id),
        Some(o) if o.0 == AssetField::MixerGroup => super::audio_mixer_window::output_field(ui, value, id),
        Some(o) => asset_field(ui, value, o.0, None, id, Some(env)),
        None if value.contains('\n') => ui.text_edit_multiline(value).changed(),
        None => ui.text_edit_singleline(value).changed(),
    }
}

fn string_readonly(value: &dyn Any, ui: &mut egui::Ui, options: &dyn Any, _: egui::Id, _: InspectorUi<'_, '_>) {
    let value = value.downcast_ref::<String>().expect("a String");
    match options.downcast_ref::<ObjectFieldOptions>() {
        Some(o) if o.0 == AssetField::AnimationClip => {
            ui.label(super::clip_field::readonly_text(ui.ctx(), value));
        }
        Some(o) if o.0 == AssetField::Bone => {
            ui.label(super::ik_fields::bone_text(value)).on_hover_text(value.as_str());
        }
        Some(o) if o.0 == AssetField::MixerGroup => {
            ui.label(super::audio_mixer_window::output_text(value)).on_hover_text(value.as_str());
        }
        Some(o) => {
            let (text, _) = asset_label(value, o.0, o.0.label(), None, None);
            ui.label(text);
        }
        None => {
            ui.label(value.as_str());
        }
    }
}

/// Several objects selected: one field for all of them when they agree.
fn string_many(
    ui: &mut egui::Ui,
    options: &dyn Any,
    id: egui::Id,
    env: InspectorUi<'_, '_>,
    values: &mut [&mut dyn PartialReflect],
    projector: &dyn ProjectorReflect,
) -> bool {
    let texts: Vec<String> =
        values.iter_mut().map(|v| projector(&mut **v).try_downcast_ref::<String>().cloned().unwrap_or_default()).collect();
    let mut temp = if texts.iter().all(|t| *t == texts[0]) { texts[0].clone() } else { String::new() };
    if !string_mut(&mut temp, ui, options, id, env) {
        return false;
    }
    for v in values.iter_mut() {
        if let Some(s) = projector(&mut **v).try_downcast_mut::<String>() {
            *s = temp.clone();
        }
    }
    true
}

/// A `DataRef<T>`: an object field taking data asset files of `T`.
fn data_ref_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, env: InspectorUi<'_, '_>) -> bool {
    let Some(info) = env.type_registry.get_type_data::<ReflectDataRef>(<dyn Any>::type_id(&*value)).cloned() else { return false };
    let Some(path) = info.path_mut(value) else { return false };
    asset_field(ui, path, AssetField::DataAsset, Some(info.data_type), id, Some(env))
}

fn data_ref_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, _: egui::Id, env: InspectorUi<'_, '_>) {
    let Some(info) = env.type_registry.get_type_data::<ReflectDataRef>(<dyn Any>::type_id(value)) else { return };
    let path = info.path(value).cloned().unwrap_or_default();
    let (text, _) = asset_label(&path, AssetField::DataAsset, editor_runtime::scene_format::short_path(info.data_type), None, None);
    ui.label(text);
}

/// Several objects selected: one field for all of them when they agree.
fn data_ref_many(
    ui: &mut egui::Ui,
    _: &dyn Any,
    id: egui::Id,
    env: InspectorUi<'_, '_>,
    values: &mut [&mut dyn PartialReflect],
    projector: &dyn ProjectorReflect,
) -> bool {
    let mut info: Option<ReflectDataRef> = None;
    let mut paths: Vec<String> = Vec::new();
    for v in values.iter_mut() {
        let Some(r) = projector(&mut **v).try_as_reflect_mut() else { return false };
        let any = r.as_any_mut();
        if info.is_none() {
            info = env.type_registry.get_type_data::<ReflectDataRef>(<dyn Any>::type_id(&*any)).cloned();
        }
        paths.push(info.as_ref().and_then(|i| i.path(any)).cloned().unwrap_or_default());
    }
    let Some(info) = info else { return false };
    let mut temp = if paths.iter().all(|p| *p == paths[0]) { paths.first().cloned().unwrap_or_default() } else { String::new() };
    if !asset_field(ui, &mut temp, AssetField::DataAsset, Some(info.data_type), id, Some(env)) {
        return false;
    }
    for v in values.iter_mut() {
        if let Some(r) = projector(&mut **v).try_as_reflect_mut()
            && let Some(p) = info.path_mut(r.as_any_mut())
        {
            *p = temp.clone();
        }
    }
    true
}

/// The type a data asset file holds (its first key), read from the file.
fn data_type_of_file(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().and_then(|t| editor_runtime::data_asset::type_of_text(&t))
}

/// "trigger_zone" for "scripts/trigger_zone.rhai" (known double extensions too).
fn file_title(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    for ext in [".material.ron", ".scn.ron", ".asset.ron"] {
        if let Some(stem) = name.strip_suffix(ext) {
            return stem;
        }
    }
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// The field's text and whether it points at nothing that exists.
/// `fbx`: the FBX an imported model's GLB came from (its name is shown).
/// `type_name`: what the field takes ("Script"; a data type's name for a `DataRef<T>`).
fn asset_label(value: &str, kind: AssetField, type_name: &str, root: Option<&Path>, fbx: Option<&str>) -> (egui::RichText, bool) {
    if value.trim().is_empty() {
        return (egui::RichText::new(format!("None ({type_name})")).weak(), false);
    }
    if let Some(source) = fbx {
        return (egui::RichText::new(format!("{} {}  (FBX {type_name})", kind.icon(), file_title(source))), false);
    }
    // A built-in asset (e.g. the Toggle's checkmark) lives in the program.
    let built_in = value.starts_with("embedded://");
    let missing = kind != AssetField::Object
        && !built_in
        && root.is_some_and(|r| !r.join(value).is_file())
        // A Spawner's primitive name ("cube") is no file.
        && !(kind == AssetField::ModelOrPrefab && !value.contains('.'));
    let title = if kind == AssetField::Object { value } else { file_title(value) };
    let text = if missing {
        egui::RichText::new(format!("Missing ({type_name}) {title}")).color(egui::Color32::from_rgb(235, 110, 100))
    } else if built_in {
        egui::RichText::new(format!("{} {title}  (built-in {type_name})", kind.icon()))
    } else {
        egui::RichText::new(format!("{} {title}  ({type_name})", kind.icon()))
    };
    (text, missing)
}

/// The field's frame; returns its response. `accept` says whether a hovering
/// payload fits (green) or not (red).
pub(super) fn field_frame(ui: &mut egui::Ui, text: egui::RichText, accept: Option<bool>) -> egui::Response {
    // Up to the panel's visible edge, leaving room for ☉. Not the available
    // width: in a grid cell that is last frame's column width, which this
    // field and ☉ make wider, so the field grew every frame (slid sideways).
    let visible = ui.clip_rect().right() - ui.cursor().min.x;
    let width = (visible - 30.0).clamp(80.0, 520.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 20.0), egui::Sense::click_and_drag());
    // Named for the UI tree, so editor.ui_find / ui_click find it by its text.
    let label = text.text().to_string();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    let visuals = ui.visuals();
    let stroke = match accept {
        Some(true) => egui::Stroke::new(1.5f32, egui::Color32::from_rgb(110, 200, 120)),
        Some(false) => egui::Stroke::new(1.5f32, egui::Color32::from_rgb(220, 90, 80)),
        None if resp.hovered() => visuals.widgets.hovered.bg_stroke,
        None => visuals.widgets.inactive.bg_stroke,
    };
    ui.painter().rect(rect, 3.0, visuals.extreme_bg_color, stroke, egui::StrokeKind::Inside);
    let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), rect.width() - 10.0, egui::TextStyle::Body);
    ui.painter().galley(egui::pos2(rect.left() + 5.0, rect.center().y - galley.size().y / 2.0), galley, visuals.text_color());
    resp
}

/// An FBX given to a model field names its generated GLB, what Bevy loads
/// (unchanged when the FBX was never imported).
fn fbx_to_generated(file: String, kind: AssetField, root: Option<&Path>) -> String {
    let model_field = matches!(kind, AssetField::Model | AssetField::ModelOrPrefab);
    match root {
        Some(root) if model_field && crate::model_import::is_fbx(&file) => crate::model_import::generated_for(root, &file).unwrap_or(file),
        _ => file,
    }
}

/// `data_type`: a `DataRef<T>` field, which only takes data assets holding `T` (its type path).
/// An asset path field outside a reflected component (no inspector world
/// view: not for `AssetField::Object`), e.g. a Shader Graph's Texture2D
/// property row on a ShaderMaterial. Drops, ☉ picker, ping and open work as
/// in a component field.
pub fn path_field(ui: &mut egui::Ui, value: &mut String, kind: AssetField, id: egui::Id) -> bool {
    asset_field(ui, value, kind, None, id, None)
}

fn asset_field(
    ui: &mut egui::Ui,
    value: &mut String,
    kind: AssetField,
    data_type: Option<&str>,
    id: egui::Id,
    mut env: Option<InspectorUi<'_, '_>>,
) -> bool {
    let mut changed = false;
    let root = ui.ctx().data(|d| d.get_temp::<PathBuf>(egui::Id::new(ROOT_ID)));
    let type_name = data_type.map(editor_runtime::scene_format::short_path).unwrap_or(kind.label());
    if let Some(Picked::Text(picked)) = ui.ctx().data_mut(|d| d.remove_temp::<Picked>(id.with("picked"))) {
        let picked = fbx_to_generated(picked, kind, root.as_deref());
        changed |= *value != picked;
        *value = picked;
    }
    let sources = ui.ctx().data(|d| d.get_temp::<std::sync::Arc<std::collections::HashMap<String, String>>>(egui::Id::new(FBX_SOURCES_ID)));
    let fbx = sources.as_ref().and_then(|s| s.get(value.as_str())).map(String::as_str);
    let (text, missing) = asset_label(value, kind, type_name, root.as_deref(), fbx);
    ui.horizontal(|ui| {
        // What hovers: a file (Assets panel) or an object (Hierarchy).
        let file = egui::DragAndDrop::payload::<AssetPayload>(ui.ctx());
        let object = egui::DragAndDrop::payload::<super::hierarchy::DragEntity>(ui.ctx());
        let fits = |p: &str| {
            kind.accepts(p)
                && data_type.is_none_or(|t| root.as_deref().and_then(|r| data_type_of_file(&r.join(p))).as_deref() == Some(t))
        };
        let pointer_over = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        let accept = if !pointer_over {
            None
        } else if let Some(f) = &file {
            Some(fits(&f.relative))
        } else if object.is_some() {
            Some(kind == AssetField::Object)
        } else {
            None
        };
        let resp = field_frame(ui, text, accept);
        if let Some(f) = resp.dnd_release_payload::<AssetPayload>()
            && fits(&f.relative)
        {
            let dropped = fbx_to_generated(f.relative.clone(), kind, root.as_deref());
            changed |= *value != dropped;
            *value = dropped;
        }
        if kind == AssetField::Object
            && let Some(o) = resp.dnd_release_payload::<super::hierarchy::DragEntity>()
            && let Some(name) = env.as_mut().and_then(|env| entity_name(env, o.0))
        {
            changed |= *value != name;
            *value = name;
        }
        let target = if kind == AssetField::Object { Target2::Name(value.clone()) } else { Target2::File(value.clone()) };
        if !value.is_empty() {
            let hint = if kind == AssetField::Object {
                "Click: show it in the Hierarchy · Double-click: select it"
            } else if missing {
                "The file is not in the assets folder"
            } else {
                "Click: show it in the Assets panel · Double-click: open it"
            };
            let resp = resp.clone().on_hover_text(format!("{value}\n{hint}"));
            if resp.double_clicked() {
                push(ui, Action::Open(target.clone()));
            } else if resp.clicked() {
                push(ui, Action::Ping(target.clone()));
            }
        } else {
            resp.clone().on_hover_text(if kind == AssetField::Object {
                "Drop an object from the Hierarchy here, or pick one with ☉"
            } else {
                "Drop a file from the Assets panel here, or pick one with ☉"
            });
        }
        resp.context_menu(|ui| {
            if !value.is_empty() {
                if ui.button(if kind == AssetField::Object { "Show in Hierarchy" } else { "Show in Assets" }).clicked() {
                    push(ui, Action::Ping(target.clone()));
                    ui.close();
                }
                if ui.button(if kind == AssetField::Object { "Select" } else { "Open" }).clicked() {
                    push(ui, Action::Open(target.clone()));
                    ui.close();
                }
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(value.clone());
                    ui.close();
                }
                if ui.button("Clear").clicked() {
                    value.clear();
                    changed = true;
                    ui.close();
                }
            }
        });
        if ui.small_button("☉").on_hover_text(format!("Select {type_name}…")).clicked() {
            push(ui, Action::Pick { field: id, kind: PickKind::Asset(kind), current: value.clone(), data_type: data_type.map(str::to_string) });
        }
    });
    changed
}

/// The `Name` of `entity` through the inspector's world view (None without one).
fn entity_name(env: &mut InspectorUi<'_, '_>, entity: Entity) -> Option<String> {
    let registry = env.type_registry;
    let world = env.context.world.as_mut()?;
    match world.get_entity_component_reflect(entity, TypeId::of::<Name>(), registry).ok()? {
        ReflectBorrow::Mutable(value) => value.downcast_ref::<Name>().map(|n| n.as_str().to_string()),
        ReflectBorrow::Immutable(value) => value.downcast_ref::<Name>().map(|n| n.as_str().to_string()),
    }
}

fn entity_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, mut env: InspectorUi<'_, '_>) -> bool {
    let value = value.downcast_mut::<Entity>().expect("an Entity");
    let mut changed = false;
    if let Some(Picked::Entity(Some(picked))) = ui.ctx().data_mut(|d| d.remove_temp::<Picked>(id.with("picked"))) {
        changed |= *value != picked;
        *value = picked;
    }
    let exists = env.context.world.as_ref().is_none_or(|w| w.contains_entity(*value));
    let text = if *value == Entity::PLACEHOLDER {
        egui::RichText::new("None (Entity)").weak()
    } else if !exists {
        egui::RichText::new(format!("Missing (Entity) {value}")).color(egui::Color32::from_rgb(235, 110, 100))
    } else {
        let name = entity_name(&mut env, *value).unwrap_or_else(|| format!("Entity {value}"));
        egui::RichText::new(format!("▣ {name}  (Entity)"))
    };
    ui.horizontal(|ui| {
        let hovering = ui.rect_contains_pointer(ui.available_rect_before_wrap())
            && egui::DragAndDrop::has_payload_of_type::<super::hierarchy::DragEntity>(ui.ctx());
        let resp = field_frame(ui, text, hovering.then_some(true));
        if let Some(o) = resp.dnd_release_payload::<super::hierarchy::DragEntity>() {
            changed |= *value != o.0;
            *value = o.0;
        }
        if exists && *value != Entity::PLACEHOLDER {
            let resp = resp.on_hover_text(format!("{value}\nClick: show it in the Hierarchy · Double-click: select it"));
            if resp.double_clicked() {
                push(ui, Action::Open(Target2::Entity(*value)));
            } else if resp.clicked() {
                push(ui, Action::Ping(Target2::Entity(*value)));
            }
        }
        if ui.small_button("☉").on_hover_text("Select an object…").clicked() {
            push(ui, Action::Pick { field: id, kind: PickKind::Entity, current: value.to_bits().to_string(), data_type: None });
        }
    });
    changed
}

/// `Option<Entity>` (a game component's `#[entities] pub door: Option<Entity>`):
/// the object field of an `Entity`, where the empty field is `None`. Without
/// this the Inspector offers a None / Some menu whose Some can't be made
/// (`Entity` has no default to build it from).
fn option_entity_mut(value: &mut dyn Any, ui: &mut egui::Ui, options: &dyn Any, id: egui::Id, env: InspectorUi<'_, '_>) -> bool {
    let value = value.downcast_mut::<Option<Entity>>().expect("an Option<Entity>");
    // The picker's "None" row: an `Entity` field ignores it, this one takes it.
    let cleared = ui.ctx().data(|d| d.get_temp::<Picked>(id.with("picked"))).is_some_and(|p| matches!(p, Picked::Entity(None)));
    // The widget draws an `Entity`; the placeholder is its picture of "no
    // object" and never leaves this function.
    let mut shown = value.unwrap_or(Entity::PLACEHOLDER);
    let mut changed = entity_mut(&mut shown, ui, options, id, env);
    if cleared {
        shown = Entity::PLACEHOLDER;
        changed |= value.is_some();
    }
    if changed {
        *value = (shown != Entity::PLACEHOLDER).then_some(shown);
    }
    changed
}

fn option_entity_readonly(value: &dyn Any, ui: &mut egui::Ui, options: &dyn Any, id: egui::Id, env: InspectorUi<'_, '_>) {
    match value.downcast_ref::<Option<Entity>>().expect("an Option<Entity>") {
        Some(entity) => entity_readonly(entity, ui, options, id, env),
        None => {
            ui.weak("None (Entity)");
        }
    }
}

fn entity_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, _: egui::Id, mut env: InspectorUi<'_, '_>) {
    let value = *value.downcast_ref::<Entity>().expect("an Entity");
    let name = entity_name(&mut env, value).unwrap_or_else(|| format!("Entity {value}"));
    let resp = ui.add(egui::Label::new(format!("▣ {name}")).sense(egui::Sense::click()));
    if resp.on_hover_text(format!("{value}\nClick: show it in the Hierarchy")).clicked() {
        push(ui, Action::Ping(Target2::Entity(value)));
    }
}

fn entity_many(
    ui: &mut egui::Ui,
    _: &dyn Any,
    _: egui::Id,
    _: InspectorUi<'_, '_>,
    _: &mut [&mut dyn PartialReflect],
    _: &dyn ProjectorReflect,
) -> bool {
    ui.weak("(differs per object)");
    false
}

// ---- after the Inspector drew -------------------------------------------------

/// A collision layer: a list of the project's layers (Unity's Layer menu).
/// A name not in the list shows in red (it counts as the first layer).
fn layer_field(ui: &mut egui::Ui, value: &mut String, id: egui::Id) -> bool {
    let layers = ui.ctx().data(|d| d.get_temp::<Vec<String>>(egui::Id::new(LAYERS_ID))).unwrap_or_default();
    let known = layers.iter().any(|l| l == value);
    let shown = if known {
        egui::RichText::new(value.as_str())
    } else {
        egui::RichText::new(format!("{value} (not a layer)")).color(ui.visuals().error_fg_color)
    };
    let mut changed = false;
    egui::ComboBox::from_id_salt(id.with("layer")).selected_text(shown).show_ui(ui, |ui| {
        for (i, l) in layers.iter().enumerate() {
            if ui.selectable_label(l == value, format!("{i}: {l}")).clicked() && l != value {
                *value = l.clone();
                changed = true;
            }
        }
        ui.separator();
        ui.weak("Edit > Project Settings > Physics adds layers.");
    });
    changed
}

/// A navigation area: a list of the project's areas (Project Settings >
/// Navigation). A name not in the list shows in red (it counts as Walkable).
fn nav_area_field(ui: &mut egui::Ui, value: &mut String, id: egui::Id) -> bool {
    let areas = ui.ctx().data(|d| d.get_temp::<Vec<String>>(egui::Id::new(NAV_AREAS_ID))).unwrap_or_default();
    let known = areas.iter().any(|a| a.eq_ignore_ascii_case(value.trim()));
    let shown = if known {
        egui::RichText::new(value.as_str())
    } else {
        egui::RichText::new(format!("{value} (not an area)")).color(ui.visuals().error_fg_color)
    };
    let mut changed = false;
    egui::ComboBox::from_id_salt(id.with("nav_area")).selected_text(shown).show_ui(ui, |ui| {
        for (i, a) in areas.iter().enumerate() {
            if ui.selectable_label(a == value, format!("{i}: {a}")).clicked() && a != value {
                *value = a.clone();
                changed = true;
            }
        }
        ui.separator();
        ui.weak("Edit > Project Settings > Navigation adds areas.");
    });
    changed
}

// ---- event rows ----------------------------------------------------------------

/// The struct behind a drawer's `&mut dyn Any` (bevy-inspector-egui hands
/// drawers the value as `Any`; its type's `ReflectFromPtr` gives it back as
/// reflect, to reach the fields by name).
fn as_struct<'v>(value: &'v mut dyn Any, registry: &TypeRegistry) -> Option<&'v mut dyn Struct> {
    let t = (*value).type_id();
    let from_ptr = registry.get_type_data::<ReflectFromPtr>(t)?;
    // SAFETY: `value` is a value of type `t` (the drawer is registered for
    // `t` only, and `Any::type_id` is the concrete type's), and `from_ptr` is
    // `t`'s ReflectFromPtr, so it reads the pointer as the right type.
    let reflect = unsafe { from_ptr.as_reflect_mut(PtrMut::new(NonNull::from(value).cast::<u8>())) };
    match reflect.reflect_mut() {
        ReflectMut::Struct(s) => Some(s),
        _ => None,
    }
}

/// The inspector options of field `name` of struct type `t` (an object field's kind).
fn field_options<'r>(registry: &'r TypeRegistry, t: TypeId, name: &str) -> &'r dyn Any {
    let Some(reg) = registry.get(t) else { return &() };
    let TypeInfo::Struct(info) = reg.type_info() else { return &() };
    let Some(i) = info.index_of(name) else { return &() };
    reg.data::<ReflectInspectorOptions>().and_then(|o| o.0.get(Target::Field(i))).unwrap_or(&())
}

fn variant_of(s: &dyn Struct, field: &str) -> String {
    match s.field(field).map(|f| f.reflect_ref()) {
        Some(ReflectRef::Enum(e)) => e.variant_name().to_string(),
        _ => String::new(),
    }
}

/// Unity's event row: the action and its function (or scene) on one line,
/// the object it acts on under it (instead of four labelled rows).
fn event_row_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, mut env: InspectorUi<'_, '_>) -> bool {
    let t = (*value).type_id();
    let registry = env.type_registry;
    let Some(s) = as_struct(value, registry) else {
        ui.weak("(this entry can't be shown)");
        return false;
    };
    let action = variant_of(s, "action");
    let target = s.field("target").and_then(|f| f.try_downcast_ref::<String>()).cloned().unwrap_or_default();
    let mut changed = false;
    // The visible width, not the available one (in a grid cell that is last
    // frame's column width, which this row would widen every frame).
    let visible = ui.clip_rect().right() - ui.cursor().min.x;
    // Unity puts the action and its function on one line; a narrow
    // Inspector stacks them.
    let one_line = visible >= 300.0;
    let width = if one_line { (visible - 40.0) / 2.0 } else { (visible - 30.0).max(90.0) };
    ui.vertical(|ui| {
        let mut action_line = |ui: &mut egui::Ui| {
            // The action's dropdown (bevy-inspector-egui's enum combo) takes the default combo width.
            ui.spacing_mut().combo_width = width;
            if let Some(f) = s.field_mut("action") {
                changed |= env.ui_for_reflect_with_options(f, ui, id.with("action"), field_options(registry, t, "action"));
            }
            match action.as_str() {
                "CallFunction" => {
                    if let Some(f) = s.field_mut("function").and_then(|f| f.try_downcast_mut::<String>()) {
                        changed |= function_field(ui, f, id.with("function"), &target, width);
                    }
                }
                "LoadScene" => {
                    if let Some(f) = s.field_mut("scene") {
                        changed |= env.ui_for_reflect_with_options(f, ui, id.with("scene"), field_options(registry, t, "scene"));
                    }
                }
                _ => {}
            }
        };
        if one_line {
            ui.horizontal(|ui| action_line(ui));
        } else {
            action_line(ui);
        }
        // A scene switch acts on no object.
        if action != "LoadScene"
            && let Some(f) = s.field_mut("target")
        {
            changed |= env.ui_for_reflect_with_options(f, ui, id.with("target"), field_options(registry, t, "target"));
        }
    });
    changed
}

fn event_row_readonly(_: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, _: egui::Id, _: InspectorUi<'_, '_>) {
    ui.weak("(an event: edit it on an object you can change)");
}

fn event_row_many(
    ui: &mut egui::Ui,
    _: &dyn Any,
    _: egui::Id,
    _: InspectorUi<'_, '_>,
    _: &mut [&mut dyn PartialReflect],
    _: &dyn ProjectorReflect,
) -> bool {
    ui.weak("Select one object to edit its events");
    false
}

/// A function of the script on `target` (an object's name; empty: the
/// inspected object), picked from a list read when the pointer comes onto
/// the dropdown (so the popup opens with it and sizes to it) or, opened by
/// keyboard, when it opens. Like Unity's, it only lists; editor.set_component
/// sets any name.
fn function_field(ui: &mut egui::Ui, value: &mut String, id: egui::Id, target: &str, width: f32) -> bool {
    let key = id.with("functions");
    let shown = if value.is_empty() { egui::RichText::new("No Function").weak() } else { egui::RichText::new(format!("{value} ()")) };
    let mut changed = false;
    let has_list = ui.ctx().data(|d| d.get_temp::<FunctionList>(key).is_some());
    let combo = egui::ComboBox::from_id_salt(id.with("function"))
        .selected_text(shown)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            // As wide as the button: a wider popup at the panel's edge flips
            // to the left, and egui then shrinks its list to a few rows.
            // Long names are cut short; hovering shows them whole.
            ui.set_max_width(width);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            match ui.ctx().data(|d| d.get_temp::<FunctionList>(key)) {
                None => {
                    push(ui, Action::ScriptFunctions { key, target: target.to_string() });
                    ui.weak("Reading the script…");
                }
                Some(FunctionList::Note(note)) => {
                    // A note wraps (it explains; nothing to pick).
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                    ui.weak(note);
                }
                Some(FunctionList::Functions { script, names }) => {
                    ui.weak(&script).on_hover_text(&script);
                    if !value.is_empty() && !names.iter().any(|(n, _)| n == value) {
                        let missing = format!("{value}: not in the script");
                        ui.colored_label(ui.visuals().error_fg_color, &missing).on_hover_text(missing);
                    }
                    if ui.selectable_label(value.is_empty(), "No Function").clicked() {
                        changed |= !value.is_empty();
                        value.clear();
                        ui.close();
                    }
                    if names.is_empty() {
                        ui.weak("It has no functions yet.");
                    }
                    for (name, label) in names {
                        if ui.selectable_label(*value == name, &label).on_hover_text(&label).clicked() {
                            changed |= *value != name;
                            *value = name;
                            ui.close();
                        }
                    }
                }
            }
        });
    let open = combo.inner.is_some();
    let hovered = combo.response.hovered();
    // While the button is pressed it isn't "hovered" in egui; the list must
    // stay for the popup that the release opens (a popup that opens with a
    // one-line placeholder keeps that size, egui sizes it once).
    let pressed = combo.response.is_pointer_button_down_on();
    if hovered && !has_list {
        push(ui, Action::ScriptFunctions { key, target: target.to_string() });
    } else if !open && !hovered && !pressed && has_list {
        // Read again next time: the script may change meanwhile.
        ui.ctx().data_mut(|d| d.remove::<FunctionList>(key));
    }
    changed
}

/// `fn name(args)` lines of a Rhai script: (name, "name(args)").
pub(crate) fn rhai_functions(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let l = line.trim_start();
            let l = l.strip_prefix("private ").unwrap_or(l);
            let rest = l.strip_prefix("fn ")?;
            let open = rest.find('(')?;
            let name = rest[..open].trim();
            if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                return None;
            }
            let close = rest[open..].find(')').map_or(rest.len(), |c| open + c + 1);
            Some((name.to_string(), format!("{name}{}", &rest[open..close])))
        })
        .collect()
}

/// The functions of the script on the object named `target` (empty: the
/// inspected object), then the project's Rust `#[ui_callback]`s (any list
/// can call those, whatever its object).
fn script_functions(world: &mut World, target: &str) -> FunctionList {
    let rust: Vec<(String, String)> = world
        .get_resource::<editor_runtime::scripts::RegisteredScripts>()
        .map(|r| {
            r.0.iter()
                .filter(|s| s.kind == editor_runtime::scripts::ScriptKind::UiCallback)
                .map(|s| (s.name.clone(), format!("{} (Rust)", s.name)))
                .collect()
        })
        .unwrap_or_default();
    match rhai_script_functions(world, target) {
        FunctionList::Functions { script, mut names } => {
            names.extend(rust);
            FunctionList::Functions { script, names }
        }
        FunctionList::Note(_) if !rust.is_empty() && script_object_exists(world, target) => {
            FunctionList::Functions { script: "#[ui_callback] functions".into(), names: rust }
        }
        note => note,
    }
}

/// Whether the object a list entry names is there (empty: the inspected one).
fn script_object_exists(world: &mut World, target: &str) -> bool {
    target.trim().is_empty()
        || world.query_filtered::<&Name, Without<EditorOnly>>().iter(world).any(|n| n.as_str() == target)
}

/// The functions of the Rhai script on the object named `target` (empty:
/// the inspected object).
fn rhai_script_functions(world: &mut World, target: &str) -> FunctionList {
    let entity = if target.trim().is_empty() {
        world.resource::<crate::state::Selection>().primary()
    } else {
        world
            .query_filtered::<(Entity, &Name), Without<EditorOnly>>()
            .iter(world)
            .find(|(_, n)| n.as_str() == target)
            .map(|(e, _)| e)
    };
    let Some(e) = entity else { return FunctionList::Note(format!("No object named \"{target}\" in the scene")) };
    let label = crate::ops::entity_label(world, e);
    let path = crate::ops::resolve_component_type(world, "Script").ok().and_then(|(t, _)| {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        let rc = registry.get(t)?.data::<ReflectComponent>()?;
        let value = rc.reflect(world.get_entity(e).ok()?)?;
        value.reflect_path("path").ok()?.try_downcast_ref::<String>().cloned()
    });
    let Some(path) = path.filter(|p| !p.trim().is_empty()) else {
        return FunctionList::Note(format!("{label} has no Script: add one, then pick its function"));
    };
    let Some(root) = world.resource::<crate::state::EditorState>().mode.assets_dir() else {
        return FunctionList::Note("No project is open".into());
    };
    match std::fs::read_to_string(root.join(&path)) {
        Ok(text) => FunctionList::Functions { script: path, names: rhai_functions(&text) },
        Err(err) => FunctionList::Note(format!("{path}: {err}")),
    }
}

/// Show a file in the Assets panel after the Inspector drew (a clip
/// field's model).
pub(super) fn ping_later(ui: &egui::Ui, path: &str) {
    push(ui, Action::Ping(Target2::File(path.to_string())));
}

/// Before the Inspector draws: where the assets are (for "Missing"), the
/// project's collision layers (for Layer fields) and the inspected object's
/// clips (for clip fields).
pub fn begin(ctx: &egui::Context, world: &mut World) {
    super::clip_field::begin(ctx, world);
    super::ik_fields::begin(ctx, world);
    super::audio_mixer_window::begin_inspector(ctx, world);
    let layers = world.get_resource::<editor_runtime::project::GameSettings>().map(|s| s.physics.layers.clone()).unwrap_or_default();
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(LAYERS_ID), layers));
    let areas: Vec<String> = world
        .get_resource::<editor_runtime::project::GameSettings>()
        .map(|s| s.navigation.areas.iter().map(|a| a.name.clone()).collect())
        .unwrap_or_else(|| editor_runtime::navmesh::BUILT_IN_AREAS.iter().map(|a| a.to_string()).collect());
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(NAV_AREAS_ID), areas));
    let sources = world.get_resource::<crate::model_import::FbxImports>().map(|i| i.sources()).unwrap_or_default();
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(FBX_SOURCES_ID), std::sync::Arc::new(sources)));
    let root = world.resource::<crate::state::EditorState>().mode.assets_dir();
    ctx.data_mut(|d| match root {
        Some(r) => {
            d.insert_temp(egui::Id::new(ROOT_ID), r);
        }
        None => {
            d.remove::<PathBuf>(egui::Id::new(ROOT_ID));
        }
    });
}

/// Do what the fields asked for (with the whole world).
pub fn process(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    let Some(Actions(actions)) = ctx.data_mut(|d| d.remove_temp::<Actions>(actions_id())) else { return };
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    for action in actions {
        match action {
            Action::Ping(Target2::File(path)) => ping_file(world, s, &path, now),
            Action::Ping(target) => {
                if let Some(e) = resolve(world, &target) {
                    s.hierarchy.ping(world, e, now);
                    s.open_tab(super::EditorTab::Hierarchy);
                }
            }
            Action::Open(Target2::File(path)) => open_file(world, s, &path, now),
            Action::Open(target) => {
                if let Some(e) = resolve(world, &target) {
                    world.resource_mut::<crate::state::Selection>().set(e);
                }
            }
            Action::ScriptFunctions { key, target } => {
                let list = script_functions(world, &target);
                ctx.data_mut(|d| d.insert_temp(key, list));
                // The open dropdown shows it (and sizes to it) on the next frame.
                ctx.request_repaint();
            }
            Action::Pick { field, kind, current, data_type } => {
                let inspected = world.resource::<crate::state::Selection>().primary();
                s.picker = Some(Picker {
                    field,
                    kind,
                    current,
                    // Object names and entities live in the scene.
                    scene_tab: matches!(kind, PickKind::Entity | PickKind::Asset(AssetField::Object)),
                    search: String::new(),
                    focus: true,
                    files: None,
                    scene: None,
                    inspected,
                    data_type,
                });
            }
        }
    }
}

/// The entity a target names (an object by `Name`: the first one in the scene).
fn resolve(world: &mut World, target: &Target2) -> Option<Entity> {
    match target {
        Target2::Entity(e) => world.get_entity(*e).is_ok().then_some(*e),
        Target2::Name(name) => {
            let found = world.query_filtered::<(Entity, &Name), Without<EditorOnly>>().iter(world).find(|(_, n)| n.as_str() == name).map(|(e, _)| e);
            if found.is_none() {
                crate::state::set_status(world, format!("No object named \"{name}\" in the scene"));
            }
            found
        }
        Target2::File(_) => None,
    }
}

/// Show a file in the Assets panel: its folder, highlighted for a moment.
pub(crate) fn ping_file(world: &mut World, s: &mut EditorUiState, path: &str, now: f64) {
    let Some(root) = world.resource::<crate::state::EditorState>().mode.assets_dir() else { return };
    if !root.join(path).is_file() {
        crate::state::set_status(world, format!("{path} is not in the assets folder"));
        return;
    }
    s.assets.show_folder(Path::new(path).parent().map(Path::to_path_buf).unwrap_or_default());
    s.assets.search.clear();
    s.assets.ping = Some((path.to_string(), now));
    s.assets.reset_ping_scroll();
    s.open_tab(super::EditorTab::Assets);
}

/// Open a file the way its kind opens (as a double-click in the Assets panel
/// does, but a model or image shows in the Inspector instead of being added).
fn open_file(world: &mut World, s: &mut EditorUiState, path: &str, now: f64) {
    use editor_runtime::asset_field::{FileKind, file_kind};
    let Some(root) = world.resource::<crate::state::EditorState>().mode.assets_dir() else { return };
    let abs = root.join(path);
    if !abs.is_file() {
        crate::state::set_status(world, format!("{path} is not in the assets folder"));
        return;
    }
    match file_kind(path) {
        // Queued: it may ask about unsaved changes (a dialog in the UI state).
        FileKind::Scene => s.queue(move |w| super::request_open_scene(w, abs)),
        FileKind::Script | FileKind::Shader | FileKind::Data => super::code::request_open(world, abs, 1),
        _ => {
            ping_file(world, s, path, now);
            world.resource_mut::<crate::state::Selection>().clear();
            world.resource_mut::<super::inspector::InspectedAsset>().0 = Some(path.to_string());
        }
    }
}

// ---- the picker ---------------------------------------------------------------

/// Every file under `root` that `kind` takes (relative, forward slashes);
/// with `data_type`, only data assets holding that type.
fn matching_files(root: &Path, kind: AssetField, data_type: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            // Generated FBX imports are picked through their .fbx.
            if name.starts_with('.') || crate::model_import::is_hidden_entry(&name, path.is_dir()) {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if !kind.accepts(&rel) {
                continue;
            }
            if let Some(t) = data_type
                && data_type_of_file(&path).as_deref() != Some(t)
            {
                continue;
            }
            // Object shaders and full-screen effects are both .wgsl.
            if matches!(kind, AssetField::Shader | AssetField::Effect) {
                let effect = std::fs::read_to_string(&path).is_ok_and(|t| editor_shaders::is_post_process_source(&t));
                if effect != (kind == AssetField::Effect) {
                    continue;
                }
            }
            out.push(rel);
            if out.len() >= 20_000 {
                break;
            }
        }
    }
    out.sort_by_key(|p| p.to_lowercase());
    out
}

/// The scene's side of a picker: its objects (for names and entities), or
/// the files of `kind` its objects use.
fn scene_entries(world: &mut World, kind: PickKind) -> Vec<(String, String, &'static str)> {
    match kind {
        PickKind::Entity | PickKind::Asset(AssetField::Object) => {
            let mut out: Vec<(String, String, &'static str)> = world
                .query_filtered::<(Entity, &Name), Without<EditorOnly>>()
                .iter(world)
                .map(|(e, n)| {
                    let value = if kind == PickKind::Entity { e.to_bits().to_string() } else { n.as_str().to_string() };
                    (value, n.as_str().to_string(), "▣")
                })
                .collect();
            out.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
            if kind != PickKind::Entity {
                out.dedup_by(|a, b| a.0 == b.0);
            }
            out.truncate(20_000);
            out
        }
        PickKind::Asset(field_kind) => {
            let used = used_files(world, field_kind);
            used.into_iter().map(|p| (p.clone(), p, field_kind.icon())).collect()
        }
    }
}

/// Files of `kind` that the scene's marked fields name.
pub fn used_files(world: &mut World, kind: AssetField) -> Vec<String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let marked: Vec<(ReflectComponent, Vec<&'static str>)> = registry
        .iter()
        .filter_map(|r| {
            let names: Vec<&'static str> =
                AssetField::fields_of(r.type_info()).into_iter().filter(|(.., k)| *k == kind).map(|(_, n, _)| n).collect();
            if names.is_empty() {
                return None;
            }
            Some((r.data::<ReflectComponent>()?.clone(), names))
        })
        .collect();
    let mut out = std::collections::BTreeSet::new();
    let mut q = world.query_filtered::<EntityRef, Without<EditorOnly>>();
    for er in q.iter(world) {
        for (reflect, names) in &marked {
            let Some(value) = reflect.reflect(er) else { continue };
            let ReflectRef::Struct(s) = value.reflect_ref() else { continue };
            for name in names {
                if let Some(text) = s.field(name).and_then(|f| f.try_downcast_ref::<String>())
                    && !text.trim().is_empty()
                {
                    out.insert(text.clone());
                }
            }
        }
    }
    out.into_iter().collect()
}

/// The picker window (drawn after the panels).
pub fn picker_window(ctx: &egui::Context, world: &mut World, s: &mut EditorUiState) {
    let Some(picker) = s.picker.as_mut() else { return };
    // It belongs to the object being inspected.
    if world.resource::<crate::state::Selection>().primary() != picker.inspected {
        s.picker = None;
        return;
    }
    let root = world.resource::<crate::state::EditorState>().mode.assets_dir();
    if !picker.scene_tab && picker.files.is_none() {
        picker.files = Some(match (picker.kind, &root) {
            (PickKind::Asset(kind), Some(root)) if kind != AssetField::Object => matching_files(root, kind, picker.data_type.as_deref()),
            _ => Vec::new(),
        });
    }
    if picker.scene_tab && picker.scene.is_none() {
        picker.scene = Some(scene_entries(world, picker.kind));
    }
    let title = match picker.kind {
        PickKind::Asset(kind) => {
            format!("Select {}", picker.data_type.as_deref().map(editor_runtime::scene_format::short_path).unwrap_or(kind.label()))
        }
        PickKind::Entity => "Select Object".to_string(),
    };
    let only_scene = matches!(picker.kind, PickKind::Entity | PickKind::Asset(AssetField::Object));
    let mut open = true;
    let mut close = false;
    let mut picked: Option<String> = None;
    egui::Window::new(title)
        .id(egui::Id::new("object_picker"))
        .open(&mut open)
        .collapsible(false)
        .default_size([360.0, 460.0])
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!only_scene, |ui| {
                    if ui.selectable_label(!picker.scene_tab, "Assets").on_hover_text("Matching files in the project").clicked() {
                        picker.scene_tab = false;
                    }
                });
                let tip = if only_scene { "Objects in the open scene" } else { "Files the open scene's objects use" };
                if ui.selectable_label(picker.scene_tab, "Scene").on_hover_text(tip).clicked() {
                    picker.scene_tab = true;
                }
            });
            let search = ui.add(egui::TextEdit::singleline(&mut picker.search).hint_text("🔍 Search").desired_width(f32::INFINITY));
            if std::mem::take(&mut picker.focus) {
                search.request_focus();
            }
            ui.separator();
            let needle = picker.search.trim().to_lowercase();
            let rows: Vec<(String, String, String, &'static str)> = if picker.scene_tab {
                picker.scene.iter().flatten().map(|(v, label, icon)| (v.clone(), label.clone(), String::new(), *icon)).collect()
            } else {
                let icon = match picker.kind {
                    PickKind::Asset(k) => k.icon(),
                    PickKind::Entity => "▣",
                };
                picker
                    .files
                    .iter()
                    .flatten()
                    .map(|p| {
                        let dir = p.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
                        (p.clone(), file_title(p).to_string(), dir, icon)
                    })
                    .collect()
            };
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let none = ui.selectable_label(picker.current.is_empty() || picker.current == Entity::PLACEHOLDER.to_bits().to_string(), "None");
                if none.clicked() {
                    picked = Some(String::new());
                }
                if none.double_clicked() {
                    close = true;
                }
                let mut shown = 0;
                for (value, label, dir, icon) in &rows {
                    if !needle.is_empty() && !label.to_lowercase().contains(&needle) && !value.to_lowercase().contains(&needle) {
                        continue;
                    }
                    shown += 1;
                    let text = if dir.is_empty() { format!("{icon} {label}") } else { format!("{icon} {label}   {dir}") };
                    let resp = ui.selectable_label(picker.current == *value, text);
                    if resp.clicked() {
                        picked = Some(value.clone());
                    }
                    if resp.double_clicked() {
                        close = true;
                    }
                }
                if shown == 0 {
                    ui.weak(if rows.is_empty() && picker.scene_tab && !only_scene {
                        "The scene uses none yet."
                    } else if rows.is_empty() {
                        "Nothing of this type in the project."
                    } else {
                        "Nothing matches the search."
                    });
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                close = true;
            }
        });
    if let Some(value) = picked {
        // Applied at once, as in Unity; the field takes it on its next draw.
        let value_for_field = match picker.kind {
            PickKind::Entity => Picked::Entity(value.parse::<u64>().ok().and_then(Entity::try_from_bits)),
            PickKind::Asset(_) => Picked::Text(value.clone()),
        };
        ctx.data_mut(|d| d.insert_temp(picker.field.with("picked"), value_for_field));
        picker.current = value;
    }
    if !open || close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        s.picker = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_functions_are_its_fn_lines() {
        let text = "// x\nfn start() {}\n  fn name_entered(text) {\n}\nprivate fn helper(a, b) {}\nlet fn_x = 1;\n";
        let names: Vec<String> = rhai_functions(text).into_iter().map(|(_, l)| l).collect();
        assert_eq!(names, ["start()", "name_entered(text)", "helper(a, b)"]);
    }

    #[test]
    fn titles_drop_known_extensions() {
        assert_eq!(file_title("scripts/trigger_zone.rhai"), "trigger_zone");
        assert_eq!(file_title("materials/gold.material.ron"), "gold");
        assert_eq!(file_title("prefabs/lamp.scn.ron"), "lamp");
        assert_eq!(file_title("data/arena_tuning.asset.ron"), "arena_tuning");
        assert_eq!(file_title("noext"), "noext");
    }

    #[test]
    fn marked_fields_get_options_and_drawers() {
        let mut registry = TypeRegistry::default();
        registry.register::<editor_runtime::Prefab>();
        registry.register::<String>();
        registry.register::<Entity>();
        install_in(&mut registry);
        let options = registry.get_type_data::<ReflectInspectorOptions>(TypeId::of::<editor_runtime::Prefab>()).expect("options");
        let field = options.0.get(Target::Field(0)).and_then(|o| o.downcast_ref::<ObjectFieldOptions>()).expect("field 0");
        assert_eq!(field.0, AssetField::Prefab);
        assert!(registry.get_type_data::<InspectorEguiImpl>(TypeId::of::<String>()).is_some());
        // A DataRef<T> is drawn as one field.
        type Ref = editor_runtime::DataRef<editor_runtime::physics_material::PhysicsMaterial>;
        let mut registry = TypeRegistry::default();
        registry.register::<Ref>();
        install_in(&mut registry);
        assert!(registry.get_type_data::<InspectorEguiImpl>(TypeId::of::<Ref>()).is_some());
    }
}
