//! `editor.scene_tree`, `editor.find`, `editor.entity`.

use super::*;

pub(super) struct TreeCtx {
    all: bool,
    components: bool,
    max: usize,
    count: usize,
    truncated: bool,
    scene_types: bevy::platform::collections::HashSet<TypeId>,
}

pub(super) fn tree_children(world: &World, e: Entity, all: bool) -> Vec<Entity> {
    // A model's glTF scene root ("Scene0", not a node of the file) is
    // skipped: its children are listed under the model, as the Hierarchy shows them.
    editor_runtime::prefab_overrides::shown_children(world, e)
        .into_iter()
        .filter(|c| if all { !is_noise(world, *c) } else { is_scene_entity(world, *c) })
        .collect()
}

pub(super) fn tree_node(world: &World, e: Entity, ctx: &mut TreeCtx, depth: usize) -> Value {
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
        // Model parts come from the file (their changes are overrides saved
        // with the model, see editor.prefab_overrides); list them with all=true.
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
    let mut q = world.query_filtered::<(Entity, Option<&ChildOf>, Has<EditorOnly>, Has<Observer>), Without<IsResource>>();
    let candidates: Vec<(Entity, Option<Entity>, bool, bool)> =
        q.iter(world).map(|(e, c, ed, obs)| (e, c.map(|c| c.parent()), ed, obs)).collect();
    let rows: Vec<(Entity, Option<Entity>)> = candidates
        .into_iter()
        .filter(|(e, _, ed, obs)| {
            if all { !*obs } else { !*ed && world.get_entity(*e).is_ok_and(|er| crate::ops::is_scene_object(&er)) }
        })
        .map(|(e, c, _, _)| (e, c))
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
    // Scene objects by default (what the Hierarchy lists: objects with a
    // Transform and UI nodes); every entity when asked for (`all`, or a
    // component to match), like the Hierarchy's All toggle.
    let scene_only = world.resource::<EditorState>().mode.is_standalone()
        && component.is_none()
        && !p_bool(&params, "all").unwrap_or(false);
    let mut q = world.query_filtered::<(Entity, Option<&Name>), (Without<EditorOnly>, Without<IsResource>, Without<Observer>)>();
    let mut hits: Vec<Entity> = q
        .iter(world)
        // (A model's glTF scene root is not an object of the scene.)
        .filter(|(e, _)| world.get::<editor_runtime::prefab_overrides::ModelSceneRoot>(*e).is_none())
        .map(|(e, n)| (e, n, world.get_entity(e).is_ok_and(|er| crate::ops::is_scene_object(&er))))
        .filter(|(_, _, scene)| !scene_only || *scene)
        .filter(|(_, n, _)| match &name {
            Some(f) => n.is_some_and(|n| n.as_str().to_lowercase().contains(f)),
            None => true,
        })
        .map(|(e, _, _)| e)
        .collect();
    if let Some(cid) = component {
        hits.retain(|e| world.get_entity(*e).is_ok_and(|er| er.contains_id(cid)));
    }
    if let Some(tag) = p_str(&params, "tag") {
        hits.retain(|e| {
            world.get::<editor_runtime::Tag>(*e).map_or(editor_runtime::UNTAGGED, |t| t.0.as_str()) == tag.as_str()
        });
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
    // (Without a model's glTF scene root in between, as the Hierarchy shows it.)
    let parent = editor_runtime::prefab_overrides::shown_parent(world, e).map(|p| entity_ref_json(world, p));
    let children: Vec<Value> =
        editor_runtime::prefab_overrides::shown_children(world, e).into_iter().map(|c| entity_ref_json(world, c)).collect();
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
    // Components of types this editor doesn't know, kept from the file (Unity's Missing Script).
    if let Some(m) = world.get::<editor_runtime::scene_format::MissingComponents>(e) {
        use editor_runtime::scene_format::MissingReason;
        let missing: Vec<Value> = m
            .entries
            .iter()
            .map(|k| {
                let reason = match &k.reason {
                    MissingReason::UnknownType => "unknown type".to_string(),
                    MissingReason::Unreadable(err) => format!("unreadable: {err}"),
                    MissingReason::NotCompiledYet => "not compiled yet".to_string(),
                };
                json!({ "type": k.type_path, "short": k.short_name(), "reason": reason, "note": k.explain(), "ron": k.ron })
            })
            .collect();
        out["missing"] = json!(missing);
    }
    Ok(out)
}
