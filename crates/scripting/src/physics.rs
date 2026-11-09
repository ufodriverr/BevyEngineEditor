//! Physics functions for scripts (cargo feature `physics`, needs `editor_physics`).
//!
//! ```rhai
//! this.velocity                      // get / set (Vec3, world space)
//! this.angular_velocity              // get / set (radians/second around each axis)
//! this.apply_impulse(vec3(0, 5, 0))  // instant kick (mass × velocity change)
//! this.apply_force(vec3(0, 20, 0))   // continuous push, call every frame
//! this.apply_torque(v) / this.apply_angular_impulse(v)
//! let hit = raycast(origin, dir, max_distance);          // or raycast(origin, dir, max, ignore_entity)
//! let hit = raycast_layers(origin, dir, max, ["Default", "Enemy"]);  // only those layers
//! if hit.hit { print(hit.entity.name + " at " + hit.distance); }
//! for e in overlap_sphere(this.position, 3.0) { }      // colliders inside a sphere
//! overlap_box(center, vec3(1, 2, 1)) / check_sphere(center, r) / ..._layers(.., ["Enemy"])
//! this.move(dir); this.jump(); this.grounded            // CharacterController3d
//! this.move_velocity(v); this.set_gravity_scale(0.0); this.apply_impulse(v)
//! this.collision_flags().sides; this.is_grounded()
//! fn on_landed(fall_speed) { } / fn on_left_ground(jumped) { }
//! fn on_controller_hit(hit) { }  // hit.other, hit.point, hit.normal, hit.move_direction
//! fn on_collision(other) { }   // a collision started
//! fn on_trigger(other) { }     // a sensor overlap started
//! fn on_collision_exit(other) { } / fn on_trigger_exit(other) { }  // ... ended
//! ```

use bevy::platform::collections::HashMap;

use avian3d::collision::collider::contact_query;
use avian3d::prelude::*;
use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use editor_physics::{CharacterLanded, CharacterLeftGround, CharacterState, CollisionFlags, ControllerColliderHit};
use rhai::{Dynamic, Engine, Map};

use crate::{ScriptEntity, Shared, lock};

/// What the physics functions do (see `api::DOCS`).
pub(crate) const DOCS: &[(&str, &str)] = &[
    ("velocity", "Rigid body velocity (world space); get / set."),
    ("angular_velocity", "Rigid body spin (world space, radians per second); get / set."),
    ("apply_impulse", "An instant change of a rigid body's momentum (world space). On a character controller: a push (knock-back) of that velocity; sideways it slides and slows down, up it launches."),
    ("apply_angular_impulse", "An instant change of a rigid body's spin (world space)."),
    ("apply_force", "Push a rigid body for this frame (world space; call it every frame)."),
    ("apply_torque", "Turn a rigid body for this frame (world space; call it every frame)."),
    ("raycast", "Cast a ray: #{ hit, point, normal, distance, entity } (entity is () when nothing was hit); optionally an entity to ignore. Hits every layer but Ignore Raycast (Unity's default)."),
    ("raycast_layers", "raycast that hits only colliders on these layers (Project Settings > Physics > Layers), e.g. raycast_layers(origin, dir, 50.0, [\"Enemy\"]); optionally an entity to ignore."),
    ("overlap_sphere", "The colliders inside a sphere, as an array of objects (Unity's Physics.OverlapSphere); every layer but Ignore Raycast, triggers included."),
    ("overlap_sphere_layers", "overlap_sphere on these layers only, e.g. overlap_sphere_layers(this.position, 5.0, [\"Enemy\"])."),
    ("overlap_box", "The colliders inside an axis-aligned box given by its center and half size (Unity's Physics.OverlapBox)."),
    ("overlap_box_layers", "overlap_box on these layers only."),
    ("check_sphere", "Whether any collider is inside a sphere (Unity's Physics.CheckSphere)."),
    ("check_sphere_layers", "check_sphere on these layers only."),
    ("move", "Character controller: walk in a direction this frame (world space)."),
    ("jump", "Character controller: jump when standing on something."),
    ("grounded", "Character controller: true while standing on something."),
    ("is_grounded", "Character controller: true while standing on something (Unity's isGrounded)."),
    ("move_velocity", "Character controller: move at this world velocity this frame (Unity's SimpleMove; y is ignored, gravity and jumps still apply). Replaces move() and the built-in input."),
    ("set_gravity_scale", "Character controller: gravity multiplier, kept until changed (1 = normal, 0 = hang in the air)."),
    ("collision_flags", "Character controller: where the last move touched something: #{ below, sides, above } (Unity's collisionFlags)."),
];

/// Argument names for the physics functions' signatures (see `api::PARAM_NAMES`).
pub(crate) const PARAM_NAMES: &[(&str, &[&str])] = &[
    ("apply_impulse", &["impulse"]),
    ("apply_force", &["force"]),
    ("apply_torque", &["torque"]),
    ("apply_angular_impulse", &["impulse"]),
    ("move", &["direction"]),
    ("move_velocity", &["velocity"]),
    ("set_gravity_scale", &["scale"]),
    ("raycast", &["origin", "direction", "max_distance"]),
    ("raycast", &["origin", "direction", "max_distance", "ignore"]),
    ("raycast_layers", &["origin", "direction", "max_distance", "layers"]),
    ("raycast_layers", &["origin", "direction", "max_distance", "layers", "ignore"]),
    ("overlap_sphere", &["center", "radius"]),
    ("overlap_sphere_layers", &["center", "radius", "layers"]),
    ("overlap_box", &["center", "half_extents"]),
    ("overlap_box_layers", &["center", "half_extents", "layers"]),
    ("check_sphere", &["center", "radius"]),
    ("check_sphere_layers", &["center", "radius", "layers"]),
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
    pub collision_flags: CollisionFlags,
    pub move_input: Option<Vec3>,
    /// `move_velocity(v)` this frame (a character controller's `motion`).
    pub motion: Option<Vec3>,
    /// `set_gravity_scale(s)` this frame.
    pub gravity_scale: Option<f32>,
    pub jump: bool,
}

#[derive(Default)]
pub(crate) struct PhysCtx {
    pub bodies: HashMap<u64, BodyData>,
    /// Snapshot of all colliders for `raycast` (only filled when a script
    /// uses it), with their layer bits.
    pub colliders: Vec<(u64, Collider, Position, Rotation, u32)>,
    /// Their bounds, for the overlap queries' first test (same order).
    pub bounds: Vec<ColliderAabb>,
    /// The project's layers (names → bits) and what `raycast` hits.
    pub layers: editor_runtime::project::PhysicsSettings,
}

/// Collision messages not yet delivered to scripts, and the touching pairs
/// that are triggers (an exit is one too, though its sensor may be gone).
#[derive(Resource, Default)]
pub(crate) struct CollisionCursor {
    start: MessageCursor<CollisionStart>,
    end: MessageCursor<CollisionEnd>,
    trigger_pairs: bevy::platform::collections::HashSet<(Entity, Entity)>,
}

/// Character controller messages not yet delivered to scripts.
#[derive(Resource, Default)]
pub(crate) struct ControllerCursor {
    landed: MessageCursor<CharacterLanded>,
    left_ground: MessageCursor<CharacterLeftGround>,
    hits: MessageCursor<ControllerColliderHit>,
}

/// What a character controller's move did, for its script's callbacks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ControllerNews {
    /// `on_landed(fall_speed)`
    Landed { fall_speed: f32 },
    /// `on_left_ground(jumped)`
    LeftGround { jumped: bool },
    /// `on_controller_hit(hit)`
    Hit { other: Entity, point: Vec3, normal: Vec3, move_direction: Vec3 },
}

impl ControllerNews {
    /// The script callback and its argument.
    pub(crate) fn hook(&self) -> (&'static str, Dynamic) {
        match *self {
            ControllerNews::Landed { fall_speed } => ("on_landed", Dynamic::from(fall_speed as f64)),
            ControllerNews::LeftGround { jumped } => ("on_left_ground", Dynamic::from(jumped)),
            ControllerNews::Hit { other, point, normal, move_direction } => {
                let mut m = Map::new();
                m.insert("other".into(), Dynamic::from(ScriptEntity { id: other.to_bits() }));
                m.insert("point".into(), Dynamic::from(point));
                m.insert("normal".into(), Dynamic::from(normal));
                m.insert("move_direction".into(), Dynamic::from(move_direction));
                ("on_controller_hit", Dynamic::from(m))
            }
        }
    }
}

/// One entity's collision news for its script.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Touch {
    pub other: Entity,
    /// One of the two is a sensor (`on_trigger` / `on_trigger_exit`).
    pub trigger: bool,
    /// They stopped touching (`on_..._exit`).
    pub ended: bool,
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<CollisionCursor>().init_resource::<ControllerCursor>();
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
    {
        let c = c.clone();
        engine.register_fn("is_grounded", move |e: &mut ScriptEntity| {
            lock(&c).phys.bodies.get(&e.id).is_some_and(|b| b.grounded)
        });
    }
    {
        let c = c.clone();
        engine.register_fn("move_velocity", move |e: &mut ScriptEntity, v: Vec3| {
            let mut g = lock(&c);
            let b = body(&mut g, e.id);
            b.motion = Some(b.motion.unwrap_or(Vec3::ZERO) + v);
        });
    }
    {
        let c = c.clone();
        engine.register_fn("set_gravity_scale", move |e: &mut ScriptEntity, s: f64| {
            body(&mut lock(&c), e.id).gravity_scale = Some(s as f32);
        });
    }
    {
        let c = c.clone();
        engine.register_fn("set_gravity_scale", move |e: &mut ScriptEntity, s: i64| {
            body(&mut lock(&c), e.id).gravity_scale = Some(s as f32);
        });
    }
    {
        let c = c.clone();
        engine.register_fn("collision_flags", move |e: &mut ScriptEntity| {
            let f = lock(&c).phys.bodies.get(&e.id).map(|b| b.collision_flags).unwrap_or_default();
            let mut m = Map::new();
            m.insert("below".into(), Dynamic::from(f.below));
            m.insert("sides".into(), Dynamic::from(f.sides));
            m.insert("above".into(), Dynamic::from(f.above));
            m
        });
    }
    // Raycasts.
    let cast = {
        let c = c.clone();
        move |origin: Vec3, dir: Vec3, max: f64, ignore: Option<u64>, mask: Option<u32>| -> Map {
            let g = lock(&c);
            let mut best: Option<(f32, Vec3, u64)> = None;
            let dir = dir.normalize_or_zero();
            let mask = mask.unwrap_or_else(|| g.phys.layers.raycast_mask());
            if dir != Vec3::ZERO {
                let max = (max as f32).max(0.0);
                for (id, col, pos, rot, bits) in &g.phys.colliders {
                    if Some(*id) == ignore || bits & mask == 0 {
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
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: f64| c2(o, d, max, None, None));
    let c2 = cast.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: i64| c2(o, d, max as f64, None, None));
    let c2 = cast.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: f64, ignore: ScriptEntity| c2(o, d, max, Some(ignore.id), None));
    let c2 = cast.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: i64, ignore: ScriptEntity| {
        c2(o, d, max as f64, Some(ignore.id), None)
    });
    // Layers by name; an unknown one is an error naming the project's layers.
    let mask_for = {
        let c = c.clone();
        move |names: &rhai::Array| -> Result<u32, Box<rhai::EvalAltResult>> {
            let g = lock(&c);
            let mut wanted = Vec::new();
            for n in names {
                let n = n.clone().into_string().map_err(|t| format!("raycast_layers: layer names are text, not {t}"))?;
                if !g.phys.layers.is_layer(&n) {
                    return Err(format!("no layer named '{n}'; the project's layers: {}", g.phys.layers.layers.join(", ")).into());
                }
                wanted.push(n);
            }
            Ok(g.phys.layers.mask_of(wanted.iter().map(String::as_str)))
        }
    };
    let (c2, m2) = (cast.clone(), mask_for.clone());
    engine.register_fn("raycast_layers", move |o: Vec3, d: Vec3, max: f64, layers: rhai::Array| {
        Ok::<_, Box<rhai::EvalAltResult>>(c2(o, d, max, None, Some(m2(&layers)?)))
    });
    let (c2, m2) = (cast.clone(), mask_for.clone());
    engine.register_fn("raycast_layers", move |o: Vec3, d: Vec3, max: i64, layers: rhai::Array| {
        Ok::<_, Box<rhai::EvalAltResult>>(c2(o, d, max as f64, None, Some(m2(&layers)?)))
    });
    let (c2, m2) = (cast.clone(), mask_for.clone());
    engine.register_fn("raycast_layers", move |o: Vec3, d: Vec3, max: f64, layers: rhai::Array, ignore: ScriptEntity| {
        Ok::<_, Box<rhai::EvalAltResult>>(c2(o, d, max, Some(ignore.id), Some(m2(&layers)?)))
    });
    let m2 = mask_for.clone();
    engine.register_fn("raycast_layers", move |o: Vec3, d: Vec3, max: i64, layers: rhai::Array, ignore: ScriptEntity| {
        Ok::<_, Box<rhai::EvalAltResult>>(cast(o, d, max as f64, Some(ignore.id), Some(m2(&layers)?)))
    });
    register_overlaps(engine, &c, mask_for);
}

/// The colliders a shape at `center` overlaps (bounds first, then the exact
/// test), on the layers in `mask` (default: all but Ignore Raycast), at most
/// `limit` of them.
fn overlapping(phys: &PhysCtx, shape: &Collider, center: Vec3, mask: Option<u32>, limit: usize) -> Vec<u64> {
    let mask = mask.unwrap_or_else(|| phys.layers.raycast_mask());
    let area = shape.aabb(center, Rotation::IDENTITY);
    let mut out = Vec::new();
    for ((id, col, pos, rot, bits), bounds) in phys.colliders.iter().zip(&phys.bounds) {
        if bits & mask == 0 || !bounds.intersects(&area) {
            continue;
        }
        if contact_query::intersection_test(shape, Position(center), Rotation::IDENTITY, col, *pos, *rot).unwrap_or(false) {
            out.push(*id);
            if out.len() == limit {
                break;
            }
        }
    }
    out
}

fn entities(ids: Vec<u64>) -> rhai::Array {
    ids.into_iter().map(|id| Dynamic::from(ScriptEntity { id })).collect()
}

/// overlap_sphere / overlap_box / check_sphere and their `_layers` forms.
fn register_overlaps(
    engine: &mut Engine,
    c: &Shared,
    mask_for: impl Fn(&rhai::Array) -> Result<u32, Box<rhai::EvalAltResult>> + Clone + Send + Sync + 'static,
) {
    type R<T> = Result<T, Box<rhai::EvalAltResult>>;
    let sphere = |r: f64| Collider::sphere((r as f32).max(0.0));
    let cuboid = |h: Vec3| Collider::cuboid(h.x.abs() * 2.0, h.y.abs() * 2.0, h.z.abs() * 2.0);
    let cc = c.clone();
    engine.register_fn("overlap_sphere", move |p: Vec3, r: f64| entities(overlapping(&lock(&cc).phys, &sphere(r), p, None, usize::MAX)));
    let cc = c.clone();
    engine.register_fn("overlap_sphere", move |p: Vec3, r: i64| entities(overlapping(&lock(&cc).phys, &sphere(r as f64), p, None, usize::MAX)));
    let (cc, m) = (c.clone(), mask_for.clone());
    engine.register_fn("overlap_sphere_layers", move |p: Vec3, r: f64, layers: rhai::Array| -> R<rhai::Array> {
        let mask = m(&layers)?;
        Ok(entities(overlapping(&lock(&cc).phys, &sphere(r), p, Some(mask), usize::MAX)))
    });
    let (cc, m) = (c.clone(), mask_for.clone());
    engine.register_fn("overlap_sphere_layers", move |p: Vec3, r: i64, layers: rhai::Array| -> R<rhai::Array> {
        let mask = m(&layers)?;
        Ok(entities(overlapping(&lock(&cc).phys, &sphere(r as f64), p, Some(mask), usize::MAX)))
    });
    let cc = c.clone();
    engine.register_fn("overlap_box", move |p: Vec3, half: Vec3| entities(overlapping(&lock(&cc).phys, &cuboid(half), p, None, usize::MAX)));
    let (cc, m) = (c.clone(), mask_for.clone());
    engine.register_fn("overlap_box_layers", move |p: Vec3, half: Vec3, layers: rhai::Array| -> R<rhai::Array> {
        let mask = m(&layers)?;
        Ok(entities(overlapping(&lock(&cc).phys, &cuboid(half), p, Some(mask), usize::MAX)))
    });
    let cc = c.clone();
    engine.register_fn("check_sphere", move |p: Vec3, r: f64| !overlapping(&lock(&cc).phys, &sphere(r), p, None, 1).is_empty());
    let cc = c.clone();
    engine.register_fn("check_sphere", move |p: Vec3, r: i64| !overlapping(&lock(&cc).phys, &sphere(r as f64), p, None, 1).is_empty());
    let (cc, m) = (c.clone(), mask_for.clone());
    engine.register_fn("check_sphere_layers", move |p: Vec3, r: f64, layers: rhai::Array| -> R<bool> {
        let mask = m(&layers)?;
        Ok(!overlapping(&lock(&cc).phys, &sphere(r), p, Some(mask), 1).is_empty())
    });
    let (cc, m) = (c.clone(), mask_for);
    engine.register_fn("check_sphere_layers", move |p: Vec3, r: i64, layers: rhai::Array| -> R<bool> {
        let mask = m(&layers)?;
        Ok(!overlapping(&lock(&cc).phys, &sphere(r as f64), p, Some(mask), 1).is_empty())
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
        b.collision_flags = s.collision_flags;
    }
    ctx.phys.colliders.clear();
    ctx.phys.bounds.clear();
    if with_colliders {
        // A collider without CollisionLayers is on the first layer (avian's default too).
        let mut q = world.query::<(Entity, &Collider, &Position, &Rotation, Option<&CollisionLayers>, &ColliderAabb)>();
        for (e, c, p, r, l, aabb) in q.iter(world) {
            ctx.phys.colliders.push((e.to_bits(), c.clone(), *p, *r, l.map_or(1, |l| l.memberships.0)));
            ctx.phys.bounds.push(*aabb);
        }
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
            if let Some(m) = b.motion {
                s.motion = Some(m);
            }
            if let Some(g) = b.gravity_scale {
                s.gravity_scale = g;
            }
            if b.jump {
                s.jump = true;
            }
            if b.dirty_velocity {
                s.velocity = b.velocity;
            }
            if b.impulse != Vec3::ZERO {
                s.add_impulse(b.impulse);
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

/// New collision starts and ends: entity → what touched it, for both sides
/// (the body and, when it is another entity, the collider).
pub(crate) fn collect_collisions(world: &mut World) -> HashMap<Entity, Vec<Touch>> {
    let mut out: HashMap<Entity, Vec<Touch>> = HashMap::new();
    world.resource_scope::<CollisionCursor, _>(|world, mut cursor| {
        let cursor = &mut *cursor;
        let mut news: Vec<(Entity, Entity, Option<Entity>, Option<Entity>, bool)> = Vec::new();
        if let Some(messages) = world.get_resource::<Messages<CollisionStart>>() {
            news.extend(cursor.start.read(messages).map(|e| (e.collider1, e.collider2, e.body1, e.body2, false)));
        }
        if let Some(messages) = world.get_resource::<Messages<CollisionEnd>>() {
            news.extend(cursor.end.read(messages).map(|e| (e.collider1, e.collider2, e.body1, e.body2, true)));
        }
        for (c1, c2, b1, b2, ended) in news {
            let pair = if c1 < c2 { (c1, c2) } else { (c2, c1) };
            let trigger = if ended {
                cursor.trigger_pairs.remove(&pair) || world.get::<Sensor>(c1).is_some() || world.get::<Sensor>(c2).is_some()
            } else {
                let t = world.get::<Sensor>(c1).is_some() || world.get::<Sensor>(c2).is_some();
                if t {
                    cursor.trigger_pairs.insert(pair);
                }
                t
            };
            let (a, b) = (b1.unwrap_or(c1), b2.unwrap_or(c2));
            for (me, my_collider, other) in [(a, c1, b), (b, c2, a)] {
                let touch = Touch { other, trigger, ended };
                out.entry(me).or_default().push(touch);
                if my_collider != me {
                    out.entry(my_collider).or_default().push(touch);
                }
            }
        }
    });
    out
}

/// New character controller news (landed, left the ground, hit something):
/// entity → what its controller's moves did since the scripts last ran.
pub(crate) fn collect_controller_news(world: &mut World) -> HashMap<Entity, Vec<ControllerNews>> {
    let mut out: HashMap<Entity, Vec<ControllerNews>> = HashMap::new();
    world.resource_scope::<ControllerCursor, _>(|world, mut cursor| {
        if let Some(messages) = world.get_resource::<Messages<CharacterLanded>>() {
            for m in cursor.landed.read(messages) {
                out.entry(m.entity).or_default().push(ControllerNews::Landed { fall_speed: m.fall_speed });
            }
        }
        if let Some(messages) = world.get_resource::<Messages<CharacterLeftGround>>() {
            for m in cursor.left_ground.read(messages) {
                out.entry(m.entity).or_default().push(ControllerNews::LeftGround { jumped: m.jumped });
            }
        }
        if let Some(messages) = world.get_resource::<Messages<ControllerColliderHit>>() {
            for m in cursor.hits.read(messages) {
                out.entry(m.entity).or_default().push(ControllerNews::Hit {
                    other: m.other,
                    point: m.point,
                    normal: m.normal,
                    move_direction: m.move_direction,
                });
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_news_calls_its_hook() {
        assert_eq!(ControllerNews::Landed { fall_speed: 7.0 }.hook().0, "on_landed");
        let (f, arg) = ControllerNews::LeftGround { jumped: true }.hook();
        assert_eq!(f, "on_left_ground");
        assert!(arg.as_bool().unwrap());
        let other = Entity::from_bits(7);
        let (f, arg) = ControllerNews::Hit { other, point: Vec3::ONE, normal: Vec3::Y, move_direction: Vec3::X }.hook();
        assert_eq!(f, "on_controller_hit");
        let m = arg.cast::<Map>();
        assert_eq!(m["normal"].clone().cast::<Vec3>(), Vec3::Y);
        assert_eq!(m["other"].clone().cast::<ScriptEntity>().id, other.to_bits());
    }
}
