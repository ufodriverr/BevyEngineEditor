//! Lines, trails, object pools and sounds at a point for scripts
//! (`editor_runtime::effects`, `editor_runtime::instantiate`, Unity's
//! LineRenderer, TrailRenderer, ObjectPool and AudioSource.PlayClipAtPoint):
//!
//! ```rhai
//! let beam = find("Laser");
//! beam.set_line_points([this.position, target]);   // a LineRenderer's points
//! beam.set_line_point(1, target);                  // one of them (Unity's SetPosition)
//! this.trail_clear();                              // a TrailRenderer starts afresh (after a teleport)
//! this.set_trail_emitting(false);                  // stop adding to the trail
//! let b = find("Bullet Pool").pool_get(muzzle);    // an object from an ObjectPool (reused or made)
//! b.pool_release();                                // back to its pool (hidden)
//! play_clip_at_point("audio/boom.ogg", pos, 0.8);  // a one-shot sound there
//! ```
//!
//! Scripts see which objects have these components (taken before they run)
//! and queue requests, applied after they ran ([`apply`]). `pool_get` is
//! applied with the frame's `instantiate` calls (the runner's spawns).

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use editor_runtime::EditorOnly;
use editor_runtime::effects::{LineRenderer, TrailRenderer, clear_trail, set_line_points};
use editor_runtime::instantiate::{ObjectPool, PooledBy, pool_release};
use rhai::{Array, Engine, EvalAltResult};

use crate::{EntityData, ScriptEntity, Shared, SpawnRequest, err, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("set_line_points", "LineRenderer: replace its points with an array of vec3 (world or local positions, as the line's use_world_space says), e.g. beam.set_line_points([this.position, target])."),
    ("set_line_point", "LineRenderer: move one of its points (Unity's SetPosition), e.g. beam.set_line_point(1, target)."),
    ("trail_clear", "TrailRenderer: forget the trail so far (Unity's Clear), e.g. after a teleport."),
    ("set_trail_emitting", "TrailRenderer: add to the trail while moving (true) or stop and let it fade (false)."),
    ("pool_get", "ObjectPool: an object from this pool at a position, reused or newly made and shown (Unity's ObjectPool.Get), e.g. find(\"Bullet Pool\").pool_get(muzzle)."),
    ("pool_release", "Give an object back to the pool it came from: hidden and kept for reuse (Unity's ObjectPool.Release)."),
    ("play_clip_at_point", "Play a sound file once at a point in the world, optionally with a volume (Unity's AudioSource.PlayClipAtPoint), e.g. play_clip_at_point(\"audio/boom.ogg\", this.position, 0.8)."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("set_line_points", &["points"]),
    ("set_line_point", &["index", "point"]),
    ("set_trail_emitting", &["on"]),
    ("pool_get", &["position"]),
    ("play_clip_at_point", &["path", "position"]),
    ("play_clip_at_point", &["path", "position", "volume"]),
];

/// What a script asks of a line, a trail or a pooled object.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EffectCommand {
    SetLinePoints(Vec<Vec3>),
    SetLinePoint(usize, Vec3),
    TrailClear,
    TrailEmitting(bool),
    PoolRelease,
}

/// The objects scripts can ask this frame, and what they asked.
#[derive(Default)]
pub(crate) struct EffectsCtx {
    /// Objects with a LineRenderer, and how many points each has.
    lines: HashMap<u64, usize>,
    trails: HashSet<u64>,
    pools: HashSet<u64>,
    /// Objects that came from a pool (and this frame's `pool_get` results).
    pooled: HashSet<u64>,
    /// (object id, request), in call order.
    pub requests: Vec<(u64, EffectCommand)>,
}

type R<T> = Result<T, Box<EvalAltResult>>;

fn name_of(g: &crate::Ctx, id: u64) -> String {
    g.entities.get(&id).map_or_else(|| format!("entity {id}"), |d| format!("'{}'", d.name))
}

fn line_points(points: &Array) -> R<Vec<Vec3>> {
    points
        .iter()
        .enumerate()
        .map(|(i, p)| p.clone().try_cast::<Vec3>().ok_or_else(|| err(format!("set_line_points: item {i} is a {}, not a vec3", p.type_name()))))
        .collect()
}

fn ask_line(c: &Shared, id: u64, command: EffectCommand) -> R<()> {
    let mut g = lock(c);
    let Some(count) = g.effects.lines.get(&id).copied() else {
        return Err(err(format!("{} has no LineRenderer (Add Component > Effects > LineRenderer)", name_of(&g, id))));
    };
    match &command {
        EffectCommand::SetLinePoints(points) => {
            g.effects.lines.insert(id, points.len());
        }
        EffectCommand::SetLinePoint(index, _) if *index >= count => {
            return Err(err(format!("set_line_point({index}, ..): {} has {count} points", name_of(&g, id))));
        }
        _ => {}
    }
    g.effects.requests.push((id, command));
    Ok(())
}

fn ask_trail(c: &Shared, id: u64, command: EffectCommand) -> R<()> {
    let mut g = lock(c);
    if !g.effects.trails.contains(&id) {
        return Err(err(format!("{} has no TrailRenderer (Add Component > Effects > TrailRenderer)", name_of(&g, id))));
    }
    g.effects.requests.push((id, command));
    Ok(())
}

fn pool_get(c: &Shared, pool: u64, position: Vec3) -> R<ScriptEntity> {
    let mut g = lock(c);
    if !g.effects.pools.contains(&pool) {
        return Err(err(format!("{} has no ObjectPool (Add Component > Gameplay > ObjectPool)", name_of(&g, pool))));
    }
    let id = g.next_pending;
    g.next_pending += 1;
    let name = g.entities.get(&pool).map(|d| format!("{} object", d.name)).unwrap_or_else(|| "Pooled object".into());
    g.entities.insert(
        id,
        EntityData { name, transform: Transform::from_translation(position), visible: true, dirty_transform: true, ..default() },
    );
    g.spawns.push(SpawnRequest { pending_id: id, kind: String::new(), pool: Some(pool) });
    g.effects.pooled.insert(id);
    Ok(ScriptEntity { id })
}

fn play_clip_at_point(c: &Shared, path: &str, position: Vec3, volume: f64) {
    let mut g = lock(c);
    let sender = g.current_entity;
    let data = serde_json::json!({ "path": path, "position": [position.x, position.y, position.z], "volume": volume });
    g.events.push((sender, "play_clip_at_point".to_string(), data));
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    let c = ctx.clone();
    engine.register_fn("set_line_points", move |e: &mut ScriptEntity, points: Array| -> R<()> {
        let points = line_points(&points)?;
        ask_line(&c, e.id, EffectCommand::SetLinePoints(points))
    });
    let c = ctx.clone();
    engine.register_fn("set_line_point", move |e: &mut ScriptEntity, index: i64, point: Vec3| -> R<()> {
        let index = usize::try_from(index).map_err(|_| err(format!("set_line_point({index}, ..): the index can't be negative")))?;
        ask_line(&c, e.id, EffectCommand::SetLinePoint(index, point))
    });
    let c = ctx.clone();
    engine.register_fn("trail_clear", move |e: &mut ScriptEntity| ask_trail(&c, e.id, EffectCommand::TrailClear));
    let c = ctx.clone();
    engine.register_fn("set_trail_emitting", move |e: &mut ScriptEntity, on: bool| ask_trail(&c, e.id, EffectCommand::TrailEmitting(on)));
    let c = ctx.clone();
    engine.register_fn("pool_get", move |pool: &mut ScriptEntity, position: Vec3| pool_get(&c, pool.id, position));
    let c = ctx.clone();
    engine.register_fn("pool_release", move |e: &mut ScriptEntity| -> R<()> {
        let mut g = lock(&c);
        if !g.effects.pooled.contains(&e.id) {
            return Err(err(format!("{} did not come from an object pool", name_of(&g, e.id))));
        }
        g.effects.requests.push((e.id, EffectCommand::PoolRelease));
        Ok(())
    });
    let c = ctx.clone();
    engine.register_fn("play_clip_at_point", move |path: &str, position: Vec3| play_clip_at_point(&c, path, position, 1.0));
    let c = ctx.clone();
    engine.register_fn("play_clip_at_point", move |path: &str, position: Vec3, volume: f64| play_clip_at_point(&c, path, position, volume));
    let c = ctx.clone();
    engine.register_fn("play_clip_at_point", move |path: &str, position: Vec3, volume: i64| play_clip_at_point(&c, path, position, volume as f64));
}

/// Before the scripts run: which objects have lines, trails and pools.
pub(crate) fn snapshot(world: &mut World, fx: &mut EffectsCtx) {
    fx.requests.clear();
    fx.lines.clear();
    fx.trails.clear();
    fx.pools.clear();
    fx.pooled.clear();
    let mut lines = world.query_filtered::<(Entity, &LineRenderer), Without<EditorOnly>>();
    for (e, line) in lines.iter(world) {
        fx.lines.insert(e.to_bits(), line.points.len());
    }
    let mut trails = world.query_filtered::<Entity, (With<TrailRenderer>, Without<EditorOnly>)>();
    fx.trails.extend(trails.iter(world).map(|e| e.to_bits()));
    let mut pools = world.query_filtered::<Entity, With<ObjectPool>>();
    fx.pools.extend(pools.iter(world).map(|e| e.to_bits()));
    let mut pooled = world.query_filtered::<Entity, With<PooledBy>>();
    fx.pooled.extend(pooled.iter(world).map(|e| e.to_bits()));
}

/// After the scripts ran (and their spawns and `pool_get`s were made): their requests.
pub(crate) fn apply(world: &mut World, requests: Vec<(u64, EffectCommand)>, spawned: &HashMap<u64, Entity>) {
    for (id, command) in requests {
        let Some(entity) = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id)) else { continue };
        let done = match command {
            EffectCommand::SetLinePoints(points) => set_line_points(world, entity, points),
            EffectCommand::SetLinePoint(index, point) => match world.get_mut::<LineRenderer>(entity) {
                Some(mut line) if index < line.points.len() => {
                    line.points[index] = point;
                    Ok(())
                }
                Some(line) => Err(format!("set_line_point({index}, ..): {entity} has {} points", line.points.len())),
                None => Err(format!("{entity} has no LineRenderer")),
            },
            EffectCommand::TrailClear => clear_trail(world, entity),
            EffectCommand::TrailEmitting(on) => match world.get_mut::<TrailRenderer>(entity) {
                Some(mut trail) => {
                    trail.emitting = on;
                    Ok(())
                }
                None => Err(format!("{entity} has no TrailRenderer")),
            },
            EffectCommand::PoolRelease => pool_release(world, entity),
        };
        if let Err(e) = done {
            warn!(target: "script", "{e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScriptHost;

    #[test]
    fn scripts_drive_lines_trails_and_pools() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            for (id, name) in [(1, "Laser"), (2, "Bullet"), (3, "Bullet Pool"), (4, "Rock")] {
                g.entities.insert(id, EntityData { name: name.into(), ..default() });
            }
            g.current_entity = 1;
            g.effects.lines.insert(1, 2);
            g.effects.trails.insert(2);
            g.effects.pools.insert(3);
        }
        let mut scope = rhai::Scope::new();
        for (name, id) in [("laser", 1), ("bullet", 2), ("pool", 3), ("rock", 4)] {
            scope.push(name, ScriptEntity { id });
        }
        let eval = |scope: &mut rhai::Scope, code: &str| host.engine.eval_with_scope::<rhai::Dynamic>(scope, code).map(|d| d.to_string());
        eval(&mut scope, "laser.set_line_points([vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0), vec3(2.0, 0.0, 0.0)]); laser.set_line_point(2, vec3(5.0, 0.0, 0.0));")
            .unwrap();
        let out = eval(&mut scope, "laser.set_line_point(3, vec3(0.0, 0.0, 0.0))").unwrap_err().to_string();
        assert!(out.contains("has 3 points"), "{out}");
        let out = eval(&mut scope, "laser.set_line_points([1, 2])").unwrap_err().to_string();
        assert!(out.contains("not a vec3"), "{out}");
        let out = eval(&mut scope, "rock.set_line_points([])").unwrap_err().to_string();
        assert!(out.contains("'Rock' has no LineRenderer"), "{out}");
        eval(&mut scope, "bullet.trail_clear(); bullet.set_trail_emitting(false);").unwrap();
        assert!(eval(&mut scope, "rock.trail_clear()").is_err());
        let b = eval(&mut scope, "let b = pool.pool_get(vec3(0.0, 1.0, 0.0)); b.pool_release(); b.position.y").unwrap();
        assert_eq!(b, "1.0");
        assert!(eval(&mut scope, "rock.pool_get(vec3(0.0, 0.0, 0.0))").unwrap_err().to_string().contains("has no ObjectPool"));
        assert!(eval(&mut scope, "rock.pool_release()").unwrap_err().to_string().contains("did not come from an object pool"));
        eval(&mut scope, "play_clip_at_point(\"audio/boom.ogg\", vec3(1.0, 2.0, 3.0)); play_clip_at_point(\"audio/boom.ogg\", vec3(0.0, 0.0, 0.0), 0.5);").unwrap();
        let g = lock(&host.ctx);
        let sent: Vec<EffectCommand> = g.effects.requests.iter().map(|(_, r)| r.clone()).collect();
        assert_eq!(
            sent,
            vec![
                EffectCommand::SetLinePoints(vec![Vec3::ZERO, Vec3::X, Vec3::new(2.0, 0.0, 0.0)]),
                EffectCommand::SetLinePoint(2, Vec3::new(5.0, 0.0, 0.0)),
                EffectCommand::TrailClear,
                EffectCommand::TrailEmitting(false),
                EffectCommand::PoolRelease,
            ]
        );
        let spawn = g.spawns.last().unwrap();
        assert_eq!(spawn.pool, Some(3));
        let clips: Vec<&serde_json::Value> = g.events.iter().filter(|(_, n, _)| n == "play_clip_at_point").map(|(_, _, d)| d).collect();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0]["position"], serde_json::json!([1.0, 2.0, 3.0]));
        assert_eq!(clips[1]["volume"], serde_json::json!(0.5));
    }
}
