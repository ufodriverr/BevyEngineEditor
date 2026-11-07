//! `editor.duplicate`, `editor.rename`, `editor.reparent`.

use super::*;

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
        // Already a root: only reorder among the roots.
        if let Some(i) = index {
            editor_runtime::scene::place_root(world, e, i);
        }
    } else {
        ops::reparent(world, e, new_parent, index)?;
    }
    let position = match new_parent {
        Some(p) => world.get::<Children>(p).and_then(|c| c.iter().position(|x| x == e)),
        None => editor_runtime::scene::root_index(world, e),
    };
    let t = world.get::<Transform>(e).copied().unwrap_or_default();
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "parent": new_parent.map(|p| entity_ref_json(world, p)),
        "index": position,
        "path": entity_path(world, e),
        "local_transform": transform_summary(&t),
    }))
}
