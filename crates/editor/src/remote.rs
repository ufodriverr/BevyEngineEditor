//! LLM / remote control: `editor.*` methods on top of the Bevy Remote Protocol.
//!
//! The editor serves JSON-RPC 2.0 over HTTP (default `http://127.0.0.1:15702`).
//! Bevy's built-in methods (`world.query`, `world.get_components`, `registry.schema`,
//! `schedule.list` …) are available too. Every `editor.*` method is implemented
//! as `fn(&mut World, Option<Value>) -> Result<Value, String>` and listed in
//! [`IMPLS`]. Names, help texts, parameter schemas and the "mutates the scene"
//! flag come from `editor_api_spec::METHODS` (shared with the MCP server).

use std::any::TypeId;

use bevy::prelude::*;
use bevy::asset::{EphemeralHandleBehavior, HandleDeserializeProcessor, HandleSerializeProcessor};
use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use editor_runtime::reflect_json::{JsonDeserializeProcessor, JsonSerializeProcessor};
use bevy::reflect::{PartialReflect, ReflectFromPtr, TypeRegistry};
use bevy::remote::{BrpError, BrpResult, RemotePlugin};
use serde::de::DeserializeSeed;
use serde_json::{Value, json};

use crate::ops;
use crate::state::{EditorState, Selection};

/// Where the remote API listens.
#[derive(Resource, Clone, Debug)]
pub struct RemoteInfo {
    pub port: u16,
    /// The port was already taken when the editor started (another editor or
    /// game listens there), so requests to it probably reach that other process.
    pub port_in_use: bool,
}

/// Can we listen on `port`? (Bevy's HTTP server fails silently when it can't.)
pub fn port_available(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

pub type MethodFn = fn(&mut World, Option<Value>) -> Result<Value, String>;

fn not_implemented(_world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    Err("this method is not implemented in this editor build yet".into())
}

fn implementation(name: &str) -> MethodFn {
    IMPLS.iter().find(|(n, _)| *n == name).map(|(_, f)| *f).unwrap_or(not_implemented)
}

/// Build the `RemotePlugin` with Bevy's default methods plus all `editor.*` methods.
pub fn remote_plugin() -> RemotePlugin {
    let mut plugin = RemotePlugin::default();
    for spec in editor_api_spec::METHODS {
        let func = implementation(spec.name);
        let mutates = spec.mutates;
        let name = spec.name;
        plugin = plugin.with_method_main(name, move |In(params): In<Option<Value>>, world: &mut World| -> BrpResult {
            // Someone is driving the editor: keep the UI tree for editor.ui_find fresh.
            let now = world.resource::<Time<Real>>().elapsed_secs_f64();
            world.get_resource_or_insert_with(crate::ui_tree::UiTree::default).keep_on(now);
            call(world, name, func, mutates, params).map_err(BrpError::internal)
        });
    }
    plugin
}

fn call(world: &mut World, name: &str, func: MethodFn, mutates: bool, params: Option<Value>) -> Result<Value, String> {
    let result = func(world, params);
    if mutates && result.is_ok() {
        crate::history::commit(world, &format!("LLM {}", name.trim_start_matches("editor.")));
    }
    result
}

/// Run a method by name without committing history (used by `editor.batch`,
/// which commits one undo step at the end).
pub fn dispatch(world: &mut World, method: &str, params: Option<Value>) -> Result<Value, String> {
    let method = if method.starts_with("editor.") { method.to_string() } else { format!("editor.{method}") };
    if editor_api_spec::find(&method).is_none() {
        return Err(format!("unknown method '{method}'"));
    }
    implementation(&method)(world, params)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub fn p<'a>(params: &'a Option<Value>, key: &str) -> Option<&'a Value> {
    params.as_ref().and_then(|v| v.get(key)).filter(|v| !v.is_null())
}

pub fn p_str(params: &Option<Value>, key: &str) -> Option<String> {
    p(params, key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

pub fn p_f32(params: &Option<Value>, key: &str) -> Option<f32> {
    p(params, key).and_then(|v| v.as_f64()).map(|v| v as f32)
}

pub fn p_bool(params: &Option<Value>, key: &str) -> Option<bool> {
    p(params, key).and_then(|v| v.as_bool())
}

pub fn json_vec2(v: &Value) -> Result<Vec2, String> {
    match v.as_array().map(|a| a.iter().map(|x| x.as_f64().map(|n| n as f32)).collect::<Option<Vec<f32>>>()) {
        Some(Some(n)) if n.len() == 2 => Ok(Vec2::new(n[0], n[1])),
        _ => Err(format!("expected [x, y], got {v}")),
    }
}

pub fn json_vec3(v: &Value) -> Result<Vec3, String> {
    if let Some(a) = v.as_array() {
        if a.len() == 3 {
            let f = |i: usize| a[i].as_f64().map(|x| x as f32).ok_or("vector components must be numbers");
            return Ok(Vec3::new(f(0)?, f(1)?, f(2)?));
        }
    } else if let Some(o) = v.as_object() {
        let f = |k: &str| o.get(k).and_then(|x| x.as_f64()).map(|x| x as f32).unwrap_or(0.0);
        return Ok(Vec3::new(f("x"), f("y"), f("z")));
    } else if let Some(n) = v.as_f64() {
        return Ok(Vec3::splat(n as f32));
    }
    Err(format!("expected [x, y, z], got {v}"))
}

pub fn vec3_json(v: Vec3) -> Value {
    json!([round(v.x), round(v.y), round(v.z)])
}

fn round(x: f32) -> f64 {
    ((x as f64) * 10000.0).round() / 10000.0
}

pub use editor_runtime::reflect_json::{json_color, merge_json};

pub fn color_json(c: Color) -> Value {
    let s = c.to_srgba();
    json!({ "hex": s.to_hex(), "rgba": [round(s.red), round(s.green), round(s.blue), round(s.alpha)] })
}

/// Resolve an entity reference: id number (Entity bits), "12v3", or a name / "Parent/Child" path.
pub fn resolve_entity(world: &mut World, v: &Value) -> Result<Entity, String> {
    if let Some(n) = v.as_u64() {
        let e = Entity::try_from_bits(n).ok_or_else(|| format!("invalid entity id {n}"))?;
        return world.get_entity(e).map(|_| e).map_err(|_| format!("entity {n} does not exist"));
    }
    let s = v.as_str().ok_or_else(|| format!("expected an entity id or name, got {v}"))?.trim();
    // An id ("4294967301") or the Hierarchy's "5v0".
    if let Some(e) = editor_runtime::reflect_json::parse_entity_ref(s)
        && world.get_entity(e).is_ok()
    {
        return Ok(e);
    }
    // Name or path.
    let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty()).collect();
    // A model's glTF scene root ("Scene0") is not a name of the scene: paths
    // go from the model object straight to its top nodes, as the Hierarchy shows them.
    let mut q = world.query_filtered::<(Entity, &Name), (
        Without<editor_runtime::EditorOnly>,
        Without<editor_runtime::prefab_overrides::ModelSceneRoot>,
    )>();
    let named: Vec<(Entity, String, Option<Entity>)> = q
        .iter(world)
        .map(|(e, n)| (e, n.as_str().to_string(), editor_runtime::prefab_overrides::shown_parent(world, e)))
        .collect();
    let last = *parts.last().ok_or("empty entity name")?;
    let mut candidates: Vec<&(Entity, String, Option<Entity>)> = named.iter().filter(|(_, n, _)| n == last).collect();
    if candidates.is_empty() {
        candidates = named.iter().filter(|(_, n, _)| n.eq_ignore_ascii_case(last)).collect();
    }
    if parts.len() > 1 {
        candidates.retain(|(e, _, _)| {
            let mut cur = Some(*e);
            for part in parts.iter().rev() {
                let Some(c) = cur else { return false };
                let name_ok = named.iter().find(|(x, _, _)| *x == c).is_some_and(|(_, n, _)| n.eq_ignore_ascii_case(part));
                if !name_ok {
                    return false;
                }
                cur = named.iter().find(|(x, _, _)| *x == c).and_then(|(_, _, p)| *p);
            }
            true
        });
    }
    // A prefab instance and its prefab's own root share a name, and a model's
    // nodes often repeat it too ("Rock" > "Rock" > Scene > "Rock"): a name
    // means the outermost instance, as in the Hierarchy. Matches inside another
    // matching instance (prefab or model) drop out; a path still reaches them.
    if candidates.len() > 1 {
        let ids: Vec<Entity> = candidates.iter().map(|c| c.0).collect();
        let inside_match = |e: Entity| {
            let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
            while let Some(a) = cur {
                if ids.contains(&a) && editor_runtime::components::is_instance_root(world, a) {
                    return true;
                }
                cur = world.get::<ChildOf>(a).map(|c| c.parent());
            }
            false
        };
        candidates.retain(|(e, _, _)| !inside_match(*e));
    }
    match candidates.len() {
        0 => Err(format!("no entity named '{s}'")),
        1 => Ok(candidates[0].0),
        n => {
            candidates.sort_by_key(|c| c.0.index());
            warn!("{n} entities are named '{s}'; using the first ({})", candidates[0].0);
            Ok(candidates[0].0)
        }
    }
}

pub fn entity_param(world: &mut World, params: &Option<Value>) -> Result<Entity, String> {
    let v = p(params, "entity").ok_or("missing 'entity' (id or name)")?.clone();
    resolve_entity(world, &v)
}

pub fn entities_param(world: &mut World, params: &Option<Value>) -> Result<Vec<Entity>, String> {
    if let Some(list) = p(params, "entities").and_then(|v| v.as_array()).cloned() {
        return list.iter().map(|v| resolve_entity(world, v)).collect();
    }
    Ok(vec![entity_param(world, params)?])
}

pub fn entity_ref_json(world: &World, e: Entity) -> Value {
    json!({ "id": e.to_bits(), "name": ops::entity_label(world, e) })
}

/// Reflect JSON of a value. Asset handles are written as their asset path (or uuid).
pub fn reflect_to_json(value: &dyn PartialReflect, registry: &TypeRegistry) -> Result<Value, String> {
    let handles = HandleSerializeProcessor { ephemeral_handle_behavior: EphemeralHandleBehavior::Silent };
    let processor = JsonSerializeProcessor { handles: Some(handles) };
    serde_json::to_value(TypedReflectSerializer::with_processor(value, registry, &processor)).map_err(|e| e.to_string())
}

pub fn json_to_reflect(type_id: TypeId, value: &Value, registry: &TypeRegistry) -> Result<Box<dyn PartialReflect>, String> {
    let reg = registry.get(type_id).ok_or("type not registered")?;
    let mut processor = JsonDeserializeProcessor { handles: None };
    TypedReflectDeserializer::with_processor(reg, registry, &mut processor).deserialize(value).map_err(|e| e.to_string())
}

/// Deserialize reflect JSON into a value of `type_id`; asset paths in handle fields are loaded.
pub fn json_to_reflect_world(world: &World, type_id: TypeId, value: &Value) -> Result<Box<dyn PartialReflect>, String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = registry.get(type_id).ok_or("type not registered")?;
    let mut server = world.resource::<AssetServer>().clone();
    let mut processor = JsonDeserializeProcessor { handles: Some(HandleDeserializeProcessor { load_from_path: &mut server }) };
    TypedReflectDeserializer::with_processor(reg, &registry, &mut processor)
        .deserialize(value)
        .map_err(|e| e.to_string())
}

/// The project folder, or an error explaining that attached mode has none.
pub fn require_project(world: &World) -> Result<std::path::PathBuf, String> {
    world.resource::<EditorState>().mode.project_dir().cloned().ok_or_else(|| {
        "no project is open: the editor is attached to a running game, so scene files, assets, undo/redo and \
         building are not available. Inspect and edit the live world instead (scene_tree, find, entity, set_component, ...)."
            .to_string()
    })
}

/// A component's value as JSON (None if not reflected / not serializable).
pub fn component_json(world: &World, e: Entity, type_id: TypeId) -> Option<Value> {
    let value = ops::reflect_component(world, e, type_id)?;
    let registry = world.resource::<AppTypeRegistry>().read();
    reflect_to_json(value.as_partial_reflect(), &registry).ok()
}

/// Debug string of a resource's value (for the States panel).
pub fn resource_debug_string(world: &World, type_id: TypeId) -> Option<String> {
    let cid = world.components().get_id(type_id)?;
    let ptr = world.get_resource_by_id(cid)?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let from_ptr = registry.get_type_data::<ReflectFromPtr>(type_id)?;
    // SAFETY: the pointer is a resource of `type_id`.
    let value = unsafe { from_ptr.as_reflect(ptr) };
    Some(format!("{value:?}"))
}

pub fn resource_json(world: &World, type_id: TypeId) -> Option<Value> {
    let cid = world.components().get_id(type_id)?;
    let ptr = world.get_resource_by_id(cid)?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let from_ptr = registry.get_type_data::<ReflectFromPtr>(type_id)?;
    // SAFETY: the pointer is a resource of `type_id`.
    let value = unsafe { from_ptr.as_reflect(ptr) };
    reflect_to_json(value.as_partial_reflect(), &registry).ok()
}

// ---------------------------------------------------------------------------
// Methods
// ---------------------------------------------------------------------------

fn m_help(_world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    Ok(Value::Array(
        editor_api_spec::METHODS
            .iter()
            .map(|m| {
                json!({
                    "method": m.name,
                    "mutates_scene": m.mutates,
                    "implemented": IMPLS.iter().any(|(n, _)| *n == m.name),
                    "help": m.help,
                    "params": serde_json::from_str::<Value>(m.params_schema).unwrap_or(Value::Null),
                })
            })
            .collect(),
    ))
}

fn m_info(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    let st = world.resource::<EditorState>().clone();
    let sim = format!("{:?}", crate::playmode::sim_state(world));
    let paused = world.resource::<Time<Virtual>>().is_paused();
    let h = world.resource::<crate::history::History>();
    let (undo, redo, dirty) = (h.undo_count(), h.redo_count(), h.is_dirty());
    let selection: Vec<Value> =
        world.resource::<Selection>().entities.clone().iter().map(|e| entity_ref_json(world, *e)).collect();
    let cam = crate::remote_world::editor_camera_json(world);
    let remote = world.get_resource::<RemoteInfo>().cloned();
    let scene_entities = if st.mode.is_standalone() { editor_runtime::scene::collect_scene_entities(world).len() } else { 0 };
    Ok(json!({
        "mode": if st.mode.is_standalone() { "standalone" } else { "attached" },
        "project_dir": st.mode.project_dir().map(|p| p.display().to_string()),
        "scene_path": st.scene_path.as_ref().map(|p| p.display().to_string()),
        "scene_asset_path": st.scene_asset_path(),
        // While playing: the scene the game runs (a script's load_scene changes it; Stop returns).
        "running_scene": (sim != "Editing")
            .then(|| world.get_resource::<editor_runtime::scene_switch::SceneSwitch>().map(|s| s.current.clone()))
            .flatten(),
        "unsaved_changes": dirty,
        // Prefab Mode: the prefab shown instead of the scene (scene_path is its file); see editor.prefab_stage.
        "prefab_mode": crate::prefab_mode::current(world),
        "simulation": sim,
        "virtual_time_paused": paused,
        "view": format!("{:?}", st.view),
        "tool": st.tool.name(),
        "selection": selection,
        "scene_entities": scene_entities,
        "total_entities": world.entities().count_spawned(),
        "undo_steps": undo,
        "redo_steps": redo,
        "editor_camera": cam,
        "remote_port": remote.as_ref().map(|r| r.port),
        "port_in_use": remote.as_ref().is_some_and(|r| r.port_in_use),
        "ui_input_pending": world.get_resource::<crate::synthetic_input::SyntheticInput>().map_or(0, |s| s.pending()),
        // A text field has keyboard focus: keys (also Ctrl+Z) go to it; Escape leaves it.
        "ui_text_focus": world.resource::<crate::ui::EguiFocus>().wants_keyboard,
        // Playing: the game has the keyboard and mouse (Game view focus: Play or a
        // click on the game gives it; Escape or a click elsewhere takes it back).
        "game_focus": st.game_focus,
        // A project with its own Rust code: its binaries and Recompile Game Code.
        "game_code": crate::game_build::info(world),
        "build": crate::game_build::player_build_info(world),
        // Where the 3D view is, in pixels of a window screenshot (for editor.ui_*).
        "scene_view_rect": st.viewport_rect.map(|r| {
            let p = st.pixels_per_point;
            [r.min.x * p, r.min.y * p, r.width() * p, r.height() * p]
        }),
        // Game view: where the game's picture is (letterboxed), same pixels.
        "game_view_rect": st.game_rect.filter(|_| st.view == crate::state::ViewMode::Game).map(|r| {
            let p = st.pixels_per_point;
            [r.min.x * p, r.min.y * p, r.width() * p, r.height() * p]
        }),
    }))
}

/// Implementations of the methods declared in `editor_api_spec::METHODS`.
pub static IMPLS: &[(&str, MethodFn)] = &[
    ("editor.help", m_help),
    ("editor.info", m_info),
    ("editor.spawn", crate::remote_core::m_spawn),
    ("editor.set_transform", crate::remote_core::m_set_transform),
    ("editor.delete", crate::remote_core::m_delete),
    ("editor.create_prefab", crate::remote_core::m_create_prefab),
    ("editor.unpack_prefab", crate::remote_core::m_unpack_prefab),
    ("editor.select", crate::remote_core::m_select),
    ("editor.focus", crate::remote_core::m_focus),
    ("editor.new_scene", crate::remote_core::m_new_scene),
    ("editor.open_scene", crate::remote_core::m_open_scene),
    ("editor.save_scene", crate::remote_core::m_save_scene),
    ("editor.list_scenes", crate::remote_core::m_list_scenes),
    ("editor.project_settings", crate::project_settings::m_project_settings),
    ("editor.set_project_settings", crate::project_settings::m_set_project_settings),
    ("editor.input_actions", crate::project_settings::m_input_actions),
    ("editor.play", crate::remote_core::m_play),
    ("editor.pause", crate::remote_core::m_pause),
    ("editor.stop", crate::remote_core::m_stop),
    ("editor.step", crate::remote_core::m_step),
    ("editor.undo", crate::remote_core::m_undo),
    ("editor.redo", crate::remote_core::m_redo),
    ("editor.set_view", crate::remote_core::m_set_view),
    ("editor.show_tab", crate::remote_core::m_show_tab),
    ("editor.open_animator", crate::ui::animator_window::m_open_animator),
    ("editor.animator_graph", crate::ui::animator_window::m_animator_graph),
    ("editor.clip_choices", crate::animator_ops::m_clip_choices),
    ("editor.set_state_motion", crate::animator_ops::m_set_state_motion),
    ("editor.animator_layers", crate::animator_ops::api::m_animator_layers),
    ("editor.animator_state", crate::animator_ops::api::m_animator_state),
    ("editor.avatar_mask", crate::animator_ops::api::m_avatar_mask),
    ("editor.anim_play", crate::animator_ops::root_motion::m_anim_play),
    ("editor.animator_live", crate::animator_ops::root_motion::m_animator_live),
    ("editor.root_motion", crate::animator_ops::root_motion::m_root_motion),
    ("editor.compute_thresholds", crate::animator_ops::root_motion::m_compute_thresholds),
    ("editor.anim_clip_create", crate::anim_clip_ops::m_anim_clip_create),
    ("editor.anim_clip_edit", crate::anim_clip_ops::m_anim_clip_edit),
    ("editor.anim_clip_info", crate::anim_clip_ops::m_anim_clip_info),
    ("editor.anim_preview", crate::anim_clip_ops::m_anim_preview),
    ("editor.refresh", crate::refresh::m_refresh),
    ("editor.ui_layout", crate::ui_layout::m_ui_layout),
    ("editor.move_asset", crate::asset_ops::m_move_asset),
    ("editor.asset_uses", crate::asset_ops::m_asset_uses),
    ("editor.delete_asset", crate::asset_ops::m_delete_asset),
    ("editor.select_assets", crate::ui::assets::m_select_assets),
    ("editor.assets_rows", crate::ui::assets::m_assets_rows),
    ("editor.expand_model", crate::ui::assets::m_expand_model),
    ("editor.align_with_view", crate::ops::m_align_with_view),
    ("editor.import_files", crate::asset_import::m_import_files),
    ("editor.drop_files", crate::asset_import::m_drop_files),
    ("editor.model_rig", crate::rig_ops::m_model_rig),
    ("editor.set_model_rig", crate::rig_ops::m_set_model_rig),
    ("editor.retarget_check", crate::rig_ops::m_retarget_check),
    ("editor.model_sub_assets", crate::model_extract::m_model_sub_assets),
    ("editor.duplicate_sub_asset", crate::model_extract::m_duplicate_sub_asset),
    ("editor.extract_materials", crate::model_extract::m_extract_materials),
    ("editor.extract_textures", crate::model_extract::m_extract_textures),
    ("editor.texture_settings", crate::texture_settings::m_texture_settings),
    ("editor.set_texture_settings", crate::texture_settings::m_set_texture_settings),
    ("editor.profiler", crate::remote_core::m_profiler),
    ("editor.physics_debug", crate::remote_world::m_physics_debug),
    ("editor.physics_debug_query", crate::physics_query_debug::m_physics_debug_query),
    ("editor.body_info", crate::remote_world::m_body_info),
    ("editor.physics_apply", crate::remote_world::m_physics_apply),
    ("editor.navmesh_bake", crate::navmesh_ops::m_navmesh_bake),
    ("editor.navmesh_path", crate::navmesh_ops::m_navmesh_path),
    ("editor.navmesh_info", crate::navmesh_ops::m_navmesh_info),
    ("editor.particles", crate::particle_preview::m_particles),
    ("editor.particles_info", crate::particle_preview::m_particles_info),
    ("editor.raycast", crate::scene_queries::m_raycast),
    ("editor.overlap", crate::scene_queries::m_overlap),
    ("editor.shape_cast", crate::scene_queries::m_shape_cast),
    ("editor.bounds", crate::scene_queries::m_bounds),
    ("editor.drop_to_ground", crate::scene_queries::m_drop_to_ground),
    ("editor.place_between", crate::scene_queries::m_place_between),
    ("editor.player_prefs", crate::project_settings::m_player_prefs),
    ("editor.save_preset", crate::remote_world::m_save_preset),
    ("editor.apply_preset", crate::remote_world::m_apply_preset),
    ("editor.screenshot", crate::remote_core::m_screenshot),
    ("editor.record", crate::recorder::m_record),
    ("editor.ui_find", crate::remote_ui::m_ui_find),
    ("editor.ui_click", crate::remote_ui::m_ui_click),
    ("editor.ui_drag", crate::remote_ui::m_ui_drag),
    ("editor.ui_hover", crate::remote_ui::m_ui_hover),
    ("editor.ui_scroll", crate::remote_ui::m_ui_scroll),
    ("editor.ui_type", crate::remote_ui::m_ui_type),
    ("editor.ui_key", crate::remote_ui::m_ui_key),
    ("editor.logs", crate::remote_core::m_logs),
    ("editor.scene_tree", crate::remote_world::m_scene_tree),
    ("editor.find", crate::remote_world::m_find),
    ("editor.entity", crate::remote_world::m_entity),
    ("editor.duplicate", crate::remote_world::m_duplicate),
    ("editor.rename", crate::remote_world::m_rename),
    ("editor.reparent", crate::remote_world::m_reparent),
    ("editor.set_component", crate::remote_world::m_set_component),
    ("editor.add_component", crate::remote_world::m_add_component),
    ("editor.remove_component", crate::remote_world::m_remove_component),
    ("editor.edit_material_file", crate::remote_world::m_edit_material_file),
    ("editor.prefab_overrides", crate::remote_core::m_prefab_overrides),
    ("editor.prefab_replace", crate::remote_core::m_prefab_replace),
    ("editor.prefab_open", crate::prefab_mode::m_prefab_open),
    ("editor.prefab_close", crate::prefab_mode::m_prefab_close),
    ("editor.prefab_stage", crate::prefab_mode::m_prefab_stage),
    ("editor.prefab_save", crate::prefab_mode::m_prefab_save),
    ("editor.prefab_create_variant", crate::prefab_variants::m_prefab_create_variant),
    ("editor.prefab_variant_info", crate::prefab_variants::m_prefab_variant_info),
    ("editor.prefab_apply_override", crate::prefab_variants::m_prefab_apply_override),
    ("editor.set_material", crate::remote_world::m_set_material),
    ("editor.component_types", crate::remote_world::m_component_types),
    ("editor.camera", crate::remote_world::m_camera),
    ("editor.list_assets", crate::remote_world::m_list_assets),
    ("editor.create_asset", crate::data_asset_ops::m_create_asset),
    ("editor.data_asset", crate::data_asset_ops::m_data_asset),
    ("editor.inspect_asset", crate::model_preview::m_inspect_asset),
    ("editor.preview_state", crate::model_preview::m_preview_state),
    ("editor.systems", crate::remote_world::m_systems),
    ("editor.resources", crate::remote_world::m_resources),
    ("editor.build", crate::remote_world::m_build),
    ("editor.recompile", crate::remote_world::m_recompile),
    ("editor.create_script", crate::remote_world::m_create_script),
    ("editor.scripts", crate::script_files::m_scripts),
    ("editor.game_code", crate::remote_world::m_game_code),
    ("editor.preferences", crate::external_editor::m_preferences),
    ("editor.projects", crate::remote_core::m_projects),
    ("editor.open_project", crate::remote_core::m_open_project),
    ("editor.new_game", crate::remote_core::m_new_game),
    ("editor.batch", crate::remote_world::m_batch),
    ("editor.find_symbol", crate::remote_code::m_find_symbol),
    ("editor.type_source", crate::type_source::m_type_source),
    ("editor.find_references", crate::remote_code::m_find_references),
    ("editor.type_uses", crate::remote_code::m_type_uses),
    ("editor.code_map", crate::remote_code::m_code_map),
    ("editor.search", crate::remote_code::m_search),
    ("editor.script_api", crate::remote_code::m_script_api),
    ("editor.code_errors", crate::code_errors::m_code_errors),
    ("editor.script_breakpoints", crate::script_debugger::m_script_breakpoints),
    ("editor.script_debug", crate::script_debugger::m_script_debug),
    ("editor.read_source", crate::remote_code::m_read_source),
    ("editor.import_project", crate::import::m_import_project),
    ("editor.scatter", crate::ui::scene_tools::scatter::api::m_scatter),
    ("editor.scatter_erase", crate::ui::scene_tools::scatter::api::m_scatter_erase),
    ("editor.scatter_settings", crate::ui::scene_tools::scatter::api::m_scatter_settings),
    ("editor.spline_create", crate::spline_ops::m_spline_create),
    ("editor.spline_set", crate::spline_ops::m_spline_set),
    ("editor.spline_add_knot", crate::spline_ops::m_spline_add_knot),
    ("editor.spline_sample", crate::spline_ops::m_spline_sample),
    ("editor.terrain_create", crate::terrain_ops::m_terrain_create),
    ("editor.terrain_brush", crate::terrain_ops::m_terrain_brush),
    ("editor.terrain_generate", crate::terrain_ops::m_terrain_generate),
    ("editor.terrain_height", crate::terrain_ops::m_terrain_height),
    ("editor.terrain_layers", crate::terrain_ops::m_terrain_layers),
    ("editor.promesh_create", crate::promesh_ops::m_promesh_create),
    ("editor.promesh_info", crate::promesh_ops::m_promesh_info),
    ("editor.promesh_edit", crate::promesh_ops::m_promesh_edit),
    ("editor.promesh_set", crate::promesh_ops::m_promesh_set),
    ("editor.probuilderize", crate::promesh_ops::m_probuilderize),
    ("editor.promesh_export", crate::promesh_ops::m_promesh_export),
    ("editor.promesh_selection", crate::ui::scene_tools::mesh_edit::m_promesh_selection),
    ("editor.promesh_polyshape", crate::promesh_ops::m_promesh_polyshape),
    ("editor.promesh_uv", crate::promesh_ops::m_promesh_uv),
    ("editor.mesh_boolean", crate::mesh_boolean::m_mesh_boolean),
    ("editor.ik_add", crate::ik_editor::m_ik_add),
    ("editor.ik_info", crate::ik_editor::m_ik_info),
    ("editor.create_hitboxes", crate::hitbox_ops::m_create_hitboxes),
    ("editor.create_ragdoll", crate::hitbox_ops::m_create_ragdoll),
    ("editor.ragdoll", crate::hitbox_ops::m_ragdoll),
    ("editor.shadergraph_create", crate::shadergraph_ops::m_shadergraph_create),
    ("editor.shadergraph_info", crate::shadergraph_ops::m_shadergraph_info),
    ("editor.shadergraph_edit", crate::shadergraph_ops::m_shadergraph_edit),
    ("editor.shadergraph_nodes", crate::shadergraph_ops::m_shadergraph_nodes),
    ("editor.shadergraph_properties", crate::shadergraph_ops::m_shadergraph_properties),
    ("editor.shadergraph_preview", crate::ui::shader_graph_window::m_shadergraph_preview),
    ("editor.mixer_create", crate::mixer_ops::m_mixer_create),
    ("editor.mixer_info", crate::mixer_ops::m_mixer_info),
    ("editor.mixer_edit", crate::mixer_ops::m_mixer_edit),
    ("editor.build_dependencies", crate::remote_world::m_build_dependencies),
    ("editor.lighting", crate::lighting_ops::m_lighting),
    ("editor.lighting_bake", crate::lighting_ops::m_lighting_bake),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_name_means_the_instance() {
        let mut world = World::new();
        let inst = world.spawn((Name::new("Rock"), editor_runtime::Prefab { path: "prefabs/Rock.scn.ron".into() })).id();
        let inner = world.spawn((Name::new("Rock"), ChildOf(inst))).id();
        // The prefab's model has a node with the same name, deeper down.
        let scene = world.spawn((Name::new("Scene"), ChildOf(inner))).id();
        world.entity_mut(inner).insert(editor_runtime::GltfModel::default());
        world.spawn((Name::new("Rock"), ChildOf(scene)));
        assert_eq!(resolve_entity(&mut world, &json!("Rock")), Ok(inst));
        assert_eq!(resolve_entity(&mut world, &json!("Rock/Rock")), Ok(inner), "a path still reaches the prefab's root");
        // Two unrelated objects with one name stay ambiguous (the first is used, with a warning).
        let other = world.spawn(Name::new("Rock")).id();
        assert!(inst.index() < other.index());
        assert_eq!(resolve_entity(&mut world, &json!("Rock")), Ok(inst));
    }
}
