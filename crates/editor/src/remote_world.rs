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
use bevy::reflect::enums::VariantInfo;
use editor_runtime::scene::SceneComponentRegistry;
use editor_runtime::{EditorOnly, GltfModel, MaterialSpec, MeshPrimitive, UsesCustomMaterial};
use serde_json::{Map, Value, json};

use crate::camera::EditorCamera;
use crate::ops::{self, short_type_name};
use crate::remote::*;
use crate::state::{EditorState, Selection};
use crate::ui::world_panels::{ScheduleInfo, is_engine_name};

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// "Parent/Child" path of an entity (names, or labels for unnamed entities).
pub fn entity_path(world: &World, e: Entity) -> String {
    let mut parts = vec![ops::entity_label(world, e)];
    let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
    let mut guard = 0;
    while let Some(p) = cur {
        guard += 1;
        if guard > 256 {
            break;
        }
        parts.push(ops::entity_label(world, p));
        cur = world.get::<ChildOf>(p).map(|c| c.parent());
    }
    parts.reverse();
    parts.join("/")
}

fn is_noise(world: &World, e: Entity) -> bool {
    world.get_entity(e).map_or(true, |er| er.contains::<IsResource>() || er.contains::<Observer>())
}

/// Scene entity = has a Transform, is not editor-only (what the hierarchy shows by default).
fn is_scene_entity(world: &World, e: Entity) -> bool {
    world
        .get_entity(e)
        .is_ok_and(|er| er.contains::<Transform>() && !er.contains::<EditorOnly>() && !er.contains::<IsResource>())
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

fn color_value(c: Color) -> Value {
    let s = c.to_srgba();
    json!({ "Srgba": { "red": s.red, "green": s.green, "blue": s.blue, "alpha": s.alpha } })
}

// ---------------------------------------------------------------------------
// Reflect-aware JSON merge
// ---------------------------------------------------------------------------

const COLOR_PATH: &str = "bevy_color::color::Color";

/// '#ff0000', 'red', [1, 0, 0] or {r, g, b} for a `Color` field → reflect JSON.
fn color_shorthand(patch: &Value) -> Option<Value> {
    let short = patch.is_string()
        || patch.is_array()
        || patch.as_object().is_some_and(|o| o.contains_key("r") && o.contains_key("g") && o.contains_key("b"));
    if !short {
        return None;
    }
    json_color(patch).ok().map(color_value)
}

fn option_inner(info: &TypeInfo) -> Option<Option<&'static TypeInfo>> {
    let TypeInfo::Enum(en) = info else { return None };
    if !info.type_path().starts_with("core::option::Option<") {
        return None;
    }
    Some(en.variant("Some").and_then(|v| match v {
        VariantInfo::Tuple(t) => t.field_at(0).and_then(|f| f.type_info()),
        _ => None,
    }))
}

/// Convert friendly shorthands (colors) inside a full value.
fn normalize(patch: &Value, info: Option<&'static TypeInfo>) -> Value {
    let Some(info) = info else { return patch.clone() };
    if info.type_path() == COLOR_PATH
        && let Some(c) = color_shorthand(patch)
    {
        return c;
    }
    if let Some(inner) = option_inner(info) {
        return if patch.is_null() { Value::Null } else { normalize(patch, inner) };
    }
    match (info, patch) {
        (TypeInfo::Struct(s), Value::Object(p)) => Value::Object(
            p.iter().map(|(k, v)| (k.clone(), normalize(v, s.field(k).and_then(|f| f.type_info())))).collect(),
        ),
        (TypeInfo::TupleStruct(ts), _) if ts.field_len() == 1 => normalize(patch, ts.field_at(0).and_then(|f| f.type_info())),
        (TypeInfo::Enum(en), Value::Object(p)) if p.len() == 1 => {
            let (k, v) = p.iter().next().unwrap();
            let payload = match en.variant(k) {
                Some(VariantInfo::Struct(sv)) => match v {
                    Value::Object(fields) => Value::Object(
                        fields
                            .iter()
                            .map(|(fk, fv)| (fk.clone(), normalize(fv, sv.field(fk).and_then(|f| f.type_info()))))
                            .collect(),
                    ),
                    other => other.clone(),
                },
                Some(VariantInfo::Tuple(tv)) if tv.field_len() == 1 => normalize(v, tv.field_at(0).and_then(|f| f.type_info())),
                _ => v.clone(),
            };
            let mut m = Map::new();
            m.insert(k.clone(), payload);
            Value::Object(m)
        }
        _ => patch.clone(),
    }
}

fn merge_variant(base: &mut Value, patch: &Value, variant: Option<&VariantInfo>) {
    match variant {
        Some(VariantInfo::Struct(sv)) => match (&mut *base, patch) {
            (Value::Object(b), Value::Object(p)) => {
                for (k, v) in p {
                    let finfo = sv.field(k).and_then(|f| f.type_info());
                    match b.get_mut(k) {
                        Some(existing) => merge_typed(existing, v, finfo),
                        None => {
                            b.insert(k.clone(), normalize(v, finfo));
                        }
                    }
                }
            }
            (b, p) => *b = p.clone(),
        },
        Some(VariantInfo::Tuple(tv)) if tv.field_len() == 1 => {
            merge_typed(base, patch, tv.field_at(0).and_then(|f| f.type_info()))
        }
        _ => merge_json(base, patch),
    }
}

/// Deep-merge `patch` into `base` following the reflected type, so that
/// structs merge field by field, enums merge the payload of the same variant
/// (or switch variant), `Option`s accept `null`, and `Color` fields accept
/// '#rrggbb' / CSS names / [r, g, b(, a)].
pub fn merge_typed(base: &mut Value, patch: &Value, info: Option<&'static TypeInfo>) {
    let Some(info) = info else {
        merge_json(base, patch);
        return;
    };
    if base.is_null() {
        *base = normalize(patch, Some(info));
        return;
    }
    if info.type_path() == COLOR_PATH
        && let Some(c) = color_shorthand(patch)
    {
        *base = c;
        return;
    }
    if let Some(inner) = option_inner(info) {
        if patch.is_null() {
            *base = Value::Null;
        } else {
            merge_typed(base, patch, inner);
        }
        return;
    }
    match info {
        TypeInfo::Struct(s) => match (&mut *base, patch) {
            (Value::Object(b), Value::Object(p)) => {
                for (k, v) in p {
                    let finfo = s.field(k).and_then(|f| f.type_info());
                    match b.get_mut(k) {
                        Some(existing) => merge_typed(existing, v, finfo),
                        None => {
                            b.insert(k.clone(), normalize(v, finfo));
                        }
                    }
                }
            }
            (b, p) => *b = normalize(p, Some(info)),
        },
        TypeInfo::TupleStruct(ts) if ts.field_len() == 1 => {
            merge_typed(base, patch, ts.field_at(0).and_then(|f| f.type_info()))
        }
        TypeInfo::Enum(en) => {
            let base_variant = base.as_object().filter(|o| o.len() == 1).and_then(|o| o.keys().next().cloned());
            match (base_variant, patch.as_object()) {
                // Same variant: merge its payload.
                (Some(bv), Some(po)) if po.len() == 1 && po.contains_key(&bv) => {
                    let v = en.variant(&bv);
                    let b = base.get_mut(&bv).unwrap();
                    merge_variant(b, &po[&bv], v);
                }
                // Only fields of the current variant were given, e.g. {"radius": 2} for {"Sphere": {...}}.
                (Some(bv), Some(po)) if !po.keys().any(|k| en.variant(k).is_some()) => {
                    let v = en.variant(&bv);
                    let b = base.get_mut(&bv).unwrap();
                    merge_variant(b, patch, v);
                }
                _ => *base = normalize(patch, Some(info)),
            }
        }
        _ => *base = normalize(patch, Some(info)),
    }
}

/// Default value of a reflected type as JSON, if it has `ReflectDefault`.
pub fn default_json(world: &World, type_id: TypeId) -> Option<Value> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let default = registry.get(type_id)?.data::<ReflectDefault>()?.default();
    reflect_to_json(default.as_partial_reflect(), &registry).ok()
}

fn type_info_of(world: &World, type_id: TypeId) -> Option<&'static TypeInfo> {
    world.resource::<AppTypeRegistry>().read().get_type_info(type_id)
}

/// Insert (replacing) a component from reflect JSON. Errors include the expected format.
fn insert_component_json(world: &mut World, e: Entity, type_id: TypeId, path: &str, value: &Value) -> Result<(), String> {
    let reflected = json_to_reflect_world(world, type_id, value).map_err(|err| {
        let template = default_json(world, type_id)
            .map(|d| {
                let s = d.to_string();
                if s.len() > 600 { format!("{}...", &s[..600]) } else { s }
            })
            .map(|s| format!(" Expected format (the default value): {s}"))
            .unwrap_or_default();
        format!("invalid value for {path}: {err}.{template}")
    })?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = registry.get(type_id).ok_or("type is not registered")?;
    let rc = reg
        .data::<ReflectComponent>()
        .ok_or_else(|| format!("{path} is not a reflected component (it lacks #[reflect(Component)])"))?;
    let mut ec = world.get_entity_mut(e).map_err(|_| format!("entity {e} does not exist"))?;
    rc.insert(&mut ec, reflected.as_partial_reflect(), &registry);
    Ok(())
}

fn has_component(world: &World, e: Entity, type_id: TypeId) -> bool {
    world.get_entity(e).is_ok_and(|er| er.contains_type_id(type_id))
}

// ---------------------------------------------------------------------------
// Inspecting
// ---------------------------------------------------------------------------

struct TreeCtx {
    all: bool,
    components: bool,
    max: usize,
    count: usize,
    truncated: bool,
    scene_types: bevy::platform::collections::HashSet<TypeId>,
}

fn tree_children(world: &World, e: Entity, all: bool) -> Vec<Entity> {
    let Some(children) = world.get::<Children>(e) else { return Vec::new() };
    children
        .iter()
        .filter(|c| if all { !is_noise(world, *c) } else { is_scene_entity(world, *c) })
        .collect()
}

fn tree_node(world: &World, e: Entity, ctx: &mut TreeCtx, depth: usize) -> Value {
    ctx.count += 1;
    let mut node = Map::new();
    node.insert("id".into(), json!(e.to_bits()));
    node.insert("name".into(), json!(ops::entity_label(world, e)));
    if ctx.components {
        // Scene view: only the saved (editable) components; all=true: everything.
        let names: Vec<String> = match world.inspect_entity(e) {
            Ok(infos) => infos
                .filter(|i| ctx.all || i.type_id().is_some_and(|t| ctx.scene_types.contains(&t)))
                .map(|i| short_type_name(&i.name().to_string()))
                .collect(),
            Err(_) => Vec::new(),
        };
        node.insert("components".into(), json!(names));
    }
    if ctx.all && world.get::<EditorOnly>(e).is_some() {
        node.insert("editor_only".into(), json!(true));
    }
    let kids = tree_children(world, e, ctx.all);
    let mut children = Vec::new();
    if !ctx.all && world.get::<GltfModel>(e).is_some() {
        // Model contents are generated from the file, not saved; list them with all=true.
        if !kids.is_empty() {
            node.insert("model_children".into(), json!(kids.len()));
        }
    } else if depth > 200 {
        node.insert("more_children".into(), json!(kids.len()));
    } else {
        for (i, c) in kids.iter().enumerate() {
            if ctx.count >= ctx.max {
                ctx.truncated = true;
                node.insert("more_children".into(), json!(kids.len() - i));
                break;
            }
            children.push(tree_node(world, *c, ctx, depth + 1));
        }
    }
    node.insert("children".into(), Value::Array(children));
    Value::Object(node)
}

pub fn m_scene_tree(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let all = p_bool(&params, "all").unwrap_or(false);
    let max = p(&params, "max_entities").and_then(|v| v.as_u64()).unwrap_or(1000).max(1) as usize;
    let components = p_bool(&params, "components").unwrap_or(false);
    let mut q = world.query_filtered::<(Entity, Option<&ChildOf>, Has<Transform>, Has<EditorOnly>, Has<Observer>), Without<IsResource>>();
    let rows: Vec<(Entity, Option<Entity>)> = q
        .iter(world)
        .filter(|(_, _, t, ed, obs)| if all { !*obs } else { *t && !*ed })
        .map(|(e, c, _, _, _)| (e, c.map(|c| c.parent())))
        .collect();
    let set: HashSet<Entity> = rows.iter().map(|r| r.0).collect();
    let mut roots: Vec<Entity> =
        rows.iter().filter(|(_, parent)| parent.is_none_or(|p| !set.contains(&p))).map(|(e, _)| *e).collect();
    // Without all=true, model contents (generated, not saved) are not part of the scene.
    // (This also refreshes the root order.)
    let scene_count = editor_runtime::scene::collect_scene_entities(world).len();
    let total = if all { rows.len() } else { scene_count };
    // Roots in the scene's order (as the Hierarchy shows them), the rest by id.
    let order: HashMap<Entity, usize> = world
        .resource::<editor_runtime::scene::RootOrder>()
        .0
        .iter()
        .enumerate()
        .map(|(i, e)| (*e, i))
        .collect();
    roots.sort_by_key(|e| (order.get(e).copied().unwrap_or(usize::MAX), e.index()));
    let scene_types = world.resource::<SceneComponentRegistry>().type_ids();
    let mut ctx = TreeCtx { all, components, max, count: 0, truncated: false, scene_types };
    let mut tree = Vec::new();
    for r in &roots {
        if ctx.count >= ctx.max {
            ctx.truncated = true;
            break;
        }
        tree.push(tree_node(world, *r, &mut ctx, 0));
    }
    let mut out = json!({
        "entities": tree,
        "count": ctx.count,
        "total": total,
        "truncated": ctx.truncated,
    });
    if ctx.truncated {
        out["hint"] = json!(format!(
            "showing {} of {} entities; raise max_entities, or use editor.find / editor.entity to look at specific ones",
            ctx.count, total
        ));
    }
    Ok(out)
}

pub fn m_find(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let name = p_str(&params, "name").map(|s| s.to_lowercase());
    let limit = p(&params, "limit").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
    let component = match p_str(&params, "component") {
        Some(c) => Some(component_id_for(world, &c)?),
        None => None,
    };
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    let mut q = world.query_filtered::<(Entity, Option<&Name>, Has<Transform>), (Without<EditorOnly>, Without<IsResource>, Without<Observer>)>();
    let mut hits: Vec<Entity> = q
        .iter(world)
        .filter(|(_, _, t)| !standalone || *t)
        .filter(|(_, n, _)| match &name {
            Some(f) => n.is_some_and(|n| n.as_str().to_lowercase().contains(f)),
            None => true,
        })
        .map(|(e, _, _)| e)
        .collect();
    if let Some(cid) = component {
        hits.retain(|e| world.get_entity(*e).is_ok_and(|er| er.contains_id(cid)));
    }
    hits.sort_by_key(|e| e.index());
    Ok(Value::Array(
        hits.into_iter()
            .take(limit.max(1))
            .map(|e| json!({ "id": e.to_bits(), "name": ops::entity_label(world, e), "path": entity_path(world, e) }))
            .collect(),
    ))
}

pub fn m_entity(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let infos: Vec<(String, Option<TypeId>)> = world
        .inspect_entity(e)
        .map_err(|_| format!("entity {e} does not exist"))?
        .map(|i| (i.name().to_string(), i.type_id()))
        .collect();
    let scene_types = world.resource::<SceneComponentRegistry>().type_ids();
    let mut components = Vec::new();
    {
        let registry = world.resource::<AppTypeRegistry>().read();
        for (name, type_id) in &infos {
            let reflected =
                type_id.and_then(|t| registry.get(t)).is_some_and(|r| r.data::<ReflectComponent>().is_some());
            let mut entry = json!({
                "type": name,
                "short": short_type_name(name),
                "reflected": reflected,
                "saved": type_id.is_some_and(|t| scene_types.contains(&t)),
                "value": Value::Null,
            });
            if reflected
                && let Some(t) = type_id
                && let Some(value) = ops::reflect_component(world, e, *t)
            {
                match reflect_to_json(value.as_partial_reflect(), &registry) {
                    Ok(v) => entry["value"] = v,
                    Err(err) => entry["error"] = json!(err),
                }
            }
            components.push(entry);
        }
    }
    // Scene components first, then the rest alphabetically.
    components.sort_by(|a, b| {
        b["saved"].as_bool().cmp(&a["saved"].as_bool()).then(a["short"].as_str().cmp(&b["short"].as_str()))
    });
    let parent = world.get::<ChildOf>(e).map(|c| entity_ref_json(world, c.parent()));
    let children: Vec<Value> = world
        .get::<Children>(e)
        .map(|c| c.iter().map(|c| entity_ref_json(world, c)).collect())
        .unwrap_or_default();
    let mut out = json!({
        "id": e.to_bits(),
        "name": ops::entity_label(world, e),
        "path": entity_path(world, e),
        "parent": parent,
        "children": children,
        "scene_entity": is_scene_entity(world, e),
        "selected": world.resource::<Selection>().contains(e),
        "components": components,
    });
    if let Some(t) = world.get::<Transform>(e).copied() {
        out["transform"] = transform_summary(&t);
        out["world_position"] = vec3_json(ops::compute_global_transform(world, e).translation());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Hierarchy
// ---------------------------------------------------------------------------

pub fn m_duplicate(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let entities = entities_param(world, &params)?;
    if let Some(e) = entities.iter().find(|e| world.get::<EditorOnly>(**e).is_some()) {
        return Err(format!("{} belongs to the editor and cannot be duplicated", ops::entity_label(world, *e)));
    }
    let copies = ops::duplicate(world, &entities)?;
    if copies.is_empty() {
        return Err("nothing was duplicated (only scene entities with a Transform can be duplicated)".into());
    }
    world.resource_mut::<Selection>().entities = copies.clone();
    Ok(json!({
        "ids": copies.iter().map(|e| e.to_bits()).collect::<Vec<_>>(),
        "entities": copies.iter().map(|e| entity_ref_json(world, *e)).collect::<Vec<_>>(),
    }))
}

pub fn m_rename(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let name = p_str(&params, "name").ok_or("missing 'name'")?;
    let name = name.trim();
    if name.is_empty() {
        return Err("'name' must not be empty".into());
    }
    if name.contains('/') {
        return Err("names must not contain '/' (it separates path segments in entity references)".into());
    }
    ops::rename(world, e, name)?;
    Ok(entity_ref_json(world, e))
}

pub fn m_reparent(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let index = p(&params, "index").and_then(|v| v.as_u64()).map(|i| i as usize);
    let parent_given = params.as_ref().and_then(|v| v.get("parent")).is_some();
    let new_parent = match p(&params, "parent") {
        Some(v) => Some(resolve_entity(world, &v.clone())?),
        None if parent_given => None,
        None => {
            if index.is_none() {
                return Err("pass 'parent' (an entity, or null for the scene root) and/or 'index'".into());
            }
            world.get::<ChildOf>(e).map(|c| c.parent())
        }
    };
    if world.get::<EditorOnly>(e).is_some() {
        return Err("editor entities cannot be reparented".into());
    }
    let current = world.get::<ChildOf>(e).map(|c| c.parent());
    if current == new_parent && new_parent.is_some() {
        // Same parent: only reorder.
        if let (Some(p), Some(i)) = (new_parent, index) {
            ops::place_child(world, p, e, i);
        }
    } else if current == new_parent {
        // Already a root; nothing to move.
    } else {
        ops::reparent(world, e, new_parent, index)?;
    }
    let position = new_parent.and_then(|p| world.get::<Children>(p)).and_then(|c| c.iter().position(|x| x == e));
    let t = world.get::<Transform>(e).copied().unwrap_or_default();
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "parent": new_parent.map(|p| entity_ref_json(world, p)),
        "index": position,
        "path": entity_path(world, e),
        "local_transform": transform_summary(&t),
    }))
}

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

pub fn m_set_component(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let name = p_str(&params, "component").ok_or("missing 'component' (short name like 'PointLight' or a type path)")?;
    let value = params.as_ref().and_then(|v| v.get("value")).cloned().ok_or("missing 'value'")?;
    let merge = p_bool(&params, "merge").unwrap_or(true);
    let (type_id, path) = resolve_component(world, &name)?;
    let present = has_component(world, e, type_id);
    let info = type_info_of(world, type_id);
    let base = if merge && present {
        component_json(world, e, type_id)
    } else {
        // Replace, or insert a new one: start from the default so omitted fields get defaults.
        default_json(world, type_id)
    };
    let merged = match base {
        Some(mut b) => {
            merge_typed(&mut b, &value, info);
            b
        }
        None => normalize(&value, info),
    };
    insert_component_json(world, e, type_id, &path, &merged)?;
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "component": path,
        "inserted": !present,
        "value": component_json(world, e, type_id),
    }))
}

pub fn m_add_component(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let name = p_str(&params, "component").ok_or("missing 'component' (short name or type path)")?;
    let (type_id, path) = resolve_component(world, &name)?;
    if has_component(world, e, type_id) {
        return Err(format!(
            "{} already has {path}; use editor.set_component to change it",
            ops::entity_label(world, e)
        ));
    }
    let info = type_info_of(world, type_id);
    let value = p(&params, "value").cloned();
    let full = match (default_json(world, type_id), value) {
        (Some(mut d), Some(v)) => {
            merge_typed(&mut d, &v, info);
            d
        }
        (Some(d), None) => d,
        (None, Some(v)) => normalize(&v, info),
        (None, None) => {
            return Err(format!("{path} has no reflected Default; pass a full 'value' (Bevy reflect JSON)"));
        }
    };
    insert_component_json(world, e, type_id, &path, &full)?;
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "component": path,
        "value": component_json(world, e, type_id),
    }))
}

pub fn m_remove_component(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let name = p_str(&params, "component").ok_or("missing 'component' (short name or type path)")?;
    let (type_id, path) = resolve_component(world, &name)?;
    if !has_component(world, e, type_id) {
        return Err(format!(
            "{} has no {path} component. It has: {}",
            ops::entity_label(world, e),
            component_short_names(world, e).join(", ")
        ));
    }
    ops::remove_component(world, e, type_id)?;
    Ok(json!({ "entity": entity_ref_json(world, e), "removed": path }))
}

fn material_spec_json(m: &MaterialSpec) -> Value {
    json!({
        "color": color_json(m.base_color),
        "metallic": round4(m.metallic),
        "roughness": round4(m.roughness),
        "emissive": color_json(m.emissive),
        "emissive_strength": round4(m.emissive_strength),
        "texture": m.texture,
        "unlit": m.unlit,
        "transparent": m.transparent,
        "double_sided": m.double_sided,
    })
}

/// The material properties a call wants changed (`editor.set_material`,
/// `editor.edit_material_file`); `None` = leave as is.
#[derive(Clone, Default)]
pub struct MaterialChanges {
    color: Option<Color>,
    emissive: Option<Color>,
    metallic: Option<f32>,
    roughness: Option<f32>,
    strength: Option<f32>,
    texture: Option<String>,
    unlit: Option<bool>,
    transparent: Option<bool>,
    double_sided: Option<bool>,
}

impl MaterialChanges {
    pub fn from_params(params: &Option<Value>) -> Result<Self, String> {
        let mut c = Self {
            color: p(params, "color").map(json_color).transpose()?,
            emissive: p(params, "emissive").map(json_color).transpose()?,
            metallic: p_f32(params, "metallic"),
            roughness: p_f32(params, "roughness"),
            strength: p_f32(params, "emissive_strength"),
            texture: params
                .as_ref()
                .and_then(|v| v.get("texture"))
                .map(|v| v.as_str().unwrap_or("").trim().replace('\\', "/")),
            unlit: p_bool(params, "unlit"),
            transparent: p_bool(params, "transparent"),
            double_sided: p_bool(params, "double_sided"),
        };
        if c.color.is_none()
            && c.emissive.is_none()
            && c.metallic.is_none()
            && c.roughness.is_none()
            && c.strength.is_none()
            && c.texture.is_none()
            && c.unlit.is_none()
            && c.transparent.is_none()
            && c.double_sided.is_none()
        {
            return Err("nothing to change: pass color, metallic, roughness, emissive, emissive_strength, texture, unlit, transparent or double_sided".into());
        }
        // A see-through color turns blending on unless said otherwise.
        if c.transparent.is_none() && c.color.is_some_and(|c| c.alpha() < 1.0) {
            c.transparent = Some(true);
        }
        Ok(c)
    }

    pub fn apply(&self, spec: &mut MaterialSpec, warnings: &mut Vec<String>) {
        if let Some(c) = self.color {
            spec.base_color = c;
        }
        if let Some(v) = self.metallic {
            spec.metallic = v.clamp(0.0, 1.0);
        }
        if let Some(v) = self.roughness {
            spec.roughness = v.clamp(0.0, 1.0);
        }
        if let Some(c) = self.emissive {
            spec.emissive = c;
        }
        if let Some(v) = self.strength {
            spec.emissive_strength = v.max(0.0);
        }
        if let Some(t) = &self.texture {
            spec.texture = t.clone();
        }
        if let Some(v) = self.unlit {
            spec.unlit = v;
        }
        if let Some(v) = self.transparent {
            spec.transparent = v;
        }
        if let Some(v) = self.double_sided {
            spec.double_sided = v;
        }
        let em = spec.emissive.to_linear();
        if self.strength.is_some() && self.emissive.is_none() && em.red + em.green + em.blue == 0.0 {
            warnings.push("emissive is black, so emissive_strength has no effect; also pass 'emissive'".into());
        }
    }
}

/// `editor.edit_material_file`: change a shared `.material.ron` (every object
/// using it updates); written at once, one undo step.
pub fn m_edit_material_file(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = p_str(&params, "path").ok_or("'path' is required (a .material.ron under assets/)")?.trim().replace('\\', "/");
    if !editor_runtime::material_asset::is_material_file(&rel) {
        return Err(format!("'{rel}' is not a material file (*.material.ron)"));
    }
    let root = crate::project_ops::assets_dir(world)?;
    if !root.join(&rel).exists() {
        return Err(format!("'{rel}' was not found under assets/ (see editor.list_assets)"));
    }
    let changes = MaterialChanges::from_params(&params)?;
    let mut spec = match crate::material_ops::current(world, &rel) {
        Some(s) => s,
        // Not loaded by the asset server yet: read the file itself.
        None => {
            let text = std::fs::read_to_string(root.join(&rel)).map_err(|e| e.to_string())?;
            editor_runtime::material_asset::material_from_ron(&text)?
        }
    };
    let mut warnings = Vec::new();
    changes.apply(&mut spec, &mut warnings);
    crate::material_ops::edit(world, &rel, spec.clone());
    crate::material_ops::flush_now(world);
    let users = crate::material_ops::users(world, &rel).len();
    let mut out = json!({ "path": rel, "material": material_spec_json(&spec), "objects_using_it": users });
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

pub fn m_set_material(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    // Use a shared material file (every object using it changes when the file does).
    if let Some(asset) = p_str(&params, "asset").map(|a| a.trim().replace('\\', "/")).filter(|a| !a.is_empty()) {
        if !editor_runtime::material_asset::is_material_file(&asset) {
            return Err(format!("'{asset}' is not a material file (*.material.ron)"));
        }
        if let Ok(root) = crate::project_ops::assets_dir(world)
            && !root.join(&asset).exists()
        {
            return Err(format!("'{asset}' was not found under assets/ (see editor.list_assets)"));
        }
        if crate::material_ops::assign_material(world, &[e], &asset) == 0 {
            return Err(format!("{} uses a custom shader (ShaderMaterial); remove it first", ops::entity_label(world, e)));
        }
        let users = crate::material_ops::users(world, &asset).len();
        return Ok(json!({ "entity": entity_ref_json(world, e), "material_asset": asset, "objects_using_it": users,
                          "hint": "edit the .material.ron file to change every object that uses it" }));
    }
    let changes = MaterialChanges::from_params(&params)?;
    let MaterialChanges { color, emissive, metallic, roughness, strength, texture, unlit, transparent, double_sided } =
        changes.clone();
    let label = ops::entity_label(world, e);
    if world.get::<UsesCustomMaterial>(e).is_some() {
        return Err(format!(
            "{label} uses a custom material (UsesCustomMaterial); edit that material's component with editor.set_component instead"
        ));
    }
    let mut warnings = Vec::new();
    if let Some(tex) = texture.as_ref().filter(|t| !t.is_empty())
        && let Ok(assets) = crate::project_ops::assets_dir(world)
        && !assets.join(tex).exists()
    {
        warnings.push(format!("texture '{tex}' was not found under assets/ (see editor.list_assets)"));
    }

    // Uses a shared material file: give it its own copy first, so only this object changes.
    if let Some(shared) = world.get::<editor_runtime::SharedMaterial>(e).map(|m| m.path.clone()) {
        let spec = crate::material_ops::current(world, &shared).unwrap_or_default();
        world.entity_mut(e).remove::<editor_runtime::SharedMaterial>().insert(spec);
        warnings.push(format!(
            "detached from the shared material '{shared}' (this object now has its own copy); to change every object using it, edit that file"
        ));
    }

    // Scene objects: edit the saved MaterialSpec (the runtime rebuilds the StandardMaterial).
    if world.get::<MaterialSpec>(e).is_some() || world.get::<MeshPrimitive>(e).is_some() {
        let mut spec = world.get::<MaterialSpec>(e).cloned().unwrap_or_default();
        changes.apply(&mut spec, &mut warnings);
        world.entity_mut(e).insert(spec.clone());
        let mut out = json!({ "entity": entity_ref_json(world, e), "material": material_spec_json(&spec), "saved_in_scene": true });
        if !warnings.is_empty() {
            out["warnings"] = json!(warnings);
        }
        return Ok(out);
    }

    // Other meshes (inside glTF models, or game entities when attached): edit the StandardMaterial asset.
    let Some(handle) = world.get::<MeshMaterial3d<StandardMaterial>>(e).map(|m| m.0.clone()) else {
        let hint = if world.get::<GltfModel>(e).is_some() {
            "it is a model root; its meshes are child entities: list them with editor.scene_tree all=true (or editor.entity) and edit those"
        } else {
            "it has no mesh. Spawn a mesh kind (cube, sphere, ...) or add a MeshPrimitive component"
        };
        return Err(format!("{label} has no StandardMaterial: {hint}"));
    };
    let shared = {
        let mut q = world.query::<&MeshMaterial3d<StandardMaterial>>();
        q.iter(world).filter(|m| m.0.id() == handle.id()).count() > 1
    };
    let mut mat = world
        .resource::<Assets<StandardMaterial>>()
        .get(&handle)
        .cloned()
        .ok_or("the material is not loaded yet; try again in a moment")?;
    if let Some(c) = color {
        mat.base_color = c;
    }
    if let Some(v) = metallic {
        mat.metallic = v.clamp(0.0, 1.0);
    }
    if let Some(v) = roughness {
        mat.perceptual_roughness = v.clamp(0.0, 1.0);
    }
    match (emissive, strength) {
        (Some(c), s) => mat.emissive = c.to_linear() * s.unwrap_or(1.0),
        (None, Some(s)) => mat.emissive = mat.emissive * s,
        _ => {}
    }
    if let Some(t) = &texture {
        mat.base_color_texture =
            if t.is_empty() { None } else { Some(world.resource::<AssetServer>().load(t.clone())) };
    }
    if let Some(v) = unlit {
        mat.unlit = v;
    }
    if let Some(v) = transparent {
        mat.alpha_mode = if v { AlphaMode::Blend } else { AlphaMode::Opaque };
    }
    if let Some(v) = double_sided {
        mat.double_sided = v;
        mat.cull_mode = if v { None } else { Some(bevy::render::render_resource::Face::Back) };
    }
    let summary = json!({
        "color": color_json(mat.base_color),
        "metallic": round4(mat.metallic),
        "roughness": round4(mat.perceptual_roughness),
        "unlit": mat.unlit,
        "transparent": !matches!(mat.alpha_mode, AlphaMode::Opaque),
        "double_sided": mat.double_sided,
    });
    if shared {
        let new_handle = world.resource_mut::<Assets<StandardMaterial>>().add(mat);
        world.entity_mut(e).insert(MeshMaterial3d(new_handle));
    } else if let Some(mut target) = world.resource_mut::<Assets<StandardMaterial>>().get_mut(&handle) {
        *target = mat;
    }
    warnings.push(format!(
        "{label} has no MaterialSpec, so this change is runtime-only and is not saved with the scene"
    ));
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "material": summary,
        "copied_shared_material": shared,
        "saved_in_scene": false,
        "warnings": warnings,
    }))
}

pub fn m_component_types(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let filter = p_str(&params, "filter").map(|s| s.to_lowercase());
    let all = p_bool(&params, "all").unwrap_or(false);
    let matches = |name: &str, path: &str| {
        filter.as_ref().is_none_or(|f| name.to_lowercase().contains(f) || path.to_lowercase().contains(f))
    };
    let scene = world.resource::<SceneComponentRegistry>().clone();
    // (category, name, type_path, type_id, scene, addable)
    let mut rows: Vec<(String, String, String, TypeId, bool, bool)> = Vec::new();
    if all {
        let registry = world.resource::<AppTypeRegistry>().read();
        for r in registry.iter() {
            if r.data::<ReflectComponent>().is_none() || r.data::<ReflectDefault>().is_none() {
                continue;
            }
            let table = r.type_info().type_path_table();
            let (name, path) = (table.short_path().to_string(), table.path().to_string());
            if !matches(&name, &path) {
                continue;
            }
            let (category, is_scene, addable) = match scene.get(r.type_id()) {
                Some(info) => (info.category.clone(), true, info.addable),
                None => (table.crate_name().unwrap_or("other").to_string(), false, true),
            };
            rows.push((category, name, path, r.type_id(), is_scene, addable));
        }
    } else {
        for info in scene.entries.iter().filter(|i| i.addable) {
            if matches(&info.name, &info.type_path) {
                rows.push((info.category.clone(), info.name.clone(), info.type_path.clone(), info.type_id, true, true));
            }
        }
    }
    rows.sort_by(|a, b| (!a.4).cmp(&!b.4).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
    // Many rows without a filter: skip the (large) default values.
    let with_defaults = rows.len() <= 150;
    let out: Vec<Value> = rows
        .iter()
        .map(|(category, name, path, type_id, is_scene, addable)| {
            let mut v = json!({
                "name": name,
                "type_path": path,
                "category": category,
                "saved_in_scene": is_scene,
            });
            if !addable {
                v["addable"] = json!(false);
            }
            if with_defaults {
                v["default"] = default_json(world, *type_id).unwrap_or(Value::Null);
            }
            v
        })
        .collect();
    if !with_defaults {
        return Ok(json!({
            "types": out,
            "note": format!("{} types: default values omitted; pass 'filter' to get them", rows.len()),
        }));
    }
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------------------
// Editor camera
// ---------------------------------------------------------------------------

fn camera_pose(cam: &EditorCamera) -> Value {
    json!({
        "position": vec3_json(cam.position()),
        "pivot": vec3_json(cam.pivot),
        "distance": round4(cam.distance),
        "yaw": round4(cam.yaw.to_degrees()),
        "pitch": round4(cam.pitch.to_degrees()),
        "forward": vec3_json(cam.rotation() * Vec3::NEG_Z),
    })
}

pub fn editor_camera_json(world: &mut World) -> Option<Value> {
    let mut q = world.query::<&EditorCamera>();
    q.iter(world).next().map(camera_pose)
}

/// A world point for a `[x, y, z]` or an entity reference (center of its bounds).
pub fn point_or_entity(world: &mut World, v: &Value) -> Result<Vec3, String> {
    if v.is_array() {
        return json_vec3(v);
    }
    let e = resolve_entity(world, v)?;
    Ok(ops::world_bounds(world, e)
        .map(|(c, _)| c)
        .unwrap_or_else(|| ops::compute_global_transform(world, e).translation()))
}

pub fn m_camera(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let position = p(&params, "position").map(json_vec3).transpose()?;
    let look_at = match p(&params, "look_at").cloned() {
        Some(v) => Some(point_or_entity(world, &v)?),
        None => None,
    };
    let pivot = p(&params, "pivot").map(json_vec3).transpose()?;
    let distance = p_f32(&params, "distance");
    let yaw = p_f32(&params, "yaw");
    let pitch = p_f32(&params, "pitch");
    let mut q = world.query::<(&mut EditorCamera, &mut Transform)>();
    let Some((mut cam, mut transform)) = q.iter_mut(world).next() else {
        return Err("the editor camera does not exist".into());
    };
    match (position, look_at) {
        (Some(pos), Some(target)) => {
            if (target - pos).length_squared() < 1e-8 {
                return Err("position and look_at are the same point".into());
            }
            cam.look_from(pos, target);
        }
        (None, Some(target)) => {
            let pos = cam.position();
            if (target - pos).length_squared() < 1e-8 {
                return Err("the camera is already at the look_at point; also pass 'position'".into());
            }
            cam.look_from(pos, target);
        }
        (Some(pos), None) => {
            // Keep the orientation and distance, move the camera.
            let fwd = cam.rotation() * Vec3::NEG_Z;
            cam.pivot = pos + fwd * cam.distance;
        }
        (None, None) => {}
    }
    if let Some(p) = pivot {
        cam.pivot = p;
    }
    if let Some(d) = distance {
        cam.distance = d.clamp(0.05, 10000.0);
    }
    if let Some(y) = yaw {
        cam.yaw = y.to_radians();
    }
    if let Some(p) = pitch {
        cam.pitch = p.clamp(-89.0, 89.0).to_radians();
    }
    let t = cam.transform();
    if *transform != t {
        *transform = t;
    }
    Ok(camera_pose(&cam))
}

// ---------------------------------------------------------------------------
// Assets
// ---------------------------------------------------------------------------

pub fn asset_kind(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".scn.ron") {
        return "scene";
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "glb" | "gltf" | "obj" | "fbx" => "model",
        "png" | "jpg" | "jpeg" | "ktx2" | "hdr" | "exr" | "tga" | "bmp" | "webp" | "dds" | "basis" => "texture",
        "ogg" | "wav" | "mp3" | "flac" => "audio",
        "rhai" | "lua" | "js" => "script",
        "wgsl" | "glsl" | "vert" | "frag" => "shader",
        "ttf" | "otf" => "font",
        "ron" | "json" | "toml" | "yaml" | "yml" | "txt" | "csv" => "data",
        "bin" => "model_data",
        _ => "other",
    }
}

pub fn m_list_assets(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let root = require_project(world).and_then(|_| crate::project_ops::assets_dir(world))?;
    let sub = p_str(&params, "dir").map(|s| s.replace('\\', "/").trim_matches('/').to_string()).unwrap_or_default();
    if sub.split('/').any(|s| s == "..") {
        return Err("'dir' must stay inside assets/ (no '..')".into());
    }
    let start = if sub.is_empty() { root.clone() } else { root.join(&sub) };
    if !start.is_dir() {
        let top: Vec<String> = std::fs::read_dir(&root)
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        return Err(format!("no folder '{sub}' in assets/. Top-level folders: {}", top.join(", ")));
    }
    const MAX: usize = 5000;
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut stack = vec![start];
    let mut truncated = false;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            if out.len() >= MAX {
                truncated = true;
                break;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(rel) = path.strip_prefix(&root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                out.push((rel.clone(), json!({ "path": rel, "kind": "folder" })));
                stack.push(path);
            } else {
                let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push((rel.clone(), json!({ "path": rel, "kind": asset_kind(&rel), "bytes": bytes })));
            }
        }
    }
    if truncated {
        warn!("editor.list_assets: more than {MAX} entries; output truncated");
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Value::Array(out.into_iter().map(|(_, v)| v).collect()))
}

// ---------------------------------------------------------------------------
// Systems / resources
// ---------------------------------------------------------------------------

const SCHEDULE_ORDER: &[&str] = &[
    "PreStartup",
    "Startup",
    "PostStartup",
    "First",
    "PreUpdate",
    "StateTransition",
    "RunFixedMainLoop",
    "FixedFirst",
    "FixedPreUpdate",
    "FixedUpdate",
    "FixedPostUpdate",
    "FixedLast",
    "Update",
    "SpawnScene",
    "PostUpdate",
    "Last",
];

pub fn m_systems(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if world.resource::<ScheduleInfo>().schedules.is_empty() {
        crate::ui::world_panels::capture_schedules(world);
    }
    let schedule = p_str(&params, "schedule");
    let filter = p_str(&params, "filter").map(|s| s.to_lowercase());
    let include_engine = p_bool(&params, "include_engine").unwrap_or(false);
    let info = world.resource::<ScheduleInfo>().clone();
    let mut names: Vec<&String> = info.schedules.keys().collect();
    if let Some(s) = &schedule {
        names.retain(|n| n.eq_ignore_ascii_case(s));
        if names.is_empty() {
            let available: Vec<&String> = info.schedules.keys().collect();
            return Err(format!(
                "no schedule '{s}'. Available: {}",
                available.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    names.sort_by_key(|n| SCHEDULE_ORDER.iter().position(|m| m == n).unwrap_or(usize::MAX - 1));
    let mut out = Vec::new();
    let mut hidden_engine = 0usize;
    for name in names {
        let systems = &info.schedules[name];
        let shown: Vec<&String> = systems
            .iter()
            .filter(|s| {
                let engine = is_engine_name(s);
                if engine && !include_engine {
                    hidden_engine += 1;
                }
                include_engine || !engine
            })
            .filter(|s| filter.as_ref().is_none_or(|f| s.to_lowercase().contains(f)))
            .collect();
        if shown.is_empty() && schedule.is_none() {
            continue;
        }
        out.push(json!({ "schedule": name, "total": systems.len(), "systems": shown }));
    }
    let mut result = json!({ "schedules": out });
    if !include_engine {
        result["note"] = json!(format!(
            "{hidden_engine} Bevy/editor systems hidden (include_engine=true lists them). Systems are listed in run order; game systems in Update usually run only in Play mode."
        ));
    }
    Ok(result)
}

fn resource_is_engine(name: &str) -> bool {
    let inner = name
        .trim_start_matches("bevy_state::state::resources::State<")
        .trim_start_matches("bevy_state::state::resources::NextState<");
    is_engine_name(inner)
}

pub fn m_resources(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let filter = p_str(&params, "filter").map(|s| s.to_lowercase());
    let include_engine = p_bool(&params, "include_engine").unwrap_or(false);
    let values = p_bool(&params, "values").unwrap_or(false);
    let rows: Vec<(String, Option<TypeId>)> =
        world.iter_resources().map(|(info, _)| (info.name().to_string(), info.type_id())).collect();
    let mut hidden = 0usize;
    let mut out: Vec<(String, Value)> = Vec::new();
    for (name, type_id) in rows {
        if !include_engine && resource_is_engine(&name) {
            hidden += 1;
            continue;
        }
        if filter.as_ref().is_some_and(|f| !name.to_lowercase().contains(f)) {
            continue;
        }
        let reflected = type_id.is_some_and(|t| {
            world
                .resource::<AppTypeRegistry>()
                .read()
                .get(t)
                .is_some_and(|r| r.data::<bevy::reflect::ReflectFromPtr>().is_some())
        });
        let short = short_type_name(&name);
        let mut v = json!({ "name": short, "type_path": name, "reflected": reflected });
        if values && reflected
            && let Some(t) = type_id
        {
            v["value"] = resource_json(world, t).unwrap_or(Value::Null);
        }
        out.push((short, v));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    let mut result = json!({ "resources": out.into_iter().map(|(_, v)| v).collect::<Vec<_>>() });
    if !include_engine {
        result["note"] = json!(format!("{hidden} Bevy/editor resources hidden (include_engine=true lists them)"));
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// Build / batch
// ---------------------------------------------------------------------------

pub fn m_build(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    require_project(world)?;
    let run = p_bool(&params, "run").unwrap_or(false);
    let dir = crate::project_ops::default_build_dir(world);
    let exe = crate::project_ops::build_game(world, &dir)?;
    let mut out = json!({ "exe": exe.display().to_string(), "dir": dir.display().to_string(), "running": false });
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
