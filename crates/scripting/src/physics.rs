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
//! let hit = sphere_cast(origin, 0.5, dir, 20.0, this);   // also capsule_cast(a, b, r, ..), box_cast(center, half, ..)
//! for h in raycast_all(origin, dir, 50.0) { }            // every hit, nearest first
//! sphere_cast_all(o, r, dir, max, ["Enemy"], "ignore")  // layers, trigger rule (use_global / ignore / collide)
//! box_cast(center, half, rotation, dir, max, [])         // a turned box (Euler degrees); [] = default layers
//! this.add_force(v, "impulse"); this.add_torque(v, "velocity_change")  // Unity's ForceMode
//! this.add_explosion_force(500.0, at, 8.0, 1.0, "impulse"); this.add_force_at_position(f, p)
//! this.sleep(); this.wake_up(); this.is_sleeping(); this.move_position(p); this.closest_point(p)
//! if hit.hitbox != () { damage *= hit.hitbox.multiplier; }  // a hitbox: name, multiplier, bone, character
//! this.ragdoll(true); this.ragdoll(true, impulse, point); this.ragdoll(false)  // Ragdoll on / off
//! overlap_capsule(a, b, r) / check_box(center, half) / check_capsule(a, b, r)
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

use avian3d::prelude::*;
use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use editor_physics::queries::{QueryFilter, QueryHit, QueryLayers, QueryShape, QueryTriggers};
use editor_physics::{CharacterLanded, CharacterLeftGround, CharacterState, ColliderSet, CollisionFlags, ControllerColliderHit};
use editor_runtime::hitbox::{RagdollCommand, RagdollRequest};
use editor_runtime::physics_debug::{BodyPush, ForceMode, PhysicsQueryLog, QueryRecord, QuerySource};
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
    ("raycast", "Cast a ray: #{ hit, point, normal, distance, entity, hitbox } (entity is () when nothing was hit); optionally an entity to ignore (its hitboxes too). Hits every layer but Ignore Raycast (Unity's default). hitbox is #{ name, multiplier, bone, character } when the collider is a hitbox (a collider on a bone: head 2x, torso 1x, limb 0.75x), else ()."),
    ("raycast_layers", "raycast that hits only colliders on these layers (Project Settings > Physics > Layers), e.g. raycast_layers(origin, dir, 50.0, [\"Enemy\"]); optionally an entity to ignore."),
    ("overlap_sphere", "The colliders inside a sphere, as an array of objects (Unity's Physics.OverlapSphere); every layer but Ignore Raycast, triggers included."),
    ("overlap_sphere_layers", "overlap_sphere on these layers only, e.g. overlap_sphere_layers(this.position, 5.0, [\"Enemy\"])."),
    ("overlap_box", "The colliders inside an axis-aligned box given by its center and half size (Unity's Physics.OverlapBox)."),
    ("overlap_box_layers", "overlap_box on these layers only."),
    ("check_sphere", "Whether any collider is inside a sphere (Unity's Physics.CheckSphere)."),
    ("check_sphere_layers", "check_sphere on these layers only."),
    ("raycast_all", "Every collider along a ray, nearest first, as an array of raycast results (Unity's Physics.RaycastAll); optionally layers ([] = all but Ignore Raycast) and a trigger rule: \"use_global\" (the project's Queries Hit Triggers), \"ignore\" or \"collide\"."),
    ("sphere_cast", "Move a sphere along a direction: the first collider it meets, as raycast's #{ hit, point, normal, distance, entity } (Unity's Physics.SphereCast). A fifth argument is an entity to ignore or a layer list; sphere_cast(o, r, dir, max, layers, triggers) also takes a trigger rule (use_global, ignore, collide). A collider it starts inside is hit at distance 0."),
    ("sphere_cast_layers", "sphere_cast that hits only colliders on these layers."),
    ("capsule_cast", "Move a capsule (the centers of its two end spheres and its radius) along a direction: the first collider it meets (Unity's Physics.CapsuleCast). A sixth argument is an entity to ignore or a layer list; then a trigger rule (use_global, ignore, collide)."),
    ("capsule_cast_layers", "capsule_cast that hits only colliders on these layers."),
    ("box_cast", "Move a box (center, half size) along a direction: the first collider it meets (Unity's Physics.BoxCast). box_cast(center, half, dir, max) is axis-aligned, a fifth argument is an entity to ignore or a layer list; box_cast(center, half, rotation, dir, max, ignore_or_layers) turns it by Euler degrees (as this.rotation), then a trigger rule (use_global, ignore, collide)."),
    ("box_cast_layers", "box_cast that hits only colliders on these layers."),
    ("sphere_cast_all", "Every collider a moving sphere meets, nearest first, as an array of raycast results (Unity's Physics.SphereCastAll); optionally layers ([] = all but Ignore Raycast) and a trigger rule (use_global, ignore, collide)."),
    ("capsule_cast_all", "Every collider a moving capsule meets, nearest first (Unity's Physics.CapsuleCastAll); optionally layers and a trigger rule."),
    ("box_cast_all", "Every collider a moving box (center, half size, rotation in Euler degrees) meets, nearest first (Unity's Physics.BoxCastAll); optionally layers and a trigger rule."),
    ("overlap_capsule", "The colliders inside a capsule given by the centers of its end spheres and its radius (Unity's Physics.OverlapCapsule)."),
    ("overlap_capsule_layers", "overlap_capsule on these layers only."),
    ("check_box", "Whether any collider is inside a box (center, half size, optionally a rotation in Euler degrees; Unity's Physics.CheckBox)."),
    ("closest_point", "The point on this object's colliders (its own, or its body's child colliders) nearest to a world point; the point itself when inside, () without a collider (Unity's Collider.ClosestPoint)."),
    ("add_force", "Push a rigid body (world space; Unity's Rigidbody.AddForce). The mode: \"force\" (default; over this frame, mass counts), \"acceleration\" (over this frame, mass ignored), \"impulse\" (at once, mass counts) or \"velocity_change\" (at once, mass ignored)."),
    ("add_relative_force", "add_force with the vector in the body's own space (Unity's AddRelativeForce)."),
    ("add_torque", "Turn a rigid body (world space; Unity's AddTorque), with the same modes as add_force."),
    ("add_relative_torque", "add_torque with the vector in the body's own space (Unity's AddRelativeTorque)."),
    ("add_force_at_position", "Push a rigid body at a world point, so it also turns (Unity's AddForceAtPosition); optionally a mode as add_force."),
    ("add_explosion_force", "Push a rigid body away from an explosion (force, center, radius; Unity's AddExplosionForce): full force at the center, fading to nothing at the radius (radius 0: everywhere). Optionally an upwards modifier (the push seems to come from that far below the center, lifting things) and a mode (default force; impulse for a one-off blast)."),
    ("sleep", "Put a rigid body to sleep until something touches it (Unity's Rigidbody.Sleep)."),
    ("wake_up", "Wake a sleeping rigid body (Unity's Rigidbody.WakeUp)."),
    ("is_sleeping", "Whether the rigid body is asleep (Unity's IsSleeping)."),
    ("move_position", "Move a rigid body to a world position in the next physics step (Unity's MovePosition): a kinematic body travels there and pushes what is in the way, a dynamic one is put there."),
    ("move_rotation", "Turn a rigid body to a rotation (Euler degrees, as this.rotation) in the next physics step (Unity's MoveRotation), like move_position."),
    ("check_capsule", "Whether any collider is inside a capsule (Unity's Physics.CheckCapsule)."),
    ("move", "Character controller: walk in a direction this frame (world space)."),
    ("jump", "Character controller: jump when standing on something."),
    ("grounded", "Character controller: true while standing on something."),
    ("is_grounded", "Character controller: true while standing on something (Unity's isGrounded)."),
    ("move_velocity", "Character controller: move at this world velocity this frame (Unity's SimpleMove; y is ignored, gravity and jumps still apply). Replaces move() and the built-in input."),
    ("set_gravity_scale", "Character controller: gravity multiplier, kept until changed (1 = normal, 0 = hang in the air)."),
    ("collision_flags", "Character controller: where the last move touched something: #{ below, sides, above } (Unity's collisionFlags)."),
    ("ragdoll", "Ragdoll on (true) or off (false) for this character's model (its Ragdoll component, made by Create Ragdoll): on, its hitboxes become bodies tied by joints and the animation lets go of their bones; off, the animation takes them back. ragdoll(true, impulse, point) also hits the part nearest the point with the impulse (world space), e.g. ragdoll(true, hit_dir * 40.0, hit.point)."),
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
    ("overlap_box", &["center", "half_extents", "rotation"]),
    ("overlap_box_layers", &["center", "half_extents", "layers"]),
    ("overlap_box_layers", &["center", "half_extents", "rotation", "layers"]),
    ("check_sphere", &["center", "radius"]),
    ("check_sphere_layers", &["center", "radius", "layers"]),
    ("raycast_all", &["origin", "direction", "max_distance"]),
    ("raycast_all", &["origin", "direction", "max_distance", "layers"]),
    ("raycast_all", &["origin", "direction", "max_distance", "layers", "triggers"]),
    ("sphere_cast", &["origin", "radius", "direction", "max_distance"]),
    ("sphere_cast", &["origin", "radius", "direction", "max_distance", "ignore_or_layers"]),
    ("sphere_cast", &["origin", "radius", "direction", "max_distance", "layers", "triggers"]),
    ("sphere_cast_layers", &["origin", "radius", "direction", "max_distance", "layers"]),
    ("capsule_cast", &["point1", "point2", "radius", "direction", "max_distance"]),
    ("capsule_cast", &["point1", "point2", "radius", "direction", "max_distance", "ignore_or_layers"]),
    ("capsule_cast", &["point1", "point2", "radius", "direction", "max_distance", "layers", "triggers"]),
    ("capsule_cast_layers", &["point1", "point2", "radius", "direction", "max_distance", "layers"]),
    ("box_cast", &["center", "half_extents", "direction", "max_distance"]),
    ("box_cast", &["center", "half_extents", "direction", "max_distance", "ignore_or_layers"]),
    ("box_cast", &["center", "half_extents", "rotation", "direction", "max_distance", "ignore_or_layers"]),
    ("box_cast", &["center", "half_extents", "rotation", "direction", "max_distance", "layers", "triggers"]),
    ("box_cast_layers", &["center", "half_extents", "direction", "max_distance", "layers"]),
    ("sphere_cast_all", &["origin", "radius", "direction", "max_distance"]),
    ("sphere_cast_all", &["origin", "radius", "direction", "max_distance", "layers"]),
    ("sphere_cast_all", &["origin", "radius", "direction", "max_distance", "layers", "triggers"]),
    ("capsule_cast_all", &["point1", "point2", "radius", "direction", "max_distance"]),
    ("capsule_cast_all", &["point1", "point2", "radius", "direction", "max_distance", "layers"]),
    ("capsule_cast_all", &["point1", "point2", "radius", "direction", "max_distance", "layers", "triggers"]),
    ("box_cast_all", &["center", "half_extents", "rotation", "direction", "max_distance"]),
    ("box_cast_all", &["center", "half_extents", "rotation", "direction", "max_distance", "layers"]),
    ("box_cast_all", &["center", "half_extents", "rotation", "direction", "max_distance", "layers", "triggers"]),
    ("overlap_capsule", &["point1", "point2", "radius"]),
    ("overlap_capsule_layers", &["point1", "point2", "radius", "layers"]),
    ("check_box", &["center", "half_extents"]),
    ("check_box", &["center", "half_extents", "rotation"]),
    ("check_capsule", &["point1", "point2", "radius"]),
    ("closest_point", &["point"]),
    ("add_force", &["force"]),
    ("add_force", &["force", "mode"]),
    ("add_relative_force", &["force"]),
    ("add_relative_force", &["force", "mode"]),
    ("add_torque", &["torque"]),
    ("add_torque", &["torque", "mode"]),
    ("add_relative_torque", &["torque"]),
    ("add_relative_torque", &["torque", "mode"]),
    ("add_force_at_position", &["force", "position"]),
    ("add_force_at_position", &["force", "position", "mode"]),
    ("add_explosion_force", &["force", "center", "radius"]),
    ("add_explosion_force", &["force", "center", "radius", "upwards_modifier"]),
    ("add_explosion_force", &["force", "center", "radius", "upwards_modifier", "mode"]),
    ("move_position", &["position"]),
    ("move_rotation", &["rotation"]),
    ("ragdoll", &["on"]),
    ("ragdoll", &["on", "impulse", "point"]),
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
    /// `add_force(v, mode)`, `add_torque`, `add_explosion_force`... this frame, in order.
    pub pushes: Vec<BodyPush>,
    /// The body sleeps (snapshot).
    pub sleeping: bool,
    /// `sleep()` (true) or `wake_up()` (false) this frame; the last one counts.
    pub sleep_request: Option<bool>,
    /// `move_position(p)` / `move_rotation(r)` this frame (Unity's MovePosition / MoveRotation).
    pub move_position: Option<Vec3>,
    pub move_rotation: Option<Quat>,
}

#[derive(Default)]
pub(crate) struct PhysCtx {
    pub bodies: HashMap<u64, BodyData>,
    /// This frame's colliders for `raycast`, the casts and the overlaps
    /// (only filled when a script uses them).
    pub colliders: ColliderSet,
    /// The project's layers (names → bits) and what `raycast` hits.
    pub layers: editor_runtime::project::PhysicsSettings,
    /// `ragdoll(on)` calls this frame: (entity, what), sent as `RagdollRequest`s.
    pub ragdoll: Vec<(u64, RagdollCommand)>,
    /// The Physics Debugger records queries ("Show script queries"): this
    /// frame's go to `PhysicsQueryLog` after the scripts ran.
    pub record_queries: bool,
    pub recorded: Vec<QueryRecord>,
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
    // Ragdoll (editor_runtime::hitbox).
    {
        let c = c.clone();
        engine.register_fn("ragdoll", move |e: &mut ScriptEntity, on: bool| {
            let command = if on { RagdollCommand::Enable { impulse: Vec3::ZERO, point: None } } else { RagdollCommand::Disable };
            lock(&c).phys.ragdoll.push((e.id, command));
        });
    }
    {
        let c = c.clone();
        engine.register_fn("ragdoll", move |e: &mut ScriptEntity, on: bool, impulse: Vec3, point: Vec3| {
            let command = if on { RagdollCommand::Enable { impulse, point: Some(point) } } else { RagdollCommand::Disable };
            lock(&c).phys.ragdoll.push((e.id, command));
        });
    }
    register_rigidbody(engine, &c);
    register_queries(engine, &c);
}

/// Unity's Rigidbody: `AddForce` / `AddRelativeForce` / `AddTorque` /
/// `AddRelativeTorque` / `AddForceAtPosition` / `AddExplosionForce` with a
/// `ForceMode`, `Sleep` / `WakeUp` / `IsSleeping`, `MovePosition` /
/// `MoveRotation`. They are requests the frame's `apply` hands to
/// `editor_physics` (`push_body`, `set_sleeping`, `KinematicMove`).
fn register_rigidbody(engine: &mut Engine, c: &Shared) {
    let push = {
        let c = c.clone();
        move |id: u64, p: BodyPush| body(&mut lock(&c), id).pushes.push(p)
    };
    for (name, torque, relative) in
        [("add_force", false, false), ("add_relative_force", false, true), ("add_torque", true, false), ("add_relative_torque", true, true)]
    {
        let make = move |vector: Vec3, mode: ForceMode| {
            if torque { BodyPush::Torque { vector, mode, relative } } else { BodyPush::Force { vector, mode, relative, at_point: None } }
        };
        let k = push.clone();
        engine.register_fn(name, move |e: &mut ScriptEntity, v: Vec3| k(e.id, make(v, ForceMode::Force)));
        let k = push.clone();
        engine.register_fn(name, move |e: &mut ScriptEntity, v: Vec3, mode: rhai::ImmutableString| -> R<()> {
            k(e.id, make(v, ForceMode::parse(mode.as_str())?));
            Ok(())
        });
    }
    let k = push.clone();
    engine.register_fn("add_force_at_position", move |e: &mut ScriptEntity, f: Vec3, at: Vec3| {
        k(e.id, BodyPush::Force { vector: f, mode: ForceMode::Force, relative: false, at_point: Some(at) })
    });
    let k = push.clone();
    engine.register_fn("add_force_at_position", move |e: &mut ScriptEntity, f: Vec3, at: Vec3, mode: rhai::ImmutableString| -> R<()> {
        k(e.id, BodyPush::Force { vector: f, mode: ForceMode::parse(mode.as_str())?, relative: false, at_point: Some(at) });
        Ok(())
    });
    let explode = {
        let k = push.clone();
        move |id: u64, force: &Dynamic, center: Vec3, radius: &Dynamic, upwards: Option<&Dynamic>, mode: Option<&str>| -> R<()> {
            let p = BodyPush::Explosion {
                force: num(force, "force")?,
                center,
                radius: num(radius, "radius")?,
                upwards_modifier: upwards.map(|u| num(u, "upwards_modifier")).transpose()?.unwrap_or(0.0),
                mode: mode.map(ForceMode::parse).transpose()?.unwrap_or(ForceMode::Force),
            };
            k(id, p);
            Ok(())
        }
    };
    let x = explode.clone();
    engine.register_fn("add_explosion_force", move |e: &mut ScriptEntity, force: Dynamic, center: Vec3, radius: Dynamic| -> R<()> {
        x(e.id, &force, center, &radius, None, None)
    });
    let x = explode.clone();
    engine.register_fn(
        "add_explosion_force",
        move |e: &mut ScriptEntity, force: Dynamic, center: Vec3, radius: Dynamic, upwards: Dynamic| -> R<()> {
            x(e.id, &force, center, &radius, Some(&upwards), None)
        },
    );
    let x = explode;
    engine.register_fn(
        "add_explosion_force",
        move |e: &mut ScriptEntity, force: Dynamic, center: Vec3, radius: Dynamic, upwards: Dynamic, mode: rhai::ImmutableString| -> R<()> {
            x(e.id, &force, center, &radius, Some(&upwards), Some(mode.as_str()))
        },
    );
    {
        let c = c.clone();
        engine.register_fn("sleep", move |e: &mut ScriptEntity| {
            body(&mut lock(&c), e.id).sleep_request = Some(true);
        });
    }
    {
        let c = c.clone();
        engine.register_fn("wake_up", move |e: &mut ScriptEntity| {
            body(&mut lock(&c), e.id).sleep_request = Some(false);
        });
    }
    {
        let c = c.clone();
        engine.register_fn("is_sleeping", move |e: &mut ScriptEntity| lock(&c).phys.bodies.get(&e.id).is_some_and(|b| b.sleeping));
    }
    {
        let c = c.clone();
        engine.register_fn("move_position", move |e: &mut ScriptEntity, p: Vec3| {
            body(&mut lock(&c), e.id).move_position = Some(p);
        });
    }
    {
        let c = c.clone();
        engine.register_fn("move_rotation", move |e: &mut ScriptEntity, degrees: Vec3| {
            body(&mut lock(&c), e.id).move_rotation = Some(crate::from_euler_degrees(degrees));
        });
    }
}

type R<T> = Result<T, Box<rhai::EvalAltResult>>;

/// A number argument: an integer or a float.
fn num(v: &Dynamic, what: &str) -> R<f32> {
    if let Ok(f) = v.as_float() {
        return Ok(f as f32);
    }
    if let Ok(i) = v.as_int() {
        return Ok(i as f32);
    }
    Err(format!("{what} must be a number, not {}", v.type_name()).into())
}

/// Layer names (Project Settings > Physics > Layers); an unknown one is an
/// error naming the project's layers. An empty list means no layer filter:
/// every layer but Ignore Raycast (the queries that take layers before a
/// trigger rule or a rotation need a list there).
fn layers_of(phys: &PhysCtx, names: &rhai::Array) -> R<QueryLayers> {
    if names.is_empty() {
        return Ok(QueryLayers::Default);
    }
    let mut wanted = Vec::with_capacity(names.len());
    for n in names {
        wanted.push(n.clone().into_string().map_err(|t| format!("layer names are text, not {t}"))?);
    }
    Ok(QueryLayers::named(&phys.layers, &wanted)?)
}

/// What a query sees: these layers (default: all but Ignore Raycast), every
/// collider of `ignore` (and of its body) passed through. Triggers count, as
/// in Unity.
fn filter(layers: Option<QueryLayers>, ignore: Option<u64>) -> QueryFilter {
    let mut f = QueryFilter::new().with_layers(layers.unwrap_or_default());
    if let Some(e) = ignore.and_then(Entity::try_from_bits) {
        f = f.excluding([e]);
    }
    f
}

/// `#{ hit, point, normal, distance, entity, hitbox }` (entity is () when
/// nothing was hit; hitbox is `#{ name, multiplier, bone, character }` when
/// the collider is a hitbox, else ()).
fn hit_map(hit: Option<QueryHit>, set: &ColliderSet) -> Map {
    let mut m = Map::new();
    m.insert("hit".into(), Dynamic::from(hit.is_some()));
    match hit {
        Some(h) => {
            m.insert("point".into(), Dynamic::from(h.point));
            m.insert("normal".into(), Dynamic::from(h.normal));
            m.insert("distance".into(), Dynamic::from(h.distance as f64));
            m.insert("entity".into(), Dynamic::from(ScriptEntity { id: h.entity.to_bits() }));
            m.insert("hitbox".into(), set.hitbox(h.entity).map_or(Dynamic::UNIT, |b| Dynamic::from(hitbox_map(b))));
        }
        None => {
            m.insert("point".into(), Dynamic::from(Vec3::ZERO));
            m.insert("normal".into(), Dynamic::from(Vec3::ZERO));
            m.insert("distance".into(), Dynamic::from(-1.0f64));
            m.insert("entity".into(), Dynamic::UNIT);
            m.insert("hitbox".into(), Dynamic::UNIT);
        }
    }
    m
}

/// A hit hitbox for scripts: `#{ name, multiplier, bone, character }`.
fn hitbox_map(h: &editor_runtime::hitbox::HitboxHit) -> Map {
    let mut m = Map::new();
    m.insert("name".into(), Dynamic::from(h.name.clone()));
    m.insert("multiplier".into(), Dynamic::from(h.damage_multiplier as f64));
    m.insert("bone".into(), h.bone.map_or(Dynamic::UNIT, |b| Dynamic::from(ScriptEntity { id: b.to_bits() })));
    m.insert("character".into(), Dynamic::from(ScriptEntity { id: h.character.to_bits() }));
    m
}

/// The filter with a trigger rule by name (`use_global`, `ignore`, `collide`); none keeps UseGlobal.
fn with_triggers(f: QueryFilter, triggers: Option<&str>) -> R<QueryFilter> {
    Ok(match triggers {
        Some(t) => f.with_triggers(QueryTriggers::parse(t)?),
        None => f,
    })
}

/// Hand a query to the Physics Debugger while "Show script queries" is on
/// (`apply` passes this frame's to `PhysicsQueryLog`).
fn note(phys: &mut PhysCtx, make: impl FnOnce() -> QueryRecord) {
    if phys.record_queries {
        phys.recorded.push(make());
    }
}

fn entities(ids: Vec<Entity>) -> rhai::Array {
    ids.into_iter().map(|e| Dynamic::from(ScriptEntity { id: e.to_bits() })).collect()
}

/// raycast / raycast_layers / raycast_all, the casts (sphere, capsule, box),
/// the overlaps and the checks. They all run `editor_physics::ColliderSet`'s
/// queries on this frame's colliders, with `QueryFilter`'s rules (the same as
/// Rust games' `PhysicsQueries` and the editor's `editor.raycast`).
fn register_queries(engine: &mut Engine, c: &Shared) {
    // Raycasts (the original signatures: a float or an integer distance).
    let ray = {
        let c = c.clone();
        move |o: Vec3, d: Vec3, max: f64, layers: Option<&rhai::Array>, ignore: Option<u64>| -> R<Map> {
            let mut g = lock(&c);
            let layers = layers.map(|l| layers_of(&g.phys, l)).transpose()?;
            let hit = g.phys.colliders.raycast(o, d, max as f32, &filter(layers, ignore));
            note(&mut g.phys, || QueryRecord::ray(o, d, max as f32, hit.as_slice(), QuerySource::Script));
            Ok(hit_map(hit, &g.phys.colliders))
        }
    };
    let r = ray.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: f64| r(o, d, max, None, None));
    let r = ray.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: i64| r(o, d, max as f64, None, None));
    let r = ray.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: f64, ignore: ScriptEntity| r(o, d, max, None, Some(ignore.id)));
    let r = ray.clone();
    engine.register_fn("raycast", move |o: Vec3, d: Vec3, max: i64, ignore: ScriptEntity| r(o, d, max as f64, None, Some(ignore.id)));
    let r = ray.clone();
    engine.register_fn("raycast_layers", move |o: Vec3, d: Vec3, max: f64, layers: rhai::Array| r(o, d, max, Some(&layers), None));
    let r = ray.clone();
    engine.register_fn("raycast_layers", move |o: Vec3, d: Vec3, max: i64, layers: rhai::Array| r(o, d, max as f64, Some(&layers), None));
    let r = ray.clone();
    engine.register_fn("raycast_layers", move |o: Vec3, d: Vec3, max: f64, layers: rhai::Array, ignore: ScriptEntity| {
        r(o, d, max, Some(&layers), Some(ignore.id))
    });
    let r = ray;
    engine.register_fn("raycast_layers", move |o: Vec3, d: Vec3, max: i64, layers: rhai::Array, ignore: ScriptEntity| {
        r(o, d, max as f64, Some(&layers), Some(ignore.id))
    });
    // Every hit along a ray, or of a shape moving along a direction
    // (Unity's RaycastAll / SphereCastAll / CapsuleCastAll / BoxCastAll),
    // nearest first. `shape` None: a ray.
    let cast_all = {
        let c = c.clone();
        move |shape: Option<QueryShape>, o: Vec3, d: Vec3, max: &Dynamic, layers: Option<&rhai::Array>, triggers: Option<&str>| -> R<rhai::Array> {
            let max = num(max, "max_distance")?;
            let mut g = lock(&c);
            let layers = layers.map(|l| layers_of(&g.phys, l)).transpose()?;
            let f = with_triggers(filter(layers, None), triggers)?;
            let hits = match &shape {
                None => g.phys.colliders.raycast_all(o, d, max, &f),
                Some(s) => g.phys.colliders.shape_cast_all(s, d, max, &f),
            };
            note(&mut g.phys, || match &shape {
                None => QueryRecord::ray(o, d, max, &hits, QuerySource::Script),
                Some(s) => QueryRecord::cast(s, d, max, &hits, QuerySource::Script),
            });
            Ok(hits.into_iter().map(|h| Dynamic::from(hit_map(Some(h), &g.phys.colliders))).collect())
        }
    };
    let k = cast_all.clone();
    engine.register_fn("raycast_all", move |o: Vec3, d: Vec3, max: Dynamic| -> R<rhai::Array> { k(None, o, d, &max, None, None) });
    let k = cast_all.clone();
    engine.register_fn("raycast_all", move |o: Vec3, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<rhai::Array> {
        k(None, o, d, &max, Some(&layers), None)
    });
    let k = cast_all.clone();
    engine.register_fn("raycast_all", move |o: Vec3, d: Vec3, max: Dynamic, layers: rhai::Array, triggers: rhai::ImmutableString| -> R<rhai::Array> {
        k(None, o, d, &max, Some(&layers), Some(triggers.as_str()))
    });

    // Shape casts (Unity's SphereCast, CapsuleCast, BoxCast): the first
    // collider the shape meets moving along the direction.
    let cast = {
        let c = c.clone();
        move |shape: QueryShape, d: Vec3, max: &Dynamic, layers: Option<&rhai::Array>, ignore: Option<u64>, triggers: Option<&str>| -> R<Map> {
            let max = num(max, "max_distance")?;
            let mut g = lock(&c);
            let layers = layers.map(|l| layers_of(&g.phys, l)).transpose()?;
            let hit = g.phys.colliders.shape_cast(&shape, d, max, &with_triggers(filter(layers, ignore), triggers)?);
            note(&mut g.phys, || QueryRecord::cast(&shape, d, max, hit.as_slice(), QuerySource::Script));
            Ok(hit_map(hit, &g.phys.colliders))
        }
    };
    let sphere = |center: Vec3, r: &Dynamic| -> R<QueryShape> { Ok(QueryShape::Sphere { center, radius: num(r, "radius")? }) };
    let capsule = |a: Vec3, b: Vec3, r: &Dynamic| -> R<QueryShape> { Ok(QueryShape::Capsule { a, b, radius: num(r, "radius")? }) };
    let cuboid = |center: Vec3, half: Vec3| QueryShape::Box { center, half_extents: half, rotation: Quat::IDENTITY };
    // A box turned by Euler degrees (x = pitch, y = yaw, z = roll), as `this.rotation`.
    let turned = |center: Vec3, half: Vec3, degrees: Vec3| QueryShape::Box { center, half_extents: half, rotation: crate::from_euler_degrees(degrees) };

    // The layer / trigger forms, and the `_all` forms.
    let k = cast.clone();
    engine.register_fn("sphere_cast", move |o: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<Map> {
        k(sphere(o, &r)?, d, &max, Some(&layers), None, None)
    });
    let k = cast.clone();
    engine.register_fn(
        "sphere_cast",
        move |o: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array, triggers: rhai::ImmutableString| -> R<Map> {
            k(sphere(o, &r)?, d, &max, Some(&layers), None, Some(triggers.as_str()))
        },
    );
    let k = cast.clone();
    engine.register_fn("capsule_cast", move |a: Vec3, b: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<Map> {
        k(capsule(a, b, &r)?, d, &max, Some(&layers), None, None)
    });
    let k = cast.clone();
    engine.register_fn(
        "capsule_cast",
        move |a: Vec3, b: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array, triggers: rhai::ImmutableString| -> R<Map> {
            k(capsule(a, b, &r)?, d, &max, Some(&layers), None, Some(triggers.as_str()))
        },
    );
    let k = cast.clone();
    engine.register_fn("box_cast", move |center: Vec3, half: Vec3, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<Map> {
        k(cuboid(center, half), d, &max, Some(&layers), None, None)
    });
    let k = cast.clone();
    engine.register_fn("box_cast", move |center: Vec3, half: Vec3, rot: Vec3, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<Map> {
        k(turned(center, half, rot), d, &max, Some(&layers), None, None)
    });
    let k = cast.clone();
    engine.register_fn(
        "box_cast",
        move |center: Vec3, half: Vec3, rot: Vec3, d: Vec3, max: Dynamic, layers: rhai::Array, triggers: rhai::ImmutableString| -> R<Map> {
            k(turned(center, half, rot), d, &max, Some(&layers), None, Some(triggers.as_str()))
        },
    );
    let k = cast_all.clone();
    engine.register_fn("sphere_cast_all", move |o: Vec3, r: Dynamic, d: Vec3, max: Dynamic| -> R<rhai::Array> {
        k(Some(sphere(o, &r)?), o, d, &max, None, None)
    });
    let k = cast_all.clone();
    engine.register_fn("sphere_cast_all", move |o: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<rhai::Array> {
        k(Some(sphere(o, &r)?), o, d, &max, Some(&layers), None)
    });
    let k = cast_all.clone();
    engine.register_fn(
        "sphere_cast_all",
        move |o: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array, triggers: rhai::ImmutableString| -> R<rhai::Array> {
            k(Some(sphere(o, &r)?), o, d, &max, Some(&layers), Some(triggers.as_str()))
        },
    );
    let k = cast_all.clone();
    engine.register_fn("capsule_cast_all", move |a: Vec3, b: Vec3, r: Dynamic, d: Vec3, max: Dynamic| -> R<rhai::Array> {
        k(Some(capsule(a, b, &r)?), (a + b) * 0.5, d, &max, None, None)
    });
    let k = cast_all.clone();
    engine.register_fn(
        "capsule_cast_all",
        move |a: Vec3, b: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<rhai::Array> {
            k(Some(capsule(a, b, &r)?), (a + b) * 0.5, d, &max, Some(&layers), None)
        },
    );
    let k = cast_all.clone();
    engine.register_fn(
        "capsule_cast_all",
        move |a: Vec3, b: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array, triggers: rhai::ImmutableString| -> R<rhai::Array> {
            k(Some(capsule(a, b, &r)?), (a + b) * 0.5, d, &max, Some(&layers), Some(triggers.as_str()))
        },
    );
    let k = cast_all.clone();
    engine.register_fn("box_cast_all", move |center: Vec3, half: Vec3, rot: Vec3, d: Vec3, max: Dynamic| -> R<rhai::Array> {
        k(Some(turned(center, half, rot)), center, d, &max, None, None)
    });
    let k = cast_all.clone();
    engine.register_fn(
        "box_cast_all",
        move |center: Vec3, half: Vec3, rot: Vec3, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<rhai::Array> {
            k(Some(turned(center, half, rot)), center, d, &max, Some(&layers), None)
        },
    );
    let k = cast_all;
    engine.register_fn(
        "box_cast_all",
        move |center: Vec3, half: Vec3, rot: Vec3, d: Vec3, max: Dynamic, layers: rhai::Array, triggers: rhai::ImmutableString| -> R<rhai::Array> {
            k(Some(turned(center, half, rot)), center, d, &max, Some(&layers), Some(triggers.as_str()))
        },
    );
    let k = cast.clone();
    engine.register_fn("sphere_cast", move |o: Vec3, r: Dynamic, d: Vec3, max: Dynamic| -> R<Map> { k(sphere(o, &r)?, d, &max, None, None, None) });
    let k = cast.clone();
    engine.register_fn("sphere_cast", move |o: Vec3, r: Dynamic, d: Vec3, max: Dynamic, ignore: ScriptEntity| -> R<Map> {
        k(sphere(o, &r)?, d, &max, None, Some(ignore.id), None)
    });
    let k = cast.clone();
    engine.register_fn("sphere_cast_layers", move |o: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<Map> {
        k(sphere(o, &r)?, d, &max, Some(&layers), None, None)
    });
    let k = cast.clone();
    engine.register_fn("capsule_cast", move |a: Vec3, b: Vec3, r: Dynamic, d: Vec3, max: Dynamic| -> R<Map> {
        k(capsule(a, b, &r)?, d, &max, None, None, None)
    });
    let k = cast.clone();
    engine.register_fn("capsule_cast", move |a: Vec3, b: Vec3, r: Dynamic, d: Vec3, max: Dynamic, ignore: ScriptEntity| -> R<Map> {
        k(capsule(a, b, &r)?, d, &max, None, Some(ignore.id), None)
    });
    let k = cast.clone();
    engine.register_fn("capsule_cast_layers", move |a: Vec3, b: Vec3, r: Dynamic, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<Map> {
        k(capsule(a, b, &r)?, d, &max, Some(&layers), None, None)
    });
    let k = cast.clone();
    engine.register_fn("box_cast", move |center: Vec3, half: Vec3, d: Vec3, max: Dynamic| -> R<Map> {
        k(cuboid(center, half), d, &max, None, None, None)
    });
    let k = cast.clone();
    engine.register_fn("box_cast", move |center: Vec3, half: Vec3, d: Vec3, max: Dynamic, ignore: ScriptEntity| -> R<Map> {
        k(cuboid(center, half), d, &max, None, Some(ignore.id), None)
    });
    let k = cast.clone();
    engine.register_fn("box_cast", move |center: Vec3, half: Vec3, rot: Vec3, d: Vec3, max: Dynamic, ignore: ScriptEntity| -> R<Map> {
        k(turned(center, half, rot), d, &max, None, Some(ignore.id), None)
    });
    let k = cast;
    engine.register_fn("box_cast_layers", move |center: Vec3, half: Vec3, d: Vec3, max: Dynamic, layers: rhai::Array| -> R<Map> {
        k(cuboid(center, half), d, &max, Some(&layers), None, None)
    });

    // Overlaps and checks (Unity's OverlapSphere / OverlapBox / OverlapCapsule, CheckSphere / CheckBox / CheckCapsule).
    let over = {
        let c = c.clone();
        move |shape: QueryShape, layers: Option<&rhai::Array>, limit: usize| -> R<Vec<Entity>> {
            let mut g = lock(&c);
            let layers = layers.map(|l| layers_of(&g.phys, l)).transpose()?;
            let found = g.phys.colliders.overlap(&shape, &filter(layers, None), limit);
            note(&mut g.phys, || QueryRecord::overlap(&shape, &found, QuerySource::Script));
            Ok(found)
        }
    };
    // A box turned by Euler degrees.
    let o = over.clone();
    engine.register_fn("overlap_box", move |p: Vec3, half: Vec3, rot: Vec3| {
        Ok::<_, Box<rhai::EvalAltResult>>(entities(o(turned(p, half, rot), None, usize::MAX)?))
    });
    let o = over.clone();
    engine.register_fn("overlap_box_layers", move |p: Vec3, half: Vec3, rot: Vec3, layers: rhai::Array| {
        Ok::<_, Box<rhai::EvalAltResult>>(entities(o(turned(p, half, rot), Some(&layers), usize::MAX)?))
    });
    let o = over.clone();
    engine.register_fn("check_box", move |p: Vec3, half: Vec3, rot: Vec3| Ok::<_, Box<rhai::EvalAltResult>>(!o(turned(p, half, rot), None, 1)?.is_empty()));
    // Unity's Collider.ClosestPoint: the point on this object's colliders
    // (its own, or its body's child colliders) nearest to p; p when inside.
    let cc = c.clone();
    engine.register_fn("closest_point", move |e: &mut ScriptEntity, p: Vec3| -> Dynamic {
        let g = lock(&cc);
        let Some(me) = Entity::try_from_bits(e.id) else { return Dynamic::UNIT };
        g.phys.colliders.closest_point(me, p).map_or(Dynamic::UNIT, Dynamic::from)
    });
    let o = over.clone();
    engine.register_fn("overlap_sphere", move |p: Vec3, r: Dynamic| Ok::<_, Box<rhai::EvalAltResult>>(entities(o(sphere(p, &r)?, None, usize::MAX)?)));
    let o = over.clone();
    engine.register_fn("overlap_sphere_layers", move |p: Vec3, r: Dynamic, layers: rhai::Array| {
        Ok::<_, Box<rhai::EvalAltResult>>(entities(o(sphere(p, &r)?, Some(&layers), usize::MAX)?))
    });
    let o = over.clone();
    engine.register_fn("overlap_box", move |p: Vec3, half: Vec3| Ok::<_, Box<rhai::EvalAltResult>>(entities(o(cuboid(p, half), None, usize::MAX)?)));
    let o = over.clone();
    engine.register_fn("overlap_box_layers", move |p: Vec3, half: Vec3, layers: rhai::Array| {
        Ok::<_, Box<rhai::EvalAltResult>>(entities(o(cuboid(p, half), Some(&layers), usize::MAX)?))
    });
    let o = over.clone();
    engine.register_fn("overlap_capsule", move |a: Vec3, b: Vec3, r: Dynamic| {
        Ok::<_, Box<rhai::EvalAltResult>>(entities(o(capsule(a, b, &r)?, None, usize::MAX)?))
    });
    let o = over.clone();
    engine.register_fn("overlap_capsule_layers", move |a: Vec3, b: Vec3, r: Dynamic, layers: rhai::Array| {
        Ok::<_, Box<rhai::EvalAltResult>>(entities(o(capsule(a, b, &r)?, Some(&layers), usize::MAX)?))
    });
    let o = over.clone();
    engine.register_fn("check_sphere", move |p: Vec3, r: Dynamic| Ok::<_, Box<rhai::EvalAltResult>>(!o(sphere(p, &r)?, None, 1)?.is_empty()));
    let o = over.clone();
    engine.register_fn("check_sphere_layers", move |p: Vec3, r: Dynamic, layers: rhai::Array| {
        Ok::<_, Box<rhai::EvalAltResult>>(!o(sphere(p, &r)?, Some(&layers), 1)?.is_empty())
    });
    let o = over.clone();
    engine.register_fn("check_box", move |p: Vec3, half: Vec3| Ok::<_, Box<rhai::EvalAltResult>>(!o(cuboid(p, half), None, 1)?.is_empty()));
    let o = over;
    engine.register_fn("check_capsule", move |a: Vec3, b: Vec3, r: Dynamic| Ok::<_, Box<rhai::EvalAltResult>>(!o(capsule(a, b, &r)?, None, 1)?.is_empty()));
}

/// Fill the physics part of the script context.
pub(crate) fn snapshot(world: &mut World, ctx: &mut crate::Ctx, with_colliders: bool) {
    ctx.phys.bodies.clear();
    let mut q = world.query::<(Entity, &LinearVelocity, &AngularVelocity, Has<Sleeping>)>();
    for (e, lv, av, sleeping) in q.iter(world) {
        ctx.phys
            .bodies
            .insert(e.to_bits(), BodyData { velocity: lv.0, angular_velocity: av.0, sleeping, ..default() });
    }
    // The Physics Debugger's "Show script queries".
    ctx.phys.record_queries = world.get_resource::<PhysicsQueryLog>().is_some_and(|l| l.enabled());
    ctx.phys.recorded.clear();
    let mut q = world.query::<(Entity, &CharacterState)>();
    for (e, s) in q.iter(world) {
        let b = ctx.phys.bodies.entry(e.to_bits()).or_default();
        b.velocity = s.velocity;
        b.grounded = s.grounded;
        b.collision_flags = s.collision_flags;
    }
    // This frame's colliders for the queries (only when a script uses them).
    ctx.phys.colliders = if with_colliders { ColliderSet::from_physics(world) } else { ColliderSet::default() };
}

/// Write velocities / forces / character input back, and send the ragdoll requests.
pub(crate) fn apply(world: &mut World, ctx: &mut crate::Ctx, spawned: &HashMap<u64, Entity>) {
    let recorded = std::mem::take(&mut ctx.phys.recorded);
    if !recorded.is_empty()
        && let Some(mut log) = world.get_resource_mut::<PhysicsQueryLog>()
    {
        log.record_all(recorded);
    }
    let ragdolls = std::mem::take(&mut ctx.phys.ragdoll);
    if !ragdolls.is_empty()
        && let Some(mut queue) = world.get_resource_mut::<Messages<RagdollRequest>>()
    {
        for (id, command) in ragdolls {
            if let Some(entity) = spawned.get(&id).copied().or_else(|| Entity::try_from_bits(id)) {
                queue.write(RagdollRequest { entity, command });
            }
        }
    }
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
        // Unity's AddForce family (a kinematic or static body takes none, as in Unity).
        for push in &b.pushes {
            let _ = editor_physics::push_body(world, entity, push);
        }
        if let Some(sleep) = b.sleep_request {
            let _ = editor_physics::set_sleeping(world, entity, sleep);
        }
        if (b.move_position.is_some() || b.move_rotation.is_some()) && world.get::<RigidBody>(entity).is_some() {
            world.entity_mut(entity).insert(editor_physics::KinematicMove::to(b.move_position, b.move_rotation));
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

    /// A floor (top at y = 0) and a trigger ball (radius 0.5 at y = 2), as a script's frame sees them.
    fn host_over_a_floor() -> crate::ScriptHost {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        let floor = editor_physics::ColliderShape::Box { size: Vec3::new(20.0, 1.0, 20.0) };
        world.spawn((Transform::from_xyz(0.0, -0.5, 0.0), editor_physics::Collider3d { shape: floor, ..default() }));
        let ball = editor_physics::ColliderShape::Sphere { radius: 0.5 };
        world.spawn((Transform::from_xyz(0.0, 2.0, 0.0), editor_physics::Collider3d { shape: ball, sensor: true, ..default() }));
        let host = crate::ScriptHost::new();
        {
            let mut g = lock(&host.ctx);
            g.phys.colliders = ColliderSet::from_scene(&mut world, None);
            g.phys.record_queries = true;
        }
        host
    }

    #[test]
    fn scripts_cast_all_with_layers_trigger_rules_and_turned_boxes() {
        let host = host_over_a_floor();
        let eval = |src: &str| host.engine.eval::<Dynamic>(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        let int = |src: &str| eval(src).as_int().unwrap();
        let float = |src: &str| eval(src).as_float().unwrap();
        // Down from y = 10: the trigger ball, then the floor (triggers count by default).
        assert_eq!(int("sphere_cast_all(vec3(0, 10, 0), 0.25, vec3(0, -1, 0), 100.0).len()"), 2);
        assert_eq!(int("sphere_cast_all(vec3(0, 10, 0), 0.25, vec3(0, -1, 0), 100.0, [], \"ignore\").len()"), 1);
        assert!((float("sphere_cast(vec3(0, 10, 0), 0.25, vec3(0, -1, 0), 100.0, [\"Default\"], \"ignore\").distance") - 9.75).abs() < 1e-3);
        assert!((float("raycast_all(vec3(0, 10, 0), vec3(0, -1, 0), 100.0)[0].distance") - 7.5).abs() < 1e-3, "the ball's top first");
        // A thin bar 2 long: lying down it drops 4.9 to the floor, stood up (roll 90) only 4.
        assert!((float("box_cast_all(vec3(5, 5, 5), vec3(1.0, 0.1, 0.1), vec3(0, 0, 0), vec3(0, -1, 0), 100.0)[0].distance") - 4.9).abs() < 1e-3);
        assert!((float("box_cast(vec3(5, 5, 5), vec3(1.0, 0.1, 0.1), vec3(0, 0, 90), vec3(0, -1, 0), 100.0, []).distance") - 4.0).abs() < 1e-3);
        assert_eq!(int("overlap_box(vec3(5.0, 0.5, 5.0), vec3(1.0, 0.1, 0.1), vec3(0, 0, 90)).len()"), 1, "stood up it reaches the floor");
        assert_eq!(int("overlap_box(vec3(5.0, 0.5, 5.0), vec3(1.0, 0.1, 0.1)).len()"), 0);
        assert!(host.engine.eval::<Dynamic>("sphere_cast_all(vec3(0, 10, 0), 0.25, vec3(0, -1, 0), 100.0, [], \"sometimes\")").is_err());
        // Every query was recorded for the Physics Debugger.
        let g = lock(&host.ctx);
        assert_eq!(g.phys.recorded.len(), 8);
        assert_eq!(g.phys.recorded[0].kind(), "sphere_cast");
        assert_eq!(g.phys.recorded[0].hits.len(), 2);
        assert_eq!(g.phys.recorded[6].kind(), "overlap_box");
    }

    #[test]
    fn scripts_push_bodies_with_force_modes() {
        let host = host_over_a_floor();
        let mut scope = rhai::Scope::new();
        scope.push("me", ScriptEntity { id: 42 });
        host.engine
            .run_with_scope(
                &mut scope,
                "me.add_force(vec3(1, 0, 0), \"impulse\"); me.add_relative_torque(vec3(0, 2, 0)); \
                 me.add_explosion_force(10.0, vec3(0, 0, 0), 5.0, 1.0, \"VelocityChange\"); me.sleep(); me.move_position(vec3(1, 2, 3));",
            )
            .unwrap();
        assert!(host.engine.run_with_scope(&mut scope, "me.add_force(vec3(1, 0, 0), \"shove\");").is_err(), "an unknown mode");
        let g = lock(&host.ctx);
        let b = &g.phys.bodies[&42];
        assert_eq!(b.pushes.len(), 3);
        assert_eq!(b.pushes[0], BodyPush::Force { vector: Vec3::X, mode: ForceMode::Impulse, relative: false, at_point: None });
        assert_eq!(b.pushes[1], BodyPush::Torque { vector: Vec3::Y * 2.0, mode: ForceMode::Force, relative: true });
        assert_eq!(
            b.pushes[2],
            BodyPush::Explosion { force: 10.0, center: Vec3::ZERO, radius: 5.0, upwards_modifier: 1.0, mode: ForceMode::VelocityChange }
        );
        assert_eq!((b.sleep_request, b.move_position), (Some(true), Some(Vec3::new(1.0, 2.0, 3.0))));
    }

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
