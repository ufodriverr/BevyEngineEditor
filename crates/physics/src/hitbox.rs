//! Hitboxes and ragdolls in Play (`editor_runtime::hitbox` has the
//! components, the bone mapping and the sizing).
//!
//! **Hitboxes follow the pose.** Each object with a [`Hitbox`] and a
//! [`Collider3d`] (usually under a bone) is its own kinematic body
//! ([`HitboxBody`]), so it never joins the character's body (a character
//! controller's capsule or a rigid body above it). Every frame, right after
//! the animation, the IK and transform propagation (`PostUpdate`), its
//! physics pose is copied from its world transform ([`follow_bones`]: only
//! for the hitboxes that exist), so the next physics step and every query
//! after it (Rust games' `PhysicsQueries`, scripts, the editor) see the pose
//! that was drawn. After each physics step the hitbox's local transform under
//! its bone is put back (avian writes it from the body's pose, measured
//! against the bone's pose before the IK).
//!
//! **Hitboxes never touch character controllers:** a controller's
//! move-and-slide passes through every hitbox (its own and other
//! characters'), and no contact is made between a hitbox and a controller's
//! capsule ([`HitboxPairs`], avian's collision hooks). So hitboxes can't push
//! a controller, and a ragdoll doesn't explode out of its own capsule. Put
//! them on the "Hitbox" layer (the default) so shots can pick them by layer.
//!
//! **Ragdoll** ([`Ragdoll`] on the model): one explicit state,
//! [`RagdollState`]. `Animated`: the parts are hitboxes like any other.
//! A [`RagdollRequest`] `Enable` makes the parts dynamic bodies (their mass
//! from the ragdoll, by collider density), ties each to its parent part with
//! a joint built from the pose at that moment (a spherical joint with swing
//! and twist limits, or a revolute joint for an elbow or knee), stops the
//! animation on their bones (`AnimatedBy` is taken off) and gives the part
//! nearest the hit point the impulse. From then on the bones follow the
//! bodies ([`drive_ragdoll_bones`], after each physics step and again after
//! the animation). `Disable` puts it back: kinematic parts, the animation on
//! the bones, the joints gone (the pose snaps back to the animation; no blend).

use avian3d::prelude::*;
use bevy::animation::AnimatedBy;
use bevy::ecs::message::MessageCursor;
use bevy::ecs::system::SystemParam;
use bevy::math::Affine3A;
use bevy::prelude::*;
use bevy::transform::TransformSystems;
use bevy::world_serialization::WorldAssetRoot;
use editor_runtime::hitbox::{
    Hitbox, HitboxFns, HitboxHit, HitboxHooks, HitboxShape, Ragdoll, RagdollJoint, RagdollPart, RagdollRequest, RagdollState, RagdollTransition,
};
use editor_runtime::ik::{self, IkSystems, bones};
use editor_runtime::scene::SceneAppExt;
use editor_runtime::{EditorOnly, GltfModel};

use crate::{CharacterController3d, Collider3d, ColliderShape, RigidBody3d};

/// A hitbox's pose is copied when it moved more than this (world units)...
const FOLLOW_DISTANCE: f32 = 1e-5;
/// ...or turned more than this (radians).
const FOLLOW_ANGLE: f32 = 1e-4;
/// A limb bent less than this (radians) when its ragdoll turns on has no
/// bend to take its hinge axis from: the model's sideways axis is used.
const STRAIGHT_LIMB: f32 = 0.05;

// ---------------------------------------------------------------------------
// Runtime components
// ---------------------------------------------------------------------------

/// Runtime (Play): the hitbox is its own kinematic body (dynamic while its
/// ragdoll is on). `local` is its transform under its bone when Play
/// started, put back after every physics step.
#[derive(Component, Clone, Copy, Debug)]
pub struct HitboxBody {
    pub local: Transform,
}

/// Runtime: the hitbox is a part of a ragdoll that is on; its bone follows it.
#[derive(Component, Clone, Copy, Debug)]
pub struct RagdollDriven {
    /// The model object with the [`Ragdoll`].
    pub owner: Entity,
    pub bone: Entity,
    /// The bone's depth in the model (parents are driven first).
    pub depth: usize,
    /// The animation player that moved the bone (given back on Disable).
    pub animated_by: Option<Entity>,
    /// Its mass from the ragdoll (kg).
    pub mass: f32,
}

/// Runtime marker on a joint a ragdoll made (taken apart on Disable and Stop).
#[derive(Component, Clone, Copy, Debug)]
pub struct RagdollJointOf {
    pub owner: Entity,
}

// ---------------------------------------------------------------------------
// Plugin part
// ---------------------------------------------------------------------------

pub(crate) fn build(app: &mut App) {
    app.register_scene_component::<Hitbox>("Physics")
        .register_scene_component::<Ragdoll>("Physics")
        .register_type::<RagdollPart>()
        .register_type::<RagdollJoint>()
        .register_type::<RagdollState>()
        .add_message::<RagdollRequest>();
    app.world_mut().get_resource_or_init::<HitboxHooks>().physics =
        Some(HitboxFns { add_collider, hit: hitbox_hit, volume: collider_volume });
    editor_runtime::play::StopCleanup::add(app, remove_ragdoll_joints);
    // A hitbox's own body before its collider is built, so the collider never
    // attaches to a body above it (a character controller's) first.
    app.add_systems(Update, apply_hitbox_bodies.in_set(crate::PhysicsSetupSystems::Apply).before(crate::apply_colliders))
        .add_systems(
            Update,
            (remove_unauthored_hitboxes, start_ragdolls, handle_ragdoll_requests)
                .chain()
                .in_set(crate::PhysicsSetupSystems::Apply)
                .after(crate::apply_colliders),
        )
        // The pose that was drawn (animation, IK) for the next physics step and the queries.
        .add_systems(PostUpdate, follow_bones.after(TransformSystems::Propagate).run_if(any_with_component::<HitboxBody>))
        // A ragdoll's bones: after the animation (which no longer moves them, but
        // a retargeted clip may give them back their player), before the IK.
        .add_systems(
            PostUpdate,
            drive_ragdoll_bones.after(bevy::app::AnimationSystems).before(IkSystems::Resolve).run_if(any_with_component::<RagdollDriven>),
        )
        .add_systems(FixedPostUpdate, after_physics_step.in_set(PhysicsSystems::Last).run_if(any_with_component::<HitboxBody>));
}

// ---------------------------------------------------------------------------
// The editor's hooks
// ---------------------------------------------------------------------------

/// A hitbox's collider: a capsule or box on `layer`.
fn add_collider(world: &mut World, e: Entity, shape: &HitboxShape, layer: &str) {
    let shape = match *shape {
        HitboxShape::Capsule { radius, length } => ColliderShape::Capsule { radius, length },
        HitboxShape::Box { size } => ColliderShape::Box { size },
    };
    if let Ok(mut ec) = world.get_entity_mut(e) {
        ec.insert(Collider3d { shape, layer: layer.to_string(), ..default() });
    }
}

/// The volume of `e`'s `Collider3d` in its own units (simple shapes only).
fn collider_volume(world: &World, e: Entity) -> Option<f32> {
    let c = world.get::<Collider3d>(e)?;
    let pi = std::f32::consts::PI;
    match c.shape {
        ColliderShape::Box { size } => Some(HitboxShape::Box { size }.volume()),
        ColliderShape::Sphere { radius } => Some(4.0 / 3.0 * pi * radius.abs().powi(3)),
        ColliderShape::Capsule { radius, length } => Some(HitboxShape::Capsule { radius: radius.abs(), length: length.abs() }.volume()),
        ColliderShape::Cylinder { radius, height } => Some(pi * radius * radius * height.abs()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Which character a hitbox belongs to
// ---------------------------------------------------------------------------

/// What an object above a hitbox is, for finding its character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerKind {
    /// A character controller or a rigid body: the character.
    Body,
    /// A model object.
    Model,
    Other,
}

/// A hitbox's character: the nearest object above it that is a body (a
/// character controller, a rigid body), else the nearest model above it,
/// else the topmost object above it (itself when it has no parent).
pub fn character_root(hitbox: Entity, parent_of: impl Fn(Entity) -> Option<Entity>, kind_of: impl Fn(Entity) -> OwnerKind) -> Entity {
    let mut model = None;
    let mut top = hitbox;
    let mut cur = parent_of(hitbox);
    for _ in 0..1024 {
        let Some(c) = cur else { break };
        match kind_of(c) {
            OwnerKind::Body => return c,
            OwnerKind::Model => {
                model.get_or_insert(c);
            }
            OwnerKind::Other => {}
        }
        top = c;
        cur = parent_of(c);
    }
    model.unwrap_or(top)
}

fn kind(body: bool, model: bool) -> OwnerKind {
    if body {
        OwnerKind::Body
    } else if model {
        OwnerKind::Model
    } else {
        OwnerKind::Other
    }
}

/// The hitbox the collider `e` is, with its bone and character (None: not a hitbox).
pub fn hitbox_hit(world: &World, e: Entity) -> Option<HitboxHit> {
    let hb = world.get::<Hitbox>(e)?;
    let parent_of = |x: Entity| world.get::<ChildOf>(x).map(|c| c.parent());
    let kind_of = |x: Entity| {
        kind(
            world.get::<CharacterController3d>(x).is_some() || world.get::<RigidBody3d>(x).is_some(),
            world.get::<GltfModel>(x).is_some() || world.get::<WorldAssetRoot>(x).is_some(),
        )
    };
    Some(HitboxHit {
        hitbox: e,
        name: hb.name.clone(),
        damage_multiplier: hb.damage_multiplier,
        bone: parent_of(e),
        character: character_root(e, parent_of, kind_of),
    })
}

/// [`hitbox_hit`] for systems (`PhysicsQueries` uses it).
#[derive(SystemParam)]
pub struct HitboxLookup<'w, 's> {
    hitboxes: Query<'w, 's, &'static Hitbox>,
    parents: Query<'w, 's, &'static ChildOf>,
    kinds: Query<'w, 's, (Has<CharacterController3d>, Has<RigidBody3d>, Has<GltfModel>, Has<WorldAssetRoot>)>,
}

impl HitboxLookup<'_, '_> {
    fn parent_of(&self, e: Entity) -> Option<Entity> {
        self.parents.get(e).ok().map(|c| c.parent())
    }

    fn kind_of(&self, e: Entity) -> OwnerKind {
        self.kinds.get(e).map_or(OwnerKind::Other, |(cc, rb, model, scene)| kind(cc || rb, model || scene))
    }

    /// The character of the hitbox `e` (None: `e` is not a hitbox).
    pub fn character(&self, e: Entity) -> Option<Entity> {
        self.hitboxes.contains(e).then(|| character_root(e, |x| self.parent_of(x), |x| self.kind_of(x)))
    }

    /// The hitbox the collider `e` is (None: not a hitbox).
    pub fn hit(&self, e: Entity) -> Option<HitboxHit> {
        let hb = self.hitboxes.get(e).ok()?;
        Some(HitboxHit {
            hitbox: e,
            name: hb.name.clone(),
            damage_multiplier: hb.damage_multiplier,
            bone: self.parent_of(e),
            character: character_root(e, |x| self.parent_of(x), |x| self.kind_of(x)),
        })
    }
}

// ---------------------------------------------------------------------------
// Hitbox bodies
// ---------------------------------------------------------------------------

/// Play: a hitbox with a collider is its own kinematic body (never part of
/// the body above it), whose contacts with character controllers are
/// filtered out ([`HitboxPairs`]).
#[allow(clippy::type_complexity)]
fn apply_hitbox_bodies(
    mut commands: Commands,
    q: Query<(Entity, &Transform), (With<Hitbox>, With<Collider3d>, Without<HitboxBody>, Without<EditorOnly>)>,
) {
    for (e, t) in &q {
        commands.entity(e).insert((RigidBody::Kinematic, HitboxBody { local: *t }, ActiveCollisionHooks::FILTER_PAIRS));
    }
}

/// A `Hitbox` or its `Collider3d` removed while playing: no body any more.
#[allow(clippy::type_complexity)]
fn remove_unauthored_hitboxes(mut commands: Commands, q: Query<Entity, (With<HitboxBody>, Or<(Without<Hitbox>, Without<Collider3d>)>)>) {
    for e in &q {
        commands.entity(e).remove::<(HitboxBody, RagdollDriven, RigidBody, ActiveCollisionHooks, ColliderDensity)>();
    }
}

/// `PostUpdate`, after transform propagation: each hitbox's physics pose is
/// the pose that was drawn (the animation and the IK). Only hitboxes that
/// moved are written.
#[allow(clippy::type_complexity)]
pub fn follow_bones(mut q: Query<(&GlobalTransform, &mut Position, &mut Rotation), (With<HitboxBody>, Without<RagdollDriven>)>) {
    for (g, mut position, mut rotation) in &mut q {
        let (_, r, t) = g.to_scale_rotation_translation();
        if position.0.distance_squared(t) > FOLLOW_DISTANCE * FOLLOW_DISTANCE {
            position.0 = t;
        }
        if rotation.0.angle_between(r) > FOLLOW_ANGLE {
            rotation.0 = r;
        }
    }
}

/// After each physics step: hitboxes keep their place under their bones,
/// and a ragdoll's bones follow its bodies.
fn after_physics_step(world: &mut World) {
    let mut q = world.query::<(&HitboxBody, &mut Transform)>();
    for (hb, mut t) in q.iter_mut(world) {
        if *t != hb.local {
            *t = hb.local;
        }
    }
    drive_ragdoll_bones(world);
}

/// Each ragdoll part's bone takes the pose that puts its hitbox where its
/// body is (parents first, so a bone sees its parent's new pose).
pub fn drive_ragdoll_bones(world: &mut World) {
    let mut parts: Vec<(RagdollDriven, Transform, Vec3, Quat)> = world
        .query::<(&RagdollDriven, &HitboxBody, &Position, &Rotation)>()
        .iter(world)
        .map(|(d, hb, p, r)| (*d, hb.local, p.0, r.0))
        .collect();
    parts.sort_by_key(|p| p.0.depth);
    for (driven, local, position, rotation) in parts {
        let Some(bone_local) = world.get::<Transform>(driven.bone).copied() else { continue };
        let parent = world.get::<ChildOf>(driven.bone).map_or(GlobalTransform::IDENTITY, |c| ik::global_transform(world, c.parent()));
        let wanted = bone_local_for_body(&parent, &bone_local, &local, position, rotation);
        let moved = wanted.translation.distance_squared(bone_local.translation) > 1e-12 || wanted.rotation.angle_between(bone_local.rotation) > 1e-6;
        if moved && let Some(mut t) = world.get_mut::<Transform>(driven.bone) {
            t.translation = wanted.translation;
            t.rotation = wanted.rotation;
        }
    }
}

/// A bone's local transform (keeping its scale) that puts a child at
/// `child_local` under it at the world pose (`position`, `rotation`), the
/// bone's parent being at `parent`.
pub fn bone_local_for_body(parent: &GlobalTransform, bone_local: &Transform, child_local: &Transform, position: Vec3, rotation: Quat) -> Transform {
    let (parent_scale, _, _) = parent.to_scale_rotation_translation();
    let body_scale = parent_scale * bone_local.scale * child_local.scale;
    let body = Affine3A::from_scale_rotation_translation(body_scale, rotation, position);
    let bone_world = body * child_local.compute_affine().inverse();
    let (_, r, t) = (parent.affine().inverse() * bone_world).to_scale_rotation_translation();
    Transform { translation: t, rotation: r.normalize(), scale: bone_local.scale }
}

/// avian's collision hooks: no contacts between a hitbox and a character
/// controller's capsule (its own character's or another's).
#[derive(SystemParam)]
pub struct HitboxPairs<'w, 's> {
    hitboxes: Query<'w, 's, (), With<HitboxBody>>,
    controllers: Query<'w, 's, (), With<CharacterController3d>>,
}

impl CollisionHooks for HitboxPairs<'_, '_> {
    fn filter_pairs(&self, collider1: Entity, collider2: Entity, _commands: &mut Commands) -> bool {
        let crosses = |a: Entity, b: Entity| self.hitboxes.contains(a) && self.controllers.contains(b);
        !(crosses(collider1, collider2) || crosses(collider2, collider1))
    }
}

// ---------------------------------------------------------------------------
// Ragdolls
// ---------------------------------------------------------------------------

/// Play: every ragdoll starts animated.
fn start_ragdolls(mut commands: Commands, q: Query<Entity, (With<Ragdoll>, Without<RagdollState>, Without<EditorOnly>)>) {
    for e in &q {
        commands.entity(e).insert(RagdollState::Animated);
    }
}

/// The object with the [`Ragdoll`] a request on `e` means: `e`, else the
/// first below it, else the nearest above it.
pub fn ragdoll_owner(world: &World, e: Entity) -> Option<Entity> {
    if world.get::<Ragdoll>(e).is_some() {
        return Some(e);
    }
    let mut queue = std::collections::VecDeque::from([e]);
    let mut seen = 0;
    while let Some(c) = queue.pop_front() {
        seen += 1;
        if seen > 100_000 {
            break;
        }
        if world.get::<Ragdoll>(c).is_some() {
            return Some(c);
        }
        if let Some(children) = world.get::<Children>(c) {
            queue.extend(children.iter());
        }
    }
    let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
    for _ in 0..1024 {
        let c = cur?;
        if world.get::<Ragdoll>(c).is_some() {
            return Some(c);
        }
        cur = world.get::<ChildOf>(c).map(|p| p.parent());
    }
    None
}

/// The ragdoll requests: on or off, explicitly.
fn handle_ragdoll_requests(world: &mut World, mut cursor: Local<MessageCursor<RagdollRequest>>) {
    let Some(messages) = world.get_resource::<Messages<RagdollRequest>>() else { return };
    let requests: Vec<RagdollRequest> = cursor.read(messages).copied().collect();
    for r in requests {
        let Some(owner) = ragdoll_owner(world, r.entity) else {
            warn!("ragdoll request on {}: no Ragdoll on it, below or above it (Create Ragdoll first)", r.entity);
            continue;
        };
        let Some(state) = world.get::<RagdollState>(owner).copied() else {
            warn!("ragdoll request on {owner}: its ragdoll has not started (it starts with Play)");
            continue;
        };
        match state.transition(r.command) {
            RagdollTransition::TurnOn { impulse, point } => enable_ragdoll(world, owner, impulse, point),
            RagdollTransition::Push { impulse, point } => push_part(world, owner, impulse, point),
            RagdollTransition::TurnOff => disable_ragdoll(world, owner),
            RagdollTransition::Stay => {}
        }
    }
}

/// A ragdoll part found in the spawned model.
struct LivePart {
    path: String,
    bone: Entity,
    body: Entity,
    part: RagdollPart,
}

/// The ragdoll's parts as bones and hitbox bodies (parts whose bone or
/// hitbox is missing are left out, with a warning).
fn live_parts(world: &World, owner: Entity, ragdoll: &Ragdoll) -> Vec<LivePart> {
    let paths = bones::bone_paths(world, owner);
    let mut out = Vec::new();
    for part in &ragdoll.parts {
        let (path, bone) = match bones::find_bone(&paths, world, &part.bone) {
            Ok(found) => found,
            Err(err) => {
                warn!("ragdoll on {owner}: {err}; that part is left out");
                continue;
            }
        };
        let body = world.get::<Children>(bone).and_then(|c| c.iter().find(|h| world.get::<HitboxBody>(*h).is_some()));
        let Some(body) = body else {
            warn!("ragdoll on {owner}: bone '{path}' has no hitbox; that part is left out");
            continue;
        };
        out.push(LivePart { path, bone, body, part: part.clone() });
    }
    out
}

/// The part's body pose now (avian's).
fn body_pose(world: &World, body: Entity) -> (Vec3, Quat) {
    let p = world.get::<Position>(body).map_or(Vec3::ZERO, |p| p.0);
    let r = world.get::<Rotation>(body).map_or(Quat::IDENTITY, |r| r.0);
    (p, r)
}

/// The hinge of a bent limb: the axis it is bent about and the limits that
/// let it go from straight (`-bend`) to `max_bend` (radians), measured from
/// its pose now (the joint's zero). A straight limb bends about `sideways`
/// either way by half of `max_bend`.
pub fn hinge_from_pose(upper: Vec3, lower: Vec3, sideways: Vec3, max_bend: f32) -> (Vec3, f32, f32) {
    let bend = upper.angle_between(lower);
    match upper.cross(lower).try_normalize() {
        Some(axis) if bend > STRAIGHT_LIMB => (axis, -bend, (max_bend - bend).max(0.0)),
        _ => (sideways.try_normalize().unwrap_or(Vec3::X), -max_bend * 0.5, max_bend * 0.5),
    }
}

/// Animated -> Ragdoll ([`RagdollTransition::TurnOn`]).
fn enable_ragdoll(world: &mut World, owner: Entity, impulse: Vec3, point: Option<Vec3>) {
    let Some(ragdoll) = world.get::<Ragdoll>(owner).cloned() else { return };
    let parts = live_parts(world, owner, &ragdoll);
    if parts.is_empty() {
        warn!("ragdoll on {owner}: none of its parts has a hitbox in Play; it stays animated");
        return;
    }
    let sideways = ik::global_transform(world, owner).to_scale_rotation_translation().1 * Vec3::X;
    // Joints from the pose now (the bodies are still where the animation put them).
    for p in &parts {
        if p.part.parent.trim().is_empty() {
            continue;
        }
        let parent = parts.iter().find(|q| q.path == p.part.parent || bones::bone_name(&q.path) == p.part.parent.trim());
        let Some(parent) = parent else {
            warn!("ragdoll on {owner}: part '{}' hangs from '{}', which is not a part; it moves freely", p.path, p.part.parent);
            continue;
        };
        let anchor = world.get::<GlobalTransform>(p.bone).map_or(Vec3::ZERO, |g| g.translation());
        let (_, child_rot) = body_pose(world, p.body);
        let (_, parent_rot) = body_pose(world, parent.body);
        let dir = child_rot * Vec3::Y;
        let mut ec = world.spawn((Name::new("Ragdoll joint (play)"), EditorOnly, RagdollJointOf { owner }, JointCollisionDisabled));
        match p.part.joint {
            RagdollJoint::None => {
                ec.insert(SphericalJoint::new(parent.body, p.body).with_anchor(anchor));
            }
            RagdollJoint::Ball { swing, twist } => {
                ec.insert(
                    SphericalJoint::new(parent.body, p.body)
                        .with_anchor(anchor)
                        .with_basis(Quat::from_rotation_arc(Vec3::Y, dir))
                        .with_twist_axis(Vec3::Y)
                        .with_swing_limits(0.0, swing.abs().to_radians())
                        .with_twist_limits(-twist.abs().to_radians(), twist.abs().to_radians()),
                );
            }
            RagdollJoint::Hinge { max_bend } => {
                let (axis, lo, hi) = hinge_from_pose(parent_rot * Vec3::Y, dir, sideways, max_bend.abs().to_radians());
                ec.insert(
                    RevoluteJoint::new(parent.body, p.body)
                        .with_anchor(anchor)
                        .with_basis(Quat::IDENTITY)
                        .with_hinge_axis(axis)
                        .with_angle_limits(lo, hi),
                );
            }
        }
    }
    // The parts: dynamic, their mass by density, their bones off the animation.
    for p in &parts {
        let depth = p.path.matches('/').count();
        let animated_by = world.entity_mut(p.bone).take::<AnimatedBy>().map(|a| a.0);
        let volume = world.get::<ColliderMassProperties>(p.body).map(|m| m.mass).unwrap_or(0.0)
            / world.get::<ColliderDensity>(p.body).map_or(1.0, |d| d.0).max(1e-9);
        let mut ec = world.entity_mut(p.body);
        ec.insert((
            RigidBody::Dynamic,
            LinearVelocity(Vec3::ZERO),
            AngularVelocity(Vec3::ZERO),
            RagdollDriven { owner, bone: p.bone, depth, animated_by, mass: p.part.mass },
        ));
        if volume > 1e-9 && p.part.mass > 0.0 {
            ec.insert(ColliderDensity(p.part.mass / volume));
        }
    }
    world.entity_mut(owner).insert(RagdollState::Ragdoll);
    push_part(world, owner, impulse, point);
}

/// The impulse on the ragdoll part nearest to `point` (the root part
/// without a point), as an instant velocity change of that part.
fn push_part(world: &mut World, owner: Entity, impulse: Vec3, point: Option<Vec3>) {
    if impulse == Vec3::ZERO {
        return;
    }
    let parts: Vec<(Entity, usize, Vec3, f32)> = world
        .query::<(Entity, &RagdollDriven, &Position)>()
        .iter(world)
        .filter(|(_, d, _)| d.owner == owner)
        .map(|(e, d, p)| (e, d.depth, p.0, d.mass))
        .collect();
    let target = match point {
        Some(at) => parts.iter().min_by(|a, b| a.2.distance_squared(at).total_cmp(&b.2.distance_squared(at))),
        None => parts.iter().min_by_key(|p| p.1),
    };
    let Some(&(body, _, _, mass)) = target else { return };
    let mass = mass.max(1e-3);
    if let Some(mut v) = world.get_mut::<LinearVelocity>(body) {
        v.0 += impulse / mass;
    }
}

/// Ragdoll -> Animated ([`RagdollTransition::TurnOff`]).
fn disable_ragdoll(world: &mut World, owner: Entity) {
    let driven: Vec<(Entity, RagdollDriven)> =
        world.query::<(Entity, &RagdollDriven)>().iter(world).filter(|(_, d)| d.owner == owner).map(|(e, d)| (e, *d)).collect();
    for (body, d) in driven {
        world
            .entity_mut(body)
            .insert((RigidBody::Kinematic, LinearVelocity(Vec3::ZERO), AngularVelocity(Vec3::ZERO)))
            .remove::<(RagdollDriven, ColliderDensity)>();
        if let Some(player) = d.animated_by.filter(|p| world.get_entity(*p).is_ok())
            && let Ok(mut bone) = world.get_entity_mut(d.bone)
        {
            bone.insert(AnimatedBy(player));
        }
    }
    let joints: Vec<Entity> =
        world.query::<(Entity, &RagdollJointOf)>().iter(world).filter(|(_, j)| j.owner == owner).map(|(e, _)| e).collect();
    for j in joints {
        world.despawn(j);
    }
    world.entity_mut(owner).insert(RagdollState::Animated);
}

/// Stop: the joints ragdolls made go (they are not scene objects).
fn remove_ragdoll_joints(world: &mut World) {
    let built: Vec<Entity> = world.query_filtered::<Entity, With<RagdollJointOf>>().iter(world).collect();
    for e in built {
        world.despawn(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queries::{ColliderSet, QueryFilter, QueryLayers};
    use editor_runtime::project::GameSettings;

    #[test]
    fn a_hitbox_belongs_to_the_body_above_else_the_model() {
        let mut world = World::new();
        let player = world.spawn((Transform::default(), CharacterController3d::default())).id();
        let model = world.spawn((Transform::default(), GltfModel::default(), ChildOf(player))).id();
        let bone = world.spawn((Transform::default(), ChildOf(model))).id();
        let head = world.spawn((Transform::default(), Hitbox { name: "head".into(), damage_multiplier: 2.0 }, ChildOf(bone))).id();
        let hit = hitbox_hit(&world, head).unwrap();
        assert_eq!((hit.character, hit.bone, hit.name.as_str(), hit.damage_multiplier), (player, Some(bone), "head", 2.0));
        // A model on its own (no controller) is the character; a group above it is not.
        let group = world.spawn(Transform::default()).id();
        let fox = world.spawn((Transform::default(), GltfModel::default(), ChildOf(group))).id();
        let leg = world.spawn((Transform::default(), ChildOf(fox))).id();
        let shin = world.spawn((Transform::default(), Hitbox::default(), ChildOf(leg))).id();
        assert_eq!(hitbox_hit(&world, shin).unwrap().character, fox);
        // A loose hitbox is its own character; a plain collider is no hitbox.
        let loose = world.spawn((Transform::default(), Hitbox::default())).id();
        assert_eq!(hitbox_hit(&world, loose).unwrap().character, loose);
        assert!(hitbox_hit(&world, group).is_none());
    }

    /// A character (controller on Default) whose model has a head hitbox
    /// (Hitbox layer) at 1.6 m, built from authoring components (Edit mode).
    #[test]
    fn rays_report_the_hitbox_its_bone_and_its_character() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        let mut settings = GameSettings::default();
        settings.physics.layers.push("Hitbox".into());
        world.insert_resource(settings);
        let player = world.spawn((Transform::from_xyz(0.0, 0.0, 0.0), CharacterController3d::default())).id();
        let model = world.spawn((Transform::default(), GltfModel::default(), ChildOf(player))).id();
        let neck = world.spawn((Transform::from_xyz(0.0, 1.5, 0.0), ChildOf(model))).id();
        let head = world
            .spawn((
                Transform::from_xyz(0.0, 0.1, 0.0),
                Collider3d { shape: ColliderShape::Sphere { radius: 0.12 }, layer: "Hitbox".into(), ..default() },
                Hitbox { name: "head".into(), damage_multiplier: 2.0 },
                ChildOf(neck),
            ))
            .id();
        let set = ColliderSet::from_scene(&mut world, None);
        // A shot from the front on the Hitbox layer: the head, not the capsule.
        let hitboxes = QueryLayers::named(&world.resource::<GameSettings>().physics, &["Hitbox"]).unwrap();
        let hit = set.raycast(Vec3::new(0.0, 1.6, 5.0), Vec3::NEG_Z, 10.0, &QueryFilter::new().with_layers(hitboxes)).unwrap();
        assert_eq!(hit.entity, head);
        assert_eq!(hit.body, Some(player), "the hitbox's body is its character");
        let h = set.hitbox(head).unwrap();
        assert_eq!((h.name.as_str(), h.damage_multiplier, h.bone, h.character), ("head", 2.0, Some(neck), player));
        // Every layer: the controller's capsule is in front of the head.
        let first = set.raycast(Vec3::new(0.0, 1.6, 5.0), Vec3::NEG_Z, 10.0, &QueryFilter::new()).unwrap();
        assert_eq!(first.entity, player);
        assert!(set.hitbox(player).is_none());
        // Excluding the character passes through its hitboxes too.
        let me = QueryFilter::new().with_layers(hitboxes).excluding([player]);
        assert!(set.raycast(Vec3::new(0.0, 1.6, 5.0), Vec3::NEG_Z, 10.0, &me).is_none());
    }

    #[test]
    fn a_bone_takes_the_pose_that_puts_its_hitbox_on_its_body() {
        // A bone under a turned, scaled parent, its hitbox offset along it.
        let parent = GlobalTransform::from(Transform::from_xyz(1.0, 2.0, 0.0).with_rotation(Quat::from_rotation_y(0.5)).with_scale(Vec3::splat(2.0)));
        let bone_local = Transform::from_xyz(0.0, 1.0, 0.0);
        let child_local = Transform::from_xyz(0.0, 0.3, 0.0).with_rotation(Quat::from_rotation_x(0.2));
        // The body somewhere else, turned.
        let (position, rotation) = (Vec3::new(3.0, 1.0, -2.0), Quat::from_rotation_z(0.8));
        let solved = bone_local_for_body(&parent, &bone_local, &child_local, position, rotation);
        let child = parent.mul_transform(solved).mul_transform(child_local);
        let (_, r, t) = child.to_scale_rotation_translation();
        assert!(t.distance(position) < 1e-4, "{t} vs {position}");
        // (Component-wise: angle_between's acos near 1 is only good to ~1e-3 in f32.)
        assert!(r.abs_diff_eq(rotation, 1e-4) || r.abs_diff_eq(-rotation, 1e-4), "{r} vs {rotation}");
        assert_eq!(solved.scale, bone_local.scale);
    }

    #[test]
    fn a_hinge_bends_the_way_the_limb_is_bent() {
        // A thigh pointing down, the shin bent back 30 degrees.
        let upper = Vec3::NEG_Y;
        let lower = Quat::from_rotation_x(-30f32.to_radians()) * Vec3::NEG_Y;
        let (axis, lo, hi) = hinge_from_pose(upper, lower, Vec3::X, 140f32.to_radians());
        assert!((lo + 30f32.to_radians()).abs() < 1e-4 && (hi - 110f32.to_radians()).abs() < 1e-4, "{lo} {hi}");
        // Turning the shin about the axis by a positive angle bends it further.
        let more = Quat::from_axis_angle(axis, 0.3) * lower;
        assert!(upper.angle_between(more) > upper.angle_between(lower));
        // A straight leg: the sideways axis, either way.
        let (axis, lo, hi) = hinge_from_pose(upper, upper, Vec3::X, 1.0);
        assert_eq!((axis, lo, hi), (Vec3::X, -0.5, 0.5));
    }

    #[test]
    fn the_character_root_rule() {
        // 0 <- 1 (model) <- 2 (body) <- 3 (model) <- 4 hitbox: the body wins over both models.
        let parents = [None, Some(0u32), Some(1), Some(2), Some(3)];
        let kinds = [OwnerKind::Other, OwnerKind::Model, OwnerKind::Body, OwnerKind::Model, OwnerKind::Other];
        let e = |i: u32| Entity::from_raw_u32(i + 1).unwrap();
        let idx = |x: Entity| x.index_u32() as usize - 1;
        let parent_of = |x: Entity| parents[idx(x)].map(e);
        let kind_of = |x: Entity| kinds[idx(x)];
        assert_eq!(character_root(e(4), parent_of, kind_of), e(2));
        let kinds = [OwnerKind::Other, OwnerKind::Model, OwnerKind::Other, OwnerKind::Model, OwnerKind::Other];
        assert_eq!(character_root(e(4), parent_of, |x: Entity| kinds[idx(x)]), e(3), "the nearest model");
        let kinds = [OwnerKind::Other; 5];
        assert_eq!(character_root(e(4), parent_of, |x: Entity| kinds[idx(x)]), e(0), "the topmost object");
    }
}
