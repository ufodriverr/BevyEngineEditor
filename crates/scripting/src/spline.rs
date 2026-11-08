//! Script functions for splines (Unity's SplineContainer.EvaluatePosition /
//! EvaluateTangent / CalculateLength / SplineUtility.GetNearestPoint, and
//! SplineAnimate's Play / Pause / Restart / NormalizedTime), on the
//! script's own object or as methods on another one:
//!
//! ```rhai
//! let road = find("Road");
//! let p = road.spline_point(0.5);           // halfway along, world space
//! let ahead = spline_tangent(road, 0.5);    // the same, called as a function
//! let near = road.spline_nearest(this.position);
//! if near.distance > 3.0 { print(`off the road at ${near.t}`); }
//! find("Train").spline_pause();             // its SplineAnimate
//! spline_seek(0.25);                        // this object's SplineAnimate
//! ```
//!
//! `t` is the fraction of the spline's length (0 = start, 1 = end), like
//! Unity's normalized t. The spline is read while the script runs; play /
//! pause / seek are sent to the SplineAnimate after the scripts ran
//! ([`apply`]).

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::spline::{
    self as sp, Spline, SplineAnimate, SplineAnimateCommand, SplineAnimateRequest, SplineAnimateState, SplineCache, SplineLut,
};
use rhai::{Dynamic, Engine, EvalAltResult, Map};

use crate::{ScriptEntity, Shared, err, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("spline_point", "The world point at t along a Spline (0 = start, 1 = end, by length): spline_point(0.5) on this object, find(\"Road\").spline_point(t) or spline_point(road, t) on another."),
    ("spline_tangent", "The unit direction of travel at t along a Spline (world space), e.g. find(\"Road\").spline_tangent(0.5)."),
    ("spline_length", "The length of a Spline in world units, e.g. find(\"Road\").spline_length()."),
    ("spline_nearest", "The point of a Spline nearest to a world point: a map with point, t (0..1 along it) and distance, e.g. find(\"Road\").spline_nearest(this.position).distance."),
    ("spline_play", "Start or resume the object's SplineAnimate (Unity's SplineAnimate.Play), e.g. find(\"Train\").spline_play()."),
    ("spline_pause", "Pause the object's SplineAnimate where it is."),
    ("spline_restart", "Put the object's SplineAnimate back at its start offset and play."),
    ("spline_seek", "Move the object's SplineAnimate to t along its path (0..1); it keeps playing or stays paused."),
    ("spline_progress", "Where the object's SplineAnimate is along its path: 0 at the start, 1 at the end."),
    ("spline_playing", "Whether the object's SplineAnimate is moving (false once a Once animation reached the end)."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("spline_point", &["t"]),
    ("spline_tangent", &["t"]),
    ("spline_nearest", &["point"]),
    ("spline_seek", &["t"]),
];

/// What scripts asked the SplineAnimates this frame.
#[derive(Default)]
pub(crate) struct SplineCtx {
    /// (object id, command), in call order.
    pub requests: Vec<(u64, SplineAnimateCommand)>,
}

type R<T> = Result<T, Box<EvalAltResult>>;

fn object_name(g: &crate::Ctx, id: u64) -> String {
    g.entities.get(&id).map_or_else(|| format!("entity {id}"), |d| format!("'{}'", d.name))
}

fn me(c: &Shared) -> u64 {
    lock(c).current_entity
}

/// Run `f` on the world while the script runs, with the object's entity.
fn with_object<T>(c: &Shared, id: u64, what: &str, f: impl FnOnce(&World, Entity, &str) -> R<T>) -> R<T> {
    let g = lock(c);
    let name = object_name(&g, id);
    let ptr = g.world.ok_or_else(|| err(format!("{what}() only works while scripts run")))?;
    // SAFETY: see components::WorldPtr.
    let world = unsafe { &*ptr.0 };
    let e = Entity::try_from_bits(id)
        .filter(|e| world.get_entity(*e).is_ok())
        .ok_or_else(|| err(format!("{what}(): {name} was made this frame (or is gone); try next frame")))?;
    f(world, e, &name)
}

/// Run `f` on the object's spline (its lookup table, its world transform).
fn on_spline<T>(c: &Shared, id: u64, what: &str, f: impl FnOnce(&Spline, &SplineLut, &GlobalTransform) -> T) -> R<T> {
    with_object(c, id, what, |world, e, name| {
        let er = world.entity(e);
        let spline = er.get::<Spline>().ok_or_else(|| err(format!("{what}(): {name} has no Spline (Add Component > Spline > Spline)")))?;
        let gt = er.get::<GlobalTransform>().copied().unwrap_or_default();
        Ok(match er.get::<SplineCache>() {
            Some(cache) => f(spline, &cache.lut, &gt),
            // Made this frame: its table is built after the scripts.
            None => f(spline, &SplineLut::new(spline), &gt),
        })
    })
}

fn point(c: &Shared, id: u64, t: f64) -> R<Vec3> {
    on_spline(c, id, "spline_point", |s, lut, gt| sp::world_frame(s, lut, gt, t as f32).0)
}

fn tangent(c: &Shared, id: u64, t: f64) -> R<Vec3> {
    on_spline(c, id, "spline_tangent", |s, lut, gt| sp::world_frame(s, lut, gt, t as f32).1)
}

fn length(c: &Shared, id: u64) -> R<f64> {
    on_spline(c, id, "spline_length", |_, lut, gt| sp::world_length(lut, gt) as f64)
}

fn nearest(c: &Shared, id: u64, p: Vec3) -> R<Dynamic> {
    let found = on_spline(c, id, "spline_nearest", |s, lut, gt| sp::world_nearest(s, lut, gt, p))?;
    let Some(n) = found else { return Ok(Dynamic::UNIT) };
    let mut m = Map::new();
    m.insert("point".into(), Dynamic::from(n.position));
    m.insert("t".into(), Dynamic::from(n.t as f64));
    m.insert("distance".into(), Dynamic::from(n.distance as f64));
    Ok(Dynamic::from_map(m))
}

/// The object's SplineAnimate play state (none before its first frame playing).
fn state(c: &Shared, id: u64, what: &str) -> R<Option<SplineAnimateState>> {
    with_object(c, id, what, |world, e, name| {
        let er = world.entity(e);
        if !er.contains::<SplineAnimate>() {
            return Err(err(format!("{what}(): {name} has no SplineAnimate (Add Component > Spline > SplineAnimate)")));
        }
        Ok(er.get::<SplineAnimateState>().copied())
    })
}

fn request(c: &Shared, id: u64, what: &str, command: SplineAnimateCommand) -> R<()> {
    state(c, id, what)?;
    lock(c).spline.requests.push((id, command));
    Ok(())
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    // Each one on the script's own object, and as a method on any entity
    // (which also reads as a function: spline_point(road, 0.5)).
    let c = ctx.clone();
    engine.register_fn("spline_point", move |t: f64| point(&c, me(&c), t));
    let c = ctx.clone();
    engine.register_fn("spline_point", move |t: i64| point(&c, me(&c), t as f64));
    let c = ctx.clone();
    engine.register_fn("spline_point", move |e: &mut ScriptEntity, t: f64| point(&c, e.id, t));
    let c = ctx.clone();
    engine.register_fn("spline_point", move |e: &mut ScriptEntity, t: i64| point(&c, e.id, t as f64));

    let c = ctx.clone();
    engine.register_fn("spline_tangent", move |t: f64| tangent(&c, me(&c), t));
    let c = ctx.clone();
    engine.register_fn("spline_tangent", move |t: i64| tangent(&c, me(&c), t as f64));
    let c = ctx.clone();
    engine.register_fn("spline_tangent", move |e: &mut ScriptEntity, t: f64| tangent(&c, e.id, t));
    let c = ctx.clone();
    engine.register_fn("spline_tangent", move |e: &mut ScriptEntity, t: i64| tangent(&c, e.id, t as f64));

    let c = ctx.clone();
    engine.register_fn("spline_length", move || length(&c, me(&c)));
    let c = ctx.clone();
    engine.register_fn("spline_length", move |e: &mut ScriptEntity| length(&c, e.id));

    let c = ctx.clone();
    engine.register_fn("spline_nearest", move |p: Vec3| nearest(&c, me(&c), p));
    let c = ctx.clone();
    engine.register_fn("spline_nearest", move |e: &mut ScriptEntity, p: Vec3| nearest(&c, e.id, p));

    let c = ctx.clone();
    engine.register_fn("spline_play", move || request(&c, me(&c), "spline_play", SplineAnimateCommand::Play));
    let c = ctx.clone();
    engine.register_fn("spline_play", move |e: &mut ScriptEntity| request(&c, e.id, "spline_play", SplineAnimateCommand::Play));
    let c = ctx.clone();
    engine.register_fn("spline_pause", move || request(&c, me(&c), "spline_pause", SplineAnimateCommand::Pause));
    let c = ctx.clone();
    engine.register_fn("spline_pause", move |e: &mut ScriptEntity| request(&c, e.id, "spline_pause", SplineAnimateCommand::Pause));
    let c = ctx.clone();
    engine.register_fn("spline_restart", move || request(&c, me(&c), "spline_restart", SplineAnimateCommand::Restart));
    let c = ctx.clone();
    engine.register_fn("spline_restart", move |e: &mut ScriptEntity| request(&c, e.id, "spline_restart", SplineAnimateCommand::Restart));
    let c = ctx.clone();
    engine.register_fn("spline_seek", move |t: f64| request(&c, me(&c), "spline_seek", SplineAnimateCommand::Seek(t as f32)));
    let c = ctx.clone();
    engine.register_fn("spline_seek", move |t: i64| request(&c, me(&c), "spline_seek", SplineAnimateCommand::Seek(t as f32)));
    let c = ctx.clone();
    engine.register_fn("spline_seek", move |e: &mut ScriptEntity, t: f64| request(&c, e.id, "spline_seek", SplineAnimateCommand::Seek(t as f32)));
    let c = ctx.clone();
    engine.register_fn("spline_seek", move |e: &mut ScriptEntity, t: i64| request(&c, e.id, "spline_seek", SplineAnimateCommand::Seek(t as f32)));

    let c = ctx.clone();
    engine.register_fn("spline_progress", move || state(&c, me(&c), "spline_progress").map(|s| s.map_or(0.0, |s| s.progress as f64)));
    let c = ctx.clone();
    engine.register_fn("spline_progress", move |e: &mut ScriptEntity| {
        state(&c, e.id, "spline_progress").map(|s| s.map_or(0.0, |s| s.progress as f64))
    });
    let c = ctx.clone();
    engine.register_fn("spline_playing", move || state(&c, me(&c), "spline_playing").map(|s| s.is_some_and(|s| s.playing)));
    let c = ctx.clone();
    engine.register_fn("spline_playing", move |e: &mut ScriptEntity| state(&c, e.id, "spline_playing").map(|s| s.is_some_and(|s| s.playing)));
}

/// After the scripts ran: their requests, as messages for the SplineAnimates.
pub(crate) fn apply(world: &mut World, requests: Vec<(u64, SplineAnimateCommand)>, spawned: &HashMap<u64, Entity>) {
    if requests.is_empty() {
        return;
    }
    // (Worlds without the runtime plugin, such as unit tests, have no queue.)
    let Some(mut queue) = world.get_resource_mut::<Messages<SplineAnimateRequest>>() else { return };
    for (id, command) in requests {
        if let Some(entity) = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id)) {
            queue.write(SplineAnimateRequest { entity, command });
        }
    }
}
