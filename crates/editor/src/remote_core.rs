//! Core `editor.*` method implementations: spawn, transform, delete, selection,
//! scenes, play mode, undo, screenshots. Registered in `remote::IMPLS`.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::PrimaryWindow;
use editor_runtime::{MaterialSpec, SimulationState};
use serde_json::{Value, json};

use crate::ops::{self, SpawnKind};
use crate::remote::*;
use crate::state::{EditorState, Selection, ViewMode};

fn transform_json(t: &Transform) -> Value {
    let (y, x, z) = t.rotation.to_euler(EulerRot::YXZ);
    json!({
        "position": vec3_json(t.translation),
        "rotation": vec3_json(Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())),
        "scale": vec3_json(t.scale),
    })
}

fn euler_to_quat(deg: Vec3) -> Quat {
    Quat::from_euler(EulerRot::YXZ, deg.y.to_radians(), deg.x.to_radians(), deg.z.to_radians())
}

pub fn m_spawn(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let spawned = spawn_object_from_params(world, params.clone())?;
    // `components` and `from` / `to` placement, in the same undo step.
    crate::scene_queries::spawn_extras(world, spawned, &params)
}

fn spawn_object_from_params(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let kind_name = p_str(&params, "kind").ok_or("missing 'kind'")?;
    if kind_name.eq_ignore_ascii_case("prefab") {
        let path = p_str(&params, "path").ok_or("kind=prefab needs 'path' (a scene file, e.g. prefabs/lamp.scn.ron)")?;
        let parent = match p(&params, "parent") {
            Some(v) => Some(resolve_entity(world, &v.clone())?),
            None => None,
        };
        let mut t = Transform::default();
        if let Some(v) = p(&params, "position") {
            t.translation = json_vec3(v)?;
        }
        if let Some(v) = p(&params, "rotation") {
            t.rotation = euler_to_quat(json_vec3(v)?);
        }
        if let Some(v) = p(&params, "scale") {
            t.scale = json_vec3(v)?;
        }
        let e = crate::prefab_ops::instantiate(world, &path, Some(t), parent);
        if let Some(name) = p_str(&params, "name") {
            world.entity_mut(e).insert(Name::new(name));
        }
        world.resource_mut::<Selection>().set(e);
        return Ok(entity_ref_json(world, e));
    }
    if kind_name.eq_ignore_ascii_case("spline") {
        return crate::spline_ops::spawn_from_params(world, &params);
    }
    let registered = world.get_resource::<editor_runtime::create_menu::CreateMenuItems>().and_then(|m| m.by_kind(&kind_name));
    if let Some(item) = registered {
        let parent = match p(&params, "parent") {
            Some(v) => Some(resolve_entity(world, &v.clone())?),
            None => None,
        };
        let e = ops::spawn_menu_item(world, item, parent);
        // An entry that doesn't use its context (NavMesh objects) still goes
        // under the asked parent, as the built-in kinds do.
        if let Some(p) = parent
            && world.get::<ChildOf>(e).is_none()
            && world.get_entity(p).is_ok()
        {
            let p = editor_runtime::prefab_overrides::content_root(world, p);
            world.entity_mut(e).insert(ChildOf(p));
        }
        // position / rotation / scale: its local transform, as for the built-in kinds.
        let mut transform = world.get::<Transform>(e).copied().unwrap_or_default();
        let mut moved = false;
        if let Some(v) = p(&params, "position") {
            transform.translation = json_vec3(v)?;
            moved = true;
        }
        if let Some(v) = p(&params, "rotation") {
            transform.rotation = euler_to_quat(json_vec3(v)?);
            moved = true;
        }
        if let Some(v) = p(&params, "scale") {
            transform.scale = json_vec3(v)?;
            moved = true;
        }
        if moved {
            world.entity_mut(e).insert(transform);
        }
        if let Some(name) = p_str(&params, "name") {
            world.entity_mut(e).insert(Name::new(name));
        }
        if p(&params, "select").and_then(|v| v.as_bool()).unwrap_or(true) {
            world.resource_mut::<Selection>().set(e);
        }
        return Ok(entity_ref_json(world, e));
    }
    // A model's own name (an FBX's file name) when the call gives none.
    let mut model_name: Option<String> = None;
    let kind = if kind_name.eq_ignore_ascii_case("model") {
        let path = p_str(&params, "path").ok_or("kind=model needs 'path' (e.g. models/tree.glb)")?;
        // An FBX becomes its generated GLB, as when dropped in the Scene view.
        let model = crate::model_import::resolve_model(world, &path)?;
        model_name = model.name;
        SpawnKind::Model(model.path)
    } else if kind_name.eq_ignore_ascii_case("sprite") {
        SpawnKind::Sprite(p_str(&params, "path").unwrap_or_default())
    } else {
        SpawnKind::from_name(&kind_name).ok_or_else(|| format!("unknown kind '{kind_name}'"))?
    };
    let parent = match p(&params, "parent") {
        Some(v) => Some(resolve_entity(world, &v.clone())?),
        None => None,
    };
    let mut transform: Option<Transform> = None;
    if let Some(v) = p(&params, "position") {
        transform.get_or_insert_with(Transform::default).translation = json_vec3(v)?;
    }
    if let Some(v) = p(&params, "rotation") {
        transform.get_or_insert_with(Transform::default).rotation = euler_to_quat(json_vec3(v)?);
    }
    if let Some(v) = p(&params, "scale") {
        transform.get_or_insert_with(Transform::default).scale = json_vec3(v)?;
    }
    let is_light = matches!(kind, SpawnKind::PointLight | SpawnKind::SpotLight | SpawnKind::DirectionalLight);
    let e = ops::spawn_object(world, kind, p_str(&params, "name").or(model_name), transform, parent);
    if let Some(c) = p(&params, "color") {
        let color = json_color(c)?;
        if is_light {
            if let Some(mut l) = world.get_mut::<PointLight>(e) {
                l.color = color;
            }
            if let Some(mut l) = world.get_mut::<SpotLight>(e) {
                l.color = color;
            }
            if let Some(mut l) = world.get_mut::<DirectionalLight>(e) {
                l.color = color;
            }
        } else if let Some(mut m) = world.get_mut::<MaterialSpec>(e) {
            m.base_color = color;
        } else if let Some(mut s) = world.get_mut::<editor_runtime::SpriteRenderer>(e) {
            s.color = color;
        }
    }
    if let Some(v) = p(&params, "size") {
        let size = crate::remote::json_vec2(v)?;
        match world.get_mut::<editor_runtime::SpriteRenderer>(e) {
            Some(mut s) => s.size = size,
            None => return Err("'size' is for kind=sprite".into()),
        }
    }
    if p_bool(&params, "select").unwrap_or(true) {
        world.resource_mut::<Selection>().set(e);
    }
    Ok(entity_ref_json(world, e))
}

pub fn m_set_transform(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let relative = p_bool(&params, "relative").unwrap_or(false);
    let mut t = world.get::<Transform>(e).copied().ok_or("entity has no Transform")?;
    if let Some(v) = p(&params, "position") {
        let v = json_vec3(v)?;
        t.translation = if relative { t.translation + v } else { v };
    }
    if let Some(v) = p(&params, "rotation") {
        let q = euler_to_quat(json_vec3(v)?);
        t.rotation = if relative { q * t.rotation } else { q };
    }
    if let Some(v) = p(&params, "scale") {
        let v = json_vec3(v)?;
        t.scale = if relative { t.scale * v } else { v };
    }
    if let Some(v) = p(&params, "look_at").cloned() {
        let target = match json_vec3(&v) {
            Ok(p) => p,
            Err(_) => {
                let other = resolve_entity(world, &v)?;
                crate::remote_world::point_or_entity(world, &json!(other.to_bits()))?
            }
        };
        // `target` is a world point; the transform is local to the parent.
        let target = match world.get::<ChildOf>(e).map(|c| c.parent()) {
            Some(parent) => ops::compute_global_transform(world, parent).affine().inverse().transform_point3(target),
            None => target,
        };
        if (target - t.translation).length_squared() > 1e-8 {
            t.look_at(target, Vec3::Y);
        }
    }
    *world.get_mut::<Transform>(e).ok_or("entity has no Transform")? = t;
    Ok(transform_json(&t))
}

pub fn m_delete(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let entities = entities_param(world, &params)?;
    let n = ops::delete_entities(world, &entities);
    Ok(json!({ "deleted": n }))
}

pub fn m_create_prefab(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let v = p(&params, "entity").cloned().ok_or("missing 'entity'")?;
    let root = resolve_entity(world, &v)?;
    let (instance, path) = crate::prefab_ops::create_prefab(world, root, p_str(&params, "path").as_deref())?;
    Ok(json!({ "path": path, "instance": entity_ref_json(world, instance) }))
}

pub fn m_unpack_prefab(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let v = p(&params, "entity").cloned().ok_or("missing 'entity'")?;
    let e = resolve_entity(world, &v)?;
    if p_bool(&params, "completely").unwrap_or(false) {
        let (e, n) = crate::prefab_ops::unpack_completely(world, e)?;
        return Ok(json!({ "unpacked": entity_ref_json(world, e), "instances": n }));
    }
    let e = crate::prefab_ops::unpack(world, e)?;
    Ok(json!({ "unpacked": entity_ref_json(world, e), "instances": 1 }))
}

/// `editor.prefab_replace {entity, path}`: Unity's Replace Prefab Asset.
pub fn m_prefab_replace(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let v = p(&params, "entity").cloned().ok_or("missing 'entity'")?;
    let e = resolve_entity(world, &v)?;
    let path = p_str(&params, "path").ok_or("missing 'path' (the prefab file to use, relative to assets/)")?;
    let rel = crate::prefab_ops::replace_prefab_asset(world, e, &path)?;
    Ok(json!({ "instance": entity_ref_json(world, e), "prefab": rel }))
}

/// A scene component's type path from its short name or type path.
fn component_type_path(world: &World, name: &str) -> Result<String, String> {
    world
        .resource::<editor_runtime::SceneComponentRegistry>()
        .find(name)
        .map(|i| i.type_path.clone())
        .ok_or_else(|| format!("unknown component '{name}'"))
}

/// `editor.prefab_overrides`: list, revert or apply an instance's overrides
/// (a prefab instance or a model).
pub fn m_prefab_overrides(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let v = p(&params, "entity").cloned().ok_or("missing 'entity'")?;
    let picked = resolve_entity(world, &v)?;
    let mut e = picked;
    // An object inside an instance stands for its instance.
    if !editor_runtime::prefab_overrides::is_override_root(world, e) {
        e = editor_runtime::prefab_overrides::overrides_of(world, e).map(|(root, _)| root).ok_or_else(|| {
            format!("{} is not a prefab instance or model, or part of one", crate::ops::entity_label(world, e))
        })?;
    }
    // Up to date with edits made since the last undo step.
    editor_runtime::prefab_overrides::refresh(world);
    let action = p_str(&params, "action").unwrap_or_else(|| "list".into());
    let mut out = json!({ "instance": entity_ref_json(world, e) });
    match action.as_str() {
        "list" => {}
        // One component of one part: `object` (a part's path, or the part
        // given as `entity`) and `component`.
        // A deleted object of the prefab comes back.
        "revert"
            if p_str(&params, "component").is_none()
                && p_str(&params, "object").is_some_and(|o| {
                    world.get::<editor_runtime::prefab_overrides::PrefabOverrides>(e).is_some_and(|x| x.removed.contains(&o))
                }) =>
        {
            let path = p_str(&params, "object").unwrap_or_default();
            crate::prefab_ops::restore_removed_object(world, e, &path)?;
            out["reverted"] = json!(1);
        }
        "revert" if p_str(&params, "component").is_some() => {
            let component = p_str(&params, "component").unwrap_or_default();
            let object = match p_str(&params, "object") {
                Some(path) => editor_runtime::prefab_overrides::part_at(world, e, &path)
                    .ok_or_else(|| format!("the instance has no part '{path}'"))?,
                None if picked != e => picked,
                None => return Err("pass 'object' (the part's path, e.g. 'Armature/Hips') or a part as 'entity'".into()),
            };
            let type_path = component_type_path(world, &component)?;
            match p_str(&params, "field").filter(|f| !f.trim().is_empty()) {
                Some(field) => crate::prefab_ops::revert_property_override(world, object, &type_path, &field)?,
                None => crate::prefab_ops::revert_component_override(world, object, &type_path)?,
            }
            out["reverted"] = json!(1);
        }
        "revert" => {
            out["reverted"] = json!(crate::prefab_ops::revert_overrides(world, e)?);
        }
        "apply" if world.get::<editor_runtime::Prefab>(e).is_none() => {
            return Err("a model instance's overrides stay in the scene (the model file is not changed); use revert".into());
        }
        "apply" => {
            out["applied_to"] = json!(crate::prefab_ops::apply_overrides(world, e)?);
        }
        other => return Err(format!("unknown action '{other}' (list, revert, apply)")),
    }
    let prefab = world.get::<editor_runtime::Prefab>(e).map(|p| p.path.clone()).unwrap_or_default();
    let model = world.get::<editor_runtime::GltfModel>(e).map(|m| m.path.clone()).unwrap_or_default();
    out["prefab"] = json!(prefab);
    out["model"] = json!(model);
    // One row per overridden property (or whole component), with the
    // prefab's value next to the instance's (Unity's Overrides diff).
    out["overrides"] = json!(crate::prefab_ops::override_rows(world, e)
        .iter()
        .map(|o| json!({
            "object": o.object,
            "component": o.component.rsplit("::").next().unwrap_or(&o.component),
            "type_path": o.component,
            "field": o.field.trim_start_matches('.'),
            "kind": o.kind.name(),
            "removed": o.kind == crate::prefab_ops::RowKind::RemovedComponent,
            "value": o.value,
            "prefab_value": o.prefab_value,
        }))
        .collect::<Vec<_>>());
    // Where Apply can write the overrides of this instance's parts.
    let part = if picked != e { Some(picked) } else { crate::prefab_ops::any_part(world, e) };
    out["apply_targets"] = json!(part
        .map(|x| crate::prefab_variants::apply_targets(world, x))
        .unwrap_or_default()
        .into_iter()
        .map(|(t, file, label)| json!({ "target": t.name(), "file": file, "label": label }))
        .collect::<Vec<_>>());
    out["removed_objects"] = json!(world
        .get::<editor_runtime::prefab_overrides::PrefabOverrides>(e)
        .map(|o| o.removed.clone())
        .unwrap_or_default());
    let added: Vec<(Entity, String)> = world
        .query::<(Entity, &editor_runtime::prefab_overrides::PrefabAttach)>()
        .iter(world)
        .filter(|(_, a)| a.instance == e)
        .map(|(x, a)| (x, a.path.clone()))
        .collect();
    out["added_objects"] =
        json!(added.iter().map(|(x, under)| json!({ "entity": entity_ref_json(world, *x), "under": under })).collect::<Vec<_>>());
    Ok(out)
}

pub fn m_select(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let list = p(&params, "entities").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let entities: Vec<Entity> = list.iter().map(|v| resolve_entity(world, v)).collect::<Result<_, _>>()?;
    world.resource_mut::<Selection>().entities = entities.clone();
    Ok(Value::Array(entities.iter().map(|e| entity_ref_json(world, *e)).collect()))
}

pub fn m_focus(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let entities = match p(&params, "entity") {
        Some(v) => vec![resolve_entity(world, &v.clone())?],
        None => world.resource::<Selection>().entities.clone(),
    };
    if entities.is_empty() {
        return Err("nothing to focus (pass 'entity' or select something)".into());
    }
    ops::frame_entities(world, &entities);
    Ok(json!({ "focused": entities.len() }))
}

pub fn m_new_scene(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    crate::project_ops::new_scene(world);
    let n = editor_runtime::scene::collect_scene_entities(world).len();
    Ok(json!({ "ok": true, "entities": n, "note": "new unsaved scene with a default environment, sun, camera and ground; save it with editor.save_scene {path}" }))
}

pub fn m_projects(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    let open = world.resource::<EditorState>().mode.project_dir().map(|d| editor_runtime::project::absolute(d));
    let projects: Vec<Value> = crate::project_ops::known_projects()
        .into_iter()
        .map(|(name, dir)| json!({ "name": name, "path": dir.display().to_string(), "open": Some(&dir) == open.as_ref() }))
        .collect();
    Ok(json!({ "projects": projects, "games_dir": crate::new_game::engine_root().join("games").display().to_string() }))
}

pub fn m_open_project(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let path = p_str(&params, "path").ok_or("missing 'path' (a project folder, e.g. games/arena_test; editor.projects lists the known ones)")?;
    let dir = crate::project_ops::switch_project(world, std::path::Path::new(&path))?;
    Ok(json!({
        "path": dir.display().to_string(),
        "restarting": true,
        "note": "The editor closes and starts again on that project (same port): wait until editor.info answers and names it.",
    }))
}

pub fn m_new_game(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let name = p_str(&params, "name").ok_or("missing 'name' (e.g. \"Space Miner\")")?;
    let open = p_bool(&params, "open").unwrap_or(true);
    if open && crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode before opening another project (or pass open: false)".into());
    }
    let dir = crate::project_ops::new_game(&name)?;
    let mut out = json!({ "path": dir.display().to_string(), "restarting": false });
    if open {
        crate::project_ops::switch_project(world, &dir)
            .map_err(|e| format!("{} was created, but could not be opened: {e} (editor.open_project opens it)", dir.display()))?;
        out["restarting"] = json!(true);
        out["note"] = json!("The editor closes and starts again on the new game (same port): wait until editor.info answers and names it.");
    }
    Ok(out)
}

pub fn m_open_scene(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let path = p_str(&params, "path").ok_or("missing 'path' (e.g. scenes/main.scn.ron)")?;
    let resolved = crate::project_ops::resolve_scene_path(world, &path)?;
    if !resolved.exists() {
        let scenes: Vec<String> = crate::project_ops::list_scenes(world).into_iter().map(|(rel, _)| rel).collect();
        return Err(format!(
            "scene '{path}' not found ({}). Scenes in assets/: {}",
            resolved.display(),
            if scenes.is_empty() { "none".to_string() } else { scenes.join(", ") }
        ));
    }
    let n = crate::project_ops::open_scene(world, &resolved)?;
    Ok(json!({ "path": resolved.display().to_string(), "entities": n }))
}

pub fn m_save_scene(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let path = match p_str(&params, "path") {
        Some(p) => crate::project_ops::resolve_scene_path(world, &p)?,
        None => world
            .resource::<EditorState>()
            .scene_path
            .clone()
            .ok_or("the scene has no file yet; pass 'path' (e.g. scenes/level1)")?,
    };
    let path = crate::project_ops::save_scene_as(world, path)?;
    Ok(json!({ "path": path.display().to_string() }))
}

pub fn m_list_scenes(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    Ok(Value::Array(crate::project_ops::list_scenes(world).into_iter().map(|(rel, _)| json!(rel)).collect()))
}

pub fn m_play(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    crate::playmode::play(world)?;
    Ok(json!({ "simulation": "Playing" }))
}

pub fn m_pause(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    // playmode::pause toggles; the API call only pauses (calling it twice stays paused).
    let already = if world.resource::<EditorState>().mode.is_standalone() {
        crate::playmode::sim_state(world) == SimulationState::Paused
    } else {
        world.resource::<Time<Virtual>>().is_paused()
    };
    if !already {
        crate::playmode::pause(world)?;
    }
    Ok(json!({ "simulation": "Paused" }))
}

pub fn m_stop(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    crate::playmode::stop(world)?;
    Ok(json!({ "simulation": "Editing" }))
}

pub fn m_step(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    crate::playmode::step(world)?;
    Ok(json!({ "ok": true }))
}

pub fn m_undo(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("undo is not available in Play mode; call editor.stop first".into());
    }
    let label = crate::history::undo(world)?;
    Ok(json!({ "undone": label }))
}

pub fn m_redo(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("redo is not available in Play mode; call editor.stop first".into());
    }
    let label = crate::history::redo(world)?;
    Ok(json!({ "redone": label }))
}

pub fn m_profiler(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    // Per-system timing runs while someone looks; an API call keeps it on for 10 s.
    let was_on = world.resource::<crate::system_profiler::SystemTimes>().is_on();
    crate::system_profiler::keep_alive(world, 10.0);
    let round3 = |v: f32| (v * 1000.0).round() / 1000.0;
    let systems: Vec<Value> = world
        .resource::<crate::system_profiler::SystemTimes>()
        .top(25)
        .into_iter()
        .map(|r| {
            json!({ "system": r.name, "avg_ms": round3(r.avg_ms), "peak_ms": round3(r.peak_ms), "runs": r.runs,
                    "includes_other_systems": r.runs_others })
        })
        .collect();
    let systems_note = if !crate::system_profiler::SystemTimes::available() {
        "no system spans: the app's Bevy is built without its `trace` feature"
    } else if !was_on {
        "per-system timing just switched on; call again in a second"
    } else {
        "smoothed ms per frame per system (all its runs), most expensive first; includes render-world systems; \
         rows with includes_other_systems run a schedule and their time contains the systems they run"
    };
    let entities = world.entities().count_spawned();
    let archetypes = world.archetypes().len();
    let meshes = world.get_resource::<Assets<Mesh>>().map_or(0, |a| a.len());
    let materials = world.get_resource::<Assets<StandardMaterial>>().map_or(0, |a| a.len());
    let images = world.get_resource::<Assets<Image>>().map_or(0, |a| a.len());
    let shadows = crate::profiler::shadow_casters(world);
    let p = world.get_resource::<crate::profiler::FrameProfiler>().ok_or("profiler not installed")?;
    let (avg, max, low) = p.frame_stats();
    let round = |v: f32| (v * 100.0).round() / 100.0;
    let phases: Vec<Value> = p
        .phases
        .iter()
        .map(|ph| json!({ "phase": ph.name, "avg_ms": round(ph.avg_ms), "peak_ms": round(ph.peak_ms) }))
        .collect();
    let ui = if p.editor_ui_ms.is_empty() { 0.0 } else { p.editor_ui_ms.iter().sum::<f32>() / p.editor_ui_ms.len() as f32 };
    let cpu = if p.cpu_ms.is_empty() { 0.0 } else { p.cpu_ms.iter().sum::<f32>() / p.cpu_ms.len() as f32 };
    Ok(json!({
        "fps": if avg > 0.0 { round(1000.0 / avg) } else { 0.0 },
        "frame_ms": { "avg": round(avg), "worst_1_percent": round(low), "max": round(max) },
        "main_world_cpu_ms": round(cpu),
        "phases": phases,
        "waiting_ms": { "avg": round(p.waiting.avg_ms), "peak": round(p.waiting.peak_ms),
                        "meaning": "time outside the main schedule: render world / GPU back-pressure, vsync, window events" },
        "editor_ui_ms": round(ui),
        "editor_ui_parts": p.editor_ui_parts.iter().map(|(part, ms)| json!({ "part": part, "ms": round(*ms) })).collect::<Vec<_>>(),
        "scripts": world.get_resource::<editor_runtime::script_debug::ScriptFrameTimes>().map(|s| json!({
            "snapshot_ms": round(s.snapshot_ms), "run_ms": round(s.run_ms), "apply_ms": round(s.apply_ms),
            "snapshot_entities": s.entities, "scripted_entities": s.scripts,
            "meaning": "Rhai scripts per frame while playing: building the world snapshot they read, running them, applying their changes",
        })),
        "render_passes": crate::profiler::render_pass_timings(world).iter().take(20).map(|t| json!({
            "pass": t.pass, "gpu_ms": t.gpu_ms.map(|v| (v * 1000.0).round() / 1000.0), "cpu_ms": t.cpu_ms.map(|v| (v * 1000.0).round() / 1000.0),
        })).collect::<Vec<_>>(),
        "systems": systems,
        "systems_note": systems_note,
        "debug_build": cfg!(debug_assertions),
        "window_focused": world.query::<&Window>().iter(world).any(|w| w.focused),
        "world": { "entities": entities, "archetypes": archetypes, "meshes": meshes, "standard_materials": materials, "images": images },
        "shadows": {
            "point_lights": shadows.point, "spot_lights": shadows.spot, "directional_lights": shadows.directional,
            "shadow_maps": shadows.maps,
            "meaning": "lights that render shadow maps; a point light renders 6 a frame, a spot light 1, a directional light one per cascade (an upper bound: lights out of view skip theirs)",
        },
        "undo_history": world.get_resource::<crate::history::History>().map(|h| json!({
            "steps": h.undo_count() + h.redo_count(),
            "bytes": h.memory_bytes(),
        })),
    }))
}

pub fn m_show_tab(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use crate::ui::EditorTab;
    let name = p_str(&params, "tab").ok_or("missing 'tab'")?;
    let tab = match name.to_ascii_lowercase().as_str() {
        "scene" => EditorTab::Scene,
        "hierarchy" => EditorTab::Hierarchy,
        "inspector" => EditorTab::Inspector,
        "assets" => EditorTab::Assets,
        "console" => EditorTab::Console,
        "systems" => EditorTab::Systems,
        // A page of Project Settings now (one place for global data).
        "resources" => {
            world.resource_scope(|w, mut s: Mut<crate::ui::EditorUiState>| {
                crate::ui::project_settings_tab::open(&mut s, w, Some(crate::ui::project_settings_tab::SettingsCategory::Resources));
            });
            return Ok(json!({ "tab": name, "note": "Resources is a page of Project Settings" }));
        }
        "profiler" => EditorTab::Profiler,
        "physics_debugger" => EditorTab::PhysicsDebugger,
        "input_debugger" => EditorTab::InputDebugger,
        "code" => EditorTab::Code,
        "code_map" => EditorTab::CodeMap,
        "project_settings" => EditorTab::ProjectSettings,
        "animator" => EditorTab::Animator,
        "animation" => EditorTab::Animation,
        "scatter_brush" => EditorTab::ScatterBrush,
        "shader_graph" => EditorTab::ShaderGraph,
        "audio_mixer" => EditorTab::AudioMixer,
        "lighting" => EditorTab::Lighting,
        other =>return Err(format!("unknown tab '{other}'")),
    };
    world.resource_mut::<crate::ui::EditorUiState>().open_tab(tab);
    Ok(json!({ "tab": name }))
}

pub fn m_set_view(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let view = p_str(&params, "view").ok_or("missing 'view' (scene|game)")?;
    let v = match view.to_ascii_lowercase().as_str() {
        "scene" => ViewMode::Scene,
        "game" => ViewMode::Game,
        _ => return Err("view must be 'scene' or 'game'".into()),
    };
    let aspect = match p_str(&params, "aspect") {
        Some(a) => Some(
            crate::state::GameAspect::parse(&a)
                .ok_or_else(|| format!("unknown aspect '{a}': use free, a ratio like 16:9, or a size like 1920x1080"))?,
        ),
        None => None,
    };
    crate::ui::set_view(world, v);
    let mut st = world.resource_mut::<EditorState>();
    if let Some(a) = aspect {
        st.game_aspect = a;
    }
    Ok(json!({ "view": view, "aspect": st.game_aspect.label() }))
}

/// Pending screenshots: (path, crop to viewport?).
#[derive(Component)]
pub struct ScreenshotJob {
    path: PathBuf,
    crop: Option<(u32, u32, u32, u32)>,
}

pub fn m_screenshot(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let region = p_str(&params, "region").unwrap_or_else(|| "viewport".into());
    let base = world
        .resource::<EditorState>()
        .mode
        .project_dir()
        .cloned()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let path = match p_str(&params, "path") {
        Some(p) => {
            let p = PathBuf::from(p);
            if p.is_absolute() { p } else { base.join(p) }
        }
        None => {
            let n = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            base.join("screenshots").join(format!("shot-{n}.png"))
        }
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let (rect, ppp, hidden) = {
        let st = world.resource::<EditorState>();
        // Game view: just the game image (letterboxed, below its toolbar).
        let rect = if st.view == ViewMode::Game { st.game_rect.or(st.viewport_rect) } else { st.viewport_rect };
        (rect, st.pixels_per_point, st.hidden)
    };
    let crop = if region == "window" || hidden {
        None
    } else {
        let r = rect.ok_or(
            "the Scene view is not visible (another tab is in front of it): call editor.show_tab {\"tab\": \"scene\"} first, or use region=window",
        )?;
        Some(((r.min.x * ppp) as u32, (r.min.y * ppp) as u32, (r.width() * ppp) as u32, (r.height() * ppp) as u32))
    };
    let window = world.resource::<crate::EditorWindow>().0;
    let target = match window {
        Some(w) => Screenshot::window(w),
        None => {
            let primary = world
                .query_filtered::<Entity, With<PrimaryWindow>>()
                .iter(world)
                .next()
                .ok_or("no window")?;
            Screenshot::window(primary)
        }
    };
    world.spawn((target, ScreenshotJob { path: path.clone(), crop })).observe(save_screenshot);
    Ok(json!({ "path": path.display().to_string(), "pending": true, "region": region }))
}

fn save_screenshot(ev: On<ScreenshotCaptured>, jobs: Query<&ScreenshotJob>) {
    let Ok(job) = jobs.get(ev.entity) else { return };
    let image = match ev.image.clone().try_into_dynamic() {
        Ok(img) => img,
        Err(e) => {
            error!("screenshot conversion failed: {e:?}");
            return;
        }
    };
    let image = match job.crop {
        Some((x, y, w, h)) => {
            let x = x.min(image.width().saturating_sub(1));
            let y = y.min(image.height().saturating_sub(1));
            let w = w.min(image.width() - x).max(1);
            let h = h.min(image.height() - y).max(1);
            image.crop_imm(x, y, w, h)
        }
        None => image,
    };
    // Drop alpha (HDR targets can carry odd alpha values).
    let rgb = image.to_rgb8();
    match rgb.save(&job.path) {
        Ok(()) => info!("screenshot saved to {}", job.path.display()),
        Err(e) => error!("could not save screenshot {}: {e}", job.path.display()),
    }
}

/// Despawn finished screenshot jobs.
pub fn cleanup_screenshot_jobs(mut commands: Commands, q: Query<Entity, (With<ScreenshotJob>, Without<Screenshot>)>) {
    for e in &q {
        commands.entity(e).despawn();
    }
}

pub fn m_logs(_world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let since = p(&params, "since").and_then(|v| v.as_u64()).unwrap_or(0);
    let limit = p(&params, "limit").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
    let filter = p_str(&params, "filter").map(|s| s.to_lowercase());
    let min_level = match p_str(&params, "level").as_deref() {
        Some("error") => bevy::log::Level::ERROR,
        Some("warn") => bevy::log::Level::WARN,
        Some("debug") => bevy::log::Level::DEBUG,
        Some("trace") => bevy::log::Level::TRACE,
        _ => bevy::log::Level::INFO,
    };
    let entries = crate::log_capture::entries_since(since);
    let next_seq = entries.last().map(|e| e.seq + 1).unwrap_or(since);
    let mut out: Vec<Value> = entries
        .into_iter()
        .filter(|e| e.level <= min_level)
        .filter(|e| filter.as_ref().is_none_or(|f| e.message.to_lowercase().contains(f) || e.target.to_lowercase().contains(f)))
        .map(|e| json!({ "seq": e.seq, "level": e.level.to_string(), "target": e.target, "message": e.message }))
        .collect();
    if out.len() > limit {
        out = out.split_off(out.len() - limit);
    }
    Ok(json!({ "entries": out, "next_seq": next_seq }))
}

pub fn sim_state_name(world: &World) -> &'static str {
    match crate::playmode::sim_state(world) {
        SimulationState::Editing => "Editing",
        SimulationState::Playing => "Playing",
        SimulationState::Paused => "Paused",
    }
}
