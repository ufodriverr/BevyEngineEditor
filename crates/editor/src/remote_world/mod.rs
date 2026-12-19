//! `editor.*` methods that inspect and edit the world in depth: scene tree,
//! find, entity details, hierarchy edits, components (with reflect-aware
//! deep merge), materials, the editor camera, assets, systems, resources,
//! building and batching. Registered in `remote::IMPLS`.

use std::any::TypeId;
use std::collections::{HashMap, HashSet};

use bevy::ecs::observer::Observer;
use bevy::ecs::resource::IsResource;
use bevy::prelude::*;
use bevy::reflect::TypeInfo;
use editor_runtime::scene::SceneComponentRegistry;
use editor_runtime::{EditorOnly, GltfModel, MaterialSpec, MeshPrimitive, UsesCustomMaterial};
use serde_json::{Map, Value, json};

use crate::camera::EditorCamera;
use crate::ops::{self, short_type_name};
use crate::remote::*;
use crate::state::{EditorState, Selection};
use crate::ui::world_panels::{ScheduleInfo, is_engine_name};

mod json_merge;
mod inspect;
mod hierarchy;
mod components;
mod materials;
mod camera;
mod assets;
mod schedules;
mod physics_debug;
mod presets;
pub use json_merge::*;
pub use presets::*;
pub use physics_debug::*;
pub use inspect::*;
pub use hierarchy::*;
pub use components::*;
pub use materials::*;
pub use camera::*;
pub use assets::*;
pub use schedules::*;

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// "Parent/Child" path of an entity (names, or labels for unnamed entities).
/// A model's glTF scene root is skipped ("Wolf/Armature/Hips"), as the
/// Hierarchy shows it.
pub fn entity_path(world: &World, e: Entity) -> String {
    let mut parts = vec![ops::entity_label(world, e)];
    let mut cur = editor_runtime::prefab_overrides::shown_parent(world, e);
    let mut guard = 0;
    while let Some(p) = cur {
        guard += 1;
        if guard > 256 {
            break;
        }
        parts.push(ops::entity_label(world, p));
        cur = editor_runtime::prefab_overrides::shown_parent(world, p);
    }
    parts.reverse();
    parts.join("/")
}

fn is_noise(world: &World, e: Entity) -> bool {
    world.get_entity(e).map_or(true, |er| er.contains::<IsResource>() || er.contains::<Observer>())
}

/// Scene entity = what the Hierarchy shows by default ([`crate::ops::is_scene_object`]), not editor-only.
fn is_scene_entity(world: &World, e: Entity) -> bool {
    world.get_entity(e).is_ok_and(|er| {
        crate::ops::is_scene_object(&er) && !er.contains::<EditorOnly>() && !er.contains::<IsResource>()
    })
}

fn component_short_names(world: &World, e: Entity) -> Vec<String> {
    match world.inspect_entity(e) {
        Ok(infos) => infos.map(|i| short_type_name(&i.name().to_string())).collect(),
        Err(_) => Vec::new(),
    }
}

fn round4(x: f32) -> f64 {
    ((x as f64) * 10000.0).round() / 10000.0
}

/// Local transform as {position, rotation (Euler degrees YXZ), scale}.
pub fn transform_summary(t: &Transform) -> Value {
    let (y, x, z) = t.rotation.to_euler(EulerRot::YXZ);
    json!({
        "position": vec3_json(t.translation),
        "rotation": vec3_json(Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())),
        "scale": vec3_json(t.scale),
    })
}

/// A component type for an LLM-given name, with close matches in the error.
pub fn resolve_component(world: &World, name: &str) -> Result<(TypeId, String), String> {
    ops::resolve_component_type(world, name).map_err(|_| {
        let s = component_suggestions(world, name);
        if s.is_empty() {
            format!(
                "unknown component type '{name}'. List the available types with editor.component_types (all=true for every reflected type)."
            )
        } else {
            format!(
                "unknown component type '{name}'. Did you mean: {}? (editor.component_types lists them; all=true for every reflected type)",
                s.join(", ")
            )
        }
    })
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Close matches (short names) for an unknown component name: substring or small typo.
pub fn component_suggestions(world: &World, name: &str) -> Vec<String> {
    let n = name.trim().rsplit("::").next().unwrap_or(name).to_lowercase();
    if n.is_empty() {
        return Vec::new();
    }
    let scene = world.resource::<SceneComponentRegistry>();
    let registry = world.resource::<AppTypeRegistry>().read();
    // (score, is_scene, short, path)
    let mut scored: Vec<(usize, bool, String)> = Vec::new();
    let mut seen = HashSet::new();
    for r in registry.iter().filter(|r| r.data::<ReflectComponent>().is_some()) {
        let short = r.type_info().type_path_table().short_path().to_string();
        let lower = short.to_lowercase();
        let score = if lower.contains(&n) || (n.len() >= 4 && n.contains(&lower)) {
            Some(lower.len().abs_diff(n.len()))
        } else {
            let d = levenshtein(&lower, &n);
            (d <= 2 + n.len() / 6).then_some(10 + d)
        };
        if let Some(score) = score
            && seen.insert(short.clone())
        {
            scored.push((score, scene.contains(r.type_id()), short));
        }
    }
    scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)).then(a.2.cmp(&b.2)));
    scored.into_iter().take(8).map(|(_, _, s)| s).collect()
}

/// Component id for a name: reflected types first, then any registered component by short name.
fn component_id_for(world: &World, name: &str) -> Result<bevy::ecs::component::ComponentId, String> {
    if let Ok((type_id, path)) = ops::resolve_component_type(world, name) {
        return world
            .components()
            .get_id(type_id)
            .ok_or_else(|| format!("no entity has ever had a {path} component"));
    }
    let n = name.trim();
    world
        .components()
        .iter_registered()
        .find(|i| {
            let full = i.name().to_string();
            full == n || short_type_name(&full).eq_ignore_ascii_case(n)
        })
        .map(|i| i.id())
        .ok_or_else(|| resolve_component(world, name).err().unwrap_or_default())
}

// ---------------------------------------------------------------------------
// Build / batch
// ---------------------------------------------------------------------------

pub fn m_recompile(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    crate::game_build::recompile(world, p_bool(&params, "clean").unwrap_or(false))?;
    Ok(json!({ "started": true, "game_code": crate::game_build::info(world) }))
}

pub fn m_create_script(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let name = crate::remote::p_str(&params, "name").ok_or("create_script needs name")?;
    crate::game_build::create_script(world, &name)
}

pub fn m_game_code(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    if let Some(on) = crate::remote::p_bool(&params, "auto_recompile") {
        crate::game_build::set_auto_recompile(world, on);
    }
    Ok(crate::game_build::info(world))
}

pub fn m_build(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let run = p_bool(&params, "run").unwrap_or(false);
    let dir = crate::project_ops::default_build_dir(world);
    let built = match crate::project_ops::build_game(world, &dir) {
        Ok(built) => built,
        Err(e) => {
            // Waiting for the player's own build: it goes on (and runs the game) by itself.
            if run {
                crate::game_build::run_when_built(world);
            }
            return Err(e);
        }
    };
    let exe = built.exe.clone();
    let mut report = built.plan.summary_json();
    report["file"] = json!(built.report.display().to_string());
    report["summary"] = json!(built.plan.summary());
    report["removed_from_earlier_build"] = json!(built.removed);
    let mut out = json!({ "exe": exe.display().to_string(), "dir": dir.display().to_string(), "running": false, "report": report });
    if run {
        match std::process::Command::new(&exe).current_dir(&dir).spawn() {
            Ok(child) => {
                info!("started {} (pid {})", exe.display(), child.id());
                out["running"] = json!(true);
                out["pid"] = json!(child.id());
            }
            Err(e) => return Err(format!("built {}, but could not start it: {e}", exe.display())),
        }
    }
    Ok(out)
}

/// `editor.build_dependencies`: what a build would ship, without building.
pub fn m_build_dependencies(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let scene = p_str(&params, "scene").filter(|s| !s.trim().is_empty());
    let (plan, scenes) = crate::project_ops::build_plan(world, scene.as_deref())?;
    let files: Vec<Value> = plan
        .included
        .iter()
        .map(|(rel, i)| json!({ "path": rel, "bytes": i.bytes, "reason": i.reason.text(), "referrer": i.reason.referrer() }))
        .collect();
    let excluded: Vec<Value> = plan.excluded.iter().map(|(rel, bytes)| json!({ "path": rel, "bytes": bytes })).collect();
    let mut out = plan.summary_json();
    out["summary"] = json!(plan.summary());
    out["scenes"] = json!(scenes);
    out["files"] = json!(files);
    out["excluded_files"] = json!(excluded);
    Ok(out)
}

pub fn m_batch(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let commands = p(&params, "commands")
        .and_then(|v| v.as_array())
        .cloned()
        .ok_or("missing 'commands': an array of {method, params}")?;
    let continue_on_error = p_bool(&params, "continue_on_error").unwrap_or(false);
    let mut results = Vec::with_capacity(commands.len());
    let mut failed: Option<usize> = None;
    for (i, cmd) in commands.iter().enumerate() {
        if let Some(f) = failed
            && !continue_on_error
        {
            results.push(json!({ "skipped": format!("not run because command {f} failed") }));
            continue;
        }
        let method = cmd.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let result = if method.is_empty() {
            Err("command has no 'method'".to_string())
        } else if method.contains('.') && !method.starts_with("editor.") {
            Err(format!("'{method}': editor.batch only runs editor.* methods (call BRP methods separately)"))
        } else {
            let params = cmd.get("params").cloned().filter(|p| !p.is_null());
            dispatch(world, method, params)
        };
        match result {
            Ok(v) => results.push(json!({ "ok": v })),
            Err(e) => {
                results.push(json!({ "error": format!("command {i} ({method}): {e}") }));
                failed.get_or_insert(i);
            }
        }
    }
    Ok(Value::Array(results))
}
