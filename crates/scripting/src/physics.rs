//! Physics functions for scripts (cargo feature `physics`, needs `editor_physics`).
//!
//! ```rhai
//! this.velocity                      // get / set (Vec3, world space)
//! this.angular_velocity              // get / set (radians/second around each axis)
//! this.apply_impulse(vec3(0, 5, 0))  // instant kick (mass × velocity change)
//! this.apply_force(vec3(0, 20, 0))   // continuous push, call every frame
//! this.apply_torque(v) / this.apply_angular_impulse(v)
//! let hit = raycast(origin, dir, max_distance);          // or raycast(origin, dir, max, ignore_entity)
//! if hit.hit { print(hit.entity.name + " at " + hit.distance); }
//! this.move(dir); this.jump(); this.grounded            // CharacterController3d
//! fn on_collision(other) { }   // a collision started
//! fn on_trigger(other) { }     // a sensor overlap started
//! ```

use bevy::platform::collections::HashMap;

use avian3d::prelude::*;
use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use editor_physics::CharacterState;
use rhai::{Dynamic, Engine, Map};

use crate::{ScriptEntity, Shared, lock};

/// What the physics functions do (see `api::DOCS`).
pub(crate) const DOCS: &[(&str, &str)] = &[
    ("velocity", "Rigid body velocity (world space); get / set."),
    ("angular_velocity", "Rigid body spin (world space, radians per second); get / set."),
    ("apply_impulse", "An instant change of a rigid body's momentum (world space)."),
    ("apply_angular_impulse", "An instant change of a rigid body's spin (world space)."),
    ("apply_force", "Push a rigid body for this frame (world space; call it every frame)."),
    ("apply_torque", "Turn a rigid body for this frame (world space; call it every frame)."),
    ("raycast", "Cast a ray: #{ hit, point, normal, distance, entity } (entity is () when nothing was hit); optionally an entity to ignore."),
    ("move", "Character controller: walk in a direction this frame (world space)."),
    ("jump", "Character controller: jump when standing on something."),
    ("grounded", "Character controller: true while standing on something."),
];

/// Argument names for the physics functions' signatures (see `api::PARAM_NAMES`).
pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("apply_impulse", &["impulse"]),
    ("apply_force", &["force"]),
    ("apply_torque", &["torque"]),
    ("apply_angular_impulse", &["impulse"]),
    ("move", &["direction"]),
    ("raycast", &["origin", "direction", "max_distance"]),
    ("raycast", &["origin", "direction", "max_distance", "ignore"]),
];

#[derive(Default, Clone, Debug)]
pub(crate) struct BodyData {
    pub velocity: Vec3,
    pub angular_velocity: Vec3,
    pub dirty_velocity: bool,
    pub dirty_angular_velocity: bool,
    pub impulse: Vec3,
    pub angular_impulse: Vec3,
    pub force: Vec3,
    pub torque: Vec3,
    pub grounded: bool,
    pub move_input: Option<Vec3>,
    pub jump: bool,
}

#[derive(Default)]
pub(crate) struct PhysCtx {
    pub bodies: HashMap<u64, BodyData>,
    /// Snapshot of all colliders for `raycast` (only filled when a script uses it).
    pub colliders: Vec<(u64, Collider, Position, Rotation)>,
}

/// Collision messages not yet delivered to scripts.
#[derive(Resource, Default)]
pub(crate) struct CollisionCursor(MessageCursor<CollisionStart>);

pub(crate) fn build(app: &mut App) {
    app.init_resource::<CollisionCursor>();
}

fn body<'a>(g: &'a mut crate::Ctx, id: u64) -> &'a mut BodyData {
    g.phys.bodies.entry(id).or_default()
}

pub(crate) fn register(engine: &mut Engine, ctx: &Shared) {
    let c = ctx.clone();
    engine.register_get_set(
        "velocity",
        {
            let c = c.clone();
            move |e: &mut ScriptEntity| lock(&c).phys.bodies.get(&e.id).map(|b| b.velocity).unwrap_or(Vec3::ZERO)
        },
        {
            let c = c.clone();
            move |e: &mut ScriptEntity, v: Vec3| {
                let mut g = lock(&c);
                let b = body(&mut g, e.id);
                b.velocity = v;
                b.dirty_velocity = true;
            }
        },
    );
    engine.register_get_set(
        "angular_velocity",
        {
            let c = c.clone();
            move |e: &mut ScriptEntity| {
                lock(&c).phys.bodies.get(&e.id).map(|b| b.angular_velocity).unwrap_or(Vec3::ZERO)
            }
        },
        {
            let c = c.clone();
            move |e: &mut ScriptEntity, v: Vec3| {
                let mut g = lock(&c);
                let b = body(&mut g, e.id);
                b.angular_velocity = v;
                b.dirty_angular_velocity = true;
            }
        },
    );
    {
        let c = c.clone();
        engine.register_fn("apply_impulse", move |e: &mut ScriptEntity, v: Vec3| {
            body(&mut lock(&c), e.id).impulse += v;
        });
    }
    {
        let c = c.clone();
        engine.register_fn("apply_force", move |e: &mut ScriptEntity, v: Vec3| {
            body(&mut lock(&c), e.id).force += v;
        });
    }
    {
        let c = c.clone();
        engine.register_fn("apply_torque", move |e: &mut ScriptEntity, v: Vec3| {
            body(&mut lock(&c), e.id).torque += v;
        });
    }
    {
        let c = c.clone();
        engine.register_fn("apply_angular_impulse", move |e: &mut ScriptEntity, v: Vec3| {
            body(&mut lock(&c), e.id).angular_impulse += v;
        });
    }
    // Character controller.
    {
        let c = c.clone();
        engine.register_fn("move", move |e: &mut ScriptEntity, v: Vec3| {
            let mut g = lock(&c);
            let b = body(&mut g, e.id);
            b.move_input = Some(b.move_input.unwrap_or(Vec3::ZERO) + v);
        });
    }
    {
        let c = c.clone();
        engine.register_fn("jump", move |e: &mut ScriptEntity| {
            body(&mut lock(&c), e.id).jump = true;
        });
    }
    {
        let c = c.clone();
        engine.register_get("grounded", move |e: &mut ScriptEntity| {
            lock(&c).phys.bodies.get(&e.id).is_some_and(|b| b.grounded)
        });
    }
    // Raycasts.
    let cast = {
        let c = c.clone();
        move |origin: Vec3, dir: Vec3, max: f64, ignore: Option<u64>| -> Map {
            let g = lock(&c);
            let mut best: Option<(f32, Vec3, u64)> = None;
            let dir = dir.normalize_or_zero();
            if dir != Vec3::ZERO {
                let max = (max as f32).max(0.0);
                for (id, col, pos, rot) in &g.phys.colliders {
                    if Some(*id) == ignore {
                        continue;
                    }
                    if let Some((dist, normal)) = col.cast_ray(*pos, *rot, origin, dir, max, true)
                        && best.is_none_or(|b| dist < b.0)
                    {
                        best = Some((dist, normal, *id));
                    }
                }
            }
            let mut m = Map::new();
            m.insert("hit".into(), Dynamic::from(best.is_some()));
            match best {
                Some((dist, normal, id)) => {
                    m.insert("point".into(), Dynamic::from(origin + dir * dist));
                    m.insert("normal".into(), Dynamic::from(normal));
                    m.insert("distance".into(), Dynamic::from(dist as f64));
                    m.insert("entity".into(), Dynamic::from(ScriptEntity { id }));
                }
                None => {
                    m.insert("point".into(), Dynamic::from(Vec3::ZERO));
                    m.insert("normal".into(), Dynamic::from(Vec3::ZERO));
                    m.insert("distance".into(), Dynamic::from(-1.0f64));
                    m.insert("entity".into(), Dynamic::UNIT);
                }
            }
            m
        }
    };
    let c2 = cast.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: f64| c2(o, d, max, None));
    let c2 = cast.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: i64| c2(o, d, max as f64, None));
    let c2 = cast.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: f64, ignore: ScriptEntity| c2(o, d, max, Some(ignore.id)));
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: i64, ignore: ScriptEntity| {
        cast(o, d, max as f64, Some(ignore.id))
    });
}

/// Fill the physics part of the script context.
pub(crate) fn snapshot(world: &mut World, ctx: &mut crate::Ctx, with_colliders: bool) {
    ctx.phys.bodies.clear();
    let mut q = world.query::<(Entity, &LinearVelocity, &AngularVelocity)>();
    for (e, lv, av) in q.iter(world) {
        ctx.phys
            .bodies
            .insert(e.to_bits(), BodyData { velocity: lv.0, angular_velocity: av.0, ..default() });
    }
    let mut q = world.query::<(Entity, &CharacterState)>();
    for (e, s) in q.iter(world) {
        let b = ctx.phys.bodies.entry(e.to_bits()).or_default();
        b.velocity = s.velocity;
        b.grounded = s.grounded;
    }
    ctx.phys.colliders.clear();
    if with_colliders {
        let mut q = world.query::<(Entity, &Collider, &Position, &Rotation)>();
        ctx.phys.colliders.extend(q.iter(world).map(|(e, c, p, r)| (e.to_bits(), c.clone(), *p, *r)));
    }
}

/// Write velocities / forces / character input back.
pub(crate) fn apply(world: &mut World, ctx: &mut crate::Ctx, spawned: &HashMap<u64, Entity>) {
    let bodies = std::mem::take(&mut ctx.phys.bodies);
    let mut forces = world.query::<Forces>();
    for (id, b) in bodies {
        let entity = match spawned.get(&id) {
            Some(e) => *e,
            None => match Entity::try_from_bits(id) {
                Some(e) => e,
                None => continue,
            },
        };
        if world.get_entity(entity).is_err() {
            continue;
        }
        if let Some(mut s) = world.get_mut::<CharacterState>(entity) {
            if let Some(m) = b.move_input {
                s.move_input = m;
            }
            if b.jump {
                s.jump = true;
            }
            if b.dirty_velocity {
                s.velocity = b.velocity;
            }
            continue;
        }
        if b.dirty_velocity
            && let Some(mut v) = world.get_mut::<LinearVelocity>(entity)
        {
            v.0 = b.velocity;
        }
        if b.dirty_angular_velocity
            && let Some(mut v) = world.get_mut::<AngularVelocity>(entity)
        {
            v.0 = b.angular_velocity;
        }
        let any_force =
            b.impulse != Vec3::ZERO || b.force != Vec3::ZERO || b.torque != Vec3::ZERO || b.angular_impulse != Vec3::ZERO;
        if any_force && let Ok(mut f) = forces.get_mut(world, entity) {
            if b.impulse != Vec3::ZERO {
                f.apply_linear_impulse(b.impulse);
            }
            if b.angular_impulse != Vec3::ZERO {
                f.apply_angular_impulse(b.angular_impulse);
            }
            if b.force != Vec3::ZERO {
                f.apply_force(b.force);
            }
            if b.torque != Vec3::ZERO {
                f.apply_torque(b.torque);
            }
        }
    }
}

/// New collision-start events: entity → [(other entity, is_trigger)], for both sides.
pub(crate) fn collect_collisions(world: &mut World) -> HashMap<Entity, Vec<(Entity, bool)>> {
    let mut out: HashMap<Entity, Vec<(Entity, bool)>> = HashMap::new();
    world.resource_scope::<CollisionCursor, _>(|world, mut cursor| {
        let Some(messages) = world.get_resource::<Messages<CollisionStart>>() else { return };
        let events: Vec<CollisionStart> = cursor.0.read(messages).copied().collect();
        for ev in events {
            let trigger = world.get::<Sensor>(ev.collider1).is_some() || world.get::<Sensor>(ev.collider2).is_some();
            let a = ev.body1.unwrap_or(ev.collider1);
            let b = ev.body2.unwrap_or(ev.collider2);
            for (me, my_collider, other) in [(a, ev.collider1, b), (b, ev.collider2, a)] {
                out.entry(me).or_default().push((other, trigger));
                if my_collider != me {
                    out.entry(my_collider).or_default().push((other, trigger));
                }
            }
        }
    });
    out
}
