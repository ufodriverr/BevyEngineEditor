//! `editor.set_component`, `add_component`, `remove_component`,
//! `component_types`.

use super::*;

pub fn m_set_component(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let name = p_str(&params, "component").ok_or("missing 'component' (short name like 'PointLight' or a type path)")?;
    let value = params.as_ref().and_then(|v| v.get("value")).cloned().ok_or("missing 'value'")?;
    let merge = p_bool(&params, "merge").unwrap_or(true);
    let (type_id, path) = resolve_component(world, &name)?;
    let (value, graph_values) = split_graph_properties(type_id, value);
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
    let shader_before = world.get::<editor_shaders::ShaderMaterial>(e).map(|m| m.shader.clone());
    insert_component_json(world, e, type_id, &path, &merged)?;
    shader_graph_defaults(world, e, type_id, shader_before.as_deref(), &value);
    if let Some(values) = graph_values {
        crate::shadergraph_ops::set_object_properties(world, e, &values).map_err(|err| format!("properties: {err}"))?;
    }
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
    let (value, graph_values) = match p(&params, "value").cloned() {
        Some(v) => {
            let (v, g) = split_graph_properties(type_id, v);
            (Some(v), g)
        }
        None => (None, None),
    };
    let full = match (default_json(world, type_id), value.clone()) {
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
    shader_graph_defaults(world, e, type_id, None, value.as_ref().unwrap_or(&Value::Null));
    if let Some(values) = graph_values {
        crate::shadergraph_ops::set_object_properties(world, e, &values).map_err(|err| format!("properties: {err}"))?;
    }
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "component": path,
        "value": component_json(world, e, type_id),
    }))
}

/// A ShaderMaterial edit that gave the object a Shader Graph and set none of
/// the property slots itself: the slots take the graph's defaults (an edit
/// that sets them keeps its values).
fn shader_graph_defaults(world: &mut World, e: Entity, type_id: std::any::TypeId, before: Option<&str>, value: &Value) {
    if type_id != std::any::TypeId::of::<editor_shaders::ShaderMaterial>() {
        return;
    }
    const SLOTS: [&str; 9] =
        ["color", "secondary_color", "params", "extra_params", "property_block", "texture", "texture_2", "texture_3", "texture_4"];
    if SLOTS.iter().any(|k| value.get(k).is_some()) {
        return;
    }
    crate::shadergraph_ops::shader_switched(world, e, before);
}

/// A ShaderMaterial value may set its Shader Graph's properties by name:
/// `properties: {"Rim Color": "#00ffff", "_Speed": 2}` (not a field: it is
/// taken out of the value and applied after the component is set).
fn split_graph_properties(type_id: std::any::TypeId, mut value: Value) -> (Value, Option<serde_json::Map<String, Value>>) {
    if type_id != std::any::TypeId::of::<editor_shaders::ShaderMaterial>() {
        return (value, None);
    }
    let named = value.as_object_mut().and_then(|o| match o.remove("properties") {
        Some(Value::Object(map)) => Some(map),
        Some(other) => {
            // (Not a by-name map: leave it for the reflected merge to report.)
            o.insert("properties".into(), other);
            None
        }
        None => None,
    });
    (value, named)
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
