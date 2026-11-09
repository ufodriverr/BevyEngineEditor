//! Script functions for the Animator (Unity's Animator.SetFloat / SetBool /
//! SetTrigger / Play), on the script's own object or on another one:
//!
//! ```rhai
//! anim_set_float("Speed", this.velocity.length());   // this object's Animator
//! anim_set_bool("Grounded", this.grounded);
//! if action_just_pressed("Jump") { anim_trigger("Jump"); }
//! find("Door").anim_trigger("Open");                  // another object's
//! if anim_state() == "Jump" { .. }
//! ```
//!
//! Scripts read a copy of each Animator's live values (taken before they
//! run; a script sees its own sets at once) and queue requests, sent as
//! `AnimatorRequest` messages after they ran ([`apply`]).
//!
//! Layers: `anim_set_layer_weight(1, 0.5)` / `anim_set_layer_weight("Upper Body", 0.5)`
//! (also `set_anim_layer_weight`), `anim_layer_weight(1)`, `anim_state(1)` /
//! `anim_layer_state(1)`, `anim_play("Wave", "Upper Body")`,
//! `anim_crossfade("Wave", 0.2, 1)` (a layer by index or name; without one,
//! the Base Layer). Animation events the Animator passed reach the object's
//! script next frame as `fn on_anim_event(name, arg)` ([`collect_events`]);
//! root motion of an Animator set to "Handled by Script" reaches it as
//! `fn on_animator_move(delta_pos, delta_rot)` ([`collect_moves`]).
//!
//! The Animation component (property clips, `*.anim.ron`, made in the
//! editor's Animation window): `anim_clip_play("door_open")`,
//! `anim_clip_stop()`, `anim_clip_sample(0.5)`, `anim_clip_is_playing()`
//! (sent as `PropertyClipRequest`s, [`apply_clip_requests`]). Their events
//! reach `fn on_anim_event(name, arg)` too.

use bevy::ecs::message::MessageCursor;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::animator::{
    AnimationEventFired, AnimatorCommand, AnimatorLayerRef, AnimatorLive, AnimatorMove, AnimatorRequest, AnimatorValue, EventArgument,
    LayerLive, RootMotionReceiver,
};
use editor_runtime::property_clip::{AnimationLive, PropertyClipCommand, PropertyClipRequest};
use rhai::{Dynamic, Engine, EvalAltResult, ImmutableString};

use crate::{ScriptEntity, Shared, err, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("anim_set_float", "Set a Float parameter of this object's Animator (Unity's Animator.SetFloat), e.g. anim_set_float(\"Speed\", 3.0); on another object: find(\"Hero\").anim_set_float(\"Speed\", 3.0)."),
    ("anim_set_int", "Set an Int parameter of the Animator (Unity's SetInteger)."),
    ("anim_set_bool", "Set a Bool parameter of the Animator (Unity's SetBool), e.g. anim_set_bool(\"Grounded\", this.grounded)."),
    ("anim_trigger", "Set a Trigger parameter of the Animator (Unity's SetTrigger); it stays set until a transition that tests it is taken, e.g. anim_trigger(\"Jump\")."),
    ("anim_reset_trigger", "Clear a Trigger parameter that no transition has used yet (Unity's ResetTrigger)."),
    ("anim_get", "The value of an Animator parameter: a number, or true / false (for a Trigger: whether it is set)."),
    ("anim_state", "The name of the Animator's current state (while crossfading, the state it blends into); \"\" until its model and controller have loaded."),
    ("anim_state_time", "How far the Animator's current state has played: 0 at the start, 1 at the end of its clip, 2.5 halfway through its third loop (Unity's normalizedTime)."),
    ("anim_play", "Make the Animator play a state now, skipping its transitions (Unity's Animator.Play), or crossfade into it over some seconds: anim_play(\"Hit\", 0.1). On another layer: anim_play(\"Wave\", \"Upper Body\") or anim_play(\"Wave\", 1) (a layer by name or index; without one, the Base Layer)."),
    ("anim_crossfade", "Crossfade the Animator into a state over some seconds (Unity's Animator.CrossFadeInFixedTime), on the Base Layer or a layer by name or index: anim_crossfade(\"Run\", 0.25) / anim_crossfade(\"Wave\", 0.2, \"Upper Body\")."),
    ("anim_set_layer_weight", "Set an Animator layer's weight, 0..1 (Unity's SetLayerWeight), by index (1 = the first layer over the Base Layer) or by name: anim_set_layer_weight(\"Upper Body\", 1.0). The Base Layer's is always 1."),
    ("anim_layer_weight", "An Animator layer's weight now, by index or name (Unity's GetLayerWeight)."),
    ("anim_layer_state", "The name of the state an Animator layer plays now, by index or name (0 = the Base Layer: the same as anim_state())."),
    ("set_anim_layer_weight", "The same as anim_set_layer_weight(layer, weight): an Animator layer's weight, 0..1, by index or name."),
    ("anim_layer_time", "How far an Animator layer's current state has played (normalized: 1 = one loop), by index or name."),
    ("anim_clip_play", "Play a clip of this object's Animation component (a property clip made in the Animation window; Unity's Animation.Play) from its start: anim_clip_play(\"door_open\") (its name, file name or path), or anim_clip_play() for the default clip. On another object: find(\"Door\").anim_clip_play(\"door_open\")."),
    ("anim_clip_stop", "Stop the clip the Animation component plays (Unity's Animation.Stop); the animated values stay where they are."),
    ("anim_clip_sample", "Show a time (seconds) of the Animation component's clip: the playing clip jumps there, a stopped one shows its default clip at that time once (Unity's AnimationState.time + Sample())."),
    ("anim_clip_is_playing", "Whether the Animation component plays a clip now (Unity's Animation.isPlaying)."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("anim_set_float", &["parameter", "value"]),
    ("anim_set_int", &["parameter", "value"]),
    ("anim_set_bool", &["parameter", "value"]),
    ("anim_trigger", &["parameter"]),
    ("anim_reset_trigger", &["parameter"]),
    ("anim_get", &["parameter"]),
    ("anim_play", &["state"]),
    // (A number of seconds fades on the Base Layer; a whole number or a name is a layer.)
    ("anim_play", &["state", "fade_seconds_or_layer"]),
    ("anim_crossfade", &["state", "seconds"]),
    ("anim_crossfade", &["state", "seconds", "layer"]),
    ("anim_state", &["layer"]),
    ("set_anim_layer_weight", &["layer", "weight"]),
    ("anim_layer_time", &["layer"]),
    ("anim_set_layer_weight", &["layer", "weight"]),
    ("anim_layer_weight", &["layer"]),
    ("anim_layer_state", &["layer"]),
    ("anim_clip_play", &["clip"]),
    ("anim_clip_sample", &["seconds"]),
];

/// The Animators scripts see this frame, and what they asked for.
#[derive(Default)]
pub(crate) struct AnimCtx {
    /// Every object with an Animator: its live values (a script's own sets
    /// show here at once).
    pub animators: HashMap<u64, AnimatorLive>,
    /// (object id, request), in call order.
    pub requests: Vec<(u64, AnimatorCommand)>,
    /// Every object with an Animation component: what it plays.
    pub clips: HashMap<u64, AnimationLive>,
    /// Requests to Animation components (object id, command), in call order.
    pub clip_requests: Vec<(u64, PropertyClipCommand)>,
}

type R<T> = Result<T, Box<EvalAltResult>>;

fn object_name(g: &crate::Ctx, id: u64) -> String {
    g.entities.get(&id).map_or_else(|| format!("entity {id}"), |d| format!("'{}'", d.name))
}

/// Set a parameter: checked against the Animator's parameters when it has
/// loaded (before that it is kept for the start), then queued.
fn set(c: &Shared, id: u64, parameter: &str, value: AnimatorValue) -> R<()> {
    let mut g = lock(c);
    let name = object_name(&g, id);
    let Some(live) = g.anim.animators.get_mut(&id) else {
        return Err(err(format!("{name} has no Animator (add one: Add Component > Animation > Animator)")));
    };
    if live.ready {
        live.parameters.set(parameter, value).map_err(|e| err(format!("Animator on {name}: {e}")))?;
    } else {
        live.parameters.set_unchecked(parameter, value);
    }
    g.anim.requests.push((id, AnimatorCommand::Set { parameter: parameter.to_string(), value }));
    Ok(())
}

fn get(c: &Shared, id: u64, parameter: &str) -> R<Dynamic> {
    let g = lock(c);
    let Some(live) = g.anim.animators.get(&id) else {
        return Err(err(format!("{} has no Animator", object_name(&g, id))));
    };
    Ok(match live.parameters.get(parameter) {
        Some(AnimatorValue::Float(v)) => Dynamic::from(v as f64),
        Some(AnimatorValue::Int(v)) => Dynamic::from(v as i64),
        Some(AnimatorValue::Bool(v)) | Some(AnimatorValue::Trigger(v)) => Dynamic::from(v),
        // Not loaded yet: nothing to read.
        None if !live.ready => Dynamic::UNIT,
        None => {
            return Err(err(format!("Animator on {}: no parameter '{parameter}'; it has: {}", object_name(&g, id), live.parameters.describe())));
        }
    })
}

/// A copy of what `f` reads from the Animator on `id`.
fn read<T>(c: &Shared, id: u64, f: impl Fn(&AnimatorLive) -> T) -> R<T> {
    let g = lock(c);
    match g.anim.animators.get(&id) {
        Some(live) => Ok(f(live)),
        None => Err(err(format!("{} has no Animator", object_name(&g, id)))),
    }
}

/// Play a state of a layer (None: the Base Layer): checked against the
/// Animator's layers when it has loaded, then queued.
fn play(c: &Shared, id: u64, state: &str, fade: f64, layer: Option<AnimatorLayerRef>) -> R<()> {
    let mut g = lock(c);
    let name = object_name(&g, id);
    let Some(live) = g.anim.animators.get(&id) else {
        return Err(err(format!("{name} has no Animator")));
    };
    if live.ready
        && let Some(l) = &layer
        && live.find_layer(l).is_none()
    {
        return Err(err(format!("Animator on {name}: no layer {}; it has: {}", layer_text(l), live.describe_layers())));
    }
    g.anim.requests.push((id, AnimatorCommand::Play { state: state.to_string(), fade: fade as f32, layer }));
    Ok(())
}

/// "1" or "'Upper Body'", for messages.
fn layer_text(layer: &AnimatorLayerRef) -> String {
    match layer {
        AnimatorLayerRef::Index(i) => i.to_string(),
        AnimatorLayerRef::Name(n) => format!("'{n}'"),
    }
}

/// Set a layer's weight: checked against the Animator's layers when it has
/// loaded (before that it is sent as it is), then queued.
fn set_layer_weight(c: &Shared, id: u64, layer: AnimatorLayerRef, weight: f64) -> R<()> {
    let mut g = lock(c);
    let name = object_name(&g, id);
    let Some(live) = g.anim.animators.get_mut(&id) else {
        return Err(err(format!("{name} has no Animator (add one: Add Component > Animation > Animator)")));
    };
    let weight = (weight as f32).clamp(0.0, 1.0);
    if live.ready {
        let Some(k) = live.find_layer(&layer) else {
            return Err(err(format!("Animator on {name}: no layer {}; it has: {}", layer_text(&layer), live.describe_layers())));
        };
        if k == 0 {
            return Err(err(format!("Animator on {name}: the Base Layer's weight is always 1")));
        }
        live.layers[k].weight = weight;
    }
    g.anim.requests.push((id, AnimatorCommand::SetLayerWeight { layer, weight }));
    Ok(())
}

/// What `f` reads from one layer of the Animator on `id` (`()` until it has loaded).
fn read_layer(c: &Shared, id: u64, layer: AnimatorLayerRef, f: fn(&LayerLive) -> Dynamic) -> R<Dynamic> {
    let g = lock(c);
    let name = object_name(&g, id);
    let Some(live) = g.anim.animators.get(&id) else {
        return Err(err(format!("{name} has no Animator")));
    };
    if !live.ready {
        return Ok(Dynamic::UNIT);
    }
    match live.find_layer(&layer) {
        Some(k) => Ok(f(&live.layers[k])),
        None => Err(err(format!("Animator on {name}: no layer {}; it has: {}", layer_text(&layer), live.describe_layers()))),
    }
}

fn index(i: i64) -> AnimatorLayerRef {
    AnimatorLayerRef::Index(usize::try_from(i).unwrap_or(usize::MAX))
}

fn named(n: &str) -> AnimatorLayerRef {
    AnimatorLayerRef::Name(n.to_string())
}

fn weight_of(l: &LayerLive) -> Dynamic {
    Dynamic::from(l.weight as f64)
}

fn state_of(l: &LayerLive) -> Dynamic {
    Dynamic::from(ImmutableString::from(l.state.as_str()))
}

fn time_of(l: &LayerLive) -> Dynamic {
    Dynamic::from(l.state_time as f64)
}

fn me(c: &Shared) -> u64 {
    lock(c).current_entity
}

/// Queue a request to the Animation component on `id` (checked: it has one).
fn clip_request(c: &Shared, id: u64, command: PropertyClipCommand) -> R<()> {
    let mut g = lock(c);
    if !g.anim.clips.contains_key(&id) {
        let name = object_name(&g, id);
        return Err(err(format!("{name} has no Animation component (Add Component > Animation > Animation, then give it a clip)")));
    }
    g.anim.clip_requests.push((id, command));
    Ok(())
}

fn clip_playing(c: &Shared, id: u64) -> R<bool> {
    let g = lock(c);
    match g.anim.clips.get(&id) {
        Some(live) => Ok(live.playing),
        None => Err(err(format!("{} has no Animation component", object_name(&g, id)))),
    }
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    // The Animation component (property clips).
    let c = ctx.clone();
    engine.register_fn("anim_clip_play", move || clip_request(&c, me(&c), PropertyClipCommand::Play(String::new())));
    let c = ctx.clone();
    engine.register_fn("anim_clip_play", move |clip: &str| clip_request(&c, me(&c), PropertyClipCommand::Play(clip.to_string())));
    let c = ctx.clone();
    engine.register_fn("anim_clip_play", move |e: &mut ScriptEntity| clip_request(&c, e.id, PropertyClipCommand::Play(String::new())));
    let c = ctx.clone();
    engine.register_fn("anim_clip_play", move |e: &mut ScriptEntity, clip: &str| clip_request(&c, e.id, PropertyClipCommand::Play(clip.to_string())));
    let c = ctx.clone();
    engine.register_fn("anim_clip_stop", move || clip_request(&c, me(&c), PropertyClipCommand::Stop));
    let c = ctx.clone();
    engine.register_fn("anim_clip_stop", move |e: &mut ScriptEntity| clip_request(&c, e.id, PropertyClipCommand::Stop));
    let c = ctx.clone();
    engine.register_fn("anim_clip_sample", move |t: f64| clip_request(&c, me(&c), PropertyClipCommand::Sample(t as f32)));
    let c = ctx.clone();
    engine.register_fn("anim_clip_sample", move |t: i64| clip_request(&c, me(&c), PropertyClipCommand::Sample(t as f32)));
    let c = ctx.clone();
    engine.register_fn("anim_clip_sample", move |e: &mut ScriptEntity, t: f64| clip_request(&c, e.id, PropertyClipCommand::Sample(t as f32)));
    let c = ctx.clone();
    engine.register_fn("anim_clip_sample", move |e: &mut ScriptEntity, t: i64| clip_request(&c, e.id, PropertyClipCommand::Sample(t as f32)));
    let c = ctx.clone();
    engine.register_fn("anim_clip_is_playing", move || clip_playing(&c, me(&c)));
    let c = ctx.clone();
    engine.register_fn("anim_clip_is_playing", move |e: &mut ScriptEntity| clip_playing(&c, e.id));

    // Each one twice: on the script's own object, and as a method on any entity.
    let c = ctx.clone();
    engine.register_fn("anim_set_float", move |p: &str, v: f64| set(&c, me(&c), p, AnimatorValue::Float(v as f32)));
    let c = ctx.clone();
    engine.register_fn("anim_set_float", move |p: &str, v: i64| set(&c, me(&c), p, AnimatorValue::Float(v as f32)));
    let c = ctx.clone();
    engine.register_fn("anim_set_float", move |e: &mut ScriptEntity, p: &str, v: f64| set(&c, e.id, p, AnimatorValue::Float(v as f32)));
    let c = ctx.clone();
    engine.register_fn("anim_set_float", move |e: &mut ScriptEntity, p: &str, v: i64| set(&c, e.id, p, AnimatorValue::Float(v as f32)));

    let c = ctx.clone();
    engine.register_fn("anim_set_int", move |p: &str, v: i64| set(&c, me(&c), p, AnimatorValue::Int(v as i32)));
    let c = ctx.clone();
    engine.register_fn("anim_set_int", move |e: &mut ScriptEntity, p: &str, v: i64| set(&c, e.id, p, AnimatorValue::Int(v as i32)));

    let c = ctx.clone();
    engine.register_fn("anim_set_bool", move |p: &str, v: bool| set(&c, me(&c), p, AnimatorValue::Bool(v)));
    let c = ctx.clone();
    engine.register_fn("anim_set_bool", move |e: &mut ScriptEntity, p: &str, v: bool| set(&c, e.id, p, AnimatorValue::Bool(v)));

    let c = ctx.clone();
    engine.register_fn("anim_trigger", move |p: &str| set(&c, me(&c), p, AnimatorValue::Trigger(true)));
    let c = ctx.clone();
    engine.register_fn("anim_trigger", move |e: &mut ScriptEntity, p: &str| set(&c, e.id, p, AnimatorValue::Trigger(true)));
    let c = ctx.clone();
    engine.register_fn("anim_reset_trigger", move |p: &str| set(&c, me(&c), p, AnimatorValue::Trigger(false)));
    let c = ctx.clone();
    engine.register_fn("anim_reset_trigger", move |e: &mut ScriptEntity, p: &str| set(&c, e.id, p, AnimatorValue::Trigger(false)));

    let c = ctx.clone();
    engine.register_fn("anim_get", move |p: &str| get(&c, me(&c), p));
    let c = ctx.clone();
    engine.register_fn("anim_get", move |e: &mut ScriptEntity, p: &str| get(&c, e.id, p));

    let c = ctx.clone();
    engine.register_fn("anim_state", move || read(&c, me(&c), |l| l.state.clone()));
    let c = ctx.clone();
    engine.register_fn("anim_state", move |e: &mut ScriptEntity| read(&c, e.id, |l| l.state.clone()));
    let c = ctx.clone();
    engine.register_fn("anim_state_time", move || read(&c, me(&c), |l| l.state_time as f64));
    let c = ctx.clone();
    engine.register_fn("anim_state_time", move |e: &mut ScriptEntity| read(&c, e.id, |l| l.state_time as f64));

    let c = ctx.clone();
    engine.register_fn("anim_play", move |s: &str| play(&c, me(&c), s, 0.0, None));
    let c = ctx.clone();
    engine.register_fn("anim_play", move |s: &str, fade: f64| play(&c, me(&c), s, fade, None));
    let c = ctx.clone();
    engine.register_fn("anim_play", move |e: &mut ScriptEntity, s: &str| play(&c, e.id, s, 0.0, None));
    let c = ctx.clone();
    engine.register_fn("anim_play", move |e: &mut ScriptEntity, s: &str, fade: f64| play(&c, e.id, s, fade, None));
    // On a layer (by index or name): anim_play("Wave", 1) / anim_play("Wave", "Upper Body").
    let c = ctx.clone();
    engine.register_fn("anim_play", move |s: &str, l: i64| play(&c, me(&c), s, 0.0, Some(index(l))));
    let c = ctx.clone();
    engine.register_fn("anim_play", move |s: &str, l: &str| play(&c, me(&c), s, 0.0, Some(named(l))));
    let c = ctx.clone();
    engine.register_fn("anim_play", move |e: &mut ScriptEntity, s: &str, l: i64| play(&c, e.id, s, 0.0, Some(index(l))));
    let c = ctx.clone();
    engine.register_fn("anim_play", move |e: &mut ScriptEntity, s: &str, l: &str| play(&c, e.id, s, 0.0, Some(named(l))));
    // Crossfades (seconds), on the Base Layer or a layer.
    let c = ctx.clone();
    engine.register_fn("anim_crossfade", move |s: &str, t: f64| play(&c, me(&c), s, t, None));
    let c = ctx.clone();
    engine.register_fn("anim_crossfade", move |s: &str, t: i64| play(&c, me(&c), s, t as f64, None));
    let c = ctx.clone();
    engine.register_fn("anim_crossfade", move |s: &str, t: f64, l: i64| play(&c, me(&c), s, t, Some(index(l))));
    let c = ctx.clone();
    engine.register_fn("anim_crossfade", move |s: &str, t: f64, l: &str| play(&c, me(&c), s, t, Some(named(l))));
    let c = ctx.clone();
    engine.register_fn("anim_crossfade", move |e: &mut ScriptEntity, s: &str, t: f64| play(&c, e.id, s, t, None));
    let c = ctx.clone();
    engine.register_fn("anim_crossfade", move |e: &mut ScriptEntity, s: &str, t: f64, l: i64| play(&c, e.id, s, t, Some(index(l))));
    let c = ctx.clone();
    engine.register_fn("anim_crossfade", move |e: &mut ScriptEntity, s: &str, t: f64, l: &str| play(&c, e.id, s, t, Some(named(l))));

    // Layers, by index or by name.
    let c = ctx.clone();
    engine.register_fn("anim_set_layer_weight", move |l: i64, w: f64| set_layer_weight(&c, me(&c), index(l), w));
    let c = ctx.clone();
    engine.register_fn("anim_set_layer_weight", move |l: i64, w: i64| set_layer_weight(&c, me(&c), index(l), w as f64));
    let c = ctx.clone();
    engine.register_fn("anim_set_layer_weight", move |l: &str, w: f64| set_layer_weight(&c, me(&c), named(l), w));
    let c = ctx.clone();
    engine.register_fn("anim_set_layer_weight", move |l: &str, w: i64| set_layer_weight(&c, me(&c), named(l), w as f64));
    let c = ctx.clone();
    engine.register_fn("anim_set_layer_weight", move |e: &mut ScriptEntity, l: i64, w: f64| set_layer_weight(&c, e.id, index(l), w));
    let c = ctx.clone();
    engine.register_fn("anim_set_layer_weight", move |e: &mut ScriptEntity, l: &str, w: f64| set_layer_weight(&c, e.id, named(l), w));
    let c = ctx.clone();
    engine.register_fn("anim_layer_weight", move |l: i64| read_layer(&c, me(&c), index(l), weight_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_weight", move |l: &str| read_layer(&c, me(&c), named(l), weight_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_weight", move |e: &mut ScriptEntity, l: i64| read_layer(&c, e.id, index(l), weight_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_weight", move |e: &mut ScriptEntity, l: &str| read_layer(&c, e.id, named(l), weight_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_state", move |l: i64| read_layer(&c, me(&c), index(l), state_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_state", move |l: &str| read_layer(&c, me(&c), named(l), state_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_state", move |e: &mut ScriptEntity, l: i64| read_layer(&c, e.id, index(l), state_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_state", move |e: &mut ScriptEntity, l: &str| read_layer(&c, e.id, named(l), state_of));
    // anim_state(layer): the same as anim_layer_state.
    let c = ctx.clone();
    engine.register_fn("anim_state", move |l: i64| read_layer(&c, me(&c), index(l), state_of));
    let c = ctx.clone();
    engine.register_fn("anim_state", move |l: &str| read_layer(&c, me(&c), named(l), state_of));
    let c = ctx.clone();
    engine.register_fn("anim_state", move |e: &mut ScriptEntity, l: i64| read_layer(&c, e.id, index(l), state_of));
    let c = ctx.clone();
    engine.register_fn("anim_state", move |e: &mut ScriptEntity, l: &str| read_layer(&c, e.id, named(l), state_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_time", move |l: i64| read_layer(&c, me(&c), index(l), time_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_time", move |l: &str| read_layer(&c, me(&c), named(l), time_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_time", move |e: &mut ScriptEntity, l: i64| read_layer(&c, e.id, index(l), time_of));
    let c = ctx.clone();
    engine.register_fn("anim_layer_time", move |e: &mut ScriptEntity, l: &str| read_layer(&c, e.id, named(l), time_of));
    // set_anim_layer_weight: the same as anim_set_layer_weight.
    let c = ctx.clone();
    engine.register_fn("set_anim_layer_weight", move |l: i64, w: f64| set_layer_weight(&c, me(&c), index(l), w));
    let c = ctx.clone();
    engine.register_fn("set_anim_layer_weight", move |l: i64, w: i64| set_layer_weight(&c, me(&c), index(l), w as f64));
    let c = ctx.clone();
    engine.register_fn("set_anim_layer_weight", move |l: &str, w: f64| set_layer_weight(&c, me(&c), named(l), w));
    let c = ctx.clone();
    engine.register_fn("set_anim_layer_weight", move |l: &str, w: i64| set_layer_weight(&c, me(&c), named(l), w as f64));
    let c = ctx.clone();
    engine.register_fn("set_anim_layer_weight", move |e: &mut ScriptEntity, l: i64, w: f64| set_layer_weight(&c, e.id, index(l), w));
    let c = ctx.clone();
    engine.register_fn("set_anim_layer_weight", move |e: &mut ScriptEntity, l: &str, w: f64| set_layer_weight(&c, e.id, named(l), w));
}

/// Where the scripts are in the Animators' event messages.
#[derive(Resource, Default)]
pub(crate) struct AnimEventCursor(MessageCursor<AnimationEventFired>);

/// An event's argument as a script value (none: `()`).
pub(crate) fn event_arg(arg: &EventArgument) -> Dynamic {
    match arg {
        EventArgument::None => Dynamic::UNIT,
        EventArgument::Float(v) => Dynamic::from(*v as f64),
        EventArgument::Int(v) => Dynamic::from(*v as i64),
        EventArgument::String(s) => Dynamic::from(ImmutableString::from(s.as_str())),
    }
}

/// The animation events Animators fired since the scripts last ran, per
/// object: (function name, argument) for `fn on_anim_event(name, arg)`.
pub(crate) fn collect_events(world: &mut World) -> HashMap<Entity, Vec<(String, Dynamic)>> {
    let mut out: HashMap<Entity, Vec<(String, Dynamic)>> = HashMap::new();
    // (Worlds without the runtime plugin, such as unit tests, have no queue.)
    if !world.contains_resource::<Messages<AnimationEventFired>>() {
        return out;
    }
    if !world.contains_resource::<AnimEventCursor>() {
        world.init_resource::<AnimEventCursor>();
    }
    world.resource_scope::<AnimEventCursor, _>(|world, mut cursor| {
        let messages = world.resource::<Messages<AnimationEventFired>>();
        for m in cursor.0.read(messages) {
            out.entry(m.entity).or_default().push((m.function.clone(), event_arg(&m.argument)));
        }
    });
    out
}

/// Where the scripts are in the Animators' root motion messages.
#[derive(Resource, Default)]
pub(crate) struct AnimMoveCursor(MessageCursor<AnimatorMove>);

/// The root motion of Animators "Handled by Script" since the scripts last
/// ran, per object, added up: (move in world space, turn as Euler degrees)
/// for `fn on_animator_move(delta_pos, delta_rot)`.
pub(crate) fn collect_moves(world: &mut World) -> HashMap<Entity, (Vec3, Vec3)> {
    let mut out: HashMap<Entity, (Vec3, Quat)> = HashMap::new();
    // (Worlds without the gameplay plugin, such as unit tests, have no queue.)
    if !world.contains_resource::<Messages<AnimatorMove>>() {
        return HashMap::new();
    }
    if !world.contains_resource::<AnimMoveCursor>() {
        world.init_resource::<AnimMoveCursor>();
    }
    world.resource_scope::<AnimMoveCursor, _>(|world, mut cursor| {
        let messages = world.resource::<Messages<AnimatorMove>>();
        for m in cursor.0.read(messages) {
            let RootMotionReceiver::Script(e) = m.receiver else { continue };
            let total = out.entry(e).or_insert((Vec3::ZERO, Quat::IDENTITY));
            total.0 += m.delta_position;
            total.1 = (m.delta_rotation * total.1).normalize();
        }
    });
    out.into_iter()
        .map(|(e, (moved, turned))| {
            let (y, x, z) = turned.to_euler(EulerRot::YXZ);
            (e, (moved, Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())))
        })
        .collect()
}

/// Before the scripts run: every Animator's live values (a few objects).
pub(crate) fn snapshot(world: &mut World, a: &mut AnimCtx) {
    a.animators.clear();
    a.requests.clear();
    a.clips.clear();
    a.clip_requests.clear();
    let mut q = world.query_filtered::<(Entity, &AnimatorLive), Without<editor_runtime::EditorOnly>>();
    for (e, live) in q.iter(world) {
        a.animators.insert(e.to_bits(), live.clone());
    }
    let mut q = world.query_filtered::<(Entity, &AnimationLive), Without<editor_runtime::EditorOnly>>();
    for (e, live) in q.iter(world) {
        a.clips.insert(e.to_bits(), live.clone());
    }
}

/// After the scripts ran: their requests to Animation components, as messages.
pub(crate) fn apply_clip_requests(world: &mut World, requests: Vec<(u64, PropertyClipCommand)>, spawned: &HashMap<u64, Entity>) {
    if requests.is_empty() {
        return;
    }
    // (Worlds without the runtime plugin, such as unit tests, have no queue.)
    let Some(mut queue) = world.get_resource_mut::<Messages<PropertyClipRequest>>() else { return };
    for (id, command) in requests {
        let entity = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id));
        if let Some(entity) = entity {
            queue.write(PropertyClipRequest { entity, command });
        }
    }
}

/// After the scripts ran: their requests, as messages for the Animator.
pub(crate) fn apply(world: &mut World, requests: Vec<(u64, AnimatorCommand)>, spawned: &HashMap<u64, Entity>) {
    if requests.is_empty() {
        return;
    }
    // (Worlds without the runtime plugin, such as unit tests, have no queue.)
    let Some(mut queue) = world.get_resource_mut::<Messages<AnimatorRequest>>() else { return };
    for (id, command) in requests {
        let entity = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id));
        if let Some(entity) = entity {
            queue.write(AnimatorRequest { entity, command });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EntityData, ScriptHost};
    use editor_runtime::animator::{AnimatorController, AnimatorParams};

    #[test]
    fn scripts_set_and_read_animator_parameters() {
        let host = ScriptHost::new();
        let c = AnimatorController::starter();
        {
            let mut g = lock(&host.ctx);
            g.entities.insert(1, EntityData { name: "Hero".into(), ..default() });
            g.entities.insert(2, EntityData { name: "Rock".into(), ..default() });
            g.current_entity = 1;
            let live = AnimatorLive {
                ready: true,
                state: "Idle".into(),
                parameters: AnimatorParams::for_controller(&c, &AnimatorParams::default()),
                ..default()
            };
            g.anim.animators.insert(1, live);
        }
        let mut scope = rhai::Scope::new();
        scope.push("hero", ScriptEntity { id: 1 });
        scope.push("rock", ScriptEntity { id: 2 });
        let eval = |scope: &mut rhai::Scope, code: &str| host.engine.eval_with_scope::<Dynamic>(scope, code).map(|d| d.to_string());
        assert_eq!(eval(&mut scope, "anim_set_float(\"Speed\", 3); anim_get(\"Speed\")").unwrap(), "3.0");
        assert_eq!(eval(&mut scope, "hero.anim_trigger(\"Jump\"); hero.anim_get(\"Jump\")").unwrap(), "true");
        assert_eq!(eval(&mut scope, "anim_state()").unwrap(), "Idle");
        let wrong_type = eval(&mut scope, "anim_set_bool(\"Speed\", true)").unwrap_err().to_string();
        assert!(wrong_type.contains("is a Float"), "{wrong_type}");
        let unknown = eval(&mut scope, "anim_set_float(\"Sped\", 1.0)").unwrap_err().to_string();
        assert!(unknown.contains("Speed (Float)"), "{unknown}");
        let none = eval(&mut scope, "rock.anim_trigger(\"Jump\")").unwrap_err().to_string();
        assert!(none.contains("'Rock' has no Animator"), "{none}");
        eval(&mut scope, "anim_play(\"Run\", 0.2)").unwrap();
        let g = lock(&host.ctx);
        let sent: Vec<&AnimatorCommand> = g.anim.requests.iter().map(|(_, r)| r).collect();
        assert_eq!(
            sent,
            vec![
                &AnimatorCommand::Set { parameter: "Speed".into(), value: AnimatorValue::Float(3.0) },
                &AnimatorCommand::Set { parameter: "Jump".into(), value: AnimatorValue::Trigger(true) },
                &AnimatorCommand::Play { state: "Run".into(), fade: 0.2, layer: None },
            ],
            "only the calls that passed are sent"
        );
    }

    #[test]
    fn scripts_set_and_read_layer_weights() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            g.entities.insert(1, EntityData { name: "Fox".into(), ..default() });
            g.current_entity = 1;
            let layer = |name: &str, weight: f32, state: &str| LayerLive { name: name.into(), weight, state: state.into(), ..default() };
            let live = AnimatorLive {
                ready: true,
                state: "Move".into(),
                layers: vec![layer("Base Layer", 1.0, "Move"), layer("Head", 0.5, "Look")],
                ..default()
            };
            g.anim.animators.insert(1, live);
        }
        let eval = |code: &str| host.engine.eval::<Dynamic>(code).map(|d| d.to_string());
        assert_eq!(eval("anim_layer_weight(1)").unwrap(), "0.5");
        assert_eq!(eval("anim_layer_state(\"Head\")").unwrap(), "Look");
        assert_eq!(eval("anim_layer_state(0)").unwrap(), "Move");
        assert_eq!(eval("anim_set_layer_weight(\"Head\", 0.25); anim_layer_weight(\"Head\")").unwrap(), "0.25");
        assert_eq!(eval("anim_set_layer_weight(1, 3); anim_layer_weight(1)").unwrap(), "1.0", "clamped to 0..1");
        let base = eval("anim_set_layer_weight(0, 0.5)").unwrap_err().to_string();
        assert!(base.contains("always 1"), "{base}");
        let unknown = eval("anim_set_layer_weight(\"Arms\", 0.5)").unwrap_err().to_string();
        assert!(unknown.contains("no layer 'Arms'") && unknown.contains("1 Head"), "{unknown}");
        let g = lock(&host.ctx);
        let sent: Vec<&AnimatorCommand> = g.anim.requests.iter().map(|(_, r)| r).collect();
        assert_eq!(
            sent,
            vec![
                &AnimatorCommand::SetLayerWeight { layer: AnimatorLayerRef::Name("Head".into()), weight: 0.25 },
                &AnimatorCommand::SetLayerWeight { layer: AnimatorLayerRef::Index(1), weight: 1.0 },
            ]
        );
        assert_eq!(event_arg(&EventArgument::Int(3)).to_string(), "3");
        assert!(event_arg(&EventArgument::None).is_unit());
    }

    #[test]
    fn scripts_play_and_read_states_on_layers() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            g.entities.insert(1, EntityData { name: "Fox".into(), ..default() });
            g.current_entity = 1;
            let layer = |name: &str, state: &str, time: f32| LayerLive { name: name.into(), weight: 1.0, state: state.into(), state_time: time, ..default() };
            let live = AnimatorLive {
                ready: true,
                state: "Move".into(),
                layers: vec![layer("Base Layer", "Move", 0.5), layer("Upper Body", "Wave", 1.25)],
                ..default()
            };
            g.anim.animators.insert(1, live);
        }
        let eval = |code: &str| host.engine.eval::<Dynamic>(code).map(|d| d.to_string());
        assert_eq!(eval("anim_state(1)").unwrap(), "Wave");
        assert_eq!(eval("anim_state(\"Upper Body\")").unwrap(), "Wave");
        assert_eq!(eval("anim_state()").unwrap(), "Move", "no layer: the Base Layer");
        assert_eq!(eval("anim_layer_time(\"Upper Body\")").unwrap(), "1.25");
        eval("anim_play(\"Wave\", \"Upper Body\")").unwrap();
        eval("anim_play(\"Wave\", 1)").unwrap();
        eval("anim_crossfade(\"Run\", 0.25)").unwrap();
        eval("anim_crossfade(\"Wave\", 0.5, 1)").unwrap();
        eval("anim_play(\"Hit\", 0.1)").unwrap();
        eval("set_anim_layer_weight(\"Upper Body\", 0.5)").unwrap();
        let unknown = eval("anim_play(\"Wave\", \"Arms\")").unwrap_err().to_string();
        assert!(unknown.contains("no layer 'Arms'") && unknown.contains("1 Upper Body"), "{unknown}");
        let g = lock(&host.ctx);
        let sent: Vec<&AnimatorCommand> = g.anim.requests.iter().map(|(_, r)| r).collect();
        let play = |state: &str, fade: f32, layer: Option<AnimatorLayerRef>| AnimatorCommand::Play { state: state.into(), fade, layer };
        assert_eq!(
            sent,
            vec![
                &play("Wave", 0.0, Some(AnimatorLayerRef::Name("Upper Body".into()))),
                &play("Wave", 0.0, Some(AnimatorLayerRef::Index(1))),
                &play("Run", 0.25, None),
                &play("Wave", 0.5, Some(AnimatorLayerRef::Index(1))),
                &play("Hit", 0.1, None),
                &AnimatorCommand::SetLayerWeight { layer: AnimatorLayerRef::Name("Upper Body".into()), weight: 0.5 },
            ]
        );
    }

    #[test]
    fn root_motion_reaches_only_scripts_that_handle_it() {
        let mut world = World::new();
        assert!(collect_moves(&mut world).is_empty(), "no queue: nothing");
        world.init_resource::<Messages<AnimatorMove>>();
        let (hero, rock) = (world.spawn_empty().id(), world.spawn_empty().id());
        let step = |animator: Entity, receiver: RootMotionReceiver, z: f32, yaw_degrees: f32| AnimatorMove {
            animator,
            receiver,
            delta_position: Vec3::new(0.0, 0.0, z),
            delta_rotation: Quat::from_rotation_y(yaw_degrees.to_radians()),
            dt: 0.016,
        };
        world.write_message(step(hero, RootMotionReceiver::Script(hero), 0.1, 2.0));
        world.write_message(step(hero, RootMotionReceiver::Script(hero), 0.2, 3.0));
        world.write_message(step(rock, RootMotionReceiver::Transform(rock), 1.0, 0.0));
        let got = collect_moves(&mut world);
        assert_eq!(got.len(), 1, "the Transform one moved by itself");
        let (moved, turned) = got[&hero];
        assert!(moved.distance(Vec3::new(0.0, 0.0, 0.3)) < 1e-5);
        assert!((turned.y - 5.0).abs() < 1e-3 && turned.x.abs() < 1e-3, "{turned}");
        assert!(collect_moves(&mut world).is_empty(), "each move once");
    }

    #[test]
    fn animation_events_are_collected_per_object() {
        let mut world = World::new();
        assert!(collect_events(&mut world).is_empty(), "no queue: nothing");
        world.init_resource::<Messages<AnimationEventFired>>();
        let fox = world.spawn_empty().id();
        world.write_message(AnimationEventFired {
            entity: fox,
            layer: 0,
            state: "Walk".into(),
            function: "Footstep".into(),
            argument: EventArgument::String("left".into()),
        });
        let got = collect_events(&mut world);
        assert_eq!(got[&fox].len(), 1);
        assert_eq!(got[&fox][0].0, "Footstep");
        assert_eq!(got[&fox][0].1.to_string(), "left");
        assert!(collect_events(&mut world).is_empty(), "each event once");
    }

    #[test]
    fn an_animator_still_loading_keeps_what_scripts_set() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            g.current_entity = 1;
            g.anim.animators.insert(1, AnimatorLive::default());
        }
        assert_eq!(host.engine.eval::<Dynamic>("anim_get(\"Speed\")").unwrap().to_string(), "");
        host.engine.run("anim_set_float(\"Speed\", 2.5); anim_trigger(\"Jump\")").unwrap();
        assert_eq!(host.engine.eval::<String>("anim_state()").unwrap(), "");
        let g = lock(&host.ctx);
        assert_eq!(g.anim.animators[&1].parameters.get("Speed"), Some(AnimatorValue::Float(2.5)));
        assert_eq!(g.anim.requests.len(), 2);
    }
}
