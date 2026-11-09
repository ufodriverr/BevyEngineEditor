//! The remote API for Animator layers, states (blend trees, events) and
//! Avatar Masks: `editor.animator_layers`, `editor.animator_state`,
//! `editor.avatar_mask` (and the helpers `editor.set_state_motion` uses).
//! Every change is one undo step, written like the Inspector's edits.

use bevy::prelude::*;
use editor_runtime::animator::{
    AnimatorController, AnimatorLayer, AnimatorTransition, AvatarMask, BASE_LAYER, BlendChild, BlendMotion, BlendTree, BlendTreeKind,
    ControllerState, EventArgument, LayerBlending, RootMotionBake, StateEvent, StateMotion, is_animator_file, is_mask_file,
};
use serde_json::{Value, json};

use super::{current, edit_as, edit_layer, normalize};
use crate::animator_graph::{self as graph, GraphItem, GraphNode};
use crate::remote::{p, p_bool, p_f32, p_str, resolve_entity};

/// The controller a call names: `path`, or `entity`'s Animator's.
pub(crate) fn controller_rel(world: &mut World, params: &Option<Value>) -> Result<String, String> {
    let rel = match (p_str(params, "path"), p(params, "entity").cloned()) {
        (Some(path), _) => normalize(&path),
        (None, Some(v)) => {
            let e = resolve_entity(world, &v)?;
            super::animator_controller_of(world, e)
                .filter(|r| !r.is_empty())
                .ok_or_else(|| format!("{} has no Animator with a controller", crate::ops::entity_label(world, e)))?
        }
        (None, None) => return Err("give 'path' (an .animator.ron under assets/) or 'entity' (an object with an Animator)".into()),
    };
    if !is_animator_file(&rel) {
        return Err(format!("'{rel}' is not an Animator Controller (*.animator.ron)"));
    }
    Ok(rel)
}

/// The layer `key` names: an index (0 = the Base Layer) or a name.
fn layer_of(c: &AnimatorController, v: &Value) -> Result<usize, String> {
    let k = match v {
        Value::Number(n) => n.as_u64().map(|k| k as usize).filter(|k| *k < c.layer_count()),
        Value::String(s) => c.layer_index(s),
        _ => None,
    };
    k.ok_or_else(|| format!("no layer {v}; it has: {}", layer_names(c)))
}

/// "0 Base Layer, 1 Head".
fn layer_names(c: &AnimatorController) -> String {
    (0..c.layer_count()).map(|k| format!("{k} {}", c.layer_name(k).unwrap_or("?"))).collect::<Vec<_>>().join(", ")
}

/// The `layer` parameter (default: the Base Layer).
pub(crate) fn layer_param(c: &AnimatorController, params: &Option<Value>) -> Result<usize, String> {
    match p(params, "layer") {
        None | Some(Value::Null) => Ok(0),
        Some(v) => layer_of(c, v),
    }
}

fn kind_from(text: &str) -> Result<BlendTreeKind, String> {
    BlendTreeKind::ALL
        .iter()
        .copied()
        .find(|k| format!("{k:?}").eq_ignore_ascii_case(text.trim()) || k.label().eq_ignore_ascii_case(text.trim()))
        .ok_or_else(|| {
            let names: Vec<String> = BlendTreeKind::ALL.iter().map(|k| format!("{k:?}")).collect();
            format!("no blend tree kind '{text}'; it is one of: {}", names.join(", "))
        })
}

fn num(v: &Value, key: &str) -> Option<f32> {
    v.get(key).and_then(Value::as_f64).map(|x| x as f32)
}

/// A blend tree from the API's JSON: `{kind: "Simple1D" | "SimpleDirectional2D" |
/// "FreeformDirectional2D" | "FreeformCartesian2D" (or Unity's "1D", "2D Simple
/// Directional"...), parameter, parameter_y, children: [{clip (a reference,
/// or the clip's name with model) | tree: {...}, threshold, position: [x, y],
/// time_scale}], automate_thresholds: [min, max], compute_positions: radius}`.
pub(crate) fn blend_tree_from_json(v: &Value) -> Result<BlendTree, String> {
    let o = v.as_object().ok_or("blend_tree: give an object {kind, parameter, parameter_y, children: [{clip, threshold, position}]}")?;
    let kind = match o.get("kind").and_then(Value::as_str) {
        Some(k) => kind_from(k)?,
        None => BlendTreeKind::Simple1D,
    };
    let text = |key: &str| o.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let mut tree = BlendTree { kind, parameter: text("parameter"), parameter_y: text("parameter_y"), children: Vec::new() };
    for (i, c) in o.get("children").and_then(Value::as_array).cloned().unwrap_or_default().iter().enumerate() {
        let motion = match (c.get("clip").and_then(Value::as_str), c.get("tree"), c.get("model").and_then(Value::as_str)) {
            (Some(clip), _, Some(model)) => BlendMotion::Clip(super::clip_ref(model, clip)),
            (Some(clip), _, None) => BlendMotion::Clip(clip.trim().to_string()),
            (None, Some(t), _) => BlendMotion::Tree(blend_tree_from_json(t)?),
            (None, None, _) => return Err(format!("blend_tree child {}: give 'clip' (a reference 'models/x.glb#Run') or 'tree'", i + 1)),
        };
        let position = match c.get("position").and_then(Value::as_array) {
            Some(a) if a.len() == 2 => Vec2::new(a[0].as_f64().unwrap_or(0.0) as f32, a[1].as_f64().unwrap_or(0.0) as f32),
            Some(_) => return Err(format!("blend_tree child {}: position is [x, y]", i + 1)),
            None => Vec2::ZERO,
        };
        tree.children.push(BlendChild {
            motion,
            threshold: num(c, "threshold").unwrap_or(0.0),
            position,
            time_scale: num(c, "time_scale").unwrap_or(1.0),
        });
    }
    if let Some(a) = o.get("automate_thresholds").and_then(Value::as_array)
        && let [min, max] = a.as_slice()
    {
        tree.automate_thresholds(min.as_f64().unwrap_or(0.0) as f32, max.as_f64().unwrap_or(1.0) as f32);
    }
    if let Some(r) = o.get("compute_positions").and_then(Value::as_f64) {
        tree.compute_positions(r as f32, kind != BlendTreeKind::FreeformCartesian2D);
    }
    Ok(tree)
}

/// A blend tree as the API shows it (the shape [`blend_tree_from_json`] reads).
pub(crate) fn blend_tree_json(t: &BlendTree) -> Value {
    let children: Vec<Value> = t
        .children
        .iter()
        .map(|c| {
            let mut v = json!({ "threshold": c.threshold, "position": [c.position.x, c.position.y], "time_scale": c.time_scale });
            match &c.motion {
                BlendMotion::Clip(clip) => v["clip"] = json!(clip),
                BlendMotion::Tree(inner) => v["tree"] = blend_tree_json(inner),
            }
            v
        })
        .collect();
    json!({
        "kind": format!("{:?}", t.kind),
        "label": t.kind.label(),
        "parameter": t.parameter,
        "parameter_y": t.parameter_y,
        "children": children,
    })
}

fn argument_json(a: &EventArgument) -> Value {
    match a {
        EventArgument::None => Value::Null,
        EventArgument::Float(x) => json!(x),
        EventArgument::Int(x) => json!(x),
        EventArgument::String(s) => json!(s),
    }
}

fn event_json(e: &StateEvent) -> Value {
    json!({ "time": e.time, "function": e.function, "argument": argument_json(&e.argument), "argument_type": e.argument.kind_name() })
}

/// An event from `{time, function, argument, argument_type}` (the type:
/// "Float" / "Int" / "String" / "None"; without it a whole number is an
/// Int, another number a Float, text a String).
fn event_from_json(v: &Value) -> Result<StateEvent, String> {
    let function = v.get("function").and_then(Value::as_str).ok_or("an event needs 'function' (the name scripts get)")?.trim().to_string();
    let time = num(v, "time").ok_or("an event needs 'time' (0 = the motion's start, 1 = its end)")?.clamp(0.0, 1.0);
    let arg = v.get("argument").cloned().unwrap_or(Value::Null);
    let argument = match (v.get("argument_type").and_then(Value::as_str), &arg) {
        (Some("None"), _) | (None, Value::Null) => EventArgument::None,
        (Some("Float"), a) | (None, a @ Value::Number(_)) if a.as_i64().is_none() || v.get("argument_type").is_some() => {
            EventArgument::Float(a.as_f64().ok_or("argument: a number")? as f32)
        }
        (Some("Int"), a) | (None, a @ Value::Number(_)) => EventArgument::Int(a.as_i64().ok_or("argument: a whole number")? as i32),
        (Some("String"), a) => EventArgument::String(a.as_str().map(str::to_string).unwrap_or_else(|| a.to_string())),
        (None, Value::String(s)) => EventArgument::String(s.clone()),
        (Some(t), _) => return Err(format!("argument_type '{t}': it is Float, Int, String or None")),
        (None, a) => return Err(format!("argument {a}: a number or a text")),
    };
    Ok(StateEvent { time, function, argument })
}

fn state_json(s: &ControllerState, default: bool) -> Value {
    let (motion, tree) = match s.motion() {
        StateMotion::Clip(_) => ("clip", Value::Null),
        StateMotion::Tree(t) => ("blend_tree", blend_tree_json(t)),
    };
    json!({
        "name": s.name,
        "default": default,
        "motion": motion,
        "clip": s.clip,
        "blend_tree": tree,
        "speed": s.speed,
        "looped": s.looped,
        "events": s.events.iter().map(event_json).collect::<Vec<_>>(),
        "root_motion": root_motion_json(s.root_motion),
    })
}

/// A state's Bake Into Pose options as the API shows and reads them.
pub(crate) fn root_motion_json(b: RootMotionBake) -> Value {
    json!({ "bake_rotation": b.rotation, "bake_position_y": b.position_y, "bake_position_xz": b.position_xz })
}

/// `{bake_rotation, bake_position_y, bake_position_xz}` (each optional) over `b`.
fn root_motion_from_json(v: &Value, mut b: RootMotionBake) -> Result<RootMotionBake, String> {
    let o = v.as_object().ok_or("root_motion: give {bake_rotation, bake_position_y, bake_position_xz} (true / false each)")?;
    for (key, value) in o {
        let on = value.as_bool().ok_or_else(|| format!("root_motion.{key}: true or false"))?;
        match key.as_str() {
            "bake_rotation" | "rotation" => b.rotation = on,
            "bake_position_y" | "position_y" => b.position_y = on,
            "bake_position_xz" | "position_xz" => b.position_xz = on,
            other => return Err(format!("root_motion: no option '{other}' (bake_rotation, bake_position_y, bake_position_xz)")),
        }
    }
    Ok(b)
}

fn layer_json(c: &AnimatorController, k: usize) -> Value {
    let Some(view) = c.layer_view(k) else { return Value::Null };
    let layer = k.checked_sub(1).and_then(|i| c.layers.get(i));
    json!({
        "index": k,
        "name": c.layer_name(k),
        "weight": layer.map_or(1.0, |l| l.weight),
        "blending": format!("{:?}", layer.map_or(LayerBlending::Override, |l| l.blending)),
        "mask": layer.map(|l| l.mask.clone()).unwrap_or_default(),
        "default_state": view.default_state,
        "states": view.states.iter().map(|s| state_json(s, s.name == view.default_state)).collect::<Vec<_>>(),
        "transitions": view.transitions.len(),
    })
}

fn blending_from(text: &str) -> Result<LayerBlending, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "override" => Ok(LayerBlending::Override),
        "additive" => Ok(LayerBlending::Additive),
        _ => Err(format!("blending '{text}': it is Override or Additive")),
    }
}

/// `editor.animator_layers`: list, add, remove or change a controller's layers.
pub fn m_animator_layers(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = controller_rel(world, &params)?;
    let mut c = current(world, &rel).ok_or_else(|| format!("{rel} has not loaded yet (or does not parse): call again"))?;
    let action = p_str(&params, "action").unwrap_or_else(|| "list".into());
    let mut changed: Option<&str> = None;
    let mut index: Option<usize> = None;
    match action.as_str() {
        "list" => {}
        "add" => {
            let base = p_str(&params, "name").map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "New Layer".into());
            if p_str(&params, "name").is_some() && c.layer_index(&base).is_some() {
                return Err(format!("there is a layer named '{base}' already"));
            }
            let name = if c.layer_index(&base).is_none() {
                base.clone()
            } else {
                (2..).map(|n| format!("{base} {n}")).find(|n| c.layer_index(n).is_none()).unwrap_or_default()
            };
            let mut layer = AnimatorLayer { name, ..default() };
            set_layer_fields(&mut layer, &params)?;
            c.layers.push(layer);
            index = Some(c.layer_count() - 1);
            changed = Some("Add Layer");
        }
        "remove" | "set" => {
            let v = p(&params, "layer").ok_or("give 'layer' (its index, 1 = the first over the Base Layer, or its name)")?;
            let k = layer_of(&c, v)?;
            if k == 0 {
                return Err(format!("the {BASE_LAYER} can't be removed or changed (its weight is always 1)"));
            }
            if action == "remove" {
                c.layers.remove(k - 1);
                changed = Some("Remove Layer");
            } else {
                if let Some(name) = p_str(&params, "name").map(|n| n.trim().to_string()) {
                    if name.is_empty() || c.layer_index(&name).is_some_and(|o| o != k) {
                        return Err(format!("layer name '{name}': empty or taken"));
                    }
                    c.layers[k - 1].name = name;
                }
                set_layer_fields(&mut c.layers[k - 1], &params)?;
                index = Some(k);
                changed = Some("Edit Layer");
            }
        }
        other => return Err(format!("action '{other}': it is list, add, remove or set")),
    }
    if let Some(label) = changed {
        edit_as(world, &rel, c.clone(), true, label);
    }
    Ok(json!({
        "controller": rel,
        "layer": index,
        "layers": (0..c.layer_count()).map(|k| layer_json(&c, k)).collect::<Vec<_>>(),
        "problems": c.problems(),
    }))
}

/// A layer's weight / blending / mask from the call's parameters.
fn set_layer_fields(l: &mut AnimatorLayer, params: &Option<Value>) -> Result<(), String> {
    if let Some(w) = p_f32(params, "weight") {
        l.weight = w.clamp(0.0, 1.0);
    }
    if let Some(b) = p_str(params, "blending") {
        l.blending = blending_from(&b)?;
    }
    if let Some(m) = p_str(params, "mask") {
        let m = normalize(&m);
        if !m.is_empty() && !is_mask_file(&m) {
            return Err(format!("mask '{m}' is not an Avatar Mask (*.mask.ron)"));
        }
        l.mask = m;
    }
    Ok(())
}

/// `editor.animator_state`: add, change or remove a state of a layer (its
/// Motion: a clip or a blend tree, speed, loop, events, the default state),
/// or add a transition to that layer.
pub fn m_animator_state(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = controller_rel(world, &params)?;
    let c = current(world, &rel).ok_or_else(|| format!("{rel} has not loaded yet (or does not parse): call again"))?;
    let k = layer_param(&c, &params)?;
    let mut view = c.layer_controller(k).ok_or("no such layer")?;
    let action = p_str(&params, "action").unwrap_or_else(|| "set".into());
    let state = p_str(&params, "state").map(|s| s.trim().to_string());
    let label;
    let mut shown = state.clone();
    match action.as_str() {
        "add" => {
            let name = state.filter(|s| !s.is_empty()).unwrap_or_else(|| "New State".into());
            if view.state_index(&name).is_some() {
                return Err(format!("there is a state '{name}' in {} already", c.layer_name(k).unwrap_or("?")));
            }
            let at = match p(&params, "position").and_then(Value::as_array) {
                Some(a) if a.len() == 2 => Vec2::new(a[0].as_f64().unwrap_or(0.0) as f32, a[1].as_f64().unwrap_or(0.0) as f32),
                _ => graph::bounds(&view, &graph::layout(&view)).center() + Vec2::new(0.0, 80.0),
            };
            let at = if at.is_finite() { at } else { Vec2::ZERO };
            let name = graph::add_state(&mut view, &name, "", at);
            let i = view.state_index(&name).ok_or("the state was not added")?;
            set_state_fields(&mut view, i, &params)?;
            shown = Some(name);
            label = "Create State";
        }
        "set" => {
            let name = state.ok_or("give 'state' (its name)")?;
            let i = view.state_index(&name).ok_or_else(|| missing_state(&c, k, &view, &name))?;
            let i = match p_str(&params, "new_name").map(|n| n.trim().to_string()) {
                Some(new) if new != name => {
                    if new.is_empty() || view.state_index(&new).is_some() {
                        return Err(format!("new_name '{new}': empty or taken"));
                    }
                    graph::pin_layout(&mut view);
                    view.rename_state(&name, &new);
                    shown = Some(new);
                    i
                }
                _ => i,
            };
            set_state_fields(&mut view, i, &params)?;
            label = "Edit State";
        }
        "remove" => {
            let name = state.ok_or("give 'state' (its name)")?;
            view.state_index(&name).ok_or_else(|| missing_state(&c, k, &view, &name))?;
            graph::pin_layout(&mut view);
            graph::delete(&mut view, &[GraphItem::Node(GraphNode::State(name))]);
            shown = None;
            label = "Delete State";
        }
        "add_transition" => {
            let t = p(&params, "transition").ok_or(
                "give 'transition': {from: {State: 'Idle'} or 'AnyState', to: 'Run', conditions: [{parameter: 'Speed', test: {Greater: 0.1}}], duration: 0.15, exit_time: null}",
            )?;
            let t: AnimatorTransition = serde_json::from_value(t.clone()).map_err(|e| format!("transition: {e}"))?;
            view.transitions.push(t);
            label = "Make Transition";
        }
        other => return Err(format!("action '{other}': it is add, set, remove or add_transition")),
    }
    edit_layer(world, &rel, k, view.clone(), true, Some(label));
    let shown_state = shown.and_then(|n| view.state_index(&n)).map(|i| state_json(&view.states[i], view.states[i].name == view.default_state));
    let mut full = c;
    full.set_layer_from(k, view);
    Ok(json!({
        "controller": rel,
        "layer": k,
        "state": shown_state,
        "states": full.layer_view(k).map(|v| v.states.iter().map(|s| s.name.clone()).collect::<Vec<_>>()),
        "transitions": full.layer_view(k).map(|v| v.transitions.len()),
        "problems": full.problems(),
    }))
}

fn missing_state(c: &AnimatorController, k: usize, view: &AnimatorController, name: &str) -> String {
    let names: Vec<&str> = view.states.iter().map(|s| s.name.as_str()).collect();
    format!("{} has no state '{name}' (it has: {})", c.layer_name(k).unwrap_or("?"), names.join(", "))
}

/// A state's fields from the call's parameters.
fn set_state_fields(view: &mut AnimatorController, i: usize, params: &Option<Value>) -> Result<(), String> {
    let s = &mut view.states[i];
    if let Some(clip) = p_str(params, "clip") {
        s.clip = match p_str(params, "model") {
            Some(model) => super::clip_ref(&model, &clip),
            None => clip.trim().to_string(),
        };
        s.blend_tree = None;
    }
    match p(params, "blend_tree") {
        Some(Value::Null) => s.blend_tree = None,
        Some(v) => s.blend_tree = Some(blend_tree_from_json(v)?),
        None => {}
    }
    if let Some(x) = p_f32(params, "speed") {
        s.speed = x;
    }
    if let Some(l) = p_bool(params, "looped") {
        s.looped = l;
    }
    if let Some(v) = p(params, "root_motion") {
        s.root_motion = root_motion_from_json(v, s.root_motion)?;
    }
    if let Some(list) = p(params, "events") {
        let list = list.as_array().ok_or("events: a list of {time, function, argument}")?;
        s.events = list.iter().map(event_from_json).collect::<Result<Vec<_>, _>>()?;
        s.events.sort_by(|a, b| a.time.total_cmp(&b.time));
    }
    if p_bool(params, "default") == Some(true) {
        view.default_state = view.states[i].name.clone();
    }
    Ok(())
}

/// The mask file's path and contents as the call names them (`create`: a
/// new one, when there is no file).
fn mask_rel(world: &mut World, params: &Option<Value>) -> Result<(String, std::path::PathBuf), String> {
    let rel = normalize(&p_str(params, "path").ok_or("give 'path' (a .mask.ron under assets/, e.g. 'animators/head.mask.ron')")?);
    if !is_mask_file(&rel) {
        return Err(format!("'{rel}' is not an Avatar Mask (*.mask.ron)"));
    }
    let root = crate::project_ops::assets_dir(world)?;
    Ok((rel.clone(), root.join(rel)))
}

/// `editor.avatar_mask`: read, create or change an Avatar Mask (its model,
/// the bones it includes: set exactly, or ticked / unticked with their
/// subtrees, as the Inspector's tree does).
pub fn m_avatar_mask(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let (rel, file) = mask_rel(world, &params)?;
    let created = !file.is_file();
    if created {
        if p_bool(&params, "create") != Some(true) {
            return Err(format!("no file assets/{rel} (create: true makes it)"));
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let model = p_str(&params, "model").map(|m| normalize(&m)).unwrap_or_default();
        std::fs::write(&file, AvatarMask { model, bones: Vec::new() }.to_ron()).map_err(|e| format!("could not write {rel}: {e}"))?;
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("could not read {rel}: {e}"))?;
    let before = AvatarMask::from_ron(&text).map_err(|e| format!("{rel}: {e}"))?;
    let mut mask = before.clone();
    if let Some(model) = p_str(&params, "model") {
        mask.model = normalize(&model);
    }
    let rows = if mask.model.is_empty() { Ok(Vec::new()) } else { super::mask::model_bones(world, &mask.model) };
    let all = rows.as_ref().map(|r| super::mask::paths(r)).unwrap_or_default();
    let list = |key: &str| -> Vec<String> {
        p(&params, key).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    if p(&params, "bones").is_some() {
        mask.bones = list("bones").iter().map(|b| editor_runtime::animator::mask::normalize_path(b)).collect();
        mask.sort(&all);
    }
    for b in list("tick") {
        mask.set_subtree(&b, true, &all);
    }
    for b in list("untick") {
        mask.set_subtree(&b, false, &all);
    }
    if mask != before {
        super::mask::save(world, &rel, mask.clone(), "Edit Avatar Mask")?;
    }
    let tree: Value = match &rows {
        Ok(rows) => json!(rows
            .iter()
            .map(|r| json!({ "path": r.path, "name": r.name, "depth": r.depth, "included": mask.includes(&r.path) }))
            .collect::<Vec<_>>()),
        Err(e) => json!(e),
    };
    Ok(json!({
        "path": rel,
        "created": created,
        "model": mask.model,
        "bones": mask.bones,
        "tree": tree,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_trees_and_events_from_json() {
        let v = json!({
            "kind": "2D Simple Directional",
            "parameter": "X",
            "parameter_y": "Y",
            "children": [
                {"clip": "Survey", "model": "models/Fox.glb"},
                {"clip": "models/Fox.glb#Walk", "time_scale": 1.5},
                {"tree": {"parameter": "Speed", "children": [{"clip": "a.glb#A"}, {"clip": "a.glb#B", "threshold": 2.0}]}},
            ],
            "compute_positions": 1.0,
        });
        let t = blend_tree_from_json(&v).unwrap();
        assert_eq!(t.kind, BlendTreeKind::SimpleDirectional2D);
        assert_eq!(t.children[0].motion, BlendMotion::Clip("models/Fox.glb#Survey".into()));
        assert_eq!(t.children[0].position, Vec2::ZERO, "the first at the center");
        assert_eq!(t.children[1].position, Vec2::Y);
        assert_eq!(t.children[1].time_scale, 1.5);
        let BlendMotion::Tree(inner) = &t.children[2].motion else { panic!("a nested tree") };
        assert_eq!(inner.children[1].threshold, 2.0);
        // What the API shows reads back the same.
        assert_eq!(blend_tree_from_json(&blend_tree_json(&t)).unwrap(), t);
        assert!(blend_tree_from_json(&json!({"kind": "3D"})).unwrap_err().contains("SimpleDirectional2D"));
        assert!(blend_tree_from_json(&json!({"children": [{}]})).unwrap_err().contains("'clip'"));
        let t = blend_tree_from_json(&json!({"kind": "1D", "parameter": "Speed", "children": [{"clip": "a"}, {"clip": "b"}, {"clip": "c"}], "automate_thresholds": [0, 4]})).unwrap();
        assert_eq!(t.children.iter().map(|c| c.threshold).collect::<Vec<_>>(), [0.0, 2.0, 4.0]);

        let e = |v: Value| event_from_json(&v).map(|e| e.argument);
        assert_eq!(e(json!({"time": 0.5, "function": "Step"})), Ok(EventArgument::None));
        assert_eq!(e(json!({"time": 0.5, "function": "Step", "argument": 2})), Ok(EventArgument::Int(2)));
        assert_eq!(e(json!({"time": 0.5, "function": "Step", "argument": 2.5})), Ok(EventArgument::Float(2.5)));
        assert_eq!(e(json!({"time": 0.5, "function": "Step", "argument": 2, "argument_type": "Float"})), Ok(EventArgument::Float(2.0)));
        assert_eq!(e(json!({"time": 0.5, "function": "Step", "argument": "grass"})), Ok(EventArgument::String("grass".into())));
        assert!(e(json!({"time": 0.5})).is_err());
        assert!(e(json!({"time": 0.5, "function": "Step", "argument": 1, "argument_type": "Vec3"})).is_err());
        assert_eq!(event_from_json(&json!({"time": 3.0, "function": "Step"})).unwrap().time, 1.0, "clamped to 0..1");
    }

    #[test]
    fn transitions_and_layers_from_json() {
        let t: AnimatorTransition = serde_json::from_value(json!({
            "from": "AnyState",
            "to": "Look",
            "conditions": [{"parameter": "Look", "test": "IsTrue"}, {"parameter": "Speed", "test": {"Greater": 0.1}}],
        }))
        .unwrap();
        assert_eq!(t.duration, 0.15, "defaults fill in");
        assert_eq!(t.conditions.len(), 2);
        let t: AnimatorTransition = serde_json::from_value(json!({"from": {"State": "Idle"}, "to": "Run", "exit_time": 0.9})).unwrap();
        assert_eq!(t.exit_time, Some(0.9));
        assert_eq!(blending_from("additive"), Ok(LayerBlending::Additive));
        assert!(blending_from("multiply").is_err());
        let mut c = AnimatorController::starter();
        c.layers.push(AnimatorLayer { name: "Head".into(), ..default() });
        assert_eq!(layer_of(&c, &json!(1)), Ok(1));
        assert_eq!(layer_of(&c, &json!("Head")), Ok(1));
        assert_eq!(layer_of(&c, &json!("Base Layer")), Ok(0));
        assert!(layer_of(&c, &json!(2)).unwrap_err().contains("1 Head"));
        assert_eq!(layer_param(&c, &None), Ok(0));
        let l = layer_json(&c, 1);
        assert_eq!(l["name"], "Head");
        assert_eq!(l["blending"], "Override");
    }
}
