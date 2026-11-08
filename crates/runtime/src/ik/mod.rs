//! Animation Rigging: IK constraints that adjust a model's animated pose
//! every frame, like Unity's Animation Rigging package.
//!
//! | Component         | What it does                                                        |
//! |-------------------|---------------------------------------------------------------------|
//! | [`TwoBoneIk`]     | a limb (thigh-knee-foot, arm-elbow-hand) reaches a target, bends to a hint |
//! | [`ChainIk`]       | a chain of any length reaches a target (FABRIK or CCD), joint limits for robots |
//! | [`LookAtIk`]      | one bone, or spine-neck-head shared out by weights, faces a target  |
//! | [`FootPlacement`] | feet stand on the colliders under them, the pelvis lowers to reach  |
//!
//! Put one on a model object (a `GltfModel`) or on any object under it (one
//! object per constraint, like Unity's rig objects, when a model needs two of
//! a kind). Bones are named by their path inside the model
//! ("Armature/Hips/Spine/Neck/Head", see [`bones`]), so they survive the
//! model respawning; targets and hints are scene objects named like a
//! joint's connected body.
//!
//! **When it runs:** in `PostUpdate`, after Bevy's animation has posed the
//! bones (`AnimationSystems`, which plays `ModelAnimation`, the Animator and
//! their editor previews) and before transform propagation, so the rendered
//! skin, picking and everything that reads `GlobalTransform` see the solved
//! pose ([`IkSystems`]). Bone paths are resolved to entities when a
//! constraint is added or changed, when it moves to another parent, and when
//! its model spawns (`WorldInstanceReady`); targets when a constraint is
//! resolved and when an object with the wanted name appears.
//!
//! **The animated pose stays the source:** every local `Transform` the IK
//! writes is put back right after propagation ([`IkPose`]), so the next frame
//! starts from the animation (or the rest pose) again: a weight below 1
//! never creeps towards 1, weight 0 is the animation untouched, and nothing
//! the IK did is saved into scenes or prefab overrides. The rendered pose
//! (`GlobalTransform`) keeps the IK result.
//!
//! IK runs while editing too, so dragging a target in the Scene view shows
//! the result. Foot placement casts its rays through the physics crate
//! ([`IkSystems::Probe`]): the colliders while playing, the meshes of
//! objects with a collider while editing.

pub mod bones;
pub mod solve;

use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;

use crate::components::EditorOnly;
use crate::create_menu::{CreateMenuAppExt, CreateMenuItem};
use crate::scene::SceneAppExt;
use solve::{Joint, Limit};

/// The category the components are listed under in Add Component.
pub const CATEGORY: &str = "Animation Rigging";

// ---------------------------------------------------------------------------
// Authoring components (saved in scenes)
// ---------------------------------------------------------------------------

/// Unity's Two Bone IK Constraint: a limb's tip (hand, foot) reaches for a
/// target object; the middle joint (elbow, knee) bends towards a hint.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct TwoBoneIk {
    /// 0 = off (the animation as it is), 1 = the tip on the target.
    pub weight: f32,
    /// The tip bone (hand, foot), by its path in the model.
    #[reflect(@crate::AssetField::Bone)]
    pub tip: String,
    /// The middle bone (elbow, knee); empty = the tip's parent.
    #[reflect(@crate::AssetField::Bone)]
    pub mid: String,
    /// The root bone (upper arm, thigh); empty = the middle bone's parent.
    #[reflect(@crate::AssetField::Bone)]
    pub root: String,
    /// The object the tip reaches for (by name).
    #[reflect(@crate::AssetField::Object)]
    pub target: String,
    /// The object the middle joint points at (by name); empty = it keeps
    /// the animation's bend.
    #[reflect(@crate::AssetField::Object)]
    pub hint: String,
    /// How much the bend turns towards the hint.
    pub hint_weight: f32,
    /// The tip also takes the target's rotation (Unity's Maintain Target
    /// Rotation), by `rotation_weight`.
    pub maintain_target_rotation: bool,
    pub rotation_weight: f32,
}

impl Default for TwoBoneIk {
    fn default() -> Self {
        Self {
            weight: 1.0,
            tip: String::new(),
            mid: String::new(),
            root: String::new(),
            target: String::new(),
            hint: String::new(),
            hint_weight: 1.0,
            maintain_target_rotation: false,
            rotation_weight: 1.0,
        }
    }
}

/// How a [`ChainIk`] solves.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum ChainSolver {
    /// Forward And Backward Reaching IK: smooth, natural for tails and tentacles.
    #[default]
    Fabrik,
    /// Cyclic Coordinate Descent: joint by joint from the tip, curls more at the end.
    Ccd,
}

/// How far a joint may turn from the pose the animation (or the rest pose)
/// gives it. Degrees.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum JointLimit {
    #[default]
    Free,
    /// The bone stays within `max_angle` of its pose direction (a ball joint).
    Cone { max_angle: f32 },
    /// The bone turns only about `axis` (in its own bone space) between
    /// `min` and `max` (a knee, an elbow, a robot's revolute joint).
    Hinge { axis: Vec3, min: f32, max: f32 },
}

impl JointLimit {
    /// The solver's limit (radians).
    pub fn to_solver(self) -> Limit {
        match self {
            JointLimit::Free => Limit::Free,
            JointLimit::Cone { max_angle } => Limit::Cone { max_angle: max_angle.abs().to_radians() },
            JointLimit::Hinge { axis, min, max } => Limit::Hinge { axis, min: min.to_radians(), max: max.to_radians() },
        }
    }
}

/// One joint's own limit in a [`ChainIk`].
#[derive(Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct BoneLimit {
    #[reflect(@crate::AssetField::Bone)]
    pub bone: String,
    pub limit: JointLimit,
}

/// Unity's Chain IK Constraint: every bone from `root` to `tip` turns so
/// the tip reaches the target (tails, tentacles, spines, robot arms).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct ChainIk {
    /// 0 = off (the animation as it is), 1 = the tip on the target.
    pub weight: f32,
    /// The first bone that turns.
    #[reflect(@crate::AssetField::Bone)]
    pub root: String,
    /// The bone that reaches the target (the chain's end).
    #[reflect(@crate::AssetField::Bone)]
    pub tip: String,
    /// The object the tip reaches for (by name).
    #[reflect(@crate::AssetField::Object)]
    pub target: String,
    pub solver: ChainSolver,
    /// Most passes per frame.
    pub iterations: u32,
    /// Close enough (world units): stop when the tip is this near the target.
    pub tolerance: f32,
    /// The tip also takes the target's rotation.
    pub maintain_target_rotation: bool,
    /// Every joint's limit, unless `limits` lists the joint.
    pub limit: JointLimit,
    /// Limits of single joints (robots: one hinge per joint).
    pub limits: Vec<BoneLimit>,
}

impl Default for ChainIk {
    fn default() -> Self {
        Self {
            weight: 1.0,
            root: String::new(),
            tip: String::new(),
            target: String::new(),
            solver: ChainSolver::Fabrik,
            iterations: 10,
            tolerance: 0.001,
            maintain_target_rotation: false,
            limit: JointLimit::Free,
            limits: Vec::new(),
        }
    }
}

/// One bone of a [`LookAtIk`] and its share of the turn.
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct AimBone {
    #[reflect(@crate::AssetField::Bone)]
    pub bone: String,
    /// The share of the turn still needed that this bone takes (the last
    /// bone usually 1, e.g. spine 0.2, neck 0.5, head 1).
    pub weight: f32,
    /// The most it turns from its animated pose, in degrees.
    pub max_angle: f32,
}

impl Default for AimBone {
    fn default() -> Self {
        Self { bone: String::new(), weight: 1.0, max_angle: 80.0 }
    }
}

/// Unity's Multi-Aim Constraint as a look-at: the last bone's `aim_axis`
/// points at the target, the turn shared out over the bones (spine, neck,
/// head) by their weights, each within its angle limit.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct LookAtIk {
    /// 0 = off (the animation as it is), 1 = fully facing the target.
    pub weight: f32,
    /// Root first (e.g. spine, neck, head); each below the one before.
    pub bones: Vec<AimBone>,
    /// The object to face (by name).
    #[reflect(@crate::AssetField::Object)]
    pub target: String,
    /// The last bone's axis that points at the target, in its own space.
    /// The Inspector's "Aim axis from target" measures it.
    pub aim_axis: Vec3,
    /// Keep the last bone's `up_axis` (its own space) as close to the world
    /// up as it can be, so the head does not roll.
    pub keep_upright: bool,
    pub up_axis: Vec3,
}

impl Default for LookAtIk {
    fn default() -> Self {
        Self { weight: 1.0, bones: Vec::new(), target: String::new(), aim_axis: Vec3::Z, keep_upright: true, up_axis: Vec3::Y }
    }
}

/// One leg of a [`FootPlacement`].
#[derive(Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone)]
pub struct IkLeg {
    /// The foot bone (a paw, a hoof; for a wolf's back legs the bone above
    /// the paw works well).
    #[reflect(@crate::AssetField::Bone)]
    pub foot: String,
    /// The knee; empty = the foot's parent.
    #[reflect(@crate::AssetField::Bone)]
    pub knee: String,
    /// The thigh; empty = the knee's parent.
    #[reflect(@crate::AssetField::Bone)]
    pub thigh: String,
}

/// Foot planting: each foot stands on the collider under it (a ray cast down
/// from above the animated foot), tilted to the ground's slope; the pelvis
/// lowers so the lower foot can reach; the legs bend with two-bone IK. For
/// two legs or four (a wolf). Set the legs with the Inspector's
/// "Detect legs" or by naming the foot bones.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct FootPlacement {
    /// 0 = off (the animation as it is), 1 = full planting.
    pub weight: f32,
    pub legs: Vec<IkLeg>,
    /// The bone every leg hangs from (hips, pelvis), lowered when a foot
    /// needs to reach down; empty = the legs' nearest common parent.
    #[reflect(@crate::AssetField::Bone)]
    pub pelvis: String,
    /// Lower the pelvis when a foot's ground is below the character's.
    pub move_pelvis: bool,
    /// Raise planted feet by this much (when the foot bone sits above or
    /// below the sole in the animation's own ground).
    pub foot_height_offset: f32,
    /// How far above the character's ground a foot may step up (the rays
    /// start this high).
    pub max_step_up: f32,
    /// How far below the character's ground a foot reaches down (the pelvis
    /// lowers at most this much; ground further down is no ground).
    pub max_step_down: f32,
    /// Collision layers the feet stand on (Project Settings > Physics >
    /// Layers); empty = every layer but Ignore Raycast.
    pub layers: Vec<String>,
    /// Tilt planted feet to the ground's slope, at most `max_foot_angle` degrees.
    pub align_to_ground: bool,
    pub max_foot_angle: f32,
    /// How fast feet follow ground height changes (per second; 0 = at once).
    pub foot_speed: f32,
    /// How fast the pelvis follows (per second; 0 = at once).
    pub pelvis_speed: f32,
}

impl Default for FootPlacement {
    fn default() -> Self {
        Self {
            weight: 1.0,
            legs: Vec::new(),
            pelvis: String::new(),
            move_pelvis: true,
            foot_height_offset: 0.0,
            max_step_up: 0.5,
            max_step_down: 0.5,
            layers: Vec::new(),
            align_to_ground: true,
            max_foot_angle: 30.0,
            foot_speed: 15.0,
            pelvis_speed: 8.0,
        }
    }
}

/// The kinds of constraint, as scripts and the API name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IkKind {
    TwoBone,
    Chain,
    LookAt,
    FootPlacement,
}

impl IkKind {
    pub const ALL: [IkKind; 4] = [IkKind::TwoBone, IkKind::Chain, IkKind::LookAt, IkKind::FootPlacement];

    pub fn label(self) -> &'static str {
        match self {
            IkKind::TwoBone => "TwoBoneIK",
            IkKind::Chain => "ChainIK",
            IkKind::LookAt => "LookAt",
            IkKind::FootPlacement => "FootPlacement",
        }
    }

    /// "TwoBoneIK", "two_bone", "chain", "fabrik", "look_at", "aim", "foot"…
    pub fn parse(s: &str) -> Option<IkKind> {
        let k: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        match k.as_str() {
            "twobone" | "twoboneik" | "twobonesik" | "limb" => Some(IkKind::TwoBone),
            "chain" | "chainik" | "fabrik" | "ccd" => Some(IkKind::Chain),
            "lookat" | "lookatik" | "aim" | "aimik" | "multiaim" => Some(IkKind::LookAt),
            "footplacement" | "foot" | "feet" | "footik" | "footplanting" => Some(IkKind::FootPlacement),
            _ => None,
        }
    }

    /// Whether `e` has this kind of constraint.
    pub fn on(self, world: &World, e: Entity) -> bool {
        match self {
            IkKind::TwoBone => world.get::<TwoBoneIk>(e).is_some(),
            IkKind::Chain => world.get::<ChainIk>(e).is_some(),
            IkKind::LookAt => world.get::<LookAtIk>(e).is_some(),
            IkKind::FootPlacement => world.get::<FootPlacement>(e).is_some(),
        }
    }

    /// The constraint's weight on `e`.
    pub fn weight(self, world: &World, e: Entity) -> Option<f32> {
        match self {
            IkKind::TwoBone => world.get::<TwoBoneIk>(e).map(|c| c.weight),
            IkKind::Chain => world.get::<ChainIk>(e).map(|c| c.weight),
            IkKind::LookAt => world.get::<LookAtIk>(e).map(|c| c.weight),
            IkKind::FootPlacement => world.get::<FootPlacement>(e).map(|c| c.weight),
        }
    }
}

/// The constraints on `e`.
pub fn kinds_on(world: &World, e: Entity) -> Vec<IkKind> {
    IkKind::ALL.into_iter().filter(|k| k.on(world, e)).collect()
}

// ---------------------------------------------------------------------------
// Runtime state (not saved)
// ---------------------------------------------------------------------------

/// What a constraint's names resolved to.
#[derive(Clone, Debug, Default)]
pub struct IkBinding {
    pub model: Option<Entity>,
    /// The bones from the chain's root to its tip, every bone between included.
    pub chain: Vec<Entity>,
    /// Their paths in the model.
    pub paths: Vec<String>,
    pub target: Option<Entity>,
    pub hint: Option<Entity>,
    /// The object names asked for (to pick up an object that appears later).
    pub target_name: String,
    pub hint_name: String,
    /// Why it does nothing (None = it is set up).
    pub problem: Option<String>,
    /// The last solve: (tip, target) in world space; None while it is off.
    pub last: Option<(Vec3, Vec3)>,
}

impl IkBinding {
    fn failed(model: Option<Entity>, problem: String) -> Self {
        Self { model, problem: Some(problem), ..default() }
    }

    /// How far the tip ended from its target in the last solve.
    pub fn reach_error(&self) -> Option<f32> {
        self.last.map(|(tip, target)| (tip - target).length())
    }
}

#[derive(Component, Clone, Debug, Default)]
pub struct TwoBoneIkState {
    pub binding: IkBinding,
    /// Where the middle bone is in `binding.chain`.
    pub mid_index: usize,
}

#[derive(Component, Clone, Debug, Default)]
pub struct ChainIkState {
    pub binding: IkBinding,
    /// One per bone (`chain.len() - 1`).
    pub limits: Vec<Limit>,
}

#[derive(Component, Clone, Debug, Default)]
pub struct LookAtIkState {
    pub binding: IkBinding,
    /// Each listed bone: (place in `binding.chain`, weight, limit in radians), root first.
    pub bones: Vec<(usize, f32, f32)>,
}

/// A ray a foot casts for its ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundRay {
    pub origin: Vec3,
    pub direction: Vec3,
    pub max_distance: f32,
}

/// Where a foot's ray met the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundHit {
    pub point: Vec3,
    pub normal: Vec3,
    pub entity: Entity,
}

/// One leg of a [`FootPlacementState`].
#[derive(Clone, Debug, Default)]
pub struct LegState {
    /// Thigh to foot.
    pub chain: Vec<Entity>,
    pub paths: Vec<String>,
    pub knee_index: usize,
    /// This frame's ray (set after the animation posed the foot).
    pub ray: Option<GroundRay>,
    /// What the ray hit (the physics crate fills it in).
    pub hit: Option<GroundHit>,
    /// The foot as the animation posed it this frame.
    pub animated_foot: Option<Joint>,
    /// The ground height under the foot relative to the character's, smoothed.
    pub offset: f32,
    pub planted: bool,
    /// Where the foot was put this frame.
    pub target: Option<Vec3>,
}

#[derive(Component, Clone, Debug, Default)]
pub struct FootPlacementState {
    pub model: Option<Entity>,
    pub pelvis: Option<Entity>,
    pub pelvis_path: String,
    pub legs: Vec<LegState>,
    /// How far the pelvis is lowered now (smoothed; 0 or negative).
    pub pelvis_offset: f32,
    pub problem: Option<String>,
}

/// The local transforms the IK wrote this frame and what they were before,
/// put back right after transform propagation ([`restore_ik_pose`]).
#[derive(Resource, Default)]
pub struct IkPose {
    saved: Vec<(Entity, Transform)>,
}

impl IkPose {
    /// Write `bone`'s local transform, keeping its animated one to put back.
    fn write(&mut self, world: &mut World, bone: Entity, t: Transform) {
        let Some(mut current) = world.get_mut::<Transform>(bone) else { return };
        if !self.saved.iter().any(|(e, _)| *e == bone) {
            self.saved.push((bone, *current));
        }
        *current = t;
    }
}

/// A script's request to an IK constraint (`ik_weight`, `ik_target`).
#[derive(Message, Clone, Debug)]
pub struct IkRequest {
    /// The object the script called it on; its constraints and those of
    /// the objects below it are searched.
    pub object: Entity,
    /// A constraint object's name ("LeftHand") or a kind ("LookAt").
    pub constraint: String,
    pub command: IkCommand,
}

#[derive(Clone, Debug, PartialEq)]
pub enum IkCommand {
    Weight(f32),
    /// A new target object (None = no target: the constraint rests).
    Target(Option<Entity>),
}

/// The IK's place in `PostUpdate` (after `AnimationSystems`, before
/// transform propagation), in this order.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum IkSystems {
    /// Scripts' requests; bone paths and targets resolved where needed.
    Resolve,
    /// Each foot's ground ray, from the animated pose.
    Prepare,
    /// The rays are cast (the physics crate's system goes here).
    Probe,
    /// The constraints adjust the pose.
    Solve,
}

pub fn build(app: &mut App) {
    use bevy::transform::TransformSystems;
    app.register_scene_component::<TwoBoneIk>(CATEGORY)
        .register_scene_component::<ChainIk>(CATEGORY)
        .register_scene_component::<LookAtIk>(CATEGORY)
        .register_scene_component::<FootPlacement>(CATEGORY)
        .register_type::<ChainSolver>()
        .register_type::<JointLimit>()
        .register_type::<BoneLimit>()
        .register_type::<AimBone>()
        .register_type::<IkLeg>()
        .add_message::<IkRequest>()
        .init_resource::<IkPose>()
        .configure_sets(
            PostUpdate,
            (IkSystems::Resolve, IkSystems::Prepare, IkSystems::Probe, IkSystems::Solve)
                .chain()
                .after(bevy::app::AnimationSystems)
                .before(TransformSystems::Propagate),
        )
        .add_systems(PostUpdate, (take_requests, find_unresolved).chain().in_set(IkSystems::Resolve))
        .add_systems(PostUpdate, prepare_foot_rays.in_set(IkSystems::Prepare))
        // (Both take the whole world: only when there is something to do.)
        .add_systems(
            PostUpdate,
            solve_ik.in_set(IkSystems::Solve).run_if(
                any_with_component::<TwoBoneIkState>
                    .or_else(any_with_component::<ChainIkState>)
                    .or_else(any_with_component::<LookAtIkState>)
                    .or_else(any_with_component::<FootPlacementState>),
            ),
        )
        .add_systems(
            PostUpdate,
            restore_ik_pose.after(TransformSystems::Propagate).run_if(|pose: Res<IkPose>| !pose.saved.is_empty()),
        )
        .add_observer(on_model_spawned)
        .add_observer(on_name_inserted)
        .add_create_menu_item(CreateMenuItem { menu: CATEGORY, label: "IK Target", kind: "ik_target", spawn: spawn_ik_target });
}

// ---------------------------------------------------------------------------
// World transforms before propagation
// ---------------------------------------------------------------------------

/// `e`'s world transform from the local transforms above it (this frame's,
/// before propagation; `GlobalTransform` is still last frame's).
pub fn global_transform(world: &World, e: Entity) -> GlobalTransform {
    let mut locals: Vec<Transform> = Vec::new();
    let mut cur = Some(e);
    while let Some(c) = cur {
        let Some(t) = world.get::<Transform>(c) else { break };
        locals.push(*t);
        if locals.len() >= 256 {
            break;
        }
        cur = world.get::<ChildOf>(c).map(|p| p.parent());
    }
    locals.iter().rev().fold(GlobalTransform::IDENTITY, |g, t| g.mul_transform(*t))
}

/// The same with a query (for systems that are not exclusive).
fn global_from(transforms: &Query<(&Transform, Option<&ChildOf>)>, e: Entity) -> GlobalTransform {
    let mut locals: Vec<Transform> = Vec::new();
    let mut cur = Some(e);
    while let Some(c) = cur {
        let Ok((t, parent)) = transforms.get(c) else { break };
        locals.push(*t);
        if locals.len() >= 256 {
            break;
        }
        cur = parent.map(|p| p.parent());
    }
    locals.iter().rev().fold(GlobalTransform::IDENTITY, |g, t| g.mul_transform(*t))
}

fn parent_global(world: &World, e: Entity) -> GlobalTransform {
    world.get::<ChildOf>(e).map(|p| global_transform(world, p.parent())).unwrap_or(GlobalTransform::IDENTITY)
}

/// The world transforms of a chain of bones (each the child of the one before).
fn chain_globals(world: &World, chain: &[Entity]) -> Vec<GlobalTransform> {
    let Some(first) = chain.first() else { return Vec::new() };
    let mut g = parent_global(world, *first);
    chain
        .iter()
        .map(|e| {
            g = g.mul_transform(world.get::<Transform>(*e).copied().unwrap_or_default());
            g
        })
        .collect()
}

fn joint(g: &GlobalTransform) -> Joint {
    Joint::new(g.translation(), g.rotation())
}

/// Give the chain's bones the world rotations in `wanted` (None = keep the
/// local rotation), top-down, writing local transforms.
fn apply_rotations(world: &mut World, pose: &mut IkPose, chain: &[Entity], wanted: &[Option<Quat>]) {
    let Some(first) = chain.first() else { return };
    let mut parent = parent_global(world, *first);
    for (e, rot) in chain.iter().zip(wanted) {
        let Some(mut local) = world.get::<Transform>(*e).copied() else { return };
        if let Some(rot) = rot {
            local.rotation = (parent.rotation().inverse() * *rot).normalize();
            pose.write(world, *e, local);
        }
        parent = parent.mul_transform(local);
    }
}

// ---------------------------------------------------------------------------
// Resolving names
// ---------------------------------------------------------------------------

/// The scene object named `name`: `keep` when it still has that name, else
/// the first one found.
pub fn find_object(world: &mut World, name: &str, keep: Option<Entity>) -> Option<Entity> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(k) = keep
        && world.get::<Name>(k).is_some_and(|n| n.as_str() == name)
    {
        return Some(k);
    }
    // Scene objects before model parts of the same name (a target "Head" is
    // not the model's head bone), then the oldest.
    let mut q = world.query_filtered::<(Entity, &Name, Has<crate::prefab_overrides::ModelNodeName>), Without<EditorOnly>>();
    q.iter(world).filter(|(_, n, _)| n.as_str() == name).map(|(e, _, part)| (part, e)).min_by_key(|(part, e)| (*part, e.index())).map(|(_, e)| e)
}

/// The model of a constraint on `e` and its bones, or why not.
fn locate(world: &World, e: Entity) -> Result<(Entity, Vec<(String, Entity)>), (Option<Entity>, String)> {
    let Some(model) = bones::model_of(world, e) else {
        return Err((None, "not on a model: put it on a model object (or an object under one)".into()));
    };
    let paths = bones::bone_paths(world, model);
    if paths.is_empty() {
        return Err((Some(model), "the model has not loaded yet".into()));
    }
    Ok((model, paths))
}

/// A bone by path, or the parent of `child` when `path` is empty.
fn bone_or_parent(
    world: &World,
    paths: &[(String, Entity)],
    path: &str,
    child: (&str, Entity),
    what: &str,
) -> Result<(String, Entity), String> {
    if !path.trim().is_empty() {
        return bones::find_bone(paths, world, path).map_err(|e| format!("{what}: {e}"));
    }
    let parent = world.get::<ChildOf>(child.1).map(|p| p.parent()).ok_or_else(|| format!("{what}: '{}' has no parent", child.0))?;
    bones::path_of(paths, parent).map(|p| (p, parent)).ok_or_else(|| format!("{what}: '{}' is the model's top bone", child.0))
}

fn paths_of(paths: &[(String, Entity)], chain: &[Entity]) -> Vec<String> {
    chain.iter().map(|e| bones::path_of(paths, *e).unwrap_or_default()).collect()
}

fn resolve_two_bone(world: &mut World, e: Entity, c: &TwoBoneIk, keep: (Option<Entity>, Option<Entity>)) -> TwoBoneIkState {
    let (model, paths) = match locate(world, e) {
        Ok(x) => x,
        Err((model, p)) => return TwoBoneIkState { binding: IkBinding::failed(model, p), mid_index: 0 },
    };
    let bones_found = (|| {
        let tip = bones::find_bone(&paths, world, &c.tip).map_err(|e| format!("tip: {e}"))?;
        let mid = bone_or_parent(world, &paths, &c.mid, (&tip.0, tip.1), "mid")?;
        let root = bone_or_parent(world, &paths, &c.root, (&mid.0, mid.1), "root")?;
        let chain = bones::chain_between(world, root.1, tip.1)?;
        let mid_index = chain.iter().position(|b| *b == mid.1).filter(|i| *i > 0 && *i + 1 < chain.len());
        let mid_index = mid_index.ok_or("the mid bone is not between the root and the tip")?;
        Ok::<_, String>((chain, mid_index))
    })();
    let mut binding = IkBinding { model: Some(model), target_name: c.target.clone(), hint_name: c.hint.clone(), ..default() };
    binding.target = find_object(world, &c.target, keep.0);
    binding.hint = find_object(world, &c.hint, keep.1);
    match bones_found {
        Ok((chain, mid_index)) => {
            binding.paths = paths_of(&paths, &chain);
            binding.chain = chain;
            TwoBoneIkState { binding, mid_index }
        }
        Err(p) => {
            binding.problem = Some(p);
            TwoBoneIkState { binding, mid_index: 0 }
        }
    }
}

fn resolve_chain(world: &mut World, e: Entity, c: &ChainIk, keep: Option<Entity>) -> ChainIkState {
    let (model, paths) = match locate(world, e) {
        Ok(x) => x,
        Err((model, p)) => return ChainIkState { binding: IkBinding::failed(model, p), limits: Vec::new() },
    };
    let found = (|| {
        let tip = bones::find_bone(&paths, world, &c.tip).map_err(|e| format!("tip: {e}"))?;
        let root = bones::find_bone(&paths, world, &c.root).map_err(|e| format!("root: {e}"))?;
        let chain = bones::chain_between(world, root.1, tip.1)?;
        if chain.len() < 2 {
            return Err("the chain needs at least two bones (root above tip)".to_string());
        }
        let mut limits = vec![c.limit.to_solver(); chain.len() - 1];
        for l in &c.limits {
            let (_, bone) = bones::find_bone(&paths, world, &l.bone).map_err(|e| format!("limit: {e}"))?;
            match chain[..chain.len() - 1].iter().position(|b| *b == bone) {
                Some(i) => limits[i] = l.limit.to_solver(),
                None => return Err(format!("limit: '{}' is not a joint of the chain (the tip has none)", l.bone)),
            }
        }
        Ok((chain, limits))
    })();
    let mut binding = IkBinding { model: Some(model), target_name: c.target.clone(), ..default() };
    binding.target = find_object(world, &c.target, keep);
    match found {
        Ok((chain, limits)) => {
            binding.paths = paths_of(&paths, &chain);
            binding.chain = chain;
            ChainIkState { binding, limits }
        }
        Err(p) => {
            binding.problem = Some(p);
            ChainIkState { binding, limits: Vec::new() }
        }
    }
}

fn resolve_look_at(world: &mut World, e: Entity, c: &LookAtIk, keep: Option<Entity>) -> LookAtIkState {
    let (model, paths) = match locate(world, e) {
        Ok(x) => x,
        Err((model, p)) => return LookAtIkState { binding: IkBinding::failed(model, p), bones: Vec::new() },
    };
    let found: Result<(Vec<Entity>, Vec<(usize, f32, f32)>), String> = (|| {
        if c.bones.is_empty() {
            return Err("no bones: add the head (and the neck and spine above it)".to_string());
        }
        let mut listed: Vec<(Entity, &AimBone)> = Vec::new();
        for b in &c.bones {
            let (_, bone) = bones::find_bone(&paths, world, &b.bone)?;
            listed.push((bone, b));
        }
        let first = listed[0].0;
        let last = listed[listed.len() - 1].0;
        let chain = bones::chain_between(world, first, last).map_err(|_| "each bone must be below the one listed before it".to_string())?;
        let mut out: Vec<(usize, f32, f32)> = Vec::new();
        for (bone, b) in &listed {
            let i = chain.iter().position(|x| x == bone).ok_or("each bone must be below the one listed before it")?;
            if out.last().is_some_and(|(prev, ..)| *prev >= i) {
                return Err("each bone must be below the one listed before it".to_string());
            }
            out.push((i, b.weight, b.max_angle.abs().to_radians()));
        }
        Ok((chain, out))
    })();
    let mut binding = IkBinding { model: Some(model), target_name: c.target.clone(), ..default() };
    binding.target = find_object(world, &c.target, keep);
    match found {
        Ok((chain, listed)) => {
            binding.paths = paths_of(&paths, &chain);
            binding.chain = chain;
            LookAtIkState { binding, bones: listed }
        }
        Err(p) => {
            binding.problem = Some(p);
            LookAtIkState { binding, bones: Vec::new() }
        }
    }
}

fn resolve_feet(world: &mut World, e: Entity, c: &FootPlacement) -> FootPlacementState {
    let (model, paths) = match locate(world, e) {
        Ok(x) => x,
        Err((model, p)) => return FootPlacementState { model, problem: Some(p), ..default() },
    };
    let found = (|| {
        if c.legs.is_empty() {
            return Err("no legs: press Detect legs or add one per foot".to_string());
        }
        let mut legs = Vec::new();
        for (i, leg) in c.legs.iter().enumerate() {
            let what = |s: &str| format!("leg {}: {s}", i + 1);
            let foot = bones::find_bone(&paths, world, &leg.foot).map_err(|e| what(&format!("foot: {e}")))?;
            let knee = bone_or_parent(world, &paths, &leg.knee, (&foot.0, foot.1), "knee").map_err(|e| what(&e))?;
            let thigh = bone_or_parent(world, &paths, &leg.thigh, (&knee.0, knee.1), "thigh").map_err(|e| what(&e))?;
            let chain = bones::chain_between(world, thigh.1, foot.1).map_err(|e| what(&e))?;
            let knee_index = chain.iter().position(|b| *b == knee.1).filter(|k| *k > 0 && *k + 1 < chain.len());
            let knee_index = knee_index.ok_or_else(|| what("the knee is not between the thigh and the foot"))?;
            legs.push(LegState { paths: paths_of(&paths, &chain), chain, knee_index, ..default() });
        }
        let thighs: Vec<String> = legs.iter().map(|l| l.paths[0].clone()).collect();
        let pelvis = if c.pelvis.trim().is_empty() {
            bones::common_parent(&thighs).ok_or("no bone above every leg: set the pelvis")?
        } else {
            c.pelvis.clone()
        };
        let (pelvis_path, pelvis) = bones::find_bone(&paths, world, &pelvis).map_err(|e| format!("pelvis: {e}"))?;
        if legs.iter().any(|l| !bones::is_ancestor_or_self(world, pelvis, l.chain[0])) {
            return Err("the pelvis must be above every leg".to_string());
        }
        Ok((legs, pelvis, pelvis_path))
    })();
    match found {
        Ok((legs, pelvis, pelvis_path)) => {
            FootPlacementState { model: Some(model), pelvis: Some(pelvis), pelvis_path, legs, ..default() }
        }
        Err(p) => FootPlacementState { model: Some(model), problem: Some(p), ..default() },
    }
}

/// Resolve the constraint of `kind` on `e` (its bones and objects).
pub fn resolve(world: &mut World, e: Entity, kind: IkKind) {
    if world.get_entity(e).is_err() {
        return;
    }
    match kind {
        IkKind::TwoBone => {
            let Some(c) = world.get::<TwoBoneIk>(e).cloned() else { return };
            let keep = world.get::<TwoBoneIkState>(e).map_or((None, None), |s| (s.binding.target, s.binding.hint));
            let state = resolve_two_bone(world, e, &c, keep);
            world.entity_mut(e).insert(state);
        }
        IkKind::Chain => {
            let Some(c) = world.get::<ChainIk>(e).cloned() else { return };
            let keep = world.get::<ChainIkState>(e).and_then(|s| s.binding.target);
            let state = resolve_chain(world, e, &c, keep);
            world.entity_mut(e).insert(state);
        }
        IkKind::LookAt => {
            let Some(c) = world.get::<LookAtIk>(e).cloned() else { return };
            let keep = world.get::<LookAtIkState>(e).and_then(|s| s.binding.target);
            let state = resolve_look_at(world, e, &c, keep);
            world.entity_mut(e).insert(state);
        }
        IkKind::FootPlacement => {
            let Some(c) = world.get::<FootPlacement>(e).cloned() else { return };
            let state = resolve_feet(world, e, &c);
            world.entity_mut(e).insert(state);
        }
    }
}

/// The constraints that need resolving: new, changed, or moved to another
/// parent (and those whose state was dropped when their model respawned).
#[allow(clippy::type_complexity)]
fn find_unresolved(
    mut commands: Commands,
    two: Query<Entity, (With<TwoBoneIk>, Or<(Changed<TwoBoneIk>, Without<TwoBoneIkState>, Changed<ChildOf>)>)>,
    chain: Query<Entity, (With<ChainIk>, Or<(Changed<ChainIk>, Without<ChainIkState>, Changed<ChildOf>)>)>,
    look: Query<Entity, (With<LookAtIk>, Or<(Changed<LookAtIk>, Without<LookAtIkState>, Changed<ChildOf>)>)>,
    feet: Query<Entity, (With<FootPlacement>, Or<(Changed<FootPlacement>, Without<FootPlacementState>, Changed<ChildOf>)>)>,
) {
    let list: Vec<(Entity, IkKind)> = two
        .iter()
        .map(|e| (e, IkKind::TwoBone))
        .chain(chain.iter().map(|e| (e, IkKind::Chain)))
        .chain(look.iter().map(|e| (e, IkKind::LookAt)))
        .chain(feet.iter().map(|e| (e, IkKind::FootPlacement)))
        .collect();
    if list.is_empty() {
        return;
    }
    commands.queue(move |world: &mut World| {
        for (e, kind) in list {
            resolve(world, e, kind);
        }
    });
}

/// A model (re)spawned its parts: the constraints on it or under it, and
/// those that worked on it, resolve again (their bones are new entities).
#[allow(clippy::type_complexity)]
fn on_model_spawned(
    ev: On<WorldInstanceReady>,
    mut commands: Commands,
    constraints: Query<
        (Entity, Option<&TwoBoneIkState>, Option<&ChainIkState>, Option<&LookAtIkState>, Option<&FootPlacementState>),
        Or<(With<TwoBoneIk>, With<ChainIk>, With<LookAtIk>, With<FootPlacement>)>,
    >,
    parents: Query<&ChildOf>,
) {
    let model = ev.entity;
    let below = |mut e: Entity| {
        for _ in 0..256 {
            if e == model {
                return true;
            }
            match parents.get(e) {
                Ok(p) => e = p.parent(),
                Err(_) => return false,
            }
        }
        false
    };
    for (e, two, chain, look, feet) in &constraints {
        let used = [two.and_then(|s| s.binding.model), chain.and_then(|s| s.binding.model), look.and_then(|s| s.binding.model), feet.and_then(|s| s.model)];
        if used.contains(&Some(model)) || below(e) {
            commands.entity(e).remove::<(TwoBoneIkState, ChainIkState, LookAtIkState, FootPlacementState)>();
        }
    }
}

/// An object got a name (spawned, renamed): a constraint waiting for an
/// object of that name takes it; one whose object was renamed away looks
/// for its name again.
fn on_name_inserted(
    ev: On<Insert, Name>,
    names: Query<&Name>,
    editor_only: Query<(), With<EditorOnly>>,
    mut two: Query<(Entity, &mut TwoBoneIkState)>,
    mut chain: Query<(Entity, &mut ChainIkState)>,
    mut look: Query<(Entity, &mut LookAtIkState)>,
    mut commands: Commands,
) {
    if editor_only.contains(ev.entity) {
        return;
    }
    let Ok(name) = names.get(ev.entity) else { return };
    let name = name.as_str();
    let mut lost: Vec<(Entity, IkKind)> = Vec::new();
    let mut check = |e: Entity, kind: IkKind, binding: &mut IkBinding| {
        for (wanted, slot) in [(&binding.target_name, &mut binding.target), (&binding.hint_name, &mut binding.hint)] {
            let wanted = wanted.trim();
            if wanted.is_empty() {
                continue;
            }
            let alive = slot.is_some_and(|t| names.get(t).is_ok_and(|n| n.as_str() == wanted));
            if wanted == name && !alive {
                *slot = Some(ev.entity);
            } else if *slot == Some(ev.entity) && wanted != name {
                *slot = None;
                lost.push((e, kind));
            }
        }
    };
    for (e, mut s) in &mut two {
        check(e, IkKind::TwoBone, &mut s.binding);
    }
    for (e, mut s) in &mut chain {
        check(e, IkKind::Chain, &mut s.binding);
    }
    for (e, mut s) in &mut look {
        check(e, IkKind::LookAt, &mut s.binding);
    }
    if !lost.is_empty() {
        commands.queue(move |world: &mut World| {
            for (e, kind) in lost {
                resolve(world, e, kind);
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Scripts' requests
// ---------------------------------------------------------------------------

/// The constraints a script means: on `object` or below it, on an object
/// named `name`, or of the kind `name` names.
pub fn constraints_named(world: &World, object: Entity, name: &str) -> Vec<(Entity, IkKind)> {
    let kind = IkKind::parse(name);
    let mut out = Vec::new();
    let mut stack = vec![object];
    while let Some(e) = stack.pop() {
        let kinds = kinds_on(world, e);
        let named = world.get::<Name>(e).is_some_and(|n| n.as_str() == name.trim());
        for k in kinds {
            if named || Some(k) == kind {
                out.push((e, k));
            }
        }
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
        if out.len() > 64 {
            break;
        }
    }
    out
}

/// Set a constraint's weight (scripts, the API). Not a change of the
/// constraint's setup, so it does not resolve the bones again.
pub fn set_weight(world: &mut World, e: Entity, kind: IkKind, weight: f32) {
    let w = weight.clamp(0.0, 1.0);
    let mut em = world.entity_mut(e);
    match kind {
        IkKind::TwoBone => {
            if let Some(mut c) = em.get_mut::<TwoBoneIk>() {
                c.bypass_change_detection().weight = w;
            }
        }
        IkKind::Chain => {
            if let Some(mut c) = em.get_mut::<ChainIk>() {
                c.bypass_change_detection().weight = w;
            }
        }
        IkKind::LookAt => {
            if let Some(mut c) = em.get_mut::<LookAtIk>() {
                c.bypass_change_detection().weight = w;
            }
        }
        IkKind::FootPlacement => {
            if let Some(mut c) = em.get_mut::<FootPlacement>() {
                c.bypass_change_detection().weight = w;
            }
        }
    }
}

/// Point a constraint at another object (scripts): that exact object, its
/// name written into the component for the Inspector.
pub fn set_target(world: &mut World, e: Entity, kind: IkKind, target: Option<Entity>) -> Result<(), String> {
    let name = target.and_then(|t| world.get::<Name>(t)).map(|n| n.as_str().to_string()).unwrap_or_default();
    let mut em = world.entity_mut(e);
    let binding = match kind {
        IkKind::TwoBone => {
            if let Some(mut c) = em.get_mut::<TwoBoneIk>() {
                c.bypass_change_detection().target = name.clone();
            }
            em.get_mut::<TwoBoneIkState>().map(|s| s.map_unchanged(|s| &mut s.binding))
        }
        IkKind::Chain => {
            if let Some(mut c) = em.get_mut::<ChainIk>() {
                c.bypass_change_detection().target = name.clone();
            }
            em.get_mut::<ChainIkState>().map(|s| s.map_unchanged(|s| &mut s.binding))
        }
        IkKind::LookAt => {
            if let Some(mut c) = em.get_mut::<LookAtIk>() {
                c.bypass_change_detection().target = name.clone();
            }
            em.get_mut::<LookAtIkState>().map(|s| s.map_unchanged(|s| &mut s.binding))
        }
        IkKind::FootPlacement => return Err("FootPlacement has no target (it finds the ground)".into()),
    };
    if let Some(mut b) = binding {
        b.target = target;
        b.target_name = name;
    }
    Ok(())
}

/// Scripts' requests of this frame, done on the world.
fn take_requests(mut requests: MessageReader<IkRequest>, mut commands: Commands) {
    let list: Vec<IkRequest> = requests.read().cloned().collect();
    if list.is_empty() {
        return;
    }
    commands.queue(move |world: &mut World| {
        for r in list {
            if world.get_entity(r.object).is_err() {
                continue;
            }
            let found = constraints_named(world, r.object, &r.constraint);
            if found.is_empty() {
                let who = world.get::<Name>(r.object).map_or_else(|| format!("{}", r.object), |n| format!("'{}'", n.as_str()));
                warn!(
                    "IK: no constraint '{}' on {who} or below it (name a constraint object, or a kind: TwoBoneIK, ChainIK, LookAt, FootPlacement)",
                    r.constraint
                );
                continue;
            }
            for (e, kind) in found {
                match &r.command {
                    IkCommand::Weight(w) => set_weight(world, e, kind, *w),
                    IkCommand::Target(t) => {
                        if let Err(msg) = set_target(world, e, kind, *t) {
                            warn!("IK: {msg}");
                        }
                    }
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Solving
// ---------------------------------------------------------------------------

/// Each foot's ray, from where the animation put it this frame: straight
/// down from `max_step_up` above the character's ground (the model object's
/// height), as far as `max_step_down` below it.
fn prepare_foot_rays(mut q: Query<(&FootPlacement, &mut FootPlacementState)>, transforms: Query<(&Transform, Option<&ChildOf>)>) {
    for (fp, mut state) in &mut q {
        let state = &mut *state;
        for leg in &mut state.legs {
            leg.ray = None;
            leg.hit = None;
            leg.animated_foot = None;
        }
        let Some(model) = state.model else { continue };
        if fp.weight <= 0.0 || state.problem.is_some() {
            continue;
        }
        let ground = global_from(&transforms, model).translation().y;
        for leg in &mut state.legs {
            let Some(foot) = leg.chain.last() else { continue };
            let g = global_from(&transforms, *foot);
            let p = g.translation();
            leg.animated_foot = Some(joint(&g));
            leg.ray = Some(GroundRay {
                origin: Vec3::new(p.x, ground + fp.max_step_up.max(0.0), p.z),
                direction: Vec3::NEG_Y,
                max_distance: fp.max_step_up.max(0.0) + fp.max_step_down.max(0.0),
            });
        }
    }
}

/// Every constraint, in this order: foot placement (it moves the pelvis),
/// two-bone, chain, look-at.
pub fn solve_ik(world: &mut World) {
    let dt = world.get_resource::<Time>().map_or(0.0, |t| t.delta_secs());
    let feet: Vec<Entity> = world.query_filtered::<Entity, With<FootPlacementState>>().iter(world).collect();
    let two: Vec<Entity> = world.query_filtered::<Entity, With<TwoBoneIkState>>().iter(world).collect();
    let chains: Vec<Entity> = world.query_filtered::<Entity, With<ChainIkState>>().iter(world).collect();
    let looks: Vec<Entity> = world.query_filtered::<Entity, With<LookAtIkState>>().iter(world).collect();
    if feet.is_empty() && two.is_empty() && chains.is_empty() && looks.is_empty() {
        return;
    }
    let mut pose = world.remove_resource::<IkPose>().unwrap_or_default();
    for e in feet {
        solve_feet(world, &mut pose, e, dt);
    }
    for e in two {
        solve_two_bone_on(world, &mut pose, e);
    }
    for e in chains {
        solve_chain_on(world, &mut pose, e);
    }
    for e in looks {
        solve_look_at_on(world, &mut pose, e);
    }
    world.insert_resource(pose);
}

/// The target's world transform, when it is set and exists.
fn target_global(world: &World, target: Option<Entity>) -> Option<GlobalTransform> {
    let t = target?;
    world.get_entity(t).ok()?;
    Some(global_transform(world, t))
}

fn solve_two_bone_on(world: &mut World, pose: &mut IkPose, e: Entity) {
    let (Some(c), Some(state)) = (world.get::<TwoBoneIk>(e), world.get::<TwoBoneIkState>(e)) else { return };
    let ready = c.weight > 0.0 && state.binding.problem.is_none() && state.binding.chain.len() >= 3;
    let target = target_global(world, state.binding.target);
    let (Some(target), true) = (target, ready) else {
        if let Some(mut s) = world.get_mut::<TwoBoneIkState>(e) {
            s.binding.last = None;
        }
        return;
    };
    let (c, chain, mid) = (c.clone(), state.binding.chain.clone(), state.mid_index);
    let hint = target_global(world, state.binding.hint).map(|g| g.translation());
    let globals = chain_globals(world, &chain);
    let last = chain.len() - 1;
    let input = solve::TwoBoneInput {
        root: joint(&globals[0]),
        mid: joint(&globals[mid]),
        tip: joint(&globals[last]),
        target: target.translation(),
        target_rotation: c.maintain_target_rotation.then(|| target.rotation()),
        hint,
        weight: c.weight,
        rotation_weight: c.rotation_weight,
        hint_weight: c.hint_weight,
    };
    let out = solve::solve_two_bone(&input);
    let mut wanted = vec![None; chain.len()];
    wanted[0] = Some(out.root);
    wanted[mid] = Some(out.mid);
    if c.maintain_target_rotation {
        wanted[last] = Some(out.tip);
    }
    apply_rotations(world, pose, &chain, &wanted);
    if let Some(mut s) = world.get_mut::<TwoBoneIkState>(e) {
        s.binding.last = Some((out.tip_position, input.target));
    }
}

fn solve_chain_on(world: &mut World, pose: &mut IkPose, e: Entity) {
    let (Some(c), Some(state)) = (world.get::<ChainIk>(e), world.get::<ChainIkState>(e)) else { return };
    let ready = c.weight > 0.0 && state.binding.problem.is_none() && state.binding.chain.len() >= 2;
    let target = target_global(world, state.binding.target);
    let (Some(target), true) = (target, ready) else {
        if let Some(mut s) = world.get_mut::<ChainIkState>(e) {
            s.binding.last = None;
        }
        return;
    };
    let (c, chain, limits) = (c.clone(), state.binding.chain.clone(), state.limits.clone());
    let globals = chain_globals(world, &chain);
    let joints: Vec<Joint> = globals.iter().map(joint).collect();
    let last = chain.len() - 1;
    let goal = joints[last].position.lerp(target.translation(), c.weight.clamp(0.0, 1.0));
    let input = solve::ChainInput {
        joints: &joints,
        base_rotation: parent_global(world, chain[0]).rotation(),
        target: goal,
        limits: &limits,
        iterations: c.iterations.clamp(1, 1000) as usize,
        tolerance: c.tolerance.max(0.0),
    };
    let out = match c.solver {
        ChainSolver::Fabrik => solve::solve_fabrik(&input),
        ChainSolver::Ccd => solve::solve_ccd(&input),
    };
    let mut wanted: Vec<Option<Quat>> = out.rotations.iter().map(|r| Some(*r)).collect();
    wanted[last] = c.maintain_target_rotation.then(|| out.rotations[last].slerp(target.rotation(), c.weight.clamp(0.0, 1.0)));
    apply_rotations(world, pose, &chain, &wanted);
    if let Some(mut s) = world.get_mut::<ChainIkState>(e) {
        s.binding.last = Some((out.tip(), goal));
    }
}

fn solve_look_at_on(world: &mut World, pose: &mut IkPose, e: Entity) {
    let (Some(c), Some(state)) = (world.get::<LookAtIk>(e), world.get::<LookAtIkState>(e)) else { return };
    let ready = c.weight > 0.0 && state.binding.problem.is_none() && !state.bones.is_empty();
    let target = target_global(world, state.binding.target);
    let (Some(target), true) = (target, ready) else {
        if let Some(mut s) = world.get_mut::<LookAtIkState>(e) {
            s.binding.last = None;
        }
        return;
    };
    let (c, chain, listed) = (c.clone(), state.binding.chain.clone(), state.bones.clone());
    let globals = chain_globals(world, &chain);
    let bones: Vec<solve::AimBone> = listed
        .iter()
        .map(|(i, weight, max_angle)| solve::AimBone { joint: joint(&globals[*i]), weight: *weight, max_angle: *max_angle })
        .collect();
    let up = c.keep_upright.then_some((c.up_axis, Vec3::Y));
    let rotations = solve::solve_aim(&bones, c.aim_axis, up, target.translation(), c.weight);
    let mut wanted = vec![None; chain.len()];
    for ((i, ..), r) in listed.iter().zip(&rotations) {
        wanted[*i] = Some(*r);
    }
    apply_rotations(world, pose, &chain, &wanted);
    // Where the last bone's aim axis points now, a unit ahead of it.
    let globals = chain_globals(world, &chain);
    if let (Some((i, ..)), Some(mut s)) = (listed.last(), world.get_mut::<LookAtIkState>(e)) {
        let g = globals[*i];
        let distance = (target.translation() - g.translation()).length();
        let aim = g.rotation() * c.aim_axis.normalize_or_zero();
        s.binding.last = Some((g.translation() + aim * distance, target.translation()));
    }
}

fn solve_feet(world: &mut World, pose: &mut IkPose, e: Entity, dt: f32) {
    let (Some(fp), Some(mut state)) = (world.get::<FootPlacement>(e).cloned(), world.get::<FootPlacementState>(e).cloned()) else { return };
    let Some(model) = state.model else { return };
    if state.problem.is_some() {
        return;
    }
    if fp.weight <= 0.0 {
        if let Some(mut s) = world.get_mut::<FootPlacementState>(e) {
            s.pelvis_offset = 0.0;
            for leg in &mut s.legs {
                leg.offset = 0.0;
                leg.planted = false;
                leg.target = None;
            }
        }
        return;
    }
    let weight = fp.weight.clamp(0.0, 1.0);
    let up = Vec3::Y;
    let ground = global_transform(world, model).translation().y;

    // Each foot's ground height relative to the character's.
    for leg in &mut state.legs {
        let wanted = match leg.hit {
            Some(hit) => {
                leg.planted = true;
                (hit.point.y - ground).clamp(-fp.max_step_down.max(0.0), fp.max_step_up.max(0.0))
            }
            None => {
                leg.planted = false;
                0.0
            }
        };
        leg.offset = solve::smooth(leg.offset, wanted * weight, fp.foot_speed, dt);
    }
    // The pelvis goes down for the lowest planted foot.
    let planted: Vec<f32> = state.legs.iter().filter(|l| l.planted).map(|l| l.offset).collect();
    let wanted = if fp.move_pelvis { solve::pelvis_offset(&planted, fp.max_step_down) } else { 0.0 };
    state.pelvis_offset = solve::smooth(state.pelvis_offset, wanted, fp.pelvis_speed, dt);
    if let Some(pelvis) = state.pelvis
        && state.pelvis_offset != 0.0
        && let Some(mut local) = world.get::<Transform>(pelvis).copied()
    {
        let world_pos = global_transform(world, pelvis).translation() + up * state.pelvis_offset;
        local.translation = parent_global(world, pelvis).affine().inverse().transform_point3(world_pos);
        pose.write(world, pelvis, local);
    }
    // Each leg reaches its foot's spot.
    for leg in &mut state.legs {
        leg.target = None;
        let Some(animated) = leg.animated_foot else { continue };
        if leg.chain.len() < 3 {
            continue;
        }
        let lift = if leg.planted { fp.foot_height_offset * weight } else { 0.0 };
        let target = animated.position + up * (leg.offset + lift);
        let rotation = match leg.hit {
            Some(hit) if fp.align_to_ground => {
                solve::weighted(solve::ground_tilt(up, hit.normal, fp.max_foot_angle.abs().to_radians()), weight) * animated.rotation
            }
            _ => animated.rotation,
        };
        let globals = chain_globals(world, &leg.chain);
        let last = leg.chain.len() - 1;
        let input = solve::TwoBoneInput {
            root: joint(&globals[0]),
            mid: joint(&globals[leg.knee_index]),
            tip: joint(&globals[last]),
            target,
            target_rotation: Some(rotation),
            hint: None,
            weight: 1.0,
            rotation_weight: 1.0,
            hint_weight: 0.0,
        };
        let out = solve::solve_two_bone(&input);
        let mut wanted = vec![None; leg.chain.len()];
        wanted[0] = Some(out.root);
        wanted[leg.knee_index] = Some(out.mid);
        wanted[last] = Some(out.tip);
        apply_rotations(world, pose, &leg.chain, &wanted);
        leg.target = Some(target);
    }
    if let Some(mut s) = world.get_mut::<FootPlacementState>(e) {
        s.pelvis_offset = state.pelvis_offset;
        for (to, from) in s.legs.iter_mut().zip(state.legs) {
            to.offset = from.offset;
            to.planted = from.planted;
            to.target = from.target;
        }
    }
}

/// Right after transform propagation: put back the local transforms the IK
/// wrote, so the next frame starts from the animated pose. The rendered
/// pose (`GlobalTransform`) keeps the IK result.
pub fn restore_ik_pose(world: &mut World) {
    let saved = match world.get_resource_mut::<IkPose>() {
        Some(mut pose) if !pose.saved.is_empty() => std::mem::take(&mut pose.saved),
        _ => return,
    };
    for (e, t) in saved {
        if let Some(mut current) = world.get_mut::<Transform>(e) {
            *current = t;
        }
    }
}

// ---------------------------------------------------------------------------
// GameObject > Animation Rigging > IK Target
// ---------------------------------------------------------------------------

/// `base`, or `base (1)`, `base (2)`… whichever no scene object has.
fn unused_name(world: &mut World, base: &str) -> String {
    let mut q = world.query_filtered::<&Name, Without<EditorOnly>>();
    let names: std::collections::HashSet<String> = q.iter(world).map(|n| n.as_str().to_string()).collect();
    if !names.contains(base) {
        return base.to_string();
    }
    (1..).map(|i| format!("{base} ({i})")).find(|n| !names.contains(n)).unwrap_or_else(|| base.to_string())
}

/// An empty "IK Target". With a constraint selected whose target is not
/// set, it goes where that constraint's tip is and becomes its target
/// (Unity's rig setup: create the target at the effector).
fn spawn_ik_target(world: &mut World, context: Option<Entity>) -> Entity {
    let name = unused_name(world, "IK Target");
    let mut at = Transform::default();
    let mut link: Option<(Entity, IkKind)> = None;
    if let Some(c) = context.filter(|c| world.get_entity(*c).is_ok()) {
        at.translation = global_transform(world, c).translation();
        for kind in [IkKind::TwoBone, IkKind::Chain, IkKind::LookAt] {
            let (target, tip) = match kind {
                IkKind::TwoBone => (world.get::<TwoBoneIk>(c).map(|x| x.target.clone()), world.get::<TwoBoneIkState>(c).and_then(|s| s.binding.chain.last().copied())),
                IkKind::Chain => (world.get::<ChainIk>(c).map(|x| x.target.clone()), world.get::<ChainIkState>(c).and_then(|s| s.binding.chain.last().copied())),
                _ => (world.get::<LookAtIk>(c).map(|x| x.target.clone()), None),
            };
            if target.is_some_and(|t| t.trim().is_empty()) {
                if let Some(tip) = tip {
                    let g = global_transform(world, tip);
                    at = Transform::from_translation(g.translation()).with_rotation(g.rotation());
                } else if kind == IkKind::LookAt {
                    at.translation += Vec3::new(0.0, 1.5, 2.0);
                }
                link = Some((c, kind));
                break;
            }
        }
    }
    let e = world.spawn((Name::new(name.clone()), at, Visibility::default())).id();
    if let Some((c, kind)) = link {
        let mut em = world.entity_mut(c);
        match kind {
            IkKind::TwoBone => {
                if let Some(mut x) = em.get_mut::<TwoBoneIk>() {
                    x.target = name;
                }
            }
            IkKind::Chain => {
                if let Some(mut x) = em.get_mut::<ChainIk>() {
                    x.target = name;
                }
            }
            IkKind::LookAt => {
                if let Some(mut x) = em.get_mut::<LookAtIk>() {
                    x.target = name;
                }
            }
            IkKind::FootPlacement => {}
        }
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::GltfModel;
    use crate::prefab_overrides::{ModelNodeName, ModelSceneRoot};

    #[test]
    fn kinds_parse_from_script_names() {
        assert_eq!(IkKind::parse("LookAt"), Some(IkKind::LookAt));
        assert_eq!(IkKind::parse("two_bone"), Some(IkKind::TwoBone));
        assert_eq!(IkKind::parse("FABRIK"), Some(IkKind::Chain));
        assert_eq!(IkKind::parse("FootPlacement"), Some(IkKind::FootPlacement));
        assert_eq!(IkKind::parse("LeftHand"), None);
        for k in IkKind::ALL {
            assert_eq!(IkKind::parse(k.label()), Some(k));
        }
    }

    /// A model with an arm: Shoulder (at 0) - Elbow (1 along X) - Hand (1
    /// further, bent a little), and a target object.
    fn arm_world() -> (World, Entity, Entity, [Entity; 3]) {
        let mut world = World::new();
        let model = world.spawn((GltfModel::default(), Transform::from_xyz(0.0, 1.0, 0.0))).id();
        let scene = world.spawn((ModelSceneRoot, Transform::default(), ChildOf(model))).id();
        let mut parent = scene;
        let mut bones = Vec::new();
        for (name, t) in [
            ("Shoulder", Transform::default()),
            ("Elbow", Transform::from_xyz(1.0, 0.0, 0.0).with_rotation(Quat::from_rotation_y(0.3))),
            ("Hand", Transform::from_xyz(1.0, 0.0, 0.0)),
        ] {
            let e = world.spawn((Name::new(name), ModelNodeName(name.into()), t, ChildOf(parent))).id();
            bones.push(e);
            parent = e;
        }
        let target = world.spawn((Name::new("Goal"), Transform::from_xyz(0.5, 2.5, 0.5))).id();
        (world, model, target, [bones[0], bones[1], bones[2]])
    }

    #[test]
    fn a_two_bone_constraint_resolves_solves_and_restores() {
        let (mut world, model, target, [shoulder, elbow, hand]) = arm_world();
        world.insert_resource(IkPose::default());
        let ik = TwoBoneIk { tip: "Hand".into(), target: "Goal".into(), ..default() };
        world.entity_mut(model).insert(ik);
        resolve(&mut world, model, IkKind::TwoBone);
        let state = world.get::<TwoBoneIkState>(model).unwrap();
        assert_eq!(state.binding.problem, None);
        assert_eq!(state.binding.chain, vec![shoulder, elbow, hand], "mid and root from the tip's parents");
        assert_eq!(state.binding.paths[2], "Shoulder/Elbow/Hand");
        assert_eq!(state.binding.target, Some(target));
        let before: Vec<Transform> = [shoulder, elbow, hand].iter().map(|e| *world.get::<Transform>(*e).unwrap()).collect();
        solve_ik(&mut world);
        let tip = global_transform(&world, hand).translation();
        let goal = global_transform(&world, target).translation();
        assert!((tip - goal).length() < 1e-3, "the hand reaches the goal: {tip} vs {goal}");
        assert!(world.get::<TwoBoneIkState>(model).unwrap().binding.reach_error().unwrap() < 1e-3);
        // Put back after propagation: the next frame starts from the animated pose.
        restore_ik_pose(&mut world);
        let after: Vec<Transform> = [shoulder, elbow, hand].iter().map(|e| *world.get::<Transform>(*e).unwrap()).collect();
        assert_eq!(before, after);
        // Weight 0: untouched.
        set_weight(&mut world, model, IkKind::TwoBone, 0.0);
        solve_ik(&mut world);
        let untouched: Vec<Transform> = [shoulder, elbow, hand].iter().map(|e| *world.get::<Transform>(*e).unwrap()).collect();
        assert_eq!(before, untouched);
        assert!(world.resource::<IkPose>().saved.is_empty());
    }

    #[test]
    fn problems_are_explained() {
        let (mut world, model, _, _) = arm_world();
        world.entity_mut(model).insert(ChainIk { root: "Shoulder".into(), tip: "Wrist".into(), ..default() });
        resolve(&mut world, model, IkKind::Chain);
        let p = world.get::<ChainIkState>(model).unwrap().binding.problem.clone().unwrap();
        assert!(p.contains("no bone 'Wrist'"), "{p}");
        let lone = world.spawn((Transform::default(), LookAtIk::default())).id();
        resolve(&mut world, lone, IkKind::LookAt);
        assert!(world.get::<LookAtIkState>(lone).unwrap().binding.problem.as_ref().unwrap().contains("not on a model"));
    }

    #[test]
    fn script_names_find_constraints_below_an_object() {
        let (mut world, model, _, _) = arm_world();
        world.entity_mut(model).insert(LookAtIk::default());
        let hand_ik = world.spawn((Name::new("LeftHand"), TwoBoneIk::default(), Transform::default(), ChildOf(model))).id();
        assert_eq!(constraints_named(&world, model, "LookAt"), vec![(model, IkKind::LookAt)]);
        assert_eq!(constraints_named(&world, model, "LeftHand"), vec![(hand_ik, IkKind::TwoBone)]);
        assert_eq!(constraints_named(&world, model, "TwoBoneIK"), vec![(hand_ik, IkKind::TwoBone)]);
        assert!(constraints_named(&world, model, "RightHand").is_empty());
    }
}
