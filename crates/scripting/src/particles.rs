//! Particle systems for scripts (`editor_runtime::particles`, Unity's
//! ParticleSystem API):
//!
//! ```rhai
//! let fx = find("Muzzle Flash");
//! fx.particles_play();               // start (a paused system resumes)
//! fx.particles_pause();
//! fx.particles_stop();               // stop emitting; live particles finish
//! fx.particles_stop(true);           // ... and remove them at once
//! fx.particles_emit(20);             // 20 particles now
//! fx.particles_clear();
//! if fx.particles_is_playing() { log(fx.particle_count()); }
//!
//! fn on_particle_collision(other, point) { }  // Collision ▸ Send Collision Messages (both objects get it)
//! fn on_particle_system_stopped() { }         // Main ▸ Stop Action ▸ Callback
//! ```
//!
//! Scripts see which objects have a particle system, how many particles
//! each has and whether it plays (taken before they run), and queue
//! requests, applied after they ran ([`apply`]).

use bevy::ecs::message::MessageCursor;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::EditorOnly;
use editor_runtime::particles::{ParticleAction, ParticleCollision, ParticleSystem, ParticleSystemState, ParticleSystemStopped, StopAction};
use rhai::{Dynamic, Engine, EvalAltResult};

use crate::{PENDING_BASE, ScriptEntity, Shared, err, lock};

pub(crate) const DOCS: &[(&str, &str)] = &[
    ("particles_play", "ParticleSystem: start playing from the beginning, or resume a paused one (Unity's Play)."),
    ("particles_pause", "ParticleSystem: freeze its particles where they are (Unity's Pause); particles_play() resumes."),
    ("particles_stop", "ParticleSystem: stop emitting and let the live particles finish; particles_stop(true) also removes them at once (Unity's Stop)."),
    ("particles_emit", "ParticleSystem: emit this many particles now, whether it is playing or not (Unity's Emit)."),
    ("particles_clear", "ParticleSystem: remove its live particles (Unity's Clear)."),
    ("particle_count", "ParticleSystem: how many particles are alive, as of the start of this frame (Unity's particleCount)."),
    ("particles_is_playing", "ParticleSystem: true while it emits or its last particles still live (Unity's isPlaying)."),
];

pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[("particles_stop", &["clear"]), ("particles_emit", &["count"])];

/// The particle systems scripts can ask this frame, and what they asked.
#[derive(Default)]
pub(crate) struct ParticlesCtx {
    /// Objects with a ParticleSystem: (live particles, playing).
    systems: HashMap<u64, (i64, bool)>,
    /// (object id, request), in call order.
    pub requests: Vec<(u64, ParticleAction)>,
}

type R<T> = Result<T, Box<EvalAltResult>>;

fn name_of(g: &crate::Ctx, id: u64) -> String {
    g.entities.get(&id).map_or_else(|| format!("entity {id}"), |d| format!("'{}'", d.name))
}

fn known(g: &crate::Ctx, id: u64) -> R<()> {
    // Objects instantiated this frame (pending ids) are made before the requests apply.
    if g.particles.systems.contains_key(&id) || id >= PENDING_BASE {
        return Ok(());
    }
    Err(err(format!("{} has no ParticleSystem (Add Component > Effects > ParticleSystem)", name_of(g, id))))
}

fn ask(c: &Shared, id: u64, action: ParticleAction) -> R<()> {
    let mut g = lock(c);
    known(&g, id)?;
    g.particles.requests.push((id, action));
    Ok(())
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    let c = ctx.clone();
    engine.register_fn("particles_play", move |e: &mut ScriptEntity| ask(&c, e.id, ParticleAction::Play));
    let c = ctx.clone();
    engine.register_fn("particles_pause", move |e: &mut ScriptEntity| ask(&c, e.id, ParticleAction::Pause));
    let c = ctx.clone();
    engine.register_fn("particles_stop", move |e: &mut ScriptEntity| ask(&c, e.id, ParticleAction::Stop { clear: false }));
    let c = ctx.clone();
    engine.register_fn("particles_stop", move |e: &mut ScriptEntity, clear: bool| ask(&c, e.id, ParticleAction::Stop { clear }));
    let c = ctx.clone();
    engine.register_fn("particles_emit", move |e: &mut ScriptEntity, count: i64| -> R<()> {
        let count = u32::try_from(count).map_err(|_| err(format!("particles_emit({count}): the count must be 0 or more")))?;
        ask(&c, e.id, ParticleAction::Emit(count))
    });
    let c = ctx.clone();
    engine.register_fn("particles_clear", move |e: &mut ScriptEntity| ask(&c, e.id, ParticleAction::Clear));
    let c = ctx.clone();
    engine.register_fn("particle_count", move |e: &mut ScriptEntity| -> R<i64> {
        let g = lock(&c);
        known(&g, e.id)?;
        Ok(g.particles.systems.get(&e.id).map_or(0, |s| s.0))
    });
    let c = ctx.clone();
    engine.register_fn("particles_is_playing", move |e: &mut ScriptEntity| -> R<bool> {
        let g = lock(&c);
        known(&g, e.id)?;
        Ok(g.particles.systems.get(&e.id).is_some_and(|s| s.1))
    });
}

/// Before the scripts run: the particle systems, their counts and playback.
pub(crate) fn snapshot(world: &mut World, p: &mut ParticlesCtx) {
    p.requests.clear();
    p.systems.clear();
    let mut q = world.query_filtered::<(Entity, Option<&ParticleSystemState>), (With<ParticleSystem>, Without<EditorOnly>)>();
    for (e, state) in q.iter(world) {
        let now = state.map_or((0, false), |s| (s.sim.particles().len() as i64, s.is_playing()));
        p.systems.insert(e.to_bits(), now);
    }
}

/// After the scripts ran (and their spawns were made): their requests.
pub(crate) fn apply(world: &mut World, requests: Vec<(u64, ParticleAction)>, spawned: &HashMap<u64, Entity>) {
    for (id, action) in requests {
        let Some(entity) = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id)) else { continue };
        if let Err(e) = editor_runtime::particles::control(world, entity, action) {
            warn!(target: "script", "{e}");
        }
    }
}

/// What happened to an object's particles (or what they hit) since the scripts last ran.
pub(crate) enum ParticleNews {
    /// `on_particle_collision(other, point)`.
    Collision { other: Entity, point: Vec3 },
    /// `on_particle_system_stopped()`.
    Stopped,
}

impl ParticleNews {
    /// The script function and its arguments.
    pub(crate) fn hook(&self) -> (&'static str, Vec<Dynamic>) {
        match self {
            ParticleNews::Collision { other, point } => {
                ("on_particle_collision", vec![Dynamic::from(ScriptEntity { id: other.to_bits() }), Dynamic::from(*point)])
            }
            ParticleNews::Stopped => ("on_particle_system_stopped", Vec::new()),
        }
    }
}

/// Where the scripts are in the particle messages.
#[derive(Resource, Default)]
pub(crate) struct ParticleNewsCursor {
    collisions: MessageCursor<ParticleCollision>,
    stopped: MessageCursor<ParticleSystemStopped>,
}

/// The particle messages since the scripts last ran, per object: a
/// collision goes to the system's object and to what it hit (Unity's
/// OnParticleCollision on both); a stop to the system's object when its
/// Stop Action is Callback.
pub(crate) fn collect_news(world: &mut World) -> HashMap<Entity, Vec<ParticleNews>> {
    let mut out: HashMap<Entity, Vec<ParticleNews>> = HashMap::new();
    // (Worlds without the runtime's particles, such as unit tests, have no queues.)
    if !world.contains_resource::<Messages<ParticleCollision>>() || !world.contains_resource::<Messages<ParticleSystemStopped>>() {
        return out;
    }
    if !world.contains_resource::<ParticleNewsCursor>() {
        world.init_resource::<ParticleNewsCursor>();
    }
    world.resource_scope::<ParticleNewsCursor, _>(|world, mut cursor| {
        let cursor = &mut *cursor;
        let collisions = world.resource::<Messages<ParticleCollision>>();
        for m in cursor.collisions.read(collisions) {
            out.entry(m.system).or_default().push(ParticleNews::Collision { other: m.other, point: m.point });
            out.entry(m.other).or_default().push(ParticleNews::Collision { other: m.system, point: m.point });
        }
        let stopped = world.resource::<Messages<ParticleSystemStopped>>();
        for m in cursor.stopped.read(stopped) {
            if m.action == StopAction::Callback {
                out.entry(m.entity).or_default().push(ParticleNews::Stopped);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EntityData, ScriptHost};

    #[test]
    fn scripts_drive_particle_systems() {
        let host = ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            for (id, name) in [(1, "Fire"), (2, "Rock")] {
                g.entities.insert(id, EntityData { name: name.into(), ..default() });
            }
            g.current_entity = 1;
            g.particles.systems.insert(1, (12, true));
        }
        let mut scope = rhai::Scope::new();
        scope.push("fire", ScriptEntity { id: 1 });
        scope.push("rock", ScriptEntity { id: 2 });
        let eval = |scope: &mut rhai::Scope, code: &str| host.engine.eval_with_scope::<rhai::Dynamic>(scope, code).map(|d| d.to_string());
        assert_eq!(eval(&mut scope, "fire.particle_count()").unwrap(), "12");
        assert_eq!(eval(&mut scope, "fire.particles_is_playing()").unwrap(), "true");
        eval(&mut scope, "fire.particles_pause(); fire.particles_play(); fire.particles_emit(5); fire.particles_stop(); fire.particles_stop(true); fire.particles_clear();")
            .unwrap();
        let out = eval(&mut scope, "rock.particles_play()").unwrap_err().to_string();
        assert!(out.contains("'Rock' has no ParticleSystem"), "{out}");
        assert!(eval(&mut scope, "fire.particles_emit(-1)").unwrap_err().to_string().contains("0 or more"));
        let g = lock(&host.ctx);
        let sent: Vec<ParticleAction> = g.particles.requests.iter().map(|(_, a)| *a).collect();
        assert_eq!(
            sent,
            vec![
                ParticleAction::Pause,
                ParticleAction::Play,
                ParticleAction::Emit(5),
                ParticleAction::Stop { clear: false },
                ParticleAction::Stop { clear: true },
                ParticleAction::Clear,
            ]
        );
    }

    #[test]
    fn collisions_reach_both_objects_and_stops_their_callback() {
        let mut world = World::new();
        world.init_resource::<Messages<ParticleCollision>>();
        world.init_resource::<Messages<ParticleSystemStopped>>();
        let fx = world.spawn_empty().id();
        let wall = world.spawn_empty().id();
        world.write_message(ParticleCollision { system: fx, other: wall, point: Vec3::ONE, normal: Vec3::Y, velocity: Vec3::ZERO });
        world.write_message(ParticleSystemStopped { entity: fx, action: StopAction::Callback });
        world.write_message(ParticleSystemStopped { entity: wall, action: StopAction::Destroy });
        let news = collect_news(&mut world);
        let names = |e: Entity| news.get(&e).map(|v| v.iter().map(|n| n.hook().0).collect::<Vec<_>>()).unwrap_or_default();
        assert_eq!(names(fx), vec!["on_particle_collision", "on_particle_system_stopped"]);
        assert_eq!(names(wall), vec!["on_particle_collision"], "a Destroy stop calls no script");
        assert!(collect_news(&mut world).is_empty(), "each message once");
    }
}
