//! Hitboxes and ragdolls: Unity's child colliders on bones and its Ragdoll
//! Wizard.
//!
//! - A [`Hitbox`] is an object under a model's bone with a collider
//!   (`Collider3d` of the physics crate) and a name and damage multiplier
//!   that hits report ("head" 2x, "torso" 1x, "limb" 0.75x). In Play it is
//!   its own kinematic body that follows the animated pose (after the
//!   animation and the IK), never joins the character's body and never
//!   blocks or pushes character controllers (`editor_physics::hitbox`).
//! - [`create_hitboxes`] is the wizard's bone mapping: it picks the main bones
//!   (a humanoid's from its avatar; otherwise the bones named like a head,
//!   spine, hips, arms and legs, or the bones the caller lists) and sizes a
//!   capsule or box per bone from the bone lengths and the mesh bounds.
//! - A [`Ragdoll`] (on the model object, made by [`create_ragdoll`] from the
//!   hitboxes) lists the parts: each hitbox becomes a dynamic body tied to its
//!   parent part by a joint (a ball joint with swing and twist limits, a hinge
//!   for elbows and knees), the total mass split by the parts' volumes. It is
//!   off while animated ([`RagdollState::Animated`]) and turns on with an
//!   explicit [`RagdollRequest`] (scripts: `this.ragdoll(true)`).
//!
//! The physics crate registers the components and does the runtime part; it
//! fills [`HitboxHooks`] so the editor (which doesn't depend on it) can give
//! hitboxes their colliders and report hits.

use std::collections::{BTreeMap, HashMap};

use bevy::camera::primitives::Aabb;
use bevy::prelude::*;

use crate::components::{EditorOnly, GltfModel};
use crate::ik::{self, bones};
use crate::prefab_overrides::ModelNodeName;
use crate::retarget::{self, AnimationType, HumanBone, Skeleton};

/// The collision layer [`create_hitboxes`] puts hitboxes on by default
/// (Project Settings > Physics > Layers; the editor adds it when missing).
pub const HITBOX_LAYER: &str = "Hitbox";

/// The mass a ragdoll gets when none is given (kg, a grown-up).
pub const DEFAULT_TOTAL_MASS: f32 = 70.0;

// ---------------------------------------------------------------------------
// Components and messages
// ---------------------------------------------------------------------------

/// What part of a body a hitbox covers: its default name and damage
/// multiplier, and how its ragdoll part bends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HitboxRole {
    Head,
    Torso,
    Limb,
}

impl HitboxRole {
    /// The name hits report by default.
    pub fn name(self) -> &'static str {
        match self {
            HitboxRole::Head => "head",
            HitboxRole::Torso => "torso",
            HitboxRole::Limb => "limb",
        }
    }

    /// The damage multiplier a hitbox of this role starts with.
    pub fn default_multiplier(self) -> f32 {
        match self {
            HitboxRole::Head => 2.0,
            HitboxRole::Torso => 1.0,
            HitboxRole::Limb => 0.75,
        }
    }

    /// "head", "torso", "limb" (any case); None for other names.
    pub fn parse(name: &str) -> Option<HitboxRole> {
        match name.trim().to_ascii_lowercase().as_str() {
            "head" => Some(HitboxRole::Head),
            "torso" | "body" | "chest" | "pelvis" => Some(HitboxRole::Torso),
            "limb" | "arm" | "leg" => Some(HitboxRole::Limb),
            _ => None,
        }
    }
}

/// A hitbox: the collider on this object (a `Collider3d`, usually under a
/// bone) is a part of a character that hits report by `name`, with a damage
/// multiplier the game applies. Raycasts and the other queries report it
/// (scripts: `hit.hitbox`), with its bone (the object's parent) and its
/// character (the nearest object above with a character controller or rigid
/// body, else the model).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct Hitbox {
    /// What hits report: "head", "torso", "limb" or any name the game uses.
    pub name: String,
    /// Damage multiplier for hits on it (head 2, torso 1, limb 0.75 by default).
    pub damage_multiplier: f32,
}

impl Default for Hitbox {
    fn default() -> Self {
        Self { name: HitboxRole::Torso.name().into(), damage_multiplier: 1.0 }
    }
}

/// How a ragdoll part is tied to its parent part (Unity's Character Joint).
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum RagdollJoint {
    /// No joint: the root part (the pelvis), which carries the others.
    #[default]
    None,
    /// Turns any way within a cone of `swing` degrees, twisting about the
    /// bone at most `twist` degrees each way (shoulders, hips, neck, spine).
    Ball { swing: f32, twist: f32 },
    /// Bends about one axis, from straight up to `max_bend` degrees (elbows,
    /// knees). The axis is the one the limb is bent about when the ragdoll
    /// turns on.
    Hinge { max_bend: f32 },
}

/// One body of a [`Ragdoll`]: the hitbox under `bone`.
#[derive(Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct RagdollPart {
    /// The bone whose hitbox is this part's body (its path in the model).
    #[reflect(@crate::AssetField::Bone)]
    pub bone: String,
    /// The part it hangs from (its bone's path); empty = the root part.
    #[reflect(@crate::AssetField::Bone)]
    pub parent: String,
    /// Its mass in kg.
    pub mass: f32,
    pub joint: RagdollJoint,
}

/// Unity's ragdoll, on a model object: its hitboxes become dynamic bodies
/// tied by joints when a [`RagdollRequest`] turns it on (scripts:
/// `this.ragdoll(true)`); until then they follow the animation.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Ragdoll {
    /// The mass the parts share (kg).
    pub total_mass: f32,
    pub parts: Vec<RagdollPart>,
}

impl Default for Ragdoll {
    fn default() -> Self {
        Self { total_mass: DEFAULT_TOTAL_MASS, parts: Vec::new() }
    }
}

/// Whether a [`Ragdoll`] is following the animation or physics (runtime:
/// set when Play starts, changed only by a [`RagdollRequest`]).
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Component, Debug, Clone)]
pub enum RagdollState {
    /// The parts are kinematic and follow the animated pose.
    Animated,
    /// The parts are dynamic bodies; the animation no longer moves their bones.
    Ragdoll,
}

/// What a [`RagdollCommand`] does to a ragdoll in a [`RagdollState`] (the
/// ragdoll's transitions, all in [`RagdollState::transition`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RagdollTransition {
    /// Animated -> Ragdoll, then the impulse.
    TurnOn { impulse: Vec3, point: Option<Vec3> },
    /// A ragdoll already: only the impulse.
    Push { impulse: Vec3, point: Option<Vec3> },
    /// Ragdoll -> Animated.
    TurnOff,
    /// Animated already: nothing to do.
    Stay,
}

impl RagdollState {
    /// What `command` does in this state.
    pub fn transition(self, command: RagdollCommand) -> RagdollTransition {
        match (self, command) {
            (RagdollState::Animated, RagdollCommand::Enable { impulse, point }) => RagdollTransition::TurnOn { impulse, point },
            (RagdollState::Ragdoll, RagdollCommand::Enable { impulse, point }) => RagdollTransition::Push { impulse, point },
            (RagdollState::Ragdoll, RagdollCommand::Disable) => RagdollTransition::TurnOff,
            (RagdollState::Animated, RagdollCommand::Disable) => RagdollTransition::Stay,
        }
    }
}

/// What a [`RagdollRequest`] asks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RagdollCommand {
    /// Physics takes the parts: the Animator stops moving their bones. The
    /// `impulse` (N s, world space) hits the part nearest to `point` (the
    /// root part without a point). On a ragdoll that is on already, only
    /// the impulse is applied.
    Enable { impulse: Vec3, point: Option<Vec3> },
    /// The animation takes the bones back; the parts are kinematic again.
    Disable,
}

/// Turn a ragdoll on or off. `entity` is the model object with the
/// [`Ragdoll`], or an object above it (the character) or below it.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct RagdollRequest {
    pub entity: Entity,
    pub command: RagdollCommand,
}

/// What a query hit when it hit a hitbox.
#[derive(Clone, Debug, PartialEq)]
pub struct HitboxHit {
    /// The hitbox object (the collider).
    pub hitbox: Entity,
    pub name: String,
    pub damage_multiplier: f32,
    /// The bone it rides on (its parent).
    pub bone: Option<Entity>,
    /// The character: the nearest object above with a character controller
    /// or rigid body, else the model object.
    pub character: Entity,
}

/// A collider shape [`create_hitboxes`] gives a hitbox (local units, before
/// the bone's scale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HitboxShape {
    /// Along local Y; `length` is the straight middle part (as `Collider3d`'s).
    Capsule { radius: f32, length: f32 },
    Box { size: Vec3 },
}

impl HitboxShape {
    pub fn volume(&self) -> f32 {
        match *self {
            HitboxShape::Capsule { radius, length } => {
                std::f32::consts::PI * radius * radius * length + 4.0 / 3.0 * std::f32::consts::PI * radius.powi(3)
            }
            HitboxShape::Box { size } => size.x.abs() * size.y.abs() * size.z.abs(),
        }
    }
}

/// What the physics crate does for the editor's hitbox tools.
#[derive(Clone, Copy)]
pub struct HitboxFns {
    /// Give `e` a collider of this shape on this layer (a `Collider3d`).
    pub add_collider: fn(&mut World, Entity, &HitboxShape, &str),
    /// The hitbox the collider `e` is, with its bone and character.
    pub hit: fn(&World, Entity) -> Option<HitboxHit>,
    /// The volume of `e`'s collider in its own units (None: no simple shape).
    pub volume: fn(&World, Entity) -> Option<f32>,
}

/// Registered by `editor_physics`; without it hitboxes can't be made.
#[derive(Resource, Default, Clone, Copy)]
pub struct HitboxHooks {
    pub physics: Option<HitboxFns>,
}

// ---------------------------------------------------------------------------
// Geometry (pure)
// ---------------------------------------------------------------------------

/// The average of a transform's scale (hitboxes assume a uniform one).
pub fn mean_scale(g: &GlobalTransform) -> f32 {
    let (s, _, _) = g.to_scale_rotation_translation();
    ((s.x.abs() + s.y.abs() + s.z.abs()) / 3.0).max(1e-6)
}

/// A child's local transform under `bone` (world pose) for a world center and rotation.
fn local_under(bone: &GlobalTransform, center: Vec3, rotation: Quat) -> Transform {
    let (_, bone_rotation, _) = bone.to_scale_rotation_translation();
    Transform {
        translation: bone.affine().inverse().transform_point3(center),
        rotation: (bone_rotation.inverse() * rotation).normalize(),
        scale: Vec3::ONE,
    }
}

/// The unit direction from `a` to `b`, or `fallback` when they meet.
fn direction(a: Vec3, b: Vec3, fallback: Vec3) -> Vec3 {
    (b - a).try_normalize().unwrap_or(fallback)
}

/// A capsule covering the segment `a`..`b` (world) with radius `radius`
/// (world units), as a child of a bone whose world pose is `bone`: its local
/// transform (capsule axis = local Y) and its shape in the bone's units.
pub fn capsule_on_bone(bone: &GlobalTransform, a: Vec3, b: Vec3, radius: f32) -> (Transform, HitboxShape) {
    let s = mean_scale(bone);
    let (_, bone_rotation, _) = bone.to_scale_rotation_translation();
    let dir = direction(a, b, bone_rotation * Vec3::Y);
    let r = radius.max(1e-4);
    let middle = (a.distance(b) - 2.0 * r).max(0.0);
    let local = local_under(bone, (a + b) * 0.5, Quat::from_rotation_arc(Vec3::Y, dir));
    (local, HitboxShape::Capsule { radius: r / s, length: middle / s })
}

/// A box from `a` to `b` (world, its local Y), `width` across along `side`
/// (made square to the segment) and `depth` front to back, as a child of a
/// bone whose world pose is `bone`.
pub fn box_on_bone(bone: &GlobalTransform, a: Vec3, b: Vec3, side: Vec3, width: f32, depth: f32) -> (Transform, HitboxShape) {
    let s = mean_scale(bone);
    let (_, bone_rotation, _) = bone.to_scale_rotation_translation();
    let y = direction(a, b, bone_rotation * Vec3::Y);
    let x = (side - y * side.dot(y)).try_normalize().unwrap_or_else(|| y.any_orthonormal_vector());
    let z = x.cross(y);
    let rotation = Quat::from_mat3(&Mat3::from_cols(x, y, z)).normalize();
    let local = local_under(bone, (a + b) * 0.5, rotation);
    let size = Vec3::new(width.max(1e-4), a.distance(b).max(1e-4), depth.max(1e-4)) / s;
    (local, HitboxShape::Box { size })
}

/// A part's radius from its segment length (world units), at most
/// `max_radius` (half the body's narrowest width, from the mesh bounds).
pub fn radius_for(role: HitboxRole, length: f32, max_radius: Option<f32>) -> f32 {
    let r = match role {
        HitboxRole::Head => 0.5 * length,
        HitboxRole::Torso => 0.45 * length,
        HitboxRole::Limb => 0.22 * length,
    };
    let r = max_radius.map_or(r, |m| r.min(m));
    r.max(length * 0.05).max(1e-4)
}

/// The largest radius the mesh bounds allow: half the narrower of the
/// bounds' width and depth.
pub fn max_radius_of(bounds: Option<(Vec3, Vec3)>) -> Option<f32> {
    let (lo, hi) = bounds?;
    let size = hi - lo;
    let m = size.x.min(size.z) * 0.5;
    (m > 1e-6).then_some(m)
}

/// The total mass shared by volume (a part with no volume gets an even share
/// of what a unit volume would).
pub fn split_mass(total: f32, volumes: &[f32]) -> Vec<f32> {
    let vols: Vec<f32> = volumes.iter().map(|v| if v.is_finite() && *v > 0.0 { *v } else { 0.0 }).collect();
    let sum: f32 = vols.iter().sum();
    if sum <= 0.0 {
        let n = volumes.len().max(1) as f32;
        return volumes.iter().map(|_| total / n).collect();
    }
    vols.iter().map(|v| total * v / sum).collect()
}

/// The joint a part gets from its role and its parent part's role (None: the root).
pub fn joint_for(role: HitboxRole, parent: Option<HitboxRole>) -> RagdollJoint {
    match (role, parent) {
        (_, None) => RagdollJoint::None,
        (HitboxRole::Head, Some(_)) => RagdollJoint::Ball { swing: 40.0, twist: 30.0 },
        (HitboxRole::Torso, Some(_)) => RagdollJoint::Ball { swing: 25.0, twist: 20.0 },
        // An elbow or knee: the parent part is the upper arm or thigh.
        (HitboxRole::Limb, Some(HitboxRole::Limb)) => RagdollJoint::Hinge { max_bend: 140.0 },
        (HitboxRole::Limb, Some(_)) => RagdollJoint::Ball { swing: 70.0, twist: 35.0 },
    }
}

// ---------------------------------------------------------------------------
// Picking bones (pure, over a skeleton view)
// ---------------------------------------------------------------------------

/// One bone of a spawned model, for planning.
#[derive(Clone, Debug)]
pub struct BoneNode {
    /// Its path in the model ("Armature/Hips/Spine").
    pub path: String,
    /// Its name in the model file.
    pub name: String,
    pub parent: Option<usize>,
    /// Its world pose now.
    pub world: GlobalTransform,
}

/// A model's bones (parents before children).
#[derive(Clone, Debug, Default)]
pub struct BoneTree {
    pub nodes: Vec<BoneNode>,
}

impl BoneTree {
    pub fn pos(&self, i: usize) -> Vec3 {
        self.nodes[i].world.translation()
    }

    pub fn children(&self, i: usize) -> Vec<usize> {
        (0..self.nodes.len()).filter(|c| self.nodes[*c].parent == Some(i)).collect()
    }

    /// Whether `i` is below `ancestor`, and how many levels.
    pub fn levels_below(&self, ancestor: usize, i: usize) -> Option<usize> {
        let mut cur = self.nodes[i].parent;
        let mut n = 1;
        while let Some(c) = cur {
            if c == ancestor {
                return Some(n);
            }
            n += 1;
            cur = self.nodes[c].parent;
        }
        None
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.path == path)
    }

    fn subtree_size(&self, i: usize) -> usize {
        (0..self.nodes.len()).filter(|c| self.levels_below(i, *c).is_some()).count()
    }

    /// The direction the bone points: from its parent to it.
    fn incoming(&self, i: usize) -> Option<Vec3> {
        let p = self.nodes[i].parent?;
        (self.pos(i) - self.pos(p)).try_normalize()
    }

    /// The node names as a `retarget::Skeleton` (for the humanoid avatar).
    pub fn skeleton(&self) -> Skeleton {
        let mut sk = Skeleton::default();
        for n in &self.nodes {
            sk.add(&n.name, n.parent, Transform::IDENTITY);
        }
        sk
    }
}

/// What a bone's name says it is: a head, part of the torso, a limb, or
/// none of the main bones (hands, feet, fingers, tails, ends, helpers).
pub fn role_by_name(name: &str) -> Option<HitboxRole> {
    let n = name.rsplit([':', '|']).next().unwrap_or(name).to_ascii_lowercase();
    // Helper and end bones, hands, feet, tails and face parts are not hit parts.
    let helper = ["armature", "twist", "pole", "target", "ctrl", "helper", "socket", "finger", "thumb", "hand", "foot", "paw", "hoof", "tail", "root"];
    if helper.iter().any(|w| n.contains(w)) {
        return None;
    }
    // Short words only at the edge of a name part (after a side prefix), not
    // inside a word: "forearm" and "RearLeg" hold "ear", "spike" holds "ik".
    // End-bone words at either end ("HeadTop", "UpperArmRoll"), face and IK
    // words at the start ("LeftEye", "Toe_Base", "IK_Foot").
    let end_words = ["end", "nub", "tip", "top", "roll"];
    let start_words = ["ik", "toe", "eye", "jaw", "ear"];
    let parts = n.split(|c: char| !c.is_ascii_alphanumeric()).filter(|p| !p.is_empty());
    let unsided = |p: &str| p.strip_prefix("left").or_else(|| p.strip_prefix("right")).unwrap_or(p).to_string();
    if parts.map(unsided).any(|p| {
        end_words.iter().any(|w| p.starts_with(w) || p.ends_with(w)) || start_words.iter().any(|w| p.starts_with(w))
    }) {
        return None;
    }
    if n.contains("head") {
        return Some(HitboxRole::Head);
    }
    if ["spine", "pelvis", "chest", "torso", "hips"].iter().any(|w| n.contains(w)) || n == "hip" || n.ends_with("_hip") || n.contains("_hip_") || n.starts_with("hip_") {
        return Some(HitboxRole::Torso);
    }
    if ["arm", "leg", "thigh", "calf", "shin", "upleg"].iter().any(|w| n.contains(w)) {
        return Some(HitboxRole::Limb);
    }
    None
}

/// The bones named like a head, the torso and the limbs (a model without
/// a humanoid avatar).
pub fn suggest_by_name(tree: &BoneTree) -> Vec<(usize, HitboxRole)> {
    tree.nodes.iter().enumerate().filter_map(|(i, n)| role_by_name(&n.name).map(|r| (i, r))).collect()
}

/// Where a picked bone's part ends: the nearest picked bone of the same
/// role below it; else the child most in line with the bone (the one with
/// the most bones below it when the bone has no parent); else the bone
/// carried on along its own direction by most of its length.
pub fn segment_end(tree: &BoneTree, i: usize, role: HitboxRole, picked: &[(usize, HitboxRole)]) -> Vec3 {
    let a = tree.pos(i);
    let incoming = tree.incoming(i);
    let along = |c: usize| incoming.map_or(0.0, |d| direction(a, tree.pos(c), Vec3::ZERO).dot(d));
    let below: Vec<(usize, usize)> = picked
        .iter()
        .filter(|(p, r)| *r == role && *p != i)
        .filter_map(|(p, _)| tree.levels_below(i, *p).map(|l| (*p, l)))
        .collect();
    if let Some(min) = below.iter().map(|(_, l)| *l).min() {
        let nearest = below.iter().filter(|(_, l)| *l == min).max_by(|x, y| along(x.0).total_cmp(&along(y.0)));
        if let Some((p, _)) = nearest
            && tree.pos(*p).distance(a) > 1e-6
        {
            return tree.pos(*p);
        }
    }
    let children: Vec<usize> = tree.children(i).into_iter().filter(|c| tree.pos(*c).distance(a) > 1e-6).collect();
    let best = if incoming.is_some() {
        children.iter().copied().max_by(|x, y| along(*x).total_cmp(&along(*y)))
    } else {
        children.iter().copied().max_by_key(|c| tree.subtree_size(*c))
    };
    if let Some(c) = best {
        return tree.pos(c);
    }
    // A leaf (a head without an end bone): on along the bone by 80% of its length.
    match tree.nodes[i].parent {
        Some(p) if tree.pos(p).distance(a) > 1e-6 => a + (a - tree.pos(p)) * 0.8,
        _ => a + Vec3::Y * 0.1,
    }
}

/// One hitbox to make.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedHitbox {
    /// The bone (an index into the [`BoneTree`]).
    pub node: usize,
    /// The object's name ("Hitbox Head").
    pub label: String,
    pub role: HitboxRole,
    pub name: String,
    pub damage_multiplier: f32,
    pub local: Transform,
    pub shape: HitboxShape,
}

fn planned(node: usize, label: String, role: HitboxRole, fit: (Transform, HitboxShape)) -> PlannedHitbox {
    PlannedHitbox { node, label, role, name: role.name().into(), damage_multiplier: role.default_multiplier(), local: fit.0, shape: fit.1 }
}

/// A capsule per picked bone, each from the bone to its [`segment_end`].
pub fn plan_generic(tree: &BoneTree, picked: &[(usize, HitboxRole)], bounds: Option<(Vec3, Vec3)>) -> Vec<PlannedHitbox> {
    let max_r = max_radius_of(bounds);
    picked
        .iter()
        .map(|&(i, role)| {
            let a = tree.pos(i);
            let b = segment_end(tree, i, role, picked);
            let r = radius_for(role, a.distance(b), max_r);
            let label = format!("Hitbox {}", tree.nodes[i].name);
            planned(i, label, role, capsule_on_bone(&tree.nodes[i].world, a, b, r))
        })
        .collect()
}

/// Unity's Ragdoll Wizard bones of a humanoid: a box on the pelvis and the
/// chest, a capsule on the head and on each upper / lower arm and leg (11
/// parts). `avatar` maps human bones to tree nodes; None when it lacks the
/// hips, the head or a leg.
pub fn plan_humanoid(tree: &BoneTree, avatar: &BTreeMap<HumanBone, usize>, bounds: Option<(Vec3, Vec3)>) -> Option<Vec<PlannedHitbox>> {
    use HumanBone as H;
    let get = |b: H| avatar.get(&b).copied();
    let hips = get(H::Hips)?;
    let head = get(H::Head)?;
    let (l_leg, r_leg) = (get(H::LeftUpperLeg)?, get(H::RightUpperLeg)?);
    let max_r = max_radius_of(bounds);
    let pos = |i: usize| tree.pos(i);
    let mut out = Vec::new();
    // The torso: pelvis from the hip joints to the spine, chest from the spine to the neck.
    let spine = get(H::Spine).or(get(H::Chest)).filter(|s| tree.levels_below(hips, *s).is_some());
    let neck = get(H::Neck).unwrap_or(head);
    let side = pos(r_leg) - pos(l_leg);
    let hip_width = side.length().max(1e-3);
    let pelvis_top = spine.map(pos).unwrap_or_else(|| pos(hips) + (pos(neck) - pos(hips)) * 0.3);
    let pelvis_bottom = (pos(l_leg) + pos(r_leg)) * 0.5;
    // At least as tall as half its width (the hip joints often sit level with the hips bone).
    let up = direction(pelvis_bottom, pelvis_top, Vec3::Y);
    let pelvis_bottom = if pelvis_bottom.distance(pelvis_top) < hip_width * 0.5 { pelvis_top - up * hip_width * 0.5 } else { pelvis_bottom };
    let width = hip_width * 1.7;
    let depth = max_r.map_or(width * 0.6, |m| (width * 0.6).min(m * 2.0));
    out.push(planned(hips, "Hitbox Pelvis".into(), HitboxRole::Torso, box_on_bone(&tree.nodes[hips].world, pelvis_bottom, pelvis_top, side, width, depth)));
    if let Some(spine) = spine {
        let chest_bone = get(H::Chest).filter(|c| tree.levels_below(spine, *c).is_some()).unwrap_or(spine);
        let shoulders = match (get(H::LeftUpperArm), get(H::RightUpperArm)) {
            (Some(l), Some(r)) => pos(r) - pos(l),
            _ => side * 2.0,
        };
        let width = shoulders.length().max(hip_width) * 1.1;
        let depth = max_r.map_or(width * 0.55, |m| (width * 0.55).min(m * 2.0));
        out.push(planned(chest_bone, "Hitbox Chest".into(), HitboxRole::Torso, box_on_bone(&tree.nodes[chest_bone].world, pos(spine), pos(neck), shoulders, width, depth)));
    }
    // The head: to its end bone, or on along the neck.
    let head_end = match tree.children(head).into_iter().max_by(|x, y| pos(*x).distance(pos(head)).total_cmp(&pos(*y).distance(pos(head)))) {
        Some(c) if pos(c).distance(pos(head)) > 1e-6 => pos(c),
        _ => pos(head) + (pos(head) - pos(neck)) * 1.5,
    };
    let head_len = pos(head).distance(head_end).max(1e-3);
    out.push(planned(head, "Hitbox Head".into(), HitboxRole::Head, capsule_on_bone(&tree.nodes[head].world, pos(head), head_end, radius_for(HitboxRole::Head, head_len, max_r))));
    // The limbs: upper part to the joint below, lower part on to the hand or foot.
    let limbs = [
        (H::LeftUpperArm, H::LeftLowerArm, 1.0f32),
        (H::LeftLowerArm, H::LeftHand, 1.25),
        (H::RightUpperArm, H::RightLowerArm, 1.0),
        (H::RightLowerArm, H::RightHand, 1.25),
        (H::LeftUpperLeg, H::LeftLowerLeg, 1.0),
        (H::LeftLowerLeg, H::LeftFoot, 1.05),
        (H::RightUpperLeg, H::RightLowerLeg, 1.0),
        (H::RightLowerLeg, H::RightFoot, 1.05),
    ];
    for (bone, end, stretch) in limbs {
        let (Some(i), Some(j)) = (get(bone), get(end)) else { continue };
        let a = pos(i);
        let b = a + (pos(j) - a) * stretch;
        let r = radius_for(HitboxRole::Limb, a.distance(pos(j)), max_r);
        let label = format!("Hitbox {}", bone.label());
        out.push(planned(i, label, HitboxRole::Limb, capsule_on_bone(&tree.nodes[i].world, a, b, r)));
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// In the world
// ---------------------------------------------------------------------------

/// The model object for `e`: `e` itself when it shows a model, the model it
/// is part of, else the first model below it (a character's).
pub fn model_for(world: &World, e: Entity) -> Option<Entity> {
    if let Some(m) = bones::model_of(world, e) {
        return Some(m);
    }
    let mut stack = vec![e];
    let mut seen = 0;
    while let Some(c) = stack.pop() {
        seen += 1;
        if seen > 100_000 {
            break;
        }
        if world.get::<GltfModel>(c).is_some() {
            return Some(c);
        }
        if let Some(children) = world.get::<Children>(c) {
            stack.extend(children.iter().rev());
        }
    }
    None
}

/// The spawned model's bones as a [`BoneTree`] and their entities (empty
/// while it has not spawned).
pub fn bone_tree(world: &World, model: Entity) -> (BoneTree, Vec<Entity>) {
    let mut paths = bones::bone_paths(world, model);
    // Hitbox objects under the bones (and anything under them) are no bones.
    let hitboxes: Vec<String> = paths.iter().filter(|(_, e)| world.get::<Hitbox>(*e).is_some()).map(|(p, _)| format!("{p}/")).collect();
    paths.retain(|(p, e)| world.get::<Hitbox>(*e).is_none() && !hitboxes.iter().any(|h| p.starts_with(h.as_str())));
    let index: HashMap<&str, usize> = paths.iter().enumerate().map(|(i, (p, _))| (p.as_str(), i)).collect();
    let mut tree = BoneTree::default();
    let mut entities = Vec::with_capacity(paths.len());
    for (path, e) in &paths {
        let parent = bones::ancestor_path(path, 1).and_then(|p| index.get(p.as_str()).copied());
        let name = world
            .get::<ModelNodeName>(*e)
            .map(|n| n.0.clone())
            .or_else(|| world.get::<Name>(*e).map(|n| n.as_str().to_string()))
            .unwrap_or_else(|| bones::bone_name(path).to_string());
        tree.nodes.push(BoneNode { path: path.clone(), name, parent, world: ik::global_transform(world, *e) });
        entities.push(*e);
    }
    (tree, entities)
}

/// The world box around the model's meshes (None until they have bounds).
pub fn model_bounds(world: &World, model: Entity) -> Option<(Vec3, Vec3)> {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    let mut found = false;
    let mut stack = vec![model];
    while let Some(e) = stack.pop() {
        if world.get::<EditorOnly>(e).is_some() || world.get::<Hitbox>(e).is_some() {
            continue;
        }
        if let (Some(aabb), true) = (world.get::<Aabb>(e), world.get::<Mesh3d>(e).is_some()) {
            let g = ik::global_transform(world, e);
            let (c, h) = (Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
            for k in 0..8 {
                let sign = Vec3::new(if k & 1 == 0 { -1.0 } else { 1.0 }, if k & 2 == 0 { -1.0 } else { 1.0 }, if k & 4 == 0 { -1.0 } else { 1.0 });
                let p = g.transform_point(c + h * sign);
                lo = lo.min(p);
                hi = hi.max(p);
            }
            found = true;
        }
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
    }
    found.then_some((lo, hi))
}

/// The humanoid avatar of a model, as tree nodes: its rig settings' bone map
/// when it is set to Humanoid with one, else found from the bone names.
pub fn humanoid_avatar(world: &World, model: Entity, tree: &BoneTree) -> BTreeMap<HumanBone, usize> {
    let sk = tree.skeleton();
    let assets = world.get_resource::<retarget::ModelAssetsDir>().map(|d| d.0.clone());
    let rig = world
        .get::<GltfModel>(model)
        .and_then(|m| retarget::read_rig(assets.as_deref(), &m.path).ok())
        .filter(|r| r.animation_type == AnimationType::Humanoid && !r.human_bones.is_empty());
    let names = match rig {
        Some(r) => r.human_bones,
        None => retarget::auto_avatar(&sk),
    };
    names.into_iter().filter_map(|(b, name)| sk.find(name.trim()).map(|i| (b, i))).collect()
}

/// The hitboxes of a model: objects with a [`Hitbox`] somewhere below it.
pub fn hitboxes_of(world: &World, model: Entity) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack = vec![model];
    while let Some(e) = stack.pop() {
        if out.len() > 10_000 {
            break;
        }
        if e != model && world.get::<Hitbox>(e).is_some() {
            out.push(e);
        }
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
    }
    out
}

/// A bone the caller picked for [`create_hitboxes`], with optional overrides.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoneChoice {
    /// A path in the model or a unique bone name.
    pub bone: String,
    /// The name hits report (default from the bone's name: head, torso or limb).
    pub name: Option<String>,
    pub damage_multiplier: Option<f32>,
}

/// What [`create_hitboxes`] made.
#[derive(Clone, Debug, PartialEq)]
pub struct CreatedHitboxes {
    pub model: Entity,
    /// The new hitbox objects, each with its bone path.
    pub hitboxes: Vec<(Entity, String)>,
    /// The bones were picked from the model's humanoid avatar.
    pub humanoid: bool,
    /// Hitboxes the model had before (replaced).
    pub replaced: usize,
}

/// The bones [`create_hitboxes`] picks when none are given: a humanoid's
/// wizard bones, else the bones named like a head, torso or limb. Returns
/// their paths and whether they came from the avatar.
pub fn suggested_bones(world: &World, model: Entity) -> (Vec<String>, bool) {
    let (tree, _) = bone_tree(world, model);
    let avatar = humanoid_avatar(world, model, &tree);
    if let Some(plan) = plan_humanoid(&tree, &avatar, None) {
        return (plan.iter().map(|p| tree.nodes[p.node].path.clone()).collect(), true);
    }
    (suggest_by_name(&tree).into_iter().map(|(i, _)| tree.nodes[i].path.clone()).collect(), false)
}

/// Unity's Ragdoll Wizard bone mapping: a hitbox object under each main bone
/// of the model `e` names (or the model's character), sized from the bone
/// lengths and the mesh bounds, with a collider on `layer`. `bones`: the
/// bones to use (else a humanoid's avatar bones, else bones named like a
/// head, torso or limb). Hitboxes the model had are replaced. The model
/// must have spawned.
pub fn create_hitboxes(world: &mut World, e: Entity, bones_wanted: Option<&[BoneChoice]>, layer: &str) -> Result<CreatedHitboxes, String> {
    let hooks = world
        .get_resource::<HitboxHooks>()
        .and_then(|h| h.physics)
        .ok_or("hitboxes need the physics plugin (Collider3d)")?;
    let model = model_for(world, e).ok_or("not a model object (a GltfModel) or an object above or below one")?;
    let (tree, entities) = bone_tree(world, model);
    if tree.nodes.is_empty() {
        return Err("the model is still loading (its bones have not spawned): try again".into());
    }
    let bounds = model_bounds(world, model);
    let (plan, humanoid) = match bones_wanted.filter(|b| !b.is_empty()) {
        Some(list) => {
            let paths = bones::bone_paths(world, model);
            let mut picked: Vec<(usize, HitboxRole)> = Vec::new();
            let mut overrides: Vec<&BoneChoice> = Vec::new();
            for choice in list {
                let (path, _) = bones::find_bone(&paths, world, &choice.bone)?;
                let i = tree.find(&path).ok_or_else(|| format!("bone '{path}' is not in the model"))?;
                if picked.iter().any(|(p, _)| *p == i) {
                    continue;
                }
                let role = choice
                    .name
                    .as_deref()
                    .and_then(HitboxRole::parse)
                    .or_else(|| role_by_name(&tree.nodes[i].name))
                    .unwrap_or(HitboxRole::Limb);
                picked.push((i, role));
                overrides.push(choice);
            }
            let mut plan = plan_generic(&tree, &picked, bounds);
            for (p, choice) in plan.iter_mut().zip(overrides) {
                if let Some(n) = choice.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                    p.name = n.to_string();
                    p.damage_multiplier = HitboxRole::parse(n).map_or(1.0, HitboxRole::default_multiplier);
                }
                if let Some(m) = choice.damage_multiplier {
                    p.damage_multiplier = m;
                }
            }
            (plan, false)
        }
        None => {
            let avatar = humanoid_avatar(world, model, &tree);
            match plan_humanoid(&tree, &avatar, bounds) {
                Some(plan) => (plan, true),
                None => {
                    let picked = suggest_by_name(&tree);
                    if picked.is_empty() {
                        return Err("no bones named like a head, spine, hips, arms or legs, and no humanoid avatar: pass the bones to use".into());
                    }
                    (plan_generic(&tree, &picked, bounds), false)
                }
            }
        }
    };
    let old = hitboxes_of(world, model);
    let replaced = old.len();
    for h in old {
        if let Ok(ec) = world.get_entity_mut(h) {
            ec.despawn();
        }
    }
    let mut made = Vec::with_capacity(plan.len());
    for p in plan {
        let bone = entities[p.node];
        let hitbox = world
            .spawn((
                Name::new(p.label.clone()),
                p.local,
                Visibility::default(),
                Hitbox { name: p.name.clone(), damage_multiplier: p.damage_multiplier },
                ChildOf(bone),
            ))
            .id();
        (hooks.add_collider)(world, hitbox, &p.shape, layer);
        made.push((hitbox, tree.nodes[p.node].path.clone()));
    }
    Ok(CreatedHitboxes { model, hitboxes: made, humanoid, replaced })
}

/// The ragdoll of a model from its hitboxes (Unity's Ragdoll Wizard after the
/// bone mapping): each hitbox under a bone of the model is a part, its parent
/// the nearest part above it, `total_mass` split by the parts' volumes, the
/// joints from their roles ([`joint_for`]). Put on the model object
/// (replacing one it had). Needs hitboxes first.
pub fn create_ragdoll(world: &mut World, e: Entity, total_mass: f32) -> Result<(Entity, Ragdoll), String> {
    let hooks = world.get_resource::<HitboxHooks>().and_then(|h| h.physics).ok_or("ragdolls need the physics plugin")?;
    let model = model_for(world, e).ok_or("not a model object (a GltfModel) or an object above or below one")?;
    let paths = bones::bone_paths(world, model);
    if paths.is_empty() {
        return Err("the model is still loading (its bones have not spawned): try again".into());
    }
    // One part per bone with a hitbox directly under it.
    let mut parts: Vec<(String, HitboxRole, f32)> = Vec::new();
    for (path, bone) in &paths {
        let Some(children) = world.get::<Children>(*bone) else { continue };
        let Some(h) = children.iter().find(|c| world.get::<Hitbox>(*c).is_some()) else { continue };
        let hb = world.get::<Hitbox>(h).cloned().unwrap_or_default();
        let role = HitboxRole::parse(&hb.name).or_else(|| role_by_name(bones::bone_name(path))).unwrap_or(HitboxRole::Limb);
        let s = mean_scale(&ik::global_transform(world, h));
        let volume = (hooks.volume)(world, h).map_or(0.0, |v| v * s * s * s);
        parts.push((path.clone(), role, volume));
    }
    if parts.is_empty() {
        return Err("the model has no hitboxes under its bones: Create Hitboxes first".into());
    }
    let total = if total_mass.is_finite() && total_mass > 0.0 { total_mass } else { DEFAULT_TOTAL_MASS };
    let masses = split_mass(total, &parts.iter().map(|p| p.2).collect::<Vec<_>>());
    let ragdoll = Ragdoll {
        total_mass: total,
        parts: parts
            .iter()
            .zip(masses)
            .map(|((path, role, _), mass)| {
                let parent = (1..)
                    .map_while(|up| bones::ancestor_path(path, up))
                    .find_map(|a| parts.iter().find(|(p, _, _)| *p == a).map(|(p, r, _)| (p.clone(), *r)));
                RagdollPart {
                    bone: path.clone(),
                    parent: parent.as_ref().map(|(p, _)| p.clone()).unwrap_or_default(),
                    mass,
                    joint: joint_for(*role, parent.map(|(_, r)| r)),
                }
            })
            .collect(),
    };
    world.entity_mut(model).insert(ragdoll.clone());
    Ok((model, ragdoll))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(path: &str, parent: Option<usize>, at: Vec3) -> BoneNode {
        BoneNode {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            parent,
            world: GlobalTransform::from(Transform::from_translation(at)),
        }
    }

    /// A T-posed humanoid, metres: hips at 1, spine, chest, neck, head and
    /// its end, arms out along X, legs down.
    fn humanoid() -> BoneTree {
        let mut t = BoneTree::default();
        let mut add = |path: &str, parent: Option<usize>, at: Vec3| {
            t.nodes.push(node(path, parent, at));
            t.nodes.len() - 1
        };
        let hips = add("Hips", None, Vec3::new(0.0, 1.0, 0.0));
        let spine = add("Hips/Spine", Some(hips), Vec3::new(0.0, 1.1, 0.0));
        let chest = add("Hips/Spine/Chest", Some(spine), Vec3::new(0.0, 1.3, 0.0));
        let neck = add("Hips/Spine/Chest/Neck", Some(chest), Vec3::new(0.0, 1.5, 0.0));
        let head = add("Hips/Spine/Chest/Neck/Head", Some(neck), Vec3::new(0.0, 1.6, 0.0));
        add("Hips/Spine/Chest/Neck/Head/HeadTop_End", Some(head), Vec3::new(0.0, 1.8, 0.0));
        for (side, x) in [("Left", 1.0f32), ("Right", -1.0)] {
            let up = add(&format!("Hips/Spine/Chest/{side}Arm"), Some(chest), Vec3::new(0.18 * x, 1.45, 0.0));
            let low = add(&format!("Hips/Spine/Chest/{side}Arm/{side}ForeArm"), Some(up), Vec3::new(0.46 * x, 1.45, 0.0));
            add(&format!("Hips/Spine/Chest/{side}Arm/{side}ForeArm/{side}Hand"), Some(low), Vec3::new(0.72 * x, 1.45, 0.0));
            let thigh = add(&format!("Hips/{side}UpLeg"), Some(hips), Vec3::new(0.09 * x, 0.95, 0.0));
            let knee = add(&format!("Hips/{side}UpLeg/{side}Leg"), Some(thigh), Vec3::new(0.09 * x, 0.5, 0.0));
            add(&format!("Hips/{side}UpLeg/{side}Leg/{side}Foot"), Some(knee), Vec3::new(0.09 * x, 0.08, 0.0));
        }
        t
    }

    /// The world segment a planned capsule covers (its axis ends, caps included).
    fn capsule_world(bone: &GlobalTransform, local: &Transform, shape: &HitboxShape) -> (Vec3, Vec3, f32) {
        let HitboxShape::Capsule { radius, length } = *shape else { panic!("not a capsule") };
        let g = bone.mul_transform(*local);
        let s = mean_scale(&g);
        let half = (length * 0.5 + radius) * s;
        let (_, rot, center) = g.to_scale_rotation_translation();
        (center - rot * Vec3::Y * half, center + rot * Vec3::Y * half, radius * s)
    }

    #[test]
    fn a_capsule_spans_its_bone_in_the_bones_units() {
        // A bone turned and scaled 2x: the capsule's numbers are in its units.
        let bone = GlobalTransform::from(
            Transform::from_xyz(1.0, 2.0, 3.0).with_rotation(Quat::from_rotation_z(1.0)).with_scale(Vec3::splat(2.0)),
        );
        let (a, b) = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 4.0, 0.0));
        let (local, shape) = capsule_on_bone(&bone, a, b, 0.5);
        let HitboxShape::Capsule { radius, length } = shape else { panic!("{shape:?}") };
        assert!((radius - 0.25).abs() < 1e-5 && (length - 1.5).abs() < 1e-5, "{shape:?}");
        let (lo, hi, r) = capsule_world(&bone, &local, &shape);
        assert!(lo.distance(a) < 1e-4 && hi.distance(b) < 1e-4, "{lo} {hi}");
        assert!((r - 0.5).abs() < 1e-5);
        // A segment shorter than the caps is a ball around its middle.
        let (_, ball) = capsule_on_bone(&GlobalTransform::IDENTITY, Vec3::ZERO, Vec3::new(0.2, 0.0, 0.0), 0.3);
        assert_eq!(ball, HitboxShape::Capsule { radius: 0.3, length: 0.0 });
    }

    #[test]
    fn a_box_stands_on_its_segment_across_its_side() {
        let bone = GlobalTransform::from(Transform::from_xyz(0.0, 1.0, 0.0).with_rotation(Quat::from_rotation_y(0.7)));
        let (local, shape) = box_on_bone(&bone, Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 1.5, 0.0), Vec3::X, 0.4, 0.2);
        let HitboxShape::Box { size } = shape else { panic!("{shape:?}") };
        assert!(size.distance(Vec3::new(0.4, 0.5, 0.2)) < 1e-5, "{size}");
        let g = bone.mul_transform(local);
        let (_, rot, center) = g.to_scale_rotation_translation();
        assert!(center.distance(Vec3::new(0.0, 1.25, 0.0)) < 1e-5);
        assert!((rot * Vec3::Y).distance(Vec3::Y) < 1e-5 && (rot * Vec3::X).distance(Vec3::X) < 1e-5, "{rot}");
    }

    #[test]
    fn radii_follow_bone_lengths_within_the_bounds() {
        assert!((radius_for(HitboxRole::Limb, 0.45, None) - 0.099).abs() < 1e-4);
        assert!((radius_for(HitboxRole::Head, 0.2, None) - 0.1).abs() < 1e-6);
        // A torso can't be fatter than half the body's depth.
        let bounds = Some((Vec3::new(-0.9, 0.0, -0.15), Vec3::new(0.9, 1.8, 0.15)));
        assert!((max_radius_of(bounds).unwrap() - 0.15).abs() < 1e-6);
        assert!((radius_for(HitboxRole::Torso, 0.5, max_radius_of(bounds)) - 0.15).abs() < 1e-6);
        // Never zero.
        assert!(radius_for(HitboxRole::Limb, 0.0, None) > 0.0);
    }

    #[test]
    fn a_humanoid_gets_the_wizards_eleven_parts() {
        let t = humanoid();
        let sk = t.skeleton();
        let avatar: BTreeMap<HumanBone, usize> =
            retarget::auto_avatar(&sk).into_iter().filter_map(|(b, n)| sk.find(&n).map(|i| (b, i))).collect();
        let plan = plan_humanoid(&t, &avatar, None).expect("a humanoid");
        assert_eq!(plan.len(), 11, "{:?}", plan.iter().map(|p| &p.label).collect::<Vec<_>>());
        let by = |label: &str| plan.iter().find(|p| p.label == label).unwrap_or_else(|| panic!("no {label}"));
        let head = by("Hitbox Head");
        assert_eq!((head.name.as_str(), head.damage_multiplier), ("head", 2.0));
        assert_eq!(t.nodes[head.node].path, "Hips/Spine/Chest/Neck/Head");
        // The head capsule runs from the head bone to its end.
        let (lo, hi, _) = capsule_world(&t.nodes[head.node].world, &head.local, &head.shape);
        assert!(lo.distance(Vec3::new(0.0, 1.6, 0.0)) < 1e-4 && hi.distance(Vec3::new(0.0, 1.8, 0.0)) < 1e-4, "{lo} {hi}");
        // A thigh: hip joint to knee, a limb.
        let thigh = by("Hitbox Left Upper Leg");
        assert_eq!((thigh.name.as_str(), thigh.damage_multiplier), ("limb", 0.75));
        let (lo, hi, r) = capsule_world(&t.nodes[thigh.node].world, &thigh.local, &thigh.shape);
        assert!(lo.distance(Vec3::new(0.09, 0.95, 0.0)) < 1e-4 && hi.distance(Vec3::new(0.09, 0.5, 0.0)) < 1e-4, "{lo} {hi}");
        assert!((r - 0.45 * 0.22).abs() < 1e-4);
        // Pelvis and chest are boxes on the torso.
        let pelvis = by("Hitbox Pelvis");
        assert!(matches!(pelvis.shape, HitboxShape::Box { .. }) && pelvis.name == "torso");
        let chest = by("Hitbox Chest");
        assert_eq!(t.nodes[chest.node].path, "Hips/Spine/Chest");
        let HitboxShape::Box { size } = chest.shape else { panic!() };
        assert!((size.y - 0.4).abs() < 1e-4 && (size.x - 0.36 * 1.1).abs() < 1e-4, "spine to neck, shoulder wide: {size}");
        // Without legs it is not a humanoid.
        let mut partial = avatar.clone();
        partial.remove(&HumanBone::LeftUpperLeg);
        assert!(plan_humanoid(&t, &partial, None).is_none());
    }

    /// The Fox's skeleton (Fox.glb): bones along +X in the file, here laid out
    /// in world space (body along +Z, legs down).
    fn fox() -> BoneTree {
        let mut t = BoneTree::default();
        let mut add = |path: &str, parent: Option<usize>, at: Vec3| {
            t.nodes.push(node(path, parent, at));
            t.nodes.len() - 1
        };
        let root = add("root/_rootJoint/b_Root_00", None, Vec3::ZERO);
        let hip = add("root/_rootJoint/b_Root_00/b_Hip_01", Some(root), Vec3::new(0.0, 27.0, 43.0));
        let s1 = add("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02", Some(hip), Vec3::new(0.0, 27.0, 30.0));
        let s2 = add("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03", Some(s1), Vec3::new(0.0, 27.0, 8.0));
        let neck = add("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04", Some(s2), Vec3::new(0.0, 35.0, -15.0));
        add("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_Neck_04/b_Head_05", Some(neck), Vec3::new(0.0, 40.0, -27.0));
        let arm = add("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_LeftUpperArm_09", Some(s2), Vec3::new(-7.0, 22.0, -10.0));
        let fore = add("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_LeftUpperArm_09/b_LeftForeArm_010", Some(arm), Vec3::new(-7.0, 10.0, -10.0));
        add("root/_rootJoint/b_Root_00/b_Hip_01/b_Spine01_02/b_Spine02_03/b_LeftUpperArm_09/b_LeftForeArm_010/b_LeftHand_011", Some(fore), Vec3::new(-7.0, 1.0, -10.0));
        add("root/_rootJoint/b_Root_00/b_Hip_01/b_Tail01_012", Some(hip), Vec3::new(0.0, 30.0, 55.0));
        let leg = add("root/_rootJoint/b_Root_00/b_Hip_01/b_LeftLeg01_015", Some(hip), Vec3::new(-7.0, 22.0, 45.0));
        let leg2 = add("root/_rootJoint/b_Root_00/b_Hip_01/b_LeftLeg01_015/b_LeftLeg02_016", Some(leg), Vec3::new(-7.0, 12.0, 50.0));
        add("root/_rootJoint/b_Root_00/b_Hip_01/b_LeftLeg01_015/b_LeftLeg02_016/b_LeftFoot01_017", Some(leg2), Vec3::new(-7.0, 3.0, 47.0));
        t
    }

    #[test]
    fn a_creature_gets_hitboxes_by_bone_names() {
        let t = fox();
        let picked = suggest_by_name(&t);
        let names: Vec<(&str, HitboxRole)> = picked.iter().map(|(i, r)| (t.nodes[*i].name.as_str(), *r)).collect();
        assert_eq!(
            names,
            vec![
                ("b_Hip_01", HitboxRole::Torso),
                ("b_Spine01_02", HitboxRole::Torso),
                ("b_Spine02_03", HitboxRole::Torso),
                ("b_Head_05", HitboxRole::Head),
                ("b_LeftUpperArm_09", HitboxRole::Limb),
                ("b_LeftForeArm_010", HitboxRole::Limb),
                ("b_LeftLeg01_015", HitboxRole::Limb),
                ("b_LeftLeg02_016", HitboxRole::Limb),
            ],
            "no root, neck, hands, feet or tail"
        );
        let at = |name: &str| t.nodes.iter().position(|n| n.name == name).unwrap();
        // The hips run to the first spine bone (the picked torso bone below), not a leg or the tail.
        assert_eq!(segment_end(&t, at("b_Hip_01"), HitboxRole::Torso, &picked), t.pos(at("b_Spine01_02")));
        // The last spine bone runs on to the neck (the child in line), not an arm.
        assert_eq!(segment_end(&t, at("b_Spine02_03"), HitboxRole::Torso, &picked), t.pos(at("b_Neck_04")));
        // The head has no end bone: on along the neck by 80% of its length.
        let head_end = segment_end(&t, at("b_Head_05"), HitboxRole::Head, &picked);
        let (neck, head) = (t.pos(at("b_Neck_04")), t.pos(at("b_Head_05")));
        assert!(head_end.distance(head + (head - neck) * 0.8) < 1e-4);
        // A thigh runs to the knee bone.
        assert_eq!(segment_end(&t, at("b_LeftLeg01_015"), HitboxRole::Limb, &picked), t.pos(at("b_LeftLeg02_016")));
        let plan = plan_generic(&t, &picked, None);
        assert_eq!(plan.len(), 8);
        assert!(plan.iter().all(|p| matches!(p.shape, HitboxShape::Capsule { .. })));
        assert_eq!(plan[3].label, "Hitbox b_Head_05");
    }

    #[test]
    fn bone_names_say_what_they_are() {
        assert_eq!(role_by_name("mixamorig:Head"), Some(HitboxRole::Head));
        assert_eq!(role_by_name("HeadTop_End"), None);
        assert_eq!(role_by_name("mixamorig:Spine1"), Some(HitboxRole::Torso));
        assert_eq!(role_by_name("pelvis"), Some(HitboxRole::Torso));
        assert_eq!(role_by_name("thigh_l"), Some(HitboxRole::Limb));
        assert_eq!(role_by_name("upperarm_r"), Some(HitboxRole::Limb));
        assert_eq!(role_by_name("mixamorig:LeftHand"), None);
        assert_eq!(role_by_name("mixamorig:LeftForeArmTwist"), None);
        assert_eq!(role_by_name("Bip01 L Thigh"), Some(HitboxRole::Limb));
        assert_eq!(HitboxRole::parse(" Head "), Some(HitboxRole::Head));
        assert_eq!(HitboxRole::parse("weak spot"), None);
    }

    #[test]
    fn the_ragdoll_turns_on_and_off_only_when_asked() {
        let hit = RagdollCommand::Enable { impulse: Vec3::Z * 40.0, point: Some(Vec3::Y) };
        assert_eq!(RagdollState::Animated.transition(hit), RagdollTransition::TurnOn { impulse: Vec3::Z * 40.0, point: Some(Vec3::Y) });
        assert_eq!(RagdollState::Ragdoll.transition(hit), RagdollTransition::Push { impulse: Vec3::Z * 40.0, point: Some(Vec3::Y) });
        assert_eq!(RagdollState::Ragdoll.transition(RagdollCommand::Disable), RagdollTransition::TurnOff);
        assert_eq!(RagdollState::Animated.transition(RagdollCommand::Disable), RagdollTransition::Stay);
    }

    #[test]
    fn masses_split_by_volume_and_joints_by_role() {
        let m = split_mass(70.0, &[2.0, 1.0, 1.0, 0.0]);
        assert_eq!(m, vec![35.0, 17.5, 17.5, 0.0]);
        let even = split_mass(10.0, &[0.0, 0.0]);
        assert_eq!(even, vec![5.0, 5.0]);
        assert!((m.iter().sum::<f32>() - 70.0).abs() < 1e-4);
        let cap = HitboxShape::Capsule { radius: 1.0, length: 2.0 };
        assert!((cap.volume() - (2.0 * std::f32::consts::PI + 4.0 / 3.0 * std::f32::consts::PI)).abs() < 1e-4);
        assert_eq!(HitboxShape::Box { size: Vec3::new(1.0, 2.0, 3.0) }.volume(), 6.0);
        assert_eq!(joint_for(HitboxRole::Torso, None), RagdollJoint::None);
        assert_eq!(joint_for(HitboxRole::Limb, Some(HitboxRole::Limb)), RagdollJoint::Hinge { max_bend: 140.0 });
        assert!(matches!(joint_for(HitboxRole::Limb, Some(HitboxRole::Torso)), RagdollJoint::Ball { .. }));
        assert!(matches!(joint_for(HitboxRole::Head, Some(HitboxRole::Torso)), RagdollJoint::Ball { swing: 40.0, .. }));
    }
}
