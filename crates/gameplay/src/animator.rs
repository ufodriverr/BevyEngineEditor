//! [`Animator`]: Unity's Animator. Runs an Animator Controller file
//! (`*.animator.ron`, see `editor_runtime::animator`) on the object's glTF
//! model: parameters, layers of states that play the model's clips or blend
//! trees of them, transitions that crossfade between them, animation
//! events and root motion.
//!
//! Scripts set the parameters (`anim_set_float("Speed", 3.0)`,
//! `anim_trigger("Jump")`), play states on any layer and set layer weights:
//! the scripting crate sends `AnimatorRequest`s (Rust game code through
//! [`crate::Animators`]), applied here in [`crate::AnimatorSystems::Apply`]
//! the same frame before the transitions are checked. Editing the controller file (in the Inspector or another
//! program) reloads it, also while playing: each layer's state and the
//! parameter values that still fit are kept.
//!
//! How it plays on Bevy's animation system: the Animator builds its own
//! `AnimationGraph` for the controller (rebuilt when the controller or a
//! mask changes): one blend node per layer with a clip node for every clip
//! of every state (blend tree leaves too), the layers stacked bottom up
//! (`base`, then `blend(base, layer 1)` / `add(base, layer 1)`, ...), each
//! layer's node masked to its Avatar Mask's bones (one Bevy mask group per
//! layer). A layer's weight is its node's weight (and 1 - weight on the
//! layers below it, for Override), changed only when a script or the file
//! sets it. Every frame each layer's state machine steps, its playback
//! (`editor_runtime::animator::playback`) moves the crossfade weights and
//! the normalized times, and each clip node is put at its time (speed 0:
//! the Animator drives time, so a blend tree's clips stay in sync) with its
//! weight (crossfade x blend tree). Events whose time playback passed are
//! sent as `AnimationEventFired`.
//!
//! Some clip nodes play a copy of their clip ([`ClipVariant`], made once
//! per clip and kept while the model is): an Additive layer's clips as
//! translation / scale differences from their first frame
//! (`animator::additive`; their turns are made in each bone's own space by
//! [`apply_additive_rotations`] after Bevy posed the bones), and with root
//! motion on, the Base Layer's clips with the root bone's motion taken out
//! (`animator::root_motion::in_place_clip`). The motion itself is measured
//! from the original clips: `run_animators` notes how far each Base Layer
//! clip played this frame ([`MotionPiece`]), and [`move_by_root_motion`]
//! (right after it) turns that into one `AnimatorMove` per Animator and
//! moves the object, unless a body (the physics crate) or the script takes it.
//!
//! A state's clip is a reference `"<model path>#<clip>"` (the editor stores
//! every clip it picks so; a plain name is a clip of the object's own
//! model). A reference to the model file the object shows plays its own
//! clip directly (`retarget::own_model_clip`); another model's clip is
//! retargeted: the Animator asks for every such clip of its controller with
//! a `RetargetRequest` before it starts, and starts once all are answered.
//!
//! A state's Motion can also be a property clip (`*.anim.ron`, made in the
//! Animation window): it is not a node of the graph; its length counts for
//! the state's time like a clip's, and while the game runs each frame's
//! property clips go on the object's `ClipDrive` (clip, time, weight =
//! crossfade x blend tree share, layer), which
//! `editor_runtime::property_clip` writes: the highest layer that animates
//! a field writes it, clips of one layer blend by weight. An Animator whose
//! object has no model (a door) runs too: its states play property clips.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use bevy::animation::AnimationTargetId;
use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationGraphNode, AnimationNodeIndex, AnimationNodeType};
use bevy::ecs::system::SystemParam;
use bevy::gltf::{Gltf, GltfNode};
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use editor_runtime::animator::additive::{LayerTurn, additive_clip, layered_rotation, turns_bone};
use editor_runtime::animator::events::{events_at_start, events_passed};
use editor_runtime::animator::playback::{LayerPlayback, clip_seek, motion_length};
use editor_runtime::animator::root_motion::{RootBone, RootDelta, blend_deltas, clip_delta, in_place_clip, pick_root};
use editor_runtime::animator::{
    AnimationEventFired, AnimatorCommand, AnimatorController, AnimatorControllerAsset, AnimatorLayerRef, AnimatorLive, AnimatorMachine,
    AnimatorMove, AnimatorParams, AvatarMask, AvatarMaskAsset, BlendLive, ControllerState, EnterState, LayerBlending, LayerLive, LayerView,
    RootMotionBake, RootMotionBody, RootMotionMode, RootMotionReceiver,
};
use editor_runtime::property_clip::{ClipDrive, ClipPose as PropertyPose, EventSpan, PropertyClipAsset, WrapMode, is_property_clip};
use editor_runtime::retarget::{self, ClipRef, ModelAssetsDir, RetargetDone, RetargetRequest, RigSettingsChanged, Skeleton};
use editor_runtime::{GltfModel, SimulationState};

use crate::ModelAnimation;
use crate::animation::{add_player_or, clip_graph, find_clip, restore_pose};

/// Unity's Animator: plays the object's glTF model ([`GltfModel`]) as an
/// Animator Controller file says. Use it or [`ModelAnimation`], not both.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(AnimatorLive, ClipDrive)]
pub struct Animator {
    /// The Animator Controller file (`*.animator.ron`): parameters, states, transitions.
    #[reflect(@editor_runtime::AssetField::AnimatorController)]
    pub controller: String,
    /// Multiplies every state's speed (Unity's Animator.speed).
    pub speed: f32,
    /// Also run while editing (from the default state, with the parameters'
    /// defaults), as a preview in the Scene view.
    pub preview: bool,
    /// Unity's Apply Root Motion: the Base Layer clips' root bone motion
    /// moves this object while playing (or the character controller / rigid
    /// body it is on or under, as its velocity), and the bone stays with the
    /// object. Handled by Script: the script's `on_animator_move(delta_pos,
    /// delta_rot)` gets it instead. Each state's Bake Into Pose options say
    /// what of the motion stays in the pose.
    pub root_motion: RootMotionMode,
    /// The bone whose motion is the root motion (its path in the model,
    /// "Armature/Hips"). Empty: the highest bone the clips move.
    #[reflect(@editor_runtime::AssetField::Bone)]
    pub root_bone: String,
}

impl Default for Animator {
    fn default() -> Self {
        Self { controller: String::new(), speed: 1.0, preview: false, root_motion: RootMotionMode::Off, root_bone: String::new() }
    }
}

/// A clip the controller names by reference ("models/wolf.fbx#run").
#[derive(Clone, Debug)]
enum RefClip {
    /// Asked for with a `RetargetRequest`; the answer is not there yet.
    Waiting,
    /// Retargeted onto this model, or the model's own clip.
    Ready(Handle<AnimationClip>),
    /// It can't play (said once, in the log).
    Failed,
}

/// The model's animation player, ready for the Animator.
struct ModelRig {
    /// The entity with the `AnimationPlayer` inside the spawned model.
    player: Entity,
    /// Every clip of the model (name, clip), in file order.
    clips: Vec<(String, Handle<AnimationClip>)>,
    /// The model's node transforms before any animation ran, restored on stop.
    rest_pose: Vec<(Entity, Transform)>,
    /// The model file the object shows (its `GltfModel` path), to tell a
    /// reference to its own model from another model's.
    model_file: String,
    /// The clips the controller names by reference: other models'
    /// (retargeted) and its own model's (played directly).
    external: HashMap<String, RefClip>,
}

impl ModelRig {
    /// The clip a state names (its name in any case, or its number; or
    /// another model's clip once it is retargeted).
    fn clip(&self, name: &str) -> Option<&Handle<AnimationClip>> {
        if let ClipRef::Other { .. } = retarget::parse_clip_ref(name) {
            return match self.external.get(name.trim()) {
                Some(RefClip::Ready(clip)) => Some(clip),
                _ => None,
            };
        }
        self.own_clip(name)
    }

    /// A clip of the model's own, by name or number.
    fn own_clip(&self, name: &str) -> Option<&Handle<AnimationClip>> {
        let names: Vec<&str> = self.clips.iter().map(|(n, _)| n.as_str()).collect();
        find_clip(&names, name).map(|i| &self.clips[i].1)
    }

    /// Resolve the controller's clip references not seen yet (every layer,
    /// blend tree leaves too): one to the object's own model plays its own
    /// clip directly; another model's is asked for (retargeting). Returns
    /// whether some are still on their way.
    fn request_external(
        &mut self,
        c: &AnimatorController,
        model: Entity,
        assets: Option<&Path>,
        who: &str,
        requests: &mut MessageWriter<RetargetRequest>,
    ) -> bool {
        for reference in c.all_clips() {
            if !matches!(retarget::parse_clip_ref(reference), ClipRef::Other { .. }) || self.external.contains_key(reference) {
                continue;
            }
            if let Some(own) = retarget::own_model_clip(reference, assets, &self.model_file) {
                let answer = match self.own_clip(own) {
                    Some(clip) => RefClip::Ready(clip.clone()),
                    None => {
                        warn!("Animator on {who}: '{reference}': the model has no clip '{own}' (it has: {})", self.clip_names());
                        RefClip::Failed
                    }
                };
                self.external.insert(reference.to_string(), answer);
                continue;
            }
            self.external.insert(reference.to_string(), RefClip::Waiting);
            requests.write(RetargetRequest { requester: model, target_root: model, reference: reference.to_string() });
        }
        self.external.values().any(|e| matches!(e, RefClip::Waiting))
    }

    fn clip_names(&self) -> String {
        self.clips.iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>().join(", ")
    }

    /// Why a clip can't play, for the log.
    fn why_missing(&self, clip: &str) -> String {
        if clip.trim().is_empty() {
            return "no clip".into();
        }
        if let ClipRef::Other { .. } = retarget::parse_clip_ref(clip) {
            return match self.external.get(clip.trim()) {
                Some(RefClip::Waiting) => format!("'{clip}' is still being retargeted"),
                _ => format!("'{clip}' can't play (see the log)"),
            };
        }
        format!("the model has no clip '{clip}' (it has: {})", self.clip_names())
    }
}

enum Rig {
    /// Waiting for the model to load and spawn under the object.
    Loading,
    Ready(ModelRig),
    /// The model has no animations, or the object also has a
    /// ModelAnimation (said once, in the log).
    Failed,
}

/// A copy of a clip that a clip node plays instead of the clip itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ClipVariant {
    /// The Base Layer with root motion on: the root bone's motion taken out
    /// (what the state's Bake Into Pose keeps stays in).
    InPlace(RootMotionBake),
    /// An Additive layer: the clip's change from its first frame.
    Additive,
}

/// Makes (once) and keeps the clip copies an Animator plays.
struct ClipMaker<'a> {
    clips: &'a mut Assets<AnimationClip>,
    variants: &'a mut HashMap<(AssetId<AnimationClip>, ClipVariant), Handle<AnimationClip>>,
    /// The root motion bone (root motion on and found).
    root: Option<&'a RootBone>,
}

impl ClipMaker<'_> {
    /// What a clip node plays for `source` on layer `k` (of blending
    /// `blending`) in `state`: the clip itself, or its copy.
    fn play_clip(&mut self, source: &Handle<AnimationClip>, k: usize, blending: LayerBlending, state: &ControllerState) -> Handle<AnimationClip> {
        let variant = match (k, blending) {
            (0, _) if self.root.is_some() => ClipVariant::InPlace(state.root_motion),
            (k, LayerBlending::Additive) if k > 0 => ClipVariant::Additive,
            _ => return source.clone(),
        };
        let key = (source.id(), variant);
        if let Some(h) = self.variants.get(&key) {
            return h.clone();
        }
        let Some(clip) = self.clips.get(source) else { return source.clone() };
        let made = match (variant, self.root) {
            (ClipVariant::InPlace(bake), Some(root)) => in_place_clip(clip, root, bake),
            (ClipVariant::Additive, _) => additive_clip(clip),
            (ClipVariant::InPlace(_), None) => return source.clone(),
        };
        let h = self.clips.add(made);
        self.variants.insert(key, h.clone());
        h
    }
}

/// One layer of the Animator's graph.
struct BuiltLayer {
    /// The layer's blend node (its Avatar Mask is on it).
    node: AnimationNodeIndex,
    /// Layers over the Base Layer: the node of the layers below, which it
    /// is blended with.
    below: Option<AnimationNodeIndex>,
    blending: LayerBlending,
    /// Per state, per clip it plays (`ControllerState::leaves` order):
    /// the clip node and the clip (the original, also when the node plays a
    /// copy: lengths and root motion are read from it); None when the clip
    /// can't play.
    states: Vec<Vec<Option<(AnimationNodeIndex, Handle<AnimationClip>)>>>,
}

/// One layer while the Animator runs.
struct LayerRun {
    machine: AnimatorMachine,
    playback: LayerPlayback,
    /// Its weight now (the file's; a script may set another).
    weight: f32,
}

/// A running Animator: its graph and its layers.
struct Running {
    graph: Handle<AnimationGraph>,
    built: Vec<BuiltLayer>,
    layers: Vec<LayerRun>,
    /// Root motion's bone (root motion on and a bone found), or why there is none.
    root: Result<Option<RootBone>, String>,
}

/// Whether the Animator runs.
enum Playback {
    /// Editing without preview: the model is in its rest pose.
    Stopped,
    /// Asked to start; starts once the model, the controller, its masks and
    /// the other models' clips it names have loaded.
    Starting,
    Running(Running),
}

/// How far one Base Layer clip played this frame (for root motion).
#[derive(Clone, Debug)]
struct MotionPiece {
    /// The original clip.
    clip: Handle<AnimationClip>,
    duration: f32,
    /// Normalized times before and after this frame.
    from: f32,
    to: f32,
    looped: bool,
    /// Its share now (crossfade x blend tree).
    weight: f32,
    bake: RootMotionBake,
}

/// Runtime state of an [`Animator`] (not saved).
#[derive(Component)]
pub struct AnimatorRuntime {
    gltf: Handle<Gltf>,
    controller: Handle<AnimatorControllerAsset>,
    /// The controller path `controller` was loaded from.
    controller_path: String,
    /// The Avatar Masks its layers use, by path (loaded when it starts).
    masks: HashMap<String, Handle<AvatarMaskAsset>>,
    rig: Rig,
    playback: Playback,
    /// The root motion settings it was set up with (another mode or bone
    /// sets it up again).
    root_setup: (RootMotionMode, String),
    /// Clip copies made for it (additive layers, in-place clips), by clip.
    variants: HashMap<(AssetId<AnimationClip>, ClipVariant), Handle<AnimationClip>>,
    /// This frame's Base Layer clip advances, from `run_animators` to
    /// [`move_by_root_motion`] (taken there).
    motion: Vec<MotionPiece>,
    /// The property clips (`*.anim.ron`) its states play, by path (kept loaded).
    prop_clips: HashMap<String, Handle<PropertyClipAsset>>,
    /// This frame's layers over the Base Layer while one of them is
    /// Additive, from `run_animators` to [`apply_additive_rotations`].
    additive: Option<AdditiveFrame>,
    /// The bones each clip turns (filled once per clip it plays).
    turned_bones: HashMap<AssetId<AnimationClip>, HashSet<AnimationTargetId>>,
}

/// One layer over the Base Layer this frame (see [`AdditiveFrame`]).
struct FrameLayer {
    additive: bool,
    weight: f32,
    /// Its Avatar Mask's group (0: none).
    mask_bit: u64,
    /// Additive layers: the original clips playing, (clip, seconds, weight).
    clips: Vec<(Handle<AnimationClip>, f32, f32)>,
}

/// What [`apply_additive_rotations`] needs of a frame: the layers over the
/// Base Layer, bottom up, and the bones the non-Additive layers turned (the
/// others take their turn from the rest pose).
struct AdditiveFrame {
    layers: Vec<FrameLayer>,
    turned_below: HashSet<AnimationTargetId>,
}

impl AnimatorRuntime {
    /// Whether the Animator is running its controller now.
    pub fn is_running(&self) -> bool {
        matches!(self.playback, Playback::Running(_))
    }

    /// The model's clip names (empty until it has loaded).
    pub fn clip_names(&self) -> impl Iterator<Item = &str> {
        let clips = match &self.rig {
            Rig::Ready(r) => r.clips.as_slice(),
            Rig::Loading | Rig::Failed => &[],
        };
        clips.iter().map(|(n, ..)| n.as_str())
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_message::<editor_runtime::animator::AnimatorRequest>()
        .add_message::<AnimationEventFired>()
        .add_message::<AnimatorMove>()
        .add_observer(on_model_respawned)
        .add_observer(on_runtime_removed)
        // Play starts from the default state; Stop puts the model back (or restarts the preview).
        .add_systems(OnTransition { exited: SimulationState::Editing, entered: SimulationState::Playing }, restart_animators)
        .add_systems(OnEnter(SimulationState::Editing), restart_animators)
        // Rhai's requests are sent when the scripts have run; Rust game code
        // orders itself `before = AnimatorSystems::Apply`.
        .configure_sets(Update, crate::AnimatorSystems::Apply.after(editor_scripting::RunScripts))
        .add_systems(
            Update,
            (restart_on_rig_change, setup_animators, receive_retargeted, animator_changed, reload_controllers, run_animators, move_by_root_motion)
                .chain()
                .in_set(crate::AnimatorSystems::Apply),
        )
        // Additive layers' turns, on the pose Bevy made and under the IK.
        .add_systems(
            PostUpdate,
            apply_additive_rotations
                .after(bevy::app::AnimationSystems)
                .before(editor_runtime::ik::IkSystems::Resolve)
                .before(bevy::transform::TransformSystems::Propagate),
        );
}

fn label(name: Option<&Name>) -> &str {
    name.map(|n| n.as_str()).unwrap_or("?")
}

/// Whether an Animator should run in this simulation state.
fn should_run(sim: SimulationState, animator: &Animator) -> bool {
    match sim {
        SimulationState::Editing => animator.preview,
        SimulationState::Playing | SimulationState::Paused => true,
    }
}

/// The root motion settings an Animator is set up for.
fn root_setup(animator: &Animator) -> (RootMotionMode, String) {
    (animator.root_motion, animator.root_bone.trim().to_string())
}

/// A model (re)spawned its glTF scene: the old player is gone, set up again.
fn on_model_respawned(ev: On<WorldInstanceReady>, mut commands: Commands, q: Query<(), With<AnimatorRuntime>>) {
    if q.contains(ev.entity) {
        commands.entity(ev.entity).remove::<AnimatorRuntime>();
    }
}

/// When the runtime goes away (component removed, model or controller
/// changed, entity despawned): stop and put the model back in its rest pose.
fn on_runtime_removed(
    ev: On<Remove, AnimatorRuntime>,
    runtimes: Query<&AnimatorRuntime>,
    mut players: Query<&mut AnimationPlayer>,
    mut transforms: Query<&mut Transform>,
) {
    let Ok(rt) = runtimes.get(ev.entity) else { return };
    if let Rig::Ready(rig) = &rt.rig {
        if let Ok(mut player) = players.get_mut(rig.player) {
            player.stop_all();
        }
        restore_pose(&rig.rest_pose, &mut transforms);
    }
}

type Players<'w, 's> = Query<'w, 's, (&'static mut AnimationPlayer, &'static mut AnimationGraphHandle)>;

/// The assets an Animator reads and makes.
#[derive(SystemParam)]
struct AnimAssets<'w> {
    asset_server: Res<'w, AssetServer>,
    controllers: Res<'w, Assets<AnimatorControllerAsset>>,
    masks: Res<'w, Assets<AvatarMaskAsset>>,
    clips: ResMut<'w, Assets<AnimationClip>>,
    graphs: ResMut<'w, Assets<AnimationGraph>>,
    gltfs: Res<'w, Assets<Gltf>>,
    gltf_nodes: Res<'w, Assets<GltfNode>>,
    assets_dir: Option<Res<'w, ModelAssetsDir>>,
    prop_assets: Res<'w, Assets<PropertyClipAsset>>,
}

/// Load the property clips a controller's states play (kept by path).
fn load_property_clips(handles: &mut HashMap<String, Handle<PropertyClipAsset>>, c: &AnimatorController, server: &AssetServer) {
    for clip in c.all_clips().into_iter().filter(|c| is_property_clip(c)) {
        // (Kept by the text the state stores; loaded by its path with forward slashes.)
        let path = clip.trim().replace('\\', "/");
        handles.entry(clip.trim().to_string()).or_insert_with(|| server.load(path));
    }
}

/// A property clip's length in seconds (0 until it has loaded).
fn property_clip_length(handles: &HashMap<String, Handle<PropertyClipAsset>>, assets: &Assets<PropertyClipAsset>, clip: &str) -> f32 {
    handles.get(clip.trim()).and_then(|h| assets.get(h)).map_or(0.0, |c| c.0.length)
}

/// The spawned model's entities, for the graph's masks.
#[derive(SystemParam)]
struct ModelTree<'w, 's> {
    children: Query<'w, 's, &'static Children>,
    targets: Query<'w, 's, &'static AnimationTargetId>,
    names: Query<'w, 's, &'static Name>,
    parents: Query<'w, 's, &'static ChildOf>,
}

/// Stop what the Animator plays and put the model in its rest pose; the
/// live view starts over (parameters set from now on are kept for the start).
fn stop(rt: &mut AnimatorRuntime, live: &mut AnimatorLive, players: &mut Players, transforms: &mut Query<&mut Transform>) {
    if let Rig::Ready(rig) = &rt.rig {
        if let Ok((mut player, _)) = players.get_mut(rig.player) {
            player.stop_all();
        }
        restore_pose(&rig.rest_pose, transforms);
    }
    rt.playback = Playback::Stopped;
    rt.motion.clear();
    *live = AnimatorLive::default();
}

/// What the graph build needs to know about the spawned model: every
/// animated node's target id and its path of names from the model object
/// down (Avatar Masks match it).
fn target_paths(model: Entity, tree: &ModelTree) -> Vec<(AnimationTargetId, String)> {
    tree.children
        .iter_descendants(model)
        .filter_map(|d| {
            let id = *tree.targets.get(d).ok()?;
            let mut parts: Vec<&str> = Vec::new();
            let mut at = d;
            while at != model {
                if let Ok(n) = tree.names.get(at) {
                    parts.push(n.as_str());
                }
                match tree.parents.get(at) {
                    Ok(p) => at = p.parent(),
                    Err(_) => break,
                }
            }
            parts.reverse();
            Some((id, parts.join("/")))
        })
        .collect()
}

/// Build the Animator's graph for a controller (see the module docs):
/// every layer's clips under its blend node, the layers stacked, masks set.
/// Layer weights are put in afterwards ([`apply_layer_weights`]).
fn build_graph(
    c: &AnimatorController,
    rig: &ModelRig,
    masks: &HashMap<String, AvatarMask>,
    targets: &[(AnimationTargetId, String)],
    maker: &mut ClipMaker,
    who: &str,
) -> (AnimationGraph, Vec<BuiltLayer>) {
    let mut g = AnimationGraph::new();
    let mut built: Vec<BuiltLayer> = Vec::new();
    let mut stack: Option<AnimationNodeIndex> = None;
    for k in 0..c.layer_count() {
        let Some(view) = c.layer_view(k) else { continue };
        let layer = k.checked_sub(1).and_then(|i| c.layers.get(i));
        let blending = layer.map_or(LayerBlending::Override, |l| l.blending);
        // A mask: the bones it leaves out join mask group k, which the layer's node masks.
        let mut mask_bits = 0u64;
        if let Some(path) = layer.map(|l| l.mask.trim()).filter(|m| !m.is_empty()) {
            match (masks.get(path), k < 64) {
                (Some(mask), true) => {
                    mask_bits = 1u64 << k;
                    for (id, node_path) in targets {
                        if !mask.includes(node_path) {
                            *g.mask_groups.entry(*id).or_default() |= mask_bits;
                        }
                    }
                }
                (Some(_), false) => warn!("Animator on {who}: layer {k} can't have a mask (64 layers at most)"),
                (None, _) => {}
            }
        }
        let node = g.graph.add_node(AnimationGraphNode { node_type: AnimationNodeType::Blend, mask: mask_bits, weight: 1.0 });
        let states: Vec<Vec<Option<(AnimationNodeIndex, Handle<AnimationClip>)>>> = view
            .states
            .iter()
            .map(|s| {
                s.leaves()
                    .iter()
                    .map(|leaf| {
                        let source = rig.clip(leaf.clip)?;
                        let plays = maker.play_clip(source, k, blending, s);
                        Some((g.add_clip(plays, 1.0, node), source.clone()))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let below = stack;
        stack = Some(match below {
            None => node,
            Some(b) => {
                let kind = match blending {
                    LayerBlending::Override => AnimationNodeType::Blend,
                    LayerBlending::Additive => AnimationNodeType::Add,
                };
                // (The layers below have the lower node index: an Add node starts from them.)
                let combine = g.graph.add_node(AnimationGraphNode { node_type: kind, mask: 0, weight: 1.0 });
                g.add_edge(combine, b);
                g.add_edge(combine, node);
                combine
            }
        });
        built.push(BuiltLayer { node, below, blending, states });
    }
    if let Some(top) = stack {
        let root = g.root;
        g.add_edge(root, top);
    }
    (g, built)
}

/// Put the layers' weights in the graph: an Override layer weighs `w`
/// against `1 - w` for the layers below it, an Additive one adds `w` of
/// itself to them.
fn apply_layer_weights(g: &mut AnimationGraph, built: &[BuiltLayer], weights: &[f32]) {
    for (layer, w) in built.iter().zip(weights) {
        let Some(below) = layer.below else { continue };
        let w = w.clamp(0.0, 1.0);
        if let Some(n) = g.get_mut(layer.node) {
            n.weight = w;
        }
        if let Some(n) = g.get_mut(below) {
            n.weight = match layer.blending {
                LayerBlending::Override => 1.0 - w,
                LayerBlending::Additive => 1.0,
            };
        }
    }
}

/// Keep each layer's state (by name) and time when the Animator is set up
/// again for an edited controller or mask (from its live view).
fn kept_state(view: LayerView<'_>, live: &AnimatorLive, k: usize) -> Option<(usize, f32)> {
    let l = live.layer(k)?;
    Some((view.state_index(&l.state)?, l.state_time))
}

/// The root motion bone for an Animator with root motion on: `Ok(None)`
/// when it is off, an error saying why there is none.
fn find_root(animator: &Animator, c: &AnimatorController, rig: &ModelRig, gltf: Option<&Gltf>, a: &AnimAssets) -> Result<Option<RootBone>, String> {
    if !animator.root_motion.is_on() {
        return Ok(None);
    }
    let gltf = gltf.ok_or("the model has not loaded")?;
    let sk = Skeleton::from_gltf(gltf, &a.gltf_nodes).ok_or("the model's nodes have not loaded")?;
    let sources: Vec<&AnimationClip> = c
        .layer_view(0)
        .map(|v| v.states.iter().flat_map(|s| s.leaves()).filter_map(|leaf| rig.clip(leaf.clip)).filter_map(|h| a.clips.get(h)).collect())
        .unwrap_or_default();
    pick_root(&sk, &sources, &animator.root_bone).map(Some)
}

/// Start (or set up again) the Animator for its controller: build and
/// install the graph, start every layer (in `keep`'s states when given).
#[allow(clippy::too_many_arguments)]
fn start_running(
    entity: Entity,
    c: &AnimatorController,
    rig: &ModelRig,
    masks: &HashMap<String, AvatarMask>,
    targets: &[(AnimationTargetId, String)],
    keep: Option<&AnimatorLive>,
    root: Result<Option<RootBone>, String>,
    variants: &mut HashMap<(AssetId<AnimationClip>, ClipVariant), Handle<AnimationClip>>,
    a: &mut AnimAssets,
    player: &mut AnimationPlayer,
    graph_handle: &mut AnimationGraphHandle,
    fired: &mut MessageWriter<AnimationEventFired>,
    who: &str,
) -> Result<Running, String> {
    if let Err(e) = &root {
        warn!("Animator on {who}: no root motion: {e}");
    }
    let (mut g, built) = {
        let mut maker = ClipMaker { clips: &mut a.clips, variants, root: root.as_ref().ok().and_then(|r| r.as_ref()) };
        build_graph(c, rig, masks, targets, &mut maker, who)
    };
    let mut layers = Vec::new();
    for k in 0..c.layer_count() {
        let view = c.layer_view(k).ok_or("no such layer")?;
        let weight = if k == 0 { 1.0 } else { c.layers[k - 1].weight };
        let kept = keep.and_then(|live| kept_state(view, live, k));
        let (machine, playback) = match kept {
            Some((state, time)) => {
                let mut playback = LayerPlayback::default();
                playback.enter(state, 0.0);
                playback.plays[0].time = time;
                (AnimatorMachine { current: state, phase: editor_runtime::animator::AnimatorPhase::Playing }, playback)
            }
            None => {
                let (machine, enter) =
                    AnimatorMachine::start(view).map_err(|e| format!("{}: {e}", c.layer_name(k).unwrap_or("?")))?;
                let mut playback = LayerPlayback::default();
                playback.enter(enter.state, 0.0);
                fire_start_events(entity, k, view, enter.state, fired);
                (machine, playback)
            }
        };
        layers.push(LayerRun { machine, playback, weight });
    }
    for (k, layer) in built.iter().enumerate() {
        let Some(view) = c.layer_view(k) else { continue };
        for (s, leaves) in layer.states.iter().enumerate() {
            let state = &view.states[s];
            for (leaf, node) in state.leaves().iter().zip(leaves) {
                if node.is_none() && !is_property_clip(leaf.clip) {
                    warn!("Animator on {who}: state '{}': {}", state.name, rig.why_missing(leaf.clip));
                }
            }
        }
    }
    let weights: Vec<f32> = layers.iter().map(|l| l.weight).collect();
    apply_layer_weights(&mut g, &built, &weights);
    player.stop_all();
    let graph = a.graphs.add(g);
    *graph_handle = AnimationGraphHandle(graph.clone());
    Ok(Running { graph, built, layers, root })
}

/// The live view of root motion for a running Animator.
fn root_live(running: &Running) -> editor_runtime::animator::RootMotionLive {
    match &running.root {
        Ok(Some(root)) => editor_runtime::animator::RootMotionLive { bone: root.path.clone(), ..default() },
        Ok(None) => default(),
        Err(e) => editor_runtime::animator::RootMotionLive { problem: e.clone(), ..default() },
    }
}

/// The events at the start of a state just entered.
fn fire_start_events(entity: Entity, layer: usize, view: LayerView<'_>, state: usize, fired: &mut MessageWriter<AnimationEventFired>) {
    let Some(s) = view.states.get(state) else { return };
    for i in events_at_start(&s.events) {
        let e = &s.events[i];
        fired.write(AnimationEventFired {
            entity,
            layer,
            state: s.name.clone(),
            function: e.function.clone(),
            argument: e.argument.clone(),
        });
    }
}

/// The masks a controller's layers use, loaded (asked for when not yet).
/// None while one is still loading; a mask that failed to load is left out
/// (its layer drives every bone; said in the log).
fn loaded_masks(
    masks_in: &mut HashMap<String, Handle<AvatarMaskAsset>>,
    c: &AnimatorController,
    asset_server: &AssetServer,
    masks: &Assets<AvatarMaskAsset>,
    who: &str,
) -> Option<HashMap<String, AvatarMask>> {
    let mut out = HashMap::new();
    let mut waiting = false;
    for path in c.masks() {
        let handle = masks_in.entry(path.to_string()).or_insert_with(|| asset_server.load(path.to_string())).clone();
        match masks.get(&handle) {
            Some(m) => {
                out.insert(path.to_string(), m.0.clone());
            }
            None => match asset_server.get_load_state(&handle) {
                Some(bevy::asset::LoadState::Failed(e)) => {
                    warn!("Animator on {who}: the Avatar Mask '{path}' can't be read: {e}");
                }
                _ => waiting = true,
            },
        }
    }
    (!waiting).then_some(out)
}

/// Start a `Starting` Animator once its model, its controller, its masks
/// and the other models' clips it names are there.
#[allow(clippy::too_many_arguments)]
fn try_start(
    entity: Entity,
    rt: &mut AnimatorRuntime,
    animator: &Animator,
    live: &mut AnimatorLive,
    a: &mut AnimAssets,
    tree: &ModelTree,
    players: &mut Players,
    requests: &mut MessageWriter<RetargetRequest>,
    fired: &mut MessageWriter<AnimationEventFired>,
    name: Option<&Name>,
) {
    if !matches!((&rt.playback, &rt.rig), (Playback::Starting, Rig::Ready(_))) {
        return;
    }
    let Some(c) = a.controllers.get(&rt.controller).map(|x| x.0.clone()) else { return };
    let Some(masks) = loaded_masks(&mut rt.masks, &c, &a.asset_server, &a.masks, label(name)) else { return };
    load_property_clips(&mut rt.prop_clips, &c, &a.asset_server);
    let assets = a.assets_dir.as_deref().map(|d| d.0.clone());
    let Rig::Ready(rig) = &mut rt.rig else { return };
    // Other models' clips: asked for now; their answers come in later frames.
    if rig.request_external(&c, entity, assets.as_deref(), label(name), requests) {
        return;
    }
    // The graph handle goes on the player with commands: next frame.
    let Ok((mut player, mut graph_handle)) = players.get_mut(rig.player) else { return };
    let targets = target_paths(entity, tree);
    live.parameters = AnimatorParams::for_controller(&c, &live.parameters);
    let root = find_root(animator, &c, rig, a.gltfs.get(&rt.gltf), a);
    let started = start_running(
        entity,
        &c,
        rig,
        &masks,
        &targets,
        None,
        root,
        &mut rt.variants,
        a,
        &mut player,
        &mut graph_handle,
        fired,
        label(name),
    );
    match started {
        Ok(running) => {
            live.ready = true;
            live.root_motion = root_live(&running);
            rt.playback = Playback::Running(running);
        }
        Err(e) => {
            warn!("Animator on {}: {}: {e}", label(name), animator.controller);
            rt.playback = Playback::Stopped;
        }
    }
}

/// Load the model and the controller of new Animators, and find the model's
/// animation player once its scene has spawned.
#[allow(clippy::too_many_arguments)]
fn setup_animators(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    sim: Res<State<SimulationState>>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    changed_models: Query<Entity, (With<AnimatorRuntime>, Changed<GltfModel>)>,
    without_runtime: Query<(Entity, &Animator, &GltfModel), Without<AnimatorRuntime>>,
    without_model: Query<(Entity, &Animator), (Without<AnimatorRuntime>, Without<GltfModel>)>,
    mut runtimes: Query<(Entity, &mut AnimatorRuntime, Option<&Name>, Has<ModelAnimation>, Option<&GltfModel>)>,
    children: Query<&Children>,
    has_player: Query<(), With<AnimationPlayer>>,
    transforms: Query<&Transform>,
) {
    // Another model file: start over.
    for e in &changed_models {
        commands.entity(e).remove::<AnimatorRuntime>();
    }
    for (entity, animator, model) in &without_runtime {
        let path = model.path.trim();
        let controller_path = animator.controller.trim();
        if path.is_empty() || controller_path.is_empty() {
            continue;
        }
        commands.entity(entity).insert(AnimatorRuntime {
            gltf: asset_server.load(path.to_string()),
            controller: asset_server.load(controller_path.to_string()),
            controller_path: controller_path.to_string(),
            masks: HashMap::new(),
            rig: Rig::Loading,
            playback: if should_run(*sim.get(), animator) { Playback::Starting } else { Playback::Stopped },
            root_setup: root_setup(animator),
            variants: HashMap::new(),
            motion: Vec::new(),
            prop_clips: HashMap::new(),
            additive: None,
            turned_bones: HashMap::new(),
        });
    }
    // No model (a door, a lamp): its states play property clips. The
    // Animator gets an empty animation player on its own object, so it
    // runs the same way (its graph has no clip nodes).
    for (entity, animator) in &without_model {
        let controller_path = animator.controller.trim();
        if controller_path.is_empty() {
            continue;
        }
        commands.entity(entity).insert((AnimationPlayer::default(), AnimationGraphHandle(graphs.add(AnimationGraph::new()))));
        commands.entity(entity).insert(AnimatorRuntime {
            gltf: Handle::default(),
            controller: asset_server.load(controller_path.to_string()),
            controller_path: controller_path.to_string(),
            masks: HashMap::new(),
            rig: Rig::Ready(ModelRig { player: entity, clips: Vec::new(), rest_pose: Vec::new(), model_file: String::new(), external: HashMap::new() }),
            playback: if should_run(*sim.get(), animator) { Playback::Starting } else { Playback::Stopped },
            root_setup: root_setup(animator),
            variants: HashMap::new(),
            motion: Vec::new(),
            prop_clips: HashMap::new(),
            additive: None,
            turned_bones: HashMap::new(),
        });
    }
    for (entity, mut rt, name, has_model_animation, model) in &mut runtimes {
        if !matches!(rt.rig, Rig::Loading) {
            continue;
        }
        if has_model_animation {
            warn!("Animator on {}: the object also has a ModelAnimation; remove one of the two", label(name));
            rt.rig = Rig::Failed;
            continue;
        }
        let Some(gltf) = gltfs.get(&rt.gltf) else {
            if let Some(bevy::asset::LoadState::Failed(_)) = asset_server.get_load_state(&rt.gltf) {
                rt.rig = Rig::Failed;
            }
            continue;
        };
        // Wait until the model's scene has been spawned under the entity.
        if !children.get(entity).is_ok_and(|c| !c.is_empty()) {
            continue;
        }
        let Some(player) = children.iter_descendants(entity).find(|d| has_player.contains(*d)) else {
            // No clips of its own: it can still play other models' clips.
            let label = label(name).to_string();
            add_player_or(&mut commands, entity, move |world| {
                warn!("Animator on {label}: the model has no animations");
                if let Some(mut rt) = world.get_mut::<AnimatorRuntime>(entity) {
                    rt.rig = Rig::Failed;
                }
            });
            continue;
        };
        let (_, clips) = clip_graph(gltf);
        let clips = clips.into_iter().map(|(name, _, clip)| (name, clip)).collect();
        let rest_pose = children.iter_descendants(entity).filter_map(|d| transforms.get(d).ok().map(|t| (d, *t))).collect();
        // The Animator's own graph replaces this one when it starts.
        commands.entity(player).insert(AnimationGraphHandle(graphs.add(AnimationGraph::new())));
        let model_file = model.map(|m| m.path.trim().to_string()).unwrap_or_default();
        rt.rig = Rig::Ready(ModelRig { player, clips, rest_pose, model_file, external: HashMap::new() });
    }
}

/// A model's rig settings changed (Rig tab > Apply): Animators playing
/// other models' clips set up again (from the default state), so they
/// retarget with the new settings.
fn restart_on_rig_change(mut changed: MessageReader<RigSettingsChanged>, mut commands: Commands, q: Query<(Entity, &AnimatorRuntime)>) {
    if changed.read().count() == 0 {
        return;
    }
    for (entity, rt) in &q {
        if let Rig::Ready(rig) = &rt.rig
            && !rig.external.is_empty()
        {
            commands.entity(entity).remove::<AnimatorRuntime>();
        }
    }
}

/// Answers to `RetargetRequest`s: another model's clip is ready to play. A
/// `Starting` Animator starts once all its clips are answered; a running
/// one whose edited controller named a new clip set up again then.
fn receive_retargeted(mut done: MessageReader<RetargetDone>, mut q: Query<(&mut AnimatorRuntime, Option<&Name>)>) {
    for d in done.read() {
        let Ok((mut rt, name)) = q.get_mut(d.requester) else { continue };
        let Rig::Ready(rig) = &mut rt.rig else { continue };
        if !matches!(rig.external.get(&d.reference), Some(RefClip::Waiting)) {
            continue;
        }
        let answer = match &d.result {
            Ok(clip) => RefClip::Ready(clip.clone()),
            Err(e) => {
                warn!("Animator on {}: '{}': {e}", label(name), d.reference);
                RefClip::Failed
            }
        };
        rig.external.insert(d.reference.clone(), answer);
    }
}

/// The Inspector (or a script, or undo) changed an Animator: another
/// controller file or other root motion settings set it up again;
/// otherwise it starts or stops as its preview flag says (a new speed is
/// read every frame).
#[allow(clippy::type_complexity)]
fn animator_changed(
    mut commands: Commands,
    sim: Res<State<SimulationState>>,
    mut q: Query<(Entity, &Animator, &mut AnimatorRuntime, &mut AnimatorLive), Changed<Animator>>,
    mut players: Players,
    mut transforms: Query<&mut Transform>,
) {
    for (entity, animator, mut rt, mut live) in &mut q {
        let rt = &mut *rt;
        if rt.controller_path != animator.controller.trim() || rt.root_setup != root_setup(animator) {
            commands.entity(entity).remove::<AnimatorRuntime>();
            continue;
        }
        if !should_run(*sim.get(), animator) {
            match rt.playback {
                Playback::Running(_) => stop(rt, &mut live, &mut players, &mut transforms),
                Playback::Starting => rt.playback = Playback::Stopped,
                Playback::Stopped => {}
            }
            continue;
        }
        if matches!(rt.playback, Playback::Stopped) {
            rt.playback = Playback::Starting;
        }
    }
}

/// Play started or stopped: every Animator starts over (from the default
/// state and the parameters' defaults) or stops.
fn restart_animators(
    sim: Res<State<SimulationState>>,
    mut q: Query<(&Animator, &mut AnimatorRuntime, &mut AnimatorLive)>,
    mut players: Players,
    mut transforms: Query<&mut Transform>,
) {
    for (animator, mut rt, mut live) in &mut q {
        stop(&mut rt, &mut live, &mut players, &mut transforms);
        if should_run(*sim.get(), animator) {
            rt.playback = Playback::Starting;
        }
    }
}

/// A controller file or an Avatar Mask loaded or changed (Bevy's asset
/// events; hot reload too): running Animators that use it are set up again
/// for it, keeping each layer's state (by name) and the parameter values
/// that still fit; a state that is gone starts the layer's default one.
#[allow(clippy::too_many_arguments)]
fn reload_controllers(
    mut events: MessageReader<AssetEvent<AnimatorControllerAsset>>,
    mut mask_events: MessageReader<AssetEvent<AvatarMaskAsset>>,
    mut a: AnimAssets,
    mut requests: MessageWriter<RetargetRequest>,
    mut fired: MessageWriter<AnimationEventFired>,
    mut q: Query<(Entity, &Animator, &mut AnimatorRuntime, &mut AnimatorLive, Option<&Name>)>,
    mut players: Players,
    tree: ModelTree,
) {
    let modified: Vec<AssetId<AnimatorControllerAsset>> = events
        .read()
        .filter_map(|ev| match ev {
            AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    let masks_modified: Vec<AssetId<AvatarMaskAsset>> = mask_events
        .read()
        .filter_map(|ev| match ev {
            AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } => Some(*id),
            _ => None,
        })
        .collect();
    if modified.is_empty() && masks_modified.is_empty() {
        return;
    }
    let assets = a.assets_dir.as_deref().map(|d| d.0.clone());
    for (entity, animator, mut rt, mut live, name) in &mut q {
        let rt = &mut *rt;
        let uses_mask = rt.masks.values().any(|h| masks_modified.contains(&h.id()));
        if !modified.contains(&rt.controller.id()) && !uses_mask {
            continue;
        }
        if !matches!(rt.playback, Playback::Running(_)) {
            continue;
        }
        let Some(c) = a.controllers.get(&rt.controller).map(|x| x.0.clone()) else { continue };
        // Masks or clips the edited controller names now that aren't there
        // yet: it starts over once they are (Starting waits for them).
        let Some(loaded) = loaded_masks(&mut rt.masks, &c, &a.asset_server, &a.masks, label(name)) else {
            rt.playback = Playback::Starting;
            continue;
        };
        load_property_clips(&mut rt.prop_clips, &c, &a.asset_server);
        let Rig::Ready(rig) = &mut rt.rig else { continue };
        if rig.request_external(&c, entity, assets.as_deref(), label(name), &mut requests) {
            rt.playback = Playback::Starting;
            continue;
        }
        let Ok((mut player, mut graph_handle)) = players.get_mut(rig.player) else { continue };
        live.parameters = AnimatorParams::for_controller(&c, &live.parameters);
        let paths = target_paths(entity, &tree);
        let keep = live.clone();
        let root = find_root(animator, &c, rig, a.gltfs.get(&rt.gltf), &a);
        let started = start_running(
            entity,
            &c,
            rig,
            &loaded,
            &paths,
            Some(&keep),
            root,
            &mut rt.variants,
            &mut a,
            &mut player,
            &mut graph_handle,
            &mut fired,
            label(name),
        );
        match started {
            Ok(running) => {
                live.root_motion = root_live(&running);
                rt.playback = Playback::Running(running);
            }
            Err(e) => warn!("Animator on {}: {}: {e}", label(name), animator.controller),
        }
    }
}

/// One clip node's weight and time this frame.
struct ClipPose {
    node: AnimationNodeIndex,
    weight: f32,
    seek: f32,
}

/// The layer a request names, in a controller (None: the Base Layer).
fn requested_layer(c: &AnimatorController, layer: &Option<AnimatorLayerRef>) -> Option<usize> {
    match layer {
        None => Some(0),
        Some(AnimatorLayerRef::Index(i)) => (*i < c.layer_count()).then_some(*i),
        Some(AnimatorLayerRef::Name(n)) => c.layer_index(n),
    }
}

/// A script's `anim_play` waiting for its Animator: (object, state, fade, layer).
type PlayRequest = (Entity, String, f32, Option<AnimatorLayerRef>);

/// Every frame: apply the scripts' requests, start Animators whose model,
/// controller and masks are ready, then step each running layer: its state
/// machine, its crossfades and times, its events, and the clip nodes' weights
/// and times on the player.
#[allow(clippy::too_many_arguments)]
fn run_animators(
    time: Res<Time>,
    mut requests: MessageReader<editor_runtime::animator::AnimatorRequest>,
    mut retarget_requests: MessageWriter<RetargetRequest>,
    mut fired: MessageWriter<AnimationEventFired>,
    mut a: AnimAssets,
    mut q: Query<(Entity, &Animator, &mut AnimatorRuntime, &mut AnimatorLive, Option<&Name>)>,
    mut players: Players,
    tree: ModelTree,
    sim: Res<State<SimulationState>>,
    mut drives: Query<&mut ClipDrive>,
) {
    // Property clips write the scene only while the game runs (the editor's
    // Animation window previews them while editing).
    let simulating = *sim.get() != SimulationState::Editing;
    // Scripts' requests, in order. Parameters set before the controller has
    // loaded are kept for its start.
    let mut plays: Vec<PlayRequest> = Vec::new();
    let mut layer_weights: Vec<(Entity, AnimatorLayerRef, f32)> = Vec::new();
    for r in requests.read() {
        let Ok((_, _, _, mut live, name)) = q.get_mut(r.entity) else { continue };
        match &r.command {
            AnimatorCommand::Set { parameter, value } if live.ready => {
                if let Err(e) = live.parameters.set(parameter, *value) {
                    warn!("Animator on {}: {e}", label(name));
                }
            }
            AnimatorCommand::Set { parameter, value } => live.parameters.set_unchecked(parameter, *value),
            AnimatorCommand::Play { state, fade, layer } => plays.push((r.entity, state.clone(), *fade, layer.clone())),
            AnimatorCommand::SetLayerWeight { layer, weight } => layer_weights.push((r.entity, layer.clone(), *weight)),
        }
    }
    let dt = time.delta_secs();
    for (entity, animator, mut rt, mut live, name) in &mut q {
        let rt = &mut *rt;
        let live = &mut *live;
        try_start(entity, rt, animator, live, &mut a, &tree, &mut players, &mut retarget_requests, &mut fired, name);
        rt.motion.clear();
        rt.additive = None;
        let (Playback::Running(running), Rig::Ready(rig)) = (&mut rt.playback, &rt.rig) else { continue };
        let Some(c) = a.controllers.get(&rt.controller).map(|x| &x.0) else { continue };
        let Ok((mut player, _)) = players.get_mut(rig.player) else { continue };

        // Layer weights scripts set (Unity's SetLayerWeight): into the graph now.
        let mut weights_changed = false;
        for (_, layer, weight) in layer_weights.iter().filter(|(e, ..)| *e == entity) {
            let k = match layer {
                AnimatorLayerRef::Index(i) => (*i < c.layer_count()).then_some(*i),
                AnimatorLayerRef::Name(n) => c.layer_index(n),
            };
            match k {
                Some(0) => warn!("anim_set_layer_weight: the Base Layer's weight on {} is always 1", label(name)),
                Some(k) if k < running.layers.len() => {
                    running.layers[k].weight = weight.clamp(0.0, 1.0);
                    weights_changed = true;
                }
                _ => warn!("anim_set_layer_weight: the Animator on {} has no layer {layer:?}", label(name)),
            }
        }
        if weights_changed && let Some(mut g) = a.graphs.get_mut(&running.graph) {
            let weights: Vec<f32> = running.layers.iter().map(|l| l.weight).collect();
            apply_layer_weights(&mut g, &running.built, &weights);
        }

        // anim_play requests: the last one per layer wins.
        let mut forced: Vec<Option<(&str, f32)>> = vec![None; running.layers.len()];
        for (_, state, fade, layer) in plays.iter().filter(|(e, ..)| *e == entity) {
            match requested_layer(c, layer).filter(|k| *k < forced.len()) {
                Some(k) => forced[k] = Some((state.as_str(), *fade)),
                None => warn!(
                    "anim_play: the Animator on {} has no layer {:?} (it has: {})",
                    label(name),
                    layer,
                    (0..c.layer_count()).filter_map(|k| c.layer_name(k)).collect::<Vec<_>>().join(", ")
                ),
            }
        }
        let root_on = matches!(running.root, Ok(Some(_)));
        let speed = animator.speed;
        let mut poses: Vec<ClipPose> = Vec::new();
        let mut layers_live: Vec<LayerLive> = Vec::new();
        let mut motion: Vec<MotionPiece> = Vec::new();
        let mut property_poses: Vec<PropertyPose> = Vec::new();
        // Additive layers: their turns are made after Bevy posed the bones.
        let has_additive = running.built.iter().skip(1).any(|b| b.blending == LayerBlending::Additive);
        let mut frame_layers: Vec<FrameLayer> = Vec::new();
        // The non-Additive layers' clips playing, with their layer's mask group.
        let mut turning_clips: Vec<(Handle<AnimationClip>, u64)> = Vec::new();
        let graph = a.graphs.get(&running.graph);
        for (k, (run, built)) in running.layers.iter_mut().zip(&running.built).enumerate() {
            let Some(view) = c.layer_view(k) else { continue };
            // The state machine: a script's anim_play on this layer, else the transitions.
            let enter: Option<EnterState> = match forced.get(k).copied().flatten() {
                Some((state, fade)) => match view.state_index(state) {
                    Some(i) => Some(run.machine.enter(i, fade)),
                    None => {
                        let names: Vec<&str> = view.states.iter().map(|s| s.name.as_str()).collect();
                        warn!(
                            "anim_play: the Animator on {} has no state '{state}' in {} (it has: {})",
                            label(name),
                            c.layer_name(k).unwrap_or("?"),
                            names.join(", ")
                        );
                        None
                    }
                },
                None => {
                    let t = run.playback.current().map_or(0.0, |p| p.time);
                    run.machine.step(view, &mut live.parameters, t, dt)
                }
            };
            let entered: Option<usize> = enter.map(|e| e.state);
            if let Some(enter) = enter {
                run.playback.enter(enter.state, enter.fade);
                fire_start_events(entity, k, view, enter.state, &mut fired);
            }
            run.playback.step_weights(dt);
            // Times, events and the clips' weights.
            let layer_on = run.weight > 0.0;
            let additive = k > 0 && built.blending == LayerBlending::Additive;
            let mask_bit = graph.and_then(|g| g.get(built.node)).map_or(0, |n| n.mask);
            if has_additive && k > 0 {
                frame_layers.push(FrameLayer { additive, weight: run.weight, mask_bit, clips: Vec::new() });
            }
            let current = run.playback.plays.len().saturating_sub(1);
            for (pi, play) in run.playback.plays.iter_mut().enumerate() {
                let (Some(state), Some(nodes)) = (view.states.get(play.state), built.states.get(play.state)) else { continue };
                let leaves = state.leaves();
                let weights = state.leaf_weights(&live.parameters);
                // (A property clip is no node: its length comes from its file.)
                let durations: Vec<f32> = nodes
                    .iter()
                    .zip(&leaves)
                    .map(|(n, leaf)| match n {
                        Some((_, h)) => a.clips.get(h).map_or(0.0, |clip| clip.duration()),
                        None if is_property_clip(leaf.clip) => property_clip_length(&rt.prop_clips, &a.prop_assets, leaf.clip),
                        None => 0.0,
                    })
                    .collect();
                let length = motion_length(weights.iter().zip(&durations).zip(&leaves).map(|((w, d), l)| (*w, *d, l.time_scale)));
                let from = play.time;
                if let Some(length) = length {
                    play.time += dt * state.speed * speed / length;
                }
                // Property clips: onto the object's drive (written by editor_runtime::property_clip).
                let just_entered = entered == Some(play.state) && pi == current;
                for ((leaf, w), d) in leaves.iter().zip(&weights).zip(&durations) {
                    let weight = if layer_on { play.weight * w } else { 0.0 };
                    if !simulating || weight <= 0.0 || *d <= 0.0 || !is_property_clip(leaf.clip) {
                        continue;
                    }
                    let Some(handle) = rt.prop_clips.get(leaf.clip.trim()) else { continue };
                    let wrap = if state.looped { WrapMode::Loop } else { WrapMode::Once };
                    let events = if just_entered {
                        EventSpan::FromStart { to: play.time * d, wrap }
                    } else {
                        EventSpan::Passed { from: from * d, to: play.time * d, wrap }
                    };
                    property_poses.push(PropertyPose {
                        clip: handle.clone(),
                        path: leaf.clip.trim().to_string(),
                        time: clip_seek(play.time, state.looped, *d),
                        weight,
                        layer: k,
                        state: state.name.clone(),
                        events,
                    });
                }
                let fires = if layer_on { events_passed(&state.events, from, play.time, state.looped) } else { Vec::new() };
                for i in fires {
                    let e = &state.events[i];
                    fired.write(AnimationEventFired {
                        entity,
                        layer: k,
                        state: state.name.clone(),
                        function: e.function.clone(),
                        argument: e.argument.clone(),
                    });
                }
                for ((node, w), d) in nodes.iter().zip(&weights).zip(&durations) {
                    let Some((node, source)) = node else { continue };
                    let weight = if layer_on { play.weight * w } else { 0.0 };
                    let seek = clip_seek(play.time, state.looped, *d);
                    if has_additive && weight > 0.0 {
                        match (additive, frame_layers.last_mut()) {
                            (true, Some(layer)) => layer.clips.push((source.clone(), seek, weight)),
                            _ => turning_clips.push((source.clone(), mask_bit)),
                        }
                    }
                    // Root motion: how far each Base Layer clip played this frame.
                    if k == 0 && root_on && weight > 0.0 {
                        motion.push(MotionPiece {
                            clip: source.clone(),
                            duration: *d,
                            from,
                            to: play.time,
                            looped: state.looped,
                            weight,
                            bake: state.root_motion,
                        });
                    }
                    // The same state twice (a crossfade into itself): its clip nodes are
                    // shared; the larger share keeps its time.
                    match poses.iter_mut().find(|p| p.node == *node) {
                        Some(p) => {
                            if weight > p.weight {
                                p.seek = seek;
                            }
                            p.weight += weight;
                        }
                        None => poses.push(ClipPose { node: *node, weight, seek }),
                    }
                }
            }
            layers_live.push(layer_live(c, k, view, run, &live.parameters));
        }
        // The player plays exactly these clip nodes, at these times.
        let stale: Vec<AnimationNodeIndex> =
            player.playing_animations().map(|(n, _)| *n).filter(|n| !poses.iter().any(|p| p.node == *n && p.weight > 0.0)).collect();
        for n in stale {
            player.stop(n);
        }
        for p in poses.iter().filter(|p| p.weight > 0.0) {
            player.play(p.node).set_speed(0.0).set_seek_time(p.seek).set_weight(p.weight);
        }
        if let Some(base) = layers_live.first() {
            live.state = base.state.clone();
            live.state_time = base.state_time;
            live.crossfading = base.crossfading;
            live.transition = base.transition;
        }
        live.layers = layers_live;
        rt.motion = motion;
        if !property_poses.is_empty()
            && let Ok(mut drive) = drives.get_mut(entity)
        {
            drive.poses.extend(property_poses);
        }
        if has_additive {
            // The bones Bevy turned this frame: keyed by a playing clip of a
            // layer whose mask lets them through.
            let mut turned_below = HashSet::new();
            for (clip, mask_bit) in &turning_clips {
                let turned = rt.turned_bones.entry(clip.id()).or_insert_with(|| {
                    a.clips.get(clip).map(|c| c.curves().keys().copied().filter(|id| turns_bone(c, *id)).collect()).unwrap_or_default()
                });
                let masked_out = |id: &AnimationTargetId| graph.and_then(|g| g.mask_groups.get(id)).is_some_and(|m| m & mask_bit != 0);
                turned_below.extend(turned.iter().filter(|id| !masked_out(*id)).copied());
            }
            rt.additive = Some(AdditiveFrame { layers: frame_layers, turned_below });
        }
    }
}

/// PostUpdate, after Bevy posed the bones: the Additive layers' turns in
/// each bone's own space, as Unity adds them (`animator::additive`). A
/// bone the layers below don't turn this frame starts from its rest pose,
/// so nothing builds up from frame to frame.
fn apply_additive_rotations(
    runtimes: Query<&AnimatorRuntime>,
    clips: Res<Assets<AnimationClip>>,
    graphs: Res<Assets<AnimationGraph>>,
    mut bones: Query<(&AnimationTargetId, &mut Transform)>,
) {
    for rt in &runtimes {
        let (Some(frame), Playback::Running(running), Rig::Ready(rig)) = (&rt.additive, &rt.playback, &rt.rig) else { continue };
        let Some(graph) = graphs.get(&running.graph) else { continue };
        let layers: Vec<LayerTurn> = frame
            .layers
            .iter()
            .map(|l| LayerTurn {
                additive: l.additive,
                weight: l.weight,
                mask_bit: l.mask_bit,
                clips: l.clips.iter().filter_map(|(h, t, w)| Some((clips.get(h)?, *t, *w))).collect(),
            })
            .collect();
        for (bone, rest) in &rig.rest_pose {
            let Ok((id, mut transform)) = bones.get_mut(*bone) else { continue };
            let base = if frame.turned_below.contains(id) { transform.rotation } else { rest.rotation };
            let masked = graph.mask_groups.get(id).copied().unwrap_or(0);
            if let Some(rotation) = layered_rotation(base, &layers, masked, *id) {
                transform.rotation = rotation;
            }
        }
    }
}

/// One layer's live view: its state, time, crossfade and the current
/// state's clip weights.
fn layer_live(c: &AnimatorController, k: usize, view: LayerView<'_>, run: &LayerRun, params: &AnimatorParams) -> LayerLive {
    let current = run.playback.current();
    let state = view.states.get(run.machine.current);
    let crossfading = run.playback.crossfading();
    let older = &run.playback.plays[..run.playback.plays.len().saturating_sub(1)];
    let from_state = older
        .iter()
        .max_by(|x, y| x.weight.total_cmp(&y.weight))
        .and_then(|p| view.states.get(p.state))
        .map(|s| s.name.clone())
        .filter(|_| crossfading)
        .unwrap_or_default();
    let blend = state
        .map(|s| s.leaves().iter().zip(s.leaf_weights(params)).map(|(l, w)| BlendLive { clip: l.clip.to_string(), weight: w }).collect())
        .unwrap_or_default();
    LayerLive {
        name: c.layer_name(k).unwrap_or_default().to_string(),
        weight: run.weight,
        state: state.map(|s| s.name.clone()).unwrap_or_default(),
        state_time: current.map_or(0.0, |p| p.time),
        crossfading,
        transition: run.machine.transition_in_progress(),
        from_state,
        transition_progress: if crossfading { current.map_or(1.0, |p| p.weight) } else { 1.0 },
        blend,
    }
}

/// Who takes an Animator's root motion: its script ("Handled by Script"),
/// the nearest object (itself or above it) that is a body, else its own
/// object.
fn receiver_of(entity: Entity, mode: RootMotionMode, bodies: &Query<(), With<RootMotionBody>>, parents: &Query<&ChildOf>) -> RootMotionReceiver {
    if mode == RootMotionMode::HandledByScript {
        return RootMotionReceiver::Script(entity);
    }
    let mut at = entity;
    loop {
        if bodies.contains(at) {
            return RootMotionReceiver::Body(at);
        }
        match parents.get(at) {
            Ok(p) => at = p.parent(),
            Err(_) => return RootMotionReceiver::Transform(entity),
        }
    }
}

/// Right after `run_animators`, while playing: each Animator with root
/// motion on turns how far its Base Layer clips played into one move
/// (weighted, loop wraps without a jump), sends it as an `AnimatorMove`,
/// and moves its object when no body or script takes it.
#[allow(clippy::too_many_arguments)]
fn move_by_root_motion(
    sim: Res<State<SimulationState>>,
    clips: Res<Assets<AnimationClip>>,
    mut q: Query<(Entity, &Animator, &mut AnimatorRuntime, &mut AnimatorLive)>,
    bodies: Query<(), With<RootMotionBody>>,
    parents: Query<&ChildOf>,
    globals: Query<&GlobalTransform>,
    mut transforms: Query<&mut Transform>,
    mut moves: MessageWriter<AnimatorMove>,
    time: Res<Time>,
) {
    let dt = time.delta_secs();
    let playing = *sim.get() == SimulationState::Playing;
    for (entity, animator, mut rt, mut live) in &mut q {
        let pieces = std::mem::take(&mut rt.motion);
        let Playback::Running(running) = &rt.playback else { continue };
        let Ok(Some(root)) = &running.root else { continue };
        if !playing || pieces.is_empty() || dt <= 0.0 {
            continue;
        }
        let parts: Vec<(f32, RootDelta)> = pieces
            .iter()
            .filter_map(|p| {
                let clip = clips.get(&p.clip)?;
                let sample = |t: f32| root.pose_at(clip, t);
                Some((p.weight, clip_delta(&sample, p.duration, p.from, p.to, p.looped, p.bake)))
            })
            .collect();
        let delta = blend_deltas(&parts);
        // Into world space: the object's axes and scale, its up axis for the turn.
        let g = globals.get(entity).copied().unwrap_or_default();
        let (_, rotation, _) = g.to_scale_rotation_translation();
        let world_move = g.affine().transform_vector3(delta.position);
        let world_turn = (rotation * delta.rotation() * rotation.inverse()).normalize();
        live.root_motion.velocity = world_move / dt;
        live.root_motion.angular_speed_degrees = delta.yaw.to_degrees() / dt;
        let receiver = receiver_of(entity, animator.root_motion, &bodies, &parents);
        if let RootMotionReceiver::Transform(e) = receiver {
            // Into the object's parent's space.
            let parent = parents.get(e).ok().and_then(|p| globals.get(p.parent()).ok()).copied();
            let (local_move, local_turn) = match parent {
                Some(pg) => {
                    let (_, pr, _) = pg.to_scale_rotation_translation();
                    (pg.affine().inverse().transform_vector3(world_move), pr.inverse() * world_turn * pr)
                }
                None => (world_move, world_turn),
            };
            if let Ok(mut t) = transforms.get_mut(e) {
                t.translation += local_move;
                t.rotation = (local_turn * t.rotation).normalize();
            }
        }
        moves.write(AnimatorMove { animator: entity, receiver, delta_position: world_move, delta_rotation: world_turn, dt });
    }
}
