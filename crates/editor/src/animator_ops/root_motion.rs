//! Root motion in the editor: each clip's root motion as Unity's import
//! settings show it (average velocity, turn rate, loop match; Model Import
//! Settings ▸ Animation and `editor.root_motion`), blend trees' Compute
//! Thresholds / Positions from it, and the live Animator's API
//! (`editor.animator_live`, `editor.anim_play`).
//!
//! A model's clips are read through `retarget::model_clips` (loaded once,
//! like retargeting's models) and measured with
//! `editor_runtime::animator::root_motion` on the bone the runtime would
//! pick (the highest one the clips move); the results are kept per model
//! until files change.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use editor_runtime::animator::root_motion::{ClipMotionInfo, ThresholdSource, pick_root};
use editor_runtime::animator::{
    AnimatorCommand, AnimatorLayerRef, AnimatorLive, AnimatorRequest, AnimatorValue, BlendMotion, BlendTree, is_animator_file,
};
use editor_runtime::retarget::{self, ClipRef, RetargetWait};
use serde_json::{Value, json};

use super::{ModelClips, current, edit_layer, normalize};
use crate::remote::{p, p_f32, p_str, resolve_entity};

/// One model's clips' root motion.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelMotion {
    /// The bone measured (its path in the model).
    pub bone: String,
    /// Each clip (file order) with its root motion.
    pub clips: Vec<(String, ClipMotionInfo)>,
}

/// Root motion per model (as the user names it), or why there is none.
#[derive(Resource, Default)]
pub struct ClipMotionCache {
    models: HashMap<String, Result<ModelMotion, String>>,
}

/// Files changed: measured again when asked.
pub fn files_changed(world: &mut World) {
    if let Some(mut c) = world.get_resource_mut::<ClipMotionCache>() {
        c.models.clear();
    }
}

/// The root motion of every clip of `model` (`Loading` until it has loaded).
pub fn model_motion(world: &mut World, model: &str) -> Result<ModelMotion, RetargetWait> {
    let model = normalize(model);
    if let Some(known) = world.get_resource::<ClipMotionCache>().and_then(|c| c.models.get(&model)) {
        return known.clone().map_err(RetargetWait::Failed);
    }
    let measured = match retarget::model_clips(world, &model) {
        Err(RetargetWait::Loading(m)) => return Err(RetargetWait::Loading(m)),
        Err(RetargetWait::Failed(e)) => Err(e),
        Ok((sk, clips)) => {
            let assets = world.resource::<Assets<AnimationClip>>();
            let loaded: Vec<(&str, &AnimationClip)> = clips.iter().filter_map(|(n, h)| Some((n.as_str(), assets.get(h)?))).collect();
            let sources: Vec<&AnimationClip> = loaded.iter().map(|(_, c)| *c).collect();
            pick_root(&sk, &sources, "")
                .map(|root| ModelMotion { clips: loaded.iter().map(|(n, c)| (n.to_string(), root.clip_info(c))).collect(), bone: root.path })
                .map_err(|e| format!("{model}: {e}"))
        }
    };
    world.get_resource_or_insert_with(ClipMotionCache::default).models.insert(model, measured.clone());
    measured.map_err(RetargetWait::Failed)
}

/// The root motion of the clip a field names: a reference `"model#clip"`,
/// or a plain name of `own_model`'s clip.
pub fn clip_motion(world: &mut World, clip: &str, own_model: Option<&str>) -> Result<ClipMotionInfo, RetargetWait> {
    let (model, name) = match retarget::parse_clip_ref(clip) {
        ClipRef::Other { model, clip } => (model.to_string(), clip),
        ClipRef::Own(name) => (own_model.ok_or_else(|| RetargetWait::Failed(format!("'{clip}' names no model")))?.to_string(), name),
    };
    let m = model_motion(world, &model)?;
    let names: Vec<&str> = m.clips.iter().map(|(n, _)| n.as_str()).collect();
    retarget::find_clip(&names, name)
        .map(|i| m.clips[i].1)
        .ok_or_else(|| RetargetWait::Failed(format!("{model} has no clip '{name}'")))
}

/// The root motion of every clip of the controller `rel` that has been
/// measured (by its reference as the states store it), for the blend
/// tree's Compute Thresholds; asks for the others (they show up once
/// their models have loaded).
pub fn controller_motions(world: &mut World, rel: &str, own: &[ModelClips]) -> Arc<HashMap<String, ClipMotionInfo>> {
    let Some(c) = current(world, rel) else { return Arc::default() };
    let own_model = own.first().map(|m| m.path.clone());
    let mut out = HashMap::new();
    for clip in c.all_clips() {
        if let Ok(info) = clip_motion(world, clip, own_model.as_deref()) {
            out.insert(clip.to_string(), info);
        }
    }
    Arc::new(out)
}

/// Unity's Compute Thresholds: every clip child of a 1D tree gets its
/// clip's value (`info` by the child's clip). Nested trees keep theirs.
/// Returns how many changed; an error names the clips without root motion
/// info (nothing changes then).
pub fn compute_thresholds(tree: &mut BlendTree, info: &dyn Fn(&str) -> Option<ClipMotionInfo>, by: ThresholdSource) -> Result<usize, String> {
    let values = child_values(tree, info, |i| i.threshold(by))?;
    let mut n = 0;
    for (c, v) in tree.children.iter_mut().zip(values) {
        if let Some(v) = v {
            c.threshold = round(v);
            n += 1;
        }
    }
    Ok(n)
}

/// Unity's 2D Compute Positions from the clips: X from `x`, Y from `y`
/// (Velocity X / Velocity Z for a walking set, Speed / Angular Speed for a
/// turning one).
pub fn compute_positions_from(
    tree: &mut BlendTree,
    info: &dyn Fn(&str) -> Option<ClipMotionInfo>,
    x: ThresholdSource,
    y: ThresholdSource,
) -> Result<usize, String> {
    let values = child_values(tree, info, |i| Vec2::new(i.threshold(x), i.threshold(y)))?;
    let mut n = 0;
    for (c, v) in tree.children.iter_mut().zip(values) {
        if let Some(v) = v {
            c.position = Vec2::new(round(v.x), round(v.y));
            n += 1;
        }
    }
    Ok(n)
}

/// Each child's value (None for a nested tree), or the clips without info.
fn child_values<T>(tree: &BlendTree, info: &dyn Fn(&str) -> Option<ClipMotionInfo>, value: impl Fn(&ClipMotionInfo) -> T) -> Result<Vec<Option<T>>, String> {
    let mut missing = Vec::new();
    let mut out = Vec::new();
    for c in &tree.children {
        match &c.motion {
            BlendMotion::Clip(clip) => match info(clip) {
                Some(i) => out.push(Some(value(&i))),
                None => {
                    missing.push(if clip.trim().is_empty() { "(no clip)".to_string() } else { clip.clone() });
                    out.push(None);
                }
            },
            BlendMotion::Tree(_) => out.push(None),
        }
    }
    if !missing.is_empty() {
        return Err(format!("no root motion known for {} (still loading, or the clip moves no bone)", missing.join(", ")));
    }
    Ok(out)
}

/// Thresholds as the Inspector shows them (3 decimals).
fn round(x: f32) -> f32 {
    let r = (x * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// A clip's root motion as the API shows it.
pub fn info_json(i: &ClipMotionInfo) -> Value {
    let (rotation, y, xz) = i.loop_matches();
    json!({
        "duration": i.duration,
        "average_velocity": [i.average_velocity.x, i.average_velocity.y, i.average_velocity.z],
        "speed": i.average_velocity.length(),
        "angular_speed_degrees": i.angular_speed_degrees,
        "loop": {
            "rotation_degrees": i.loop_rotation_degrees, "rotation_matches": rotation,
            "position_y": i.loop_position_y, "position_y_matches": y,
            "position_xz": i.loop_position_xz, "position_xz_matches": xz,
        },
    })
}

/// `editor.root_motion`: every clip of a model with its root motion.
pub fn m_root_motion(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let model = p_str(&params, "model").ok_or("give 'model' (a model file relative to assets/, e.g. 'models/Fox.glb')")?;
    let m = model_motion(world, &model).map_err(|e| e.message())?;
    let wanted = p_str(&params, "clip");
    let clips: Vec<Value> = m
        .clips
        .iter()
        .filter(|(n, _)| wanted.as_deref().is_none_or(|w| retarget::find_clip(&[n.as_str()], w).is_some()))
        .map(|(n, i)| {
            let mut v = info_json(i);
            v["clip"] = json!(n);
            v["reference"] = json!(retarget::clip_ref(&model, n));
            v
        })
        .collect();
    if let Some(w) = &wanted
        && clips.is_empty()
    {
        let names: Vec<&str> = m.clips.iter().map(|(n, _)| n.as_str()).collect();
        return Err(format!("{model} has no clip '{w}' (it has: {})", names.join(", ")));
    }
    Ok(json!({ "model": normalize(&model), "bone": m.bone, "clips": clips }))
}

fn source_from(v: Option<String>, default: ThresholdSource) -> Result<ThresholdSource, String> {
    match v {
        None => Ok(default),
        Some(k) => ThresholdSource::from_key(&k).ok_or_else(|| {
            let keys: Vec<&str> = ThresholdSource::ALL.iter().map(|s| s.key()).collect();
            format!("no threshold source '{k}'; it is one of: {}", keys.join(", "))
        }),
    }
}

/// `editor.compute_thresholds`: a blend tree's thresholds (1D) or positions
/// (2D) from its clips' root motion, one undo step.
pub fn m_compute_thresholds(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = super::api::controller_rel(world, &params)?;
    let c = current(world, &rel).ok_or_else(|| format!("{rel} has not loaded yet (or does not parse): call again"))?;
    let k = super::api::layer_param(&c, &params)?;
    let mut view = c.layer_controller(k).ok_or("no such layer")?;
    let state = p_str(&params, "state").ok_or("give 'state' (a state whose Motion is a blend tree)")?;
    let i = view.state_index(&state).ok_or_else(|| format!("{rel} has no state '{state}' in {}", c.layer_name(k).unwrap_or("?")))?;
    let path: Vec<usize> = match p(&params, "tree") {
        Some(Value::Array(a)) => a.iter().map(|v| v.as_u64().map(|x| x as usize).ok_or("tree: child indices, e.g. [1]")).collect::<Result<_, _>>()?,
        _ => Vec::new(),
    };
    let infos = super::controller_clip_context(world, &rel).motion;
    let tree = view.states[i].blend_tree.as_mut().ok_or_else(|| format!("state '{state}' plays a clip, not a blend tree"))?;
    let tree = tree.at_mut(&path).ok_or_else(|| format!("state '{state}' has no nested blend tree at {path:?}"))?;
    let lookup = |clip: &str| infos.get(clip).copied();
    let changed = if tree.kind.is_2d() {
        let x = source_from(p_str(&params, "by").or_else(|| p_str(&params, "x")), ThresholdSource::VelocityX)?;
        let y = source_from(p_str(&params, "y"), ThresholdSource::VelocityZ)?;
        compute_positions_from(tree, &lookup, x, y)?
    } else {
        let by = source_from(p_str(&params, "by"), ThresholdSource::Speed)?;
        compute_thresholds(tree, &lookup, by)?
    };
    let shown = super::api::blend_tree_json(tree);
    edit_layer(world, &rel, k, view, true, Some("Compute Thresholds"));
    Ok(json!({ "controller": rel, "layer": k, "state": state, "changed": changed, "blend_tree": shown }))
}

/// The object a live call names and its live Animator.
fn live_of(world: &mut World, params: &Option<Value>) -> Result<(Entity, AnimatorLive), String> {
    let v = p(params, "entity").cloned().ok_or("give 'entity' (an object with an Animator)")?;
    let e = resolve_entity(world, &v)?;
    let live = world.get::<AnimatorLive>(e).cloned().ok_or_else(|| format!("{} has no Animator", crate::ops::entity_label(world, e)))?;
    Ok((e, live))
}

/// An Animator's live view as the API shows it (Unity's Animator window
/// while playing: parameters, and per layer its state, time, crossfade and
/// blend weights; root motion).
pub fn live_json(live: &AnimatorLive) -> Value {
    json!({
        "ready": live.ready,
        "parameters": live.parameters.values.iter().map(|v| json!({ "name": v.name, "type": v.value.kind_name(), "value": value_json(v.value) })).collect::<Vec<_>>(),
        "layers": live.layers.iter().enumerate().map(|(k, l)| json!({
            "index": k,
            "name": l.name,
            "weight": l.weight,
            "state": l.state,
            "normalized_time": l.state_time,
            "crossfading": l.crossfading,
            "from_state": l.from_state,
            "transition_progress": l.transition_progress,
            "transition": l.transition,
            "blend": l.blend.iter().map(|b| json!({ "clip": b.clip, "weight": b.weight })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "root_motion": {
            "bone": live.root_motion.bone,
            "problem": live.root_motion.problem,
            "velocity": [live.root_motion.velocity.x, live.root_motion.velocity.y, live.root_motion.velocity.z],
            "angular_speed_degrees": live.root_motion.angular_speed_degrees,
        },
    })
}

fn value_json(v: AnimatorValue) -> Value {
    match v {
        AnimatorValue::Float(x) => json!(x),
        AnimatorValue::Int(x) => json!(x),
        AnimatorValue::Bool(x) | AnimatorValue::Trigger(x) => json!(x),
    }
}

/// A JSON value for a parameter of `kind`'s type.
pub fn value_from_json(kind: AnimatorValue, v: &Value) -> Result<AnimatorValue, String> {
    let wrong = || format!("a {} parameter takes {}", kind.kind_name(), if matches!(kind, AnimatorValue::Float(_) | AnimatorValue::Int(_)) { "a number" } else { "true or false" });
    Ok(match kind {
        AnimatorValue::Float(_) => AnimatorValue::Float(v.as_f64().ok_or_else(wrong)? as f32),
        AnimatorValue::Int(_) => AnimatorValue::Int(v.as_f64().ok_or_else(wrong)?.round() as i32),
        AnimatorValue::Bool(_) => AnimatorValue::Bool(v.as_bool().ok_or_else(wrong)?),
        AnimatorValue::Trigger(_) => AnimatorValue::Trigger(v.as_bool().ok_or_else(wrong)?),
    })
}

/// `editor.animator_live`: a running Animator's parameters and layers (and
/// `set`: parameter values, like the card's fields while playing).
pub fn m_animator_live(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let (e, live) = live_of(world, &params)?;
    let mut set = Vec::new();
    if let Some(values) = p(&params, "set") {
        let values = values.as_object().ok_or("set: an object {parameter: value}, e.g. {\"Speed\": 3.0, \"Jump\": true}")?;
        if !live.ready {
            return Err("the Animator is not running yet (Play, or turn on its preview): its parameters can't be set".into());
        }
        for (name, v) in values {
            let kind = live.parameters.get(name).ok_or_else(|| format!("no parameter '{name}'; it has: {}", live.parameters.describe()))?;
            let value = value_from_json(kind, v).map_err(|err| format!("'{name}': {err}"))?;
            super::set_live_parameter(world, e, name, value);
            set.push(name.clone());
        }
    }
    let mut out = live_json(&live);
    out["entity"] = json!(e.to_bits());
    out["set"] = json!(set);
    if !set.is_empty() {
        out["note"] = json!("set values apply on the Animator's next update: call again to read them");
    }
    Ok(out)
}

/// `editor.anim_play`: play (or crossfade into) a state of a running
/// Animator's layer, as a script's anim_play / anim_crossfade does.
pub fn m_anim_play(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let (e, live) = live_of(world, &params)?;
    let state = p_str(&params, "state").ok_or("give 'state' (the state's name)")?;
    let fade = p_f32(&params, "fade").unwrap_or(0.0).max(0.0);
    let layer = match p(&params, "layer") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(AnimatorLayerRef::Index(n.as_u64().ok_or("layer: an index (0 = Base Layer) or a name")? as usize)),
        Some(Value::String(s)) => Some(AnimatorLayerRef::Name(s.clone())),
        Some(_) => return Err("layer: an index (0 = Base Layer) or a name".into()),
    };
    if !live.ready {
        return Err("the Animator is not running yet (Play, or turn on its preview)".into());
    }
    let k = match &layer {
        None => 0,
        Some(l) => live.find_layer(l).ok_or_else(|| format!("no layer {l:?}; it has: {}", live.describe_layers()))?,
    };
    if !world.contains_resource::<bevy::ecs::message::Messages<AnimatorRequest>>() {
        return Err("no Animator runs here (the gameplay plugin is not part of this app)".into());
    }
    // A state the layer doesn't have is said here (the controller as the editor has it).
    if let Some(rel) = super::animator_controller_of(world, e).filter(|r| is_animator_file(r))
        && let Some(c) = current(world, &rel)
        && let Some(view) = c.layer_view(k)
        && view.state_index(&state).is_none()
    {
        let names: Vec<&str> = view.states.iter().map(|s| s.name.as_str()).collect();
        return Err(format!("{} has no state '{state}' (it has: {})", c.layer_name(k).unwrap_or("?"), names.join(", ")));
    }
    world.write_message(AnimatorRequest { entity: e, command: AnimatorCommand::Play { state: state.clone(), fade, layer } });
    Ok(json!({ "entity": e.to_bits(), "layer": k, "state": state, "fade": fade, "note": "it plays from the Animator's next update: read it with editor.animator_live" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_runtime::animator::{BlendChild, BlendTreeKind};

    fn info(x: f32, z: f32, turn: f32) -> ClipMotionInfo {
        ClipMotionInfo { duration: 1.0, average_velocity: Vec3::new(x, 0.0, z), angular_speed_degrees: turn, ..Default::default() }
    }

    fn tree(kind: BlendTreeKind, clips: &[&str]) -> BlendTree {
        BlendTree {
            kind,
            parameter: "Speed".into(),
            children: clips.iter().map(|c| BlendChild { motion: BlendMotion::Clip(c.to_string()), ..Default::default() }).collect(),
            ..Default::default()
        }
    }

    fn known(clip: &str) -> Option<ClipMotionInfo> {
        match clip {
            "m.glb#Idle" => Some(info(0.0, 0.0, 0.0)),
            "m.glb#Walk" => Some(info(0.0, 1.5, 0.0)),
            "m.glb#Run" => Some(info(0.3, 4.0, 0.0)),
            "m.glb#TurnLeft" => Some(info(0.0, 1.0, 90.0)),
            _ => None,
        }
    }

    #[test]
    fn thresholds_come_from_the_clips() {
        let mut t = tree(BlendTreeKind::Simple1D, &["m.glb#Idle", "m.glb#Walk", "m.glb#Run"]);
        assert_eq!(compute_thresholds(&mut t, &known, ThresholdSource::Speed), Ok(3));
        let th: Vec<f32> = t.children.iter().map(|c| c.threshold).collect();
        assert_eq!(th[0], 0.0);
        assert_eq!(th[1], 1.5);
        assert!((th[2] - Vec3::new(0.3, 0.0, 4.0).length()).abs() < 1e-3);
        compute_thresholds(&mut t, &known, ThresholdSource::VelocityX).unwrap();
        assert_eq!(t.children[2].threshold, 0.3);
        let mut turns = tree(BlendTreeKind::Simple1D, &["m.glb#Walk", "m.glb#TurnLeft"]);
        compute_thresholds(&mut turns, &known, ThresholdSource::AngularSpeedDegrees).unwrap();
        assert_eq!(turns.children[1].threshold, 90.0);
        // A clip without info: nothing changes, and it is named.
        let mut t = tree(BlendTreeKind::Simple1D, &["m.glb#Walk", "m.glb#Swim"]);
        let err = compute_thresholds(&mut t, &known, ThresholdSource::Speed).unwrap_err();
        assert!(err.contains("m.glb#Swim"), "{err}");
        assert_eq!(t.children[0].threshold, 0.0);
        // Nested trees keep their threshold.
        let mut t = tree(BlendTreeKind::Simple1D, &["m.glb#Walk"]);
        t.children.push(BlendChild { motion: BlendMotion::Tree(tree(BlendTreeKind::Simple1D, &["m.glb#Run"])), threshold: 7.0, ..Default::default() });
        assert_eq!(compute_thresholds(&mut t, &known, ThresholdSource::Speed), Ok(1));
        assert_eq!(t.children[1].threshold, 7.0);
    }

    #[test]
    fn positions_come_from_the_clips_velocities() {
        let mut t = tree(BlendTreeKind::FreeformDirectional2D, &["m.glb#Idle", "m.glb#Walk", "m.glb#Run"]);
        assert_eq!(compute_positions_from(&mut t, &known, ThresholdSource::VelocityX, ThresholdSource::VelocityZ), Ok(3));
        assert_eq!(t.children[1].position, Vec2::new(0.0, 1.5));
        assert_eq!(t.children[2].position, Vec2::new(0.3, 4.0));
    }

    #[test]
    fn live_values_from_json_follow_the_parameter_type() {
        assert_eq!(value_from_json(AnimatorValue::Float(0.0), &json!(2.5)), Ok(AnimatorValue::Float(2.5)));
        assert_eq!(value_from_json(AnimatorValue::Int(0), &json!(2.6)), Ok(AnimatorValue::Int(3)));
        assert_eq!(value_from_json(AnimatorValue::Trigger(false), &json!(true)), Ok(AnimatorValue::Trigger(true)));
        assert!(value_from_json(AnimatorValue::Bool(false), &json!(1)).unwrap_err().contains("true or false"));
        let live = AnimatorLive { ready: true, ..Default::default() };
        assert_eq!(live_json(&live)["ready"], json!(true));
        let i = info(0.0, 2.0, 10.0);
        assert_eq!(info_json(&i)["speed"], json!(2.0));
    }
}
