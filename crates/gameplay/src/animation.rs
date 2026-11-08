//! [`ModelAnimation`]: plays an animation clip of a glTF model.

use std::collections::HashMap;

use bevy::animation::RepeatAnimation;
use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex};
use bevy::gltf::Gltf;
use bevy::mesh::morph::MorphWeights;
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use editor_runtime::retarget::{self, ClipRef, ModelAssetsDir, RetargetDone, RetargetRequest, RigSettingsChanged};
use editor_runtime::{GltfModel, SimulationState};
use editor_scripting::ScriptEvent;

use crate::{GameplaySystems, event_str, event_target};

/// Plays one of the animations stored in the entity's glTF model ([`GltfModel`]).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct ModelAnimation {
    /// Clip to play (Unity's AnimationClip field): a reference
    /// "models/wolf.fbx#run" (what the editor stores; another model's clip is
    /// retargeted, see the Rig tab), or a name / number ("0", "1"…) of the
    /// object's own model's clip. Empty = the first clip.
    #[reflect(@editor_runtime::AssetField::AnimationClip)]
    pub clip: String,
    /// Playback speed (1 = normal, negative = backwards).
    pub speed: f32,
    /// Repeat forever instead of stopping at the end.
    pub looped: bool,
    /// Start playing when Play starts.
    pub play_on_start: bool,
    /// Also play while editing, as a preview in the Scene view.
    pub preview: bool,
}

impl Default for ModelAnimation {
    fn default() -> Self {
        Self { clip: String::new(), speed: 1.0, looped: true, play_on_start: true, preview: false }
    }
}

/// Runtime state of a [`ModelAnimation`] (not saved).
#[derive(Component)]
pub struct ModelAnimationState {
    gltf: Handle<Gltf>,
    /// The model file the object shows (its `GltfModel` path), to tell a
    /// reference to its own model from another model's.
    model_file: String,
    /// The entity with the `AnimationPlayer` inside the spawned model.
    player: Option<Entity>,
    /// Set up failed for good (model without animations / player).
    failed: bool,
    /// (clip name, graph node) for every clip of the model, in file order.
    clips: Vec<(String, AnimationNodeIndex)>,
    /// The player's animation graph (other models' clips are added to it).
    graph: Option<Handle<AnimationGraph>>,
    /// Other models' clips by reference ("models/wolf.fbx#run").
    external: HashMap<String, ExternalClip>,
    /// Transforms of the model's nodes before any animation ran, restored on stop.
    rest_pose: Vec<(Entity, Transform)>,
    /// Blend shape (morph) weights of the model's meshes before any animation ran, restored on stop.
    rest_weights: Vec<(Entity, Vec<f32>)>,
    /// Currently playing node.
    playing: Option<AnimationNodeIndex>,
    /// Scripts' `play_animation` / `stop_animation` override `play_on_start`.
    script_play: Option<bool>,
    script_clip: Option<String>,
    /// Re-evaluate what should play.
    dirty: bool,
}

/// Another model's clip, asked for with a `RetargetRequest`.
#[derive(Clone, Debug)]
pub(crate) enum ExternalClip {
    /// Asked; the `RetargetDone` answer is not there yet.
    Waiting,
    /// Retargeted and added to the player's graph.
    Ready { node: AnimationNodeIndex, clip: Handle<AnimationClip> },
    /// The reference names the object's own model file: its own clip,
    /// played directly (nothing retargeted).
    Own { node: AnimationNodeIndex, clip: Handle<AnimationClip> },
    /// It can't play (said once, in the log).
    Failed,
}

impl ModelAnimationState {
    /// Names of the model's clips (empty until the model has loaded).
    pub fn clip_names(&self) -> impl Iterator<Item = &str> {
        self.clips.iter().map(|(n, _)| n.as_str())
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_observer(on_model_respawned)
        .add_observer(on_state_removed)
        .add_systems(Update, (restart_on_rig_change, setup_model_animations, receive_retargeted, apply_model_animations).chain())
        .add_systems(Update, handle_animation_events.in_set(GameplaySystems::ScriptEvents).before(apply_model_animations));
}

/// A model (re)spawned its glTF scene: the old player/graph are gone, set up again.
fn on_model_respawned(ev: On<WorldInstanceReady>, mut commands: Commands, q: Query<(), With<ModelAnimationState>>) {
    if q.contains(ev.entity) {
        commands.entity(ev.entity).remove::<ModelAnimationState>();
    }
}

/// When the state goes away (component removed, Play stopped, entity despawned),
/// stop the animation and put the model back in its rest pose.
fn on_state_removed(
    ev: On<Remove, ModelAnimationState>,
    states: Query<&ModelAnimationState>,
    mut players: Query<&mut AnimationPlayer>,
    mut transforms: Query<&mut Transform>,
    mut weights: Query<&mut MorphWeights>,
) {
    let Ok(state) = states.get(ev.entity) else { return };
    stop_and_reset(state, &mut players, &mut transforms, &mut weights);
}

fn stop_and_reset(
    state: &ModelAnimationState,
    players: &mut Query<&mut AnimationPlayer>,
    transforms: &mut Query<&mut Transform>,
    weights: &mut Query<&mut MorphWeights>,
) {
    if let Some(mut player) = state.player.and_then(|p| players.get_mut(p).ok()) {
        player.stop_all();
    }
    restore_pose(&state.rest_pose, transforms);
    restore_weights(&state.rest_weights, weights);
}

/// Put a model's nodes back where they were before any animation ran.
pub(crate) fn restore_pose(rest_pose: &[(Entity, Transform)], transforms: &mut Query<&mut Transform>) {
    for (e, t) in rest_pose {
        if let Ok(mut current) = transforms.get_mut(*e)
            && *current != *t
        {
            *current = *t;
        }
    }
}

/// Put a model's blend shape (morph) weights back as they were before any
/// animation ran.
pub(crate) fn restore_weights(rest_weights: &[(Entity, Vec<f32>)], weights: &mut Query<&mut MorphWeights>) {
    for (e, rest) in rest_weights {
        if let Ok(mut current) = weights.get_mut(*e)
            && current.weights() != rest.as_slice()
            && current.weights().len() == rest.len()
        {
            current.weights_mut().copy_from_slice(rest);
        }
    }
}

/// A model's clips in file order (name, graph node, clip) and an animation
/// graph that holds them all.
pub(crate) fn clip_graph(gltf: &Gltf) -> (AnimationGraph, Vec<(String, AnimationNodeIndex, Handle<AnimationClip>)>) {
    let (graph, nodes) = AnimationGraph::from_clips(gltf.animations.iter().cloned());
    let clip_name = |h: &Handle<AnimationClip>| {
        gltf.named_animations.iter().find(|(_, nh)| *nh == h).map(|(n, _)| n.to_string()).unwrap_or_default()
    };
    let clips = gltf.animations.iter().zip(nodes).map(|(h, n)| (clip_name(h), n, h.clone())).collect();
    (graph, clips)
}

/// Which of a model's clip `names` a clip field means: the same name, the
/// name in any case, the part after an FBX take's `|`, else its number in
/// the file ("0", "1"…). Retargeted references use the same rule.
pub(crate) fn find_clip(names: &[&str], clip: &str) -> Option<usize> {
    retarget::find_clip(names, clip)
}

/// A model without clips of its own has no animation player: add one (next
/// frame's setup finds it) so other models' clips can play on it. `failed`
/// runs when the model can't have one.
pub(crate) fn add_player_or(commands: &mut Commands, model: Entity, failed: impl FnOnce(&mut World) + Send + 'static) {
    commands.queue(move |world: &mut World| {
        if retarget::ensure_player(world, model).is_none() {
            failed(world);
        }
    });
}

/// A model's rig settings changed (Rig tab ▸ Apply): objects playing other
/// models' clips set up again, so they retarget with the new settings.
fn restart_on_rig_change(mut changed: MessageReader<RigSettingsChanged>, mut commands: Commands, q: Query<(Entity, &ModelAnimationState)>) {
    if changed.read().count() == 0 {
        return;
    }
    for (entity, state) in &q {
        if !state.external.is_empty() {
            commands.entity(entity).remove::<ModelAnimationState>();
        }
    }
}

/// Answers to `RetargetRequest`s: another model's clip joins the player's
/// graph, and the object plays again what it should.
fn receive_retargeted(
    mut done: MessageReader<RetargetDone>,
    mut states: Query<(&mut ModelAnimationState, Option<&Name>)>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
) {
    for d in done.read() {
        let Ok((mut state, name)) = states.get_mut(d.requester) else { continue };
        if !matches!(state.external.get(&d.reference), Some(ExternalClip::Waiting)) {
            continue;
        }
        let graph = match &state.graph {
            Some(g) => graphs.get_mut(g),
            None => None,
        };
        let answer = match (&d.result, graph) {
            (Ok(clip), Some(mut graph)) => {
                let root = graph.root;
                ExternalClip::Ready { node: graph.add_clip(clip.clone(), 1.0, root), clip: clip.clone() }
            }
            (Ok(_), None) => ExternalClip::Failed,
            (Err(e), _) => {
                warn!("ModelAnimation on {}: '{}': {e}", name.map(|n| n.as_str()).unwrap_or("?"), d.reference);
                ExternalClip::Failed
            }
        };
        state.external.insert(d.reference.clone(), answer);
        state.dirty = true;
    }
}

#[allow(clippy::too_many_arguments)]
fn setup_model_animations(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    changed_models: Query<Entity, (With<ModelAnimationState>, Changed<GltfModel>)>,
    without_state: Query<(Entity, &GltfModel), (With<ModelAnimation>, Without<ModelAnimationState>)>,
    mut states: Query<(Entity, &mut ModelAnimationState)>,
    children: Query<&Children>,
    has_player: Query<(), With<AnimationPlayer>>,
    transforms: Query<&Transform>,
    morph_weights: Query<&MorphWeights>,
    names: Query<&Name>,
) {
    // A different model file: start over.
    for e in &changed_models {
        commands.entity(e).remove::<ModelAnimationState>();
    }
    for (entity, model) in &without_state {
        let path = model.path.trim();
        if path.is_empty() {
            continue;
        }
        commands.entity(entity).insert(ModelAnimationState {
            gltf: asset_server.load(path.to_string()),
            model_file: path.to_string(),
            player: None,
            failed: false,
            clips: Vec::new(),
            graph: None,
            external: HashMap::new(),
            rest_pose: Vec::new(),
            rest_weights: Vec::new(),
            playing: None,
            script_play: None,
            script_clip: None,
            dirty: true,
        });
    }
    for (entity, mut state) in &mut states {
        if state.player.is_some() || state.failed {
            continue;
        }
        let Some(gltf) = gltfs.get(&state.gltf) else {
            if let Some(bevy::asset::LoadState::Failed(_)) = asset_server.get_load_state(&state.gltf) {
                state.failed = true;
            }
            continue;
        };
        // Wait until the model's scene has been spawned under the entity.
        if !children.get(entity).is_ok_and(|c| !c.is_empty()) {
            continue;
        }
        let player = children.iter_descendants(entity).find(|d| has_player.contains(*d));
        let Some(player) = player else {
            // No clips of its own: it can still play other models' clips.
            let label = names.get(entity).map(|n| n.as_str()).unwrap_or("?").to_string();
            add_player_or(&mut commands, entity, move |world| {
                warn!("ModelAnimation on {label}: the model has no animations");
                if let Some(mut state) = world.get_mut::<ModelAnimationState>(entity) {
                    state.failed = true;
                }
            });
            continue;
        };
        let (graph, clips) = clip_graph(gltf);
        state.clips = clips.into_iter().map(|(name, node, _)| (name, node)).collect();
        state.rest_pose =
            children.iter_descendants(entity).filter_map(|d| transforms.get(d).ok().map(|t| (d, *t))).collect();
        state.rest_weights = children
            .iter_descendants(entity)
            .filter_map(|d| morph_weights.get(d).ok().map(|m| (d, m.weights().to_vec())))
            .collect();
        state.player = Some(player);
        state.dirty = true;
        let graph = graphs.add(graph);
        state.graph = Some(graph.clone());
        commands.entity(player).insert(AnimationGraphHandle(graph));
    }
}

fn pick_clip(state: &ModelAnimationState, clip: &str) -> Option<AnimationNodeIndex> {
    let clip = clip.trim();
    if clip.is_empty() {
        return state.clips.first().map(|(_, n)| *n);
    }
    let names: Vec<&str> = state.clips.iter().map(|(n, _)| n.as_str()).collect();
    find_clip(&names, clip).map(|i| state.clips[i].1)
}

fn apply_model_animations(
    sim: Res<State<SimulationState>>,
    assets: Option<Res<ModelAssetsDir>>,
    mut requests: MessageWriter<RetargetRequest>,
    mut q: Query<(Entity, Ref<ModelAnimation>, &mut ModelAnimationState, &Name)>,
    mut players: Query<&mut AnimationPlayer>,
    mut transforms: Query<&mut Transform>,
    mut weights: Query<&mut MorphWeights>,
) {
    let sim_changed = sim.is_changed();
    for (entity, anim, mut state, name) in &mut q {
        if state.player.is_none() {
            continue;
        }
        if sim_changed {
            // Play started / stopped: always start from the beginning.
            stop_and_reset(&state, &mut players, &mut transforms, &mut weights);
            state.playing = None;
            state.script_play = None;
            state.script_clip = None;
            state.dirty = true;
        }
        if !state.dirty && !anim.is_changed() {
            continue;
        }
        state.dirty = false;
        let want = match sim.get() {
            SimulationState::Editing => anim.preview,
            _ => state.script_play.unwrap_or(anim.play_on_start),
        };
        let Some(mut player) = state.player.and_then(|p| players.get_mut(p).ok()) else { continue };
        if !want {
            if state.playing.take().is_some() {
                drop(player);
                stop_and_reset(&state, &mut players, &mut transforms, &mut weights);
            }
            continue;
        }
        let clip = state.script_clip.clone().unwrap_or_else(|| anim.clip.clone());
        // A reference to the model file the object shows: its own clip, played
        // directly (nothing retargeted).
        let own_reference = retarget::own_model_clip(&clip, assets.as_deref().map(|a| a.0.as_path()), &state.model_file);
        let node = match (retarget::parse_clip_ref(&clip), own_reference) {
            (ClipRef::Other { .. }, Some(own)) => match pick_clip(&state, own) {
                Some(node) => node,
                None => {
                    warn!("ModelAnimation on {}: '{clip}': the model has no clip '{own}'", name.as_str());
                    continue;
                }
            },
            // Another model's clip: asked for once; its answer marks the state dirty.
            (ClipRef::Other { .. }, None) => match state.external.get(clip.trim()) {
                Some(ExternalClip::Ready { node, .. } | ExternalClip::Own { node, .. }) => *node,
                Some(ExternalClip::Waiting | ExternalClip::Failed) => continue,
                None => {
                    state.external.insert(clip.trim().to_string(), ExternalClip::Waiting);
                    requests.write(RetargetRequest { requester: entity, target_root: entity, reference: clip.trim().to_string() });
                    continue;
                }
            },
            (ClipRef::Own(_), _) => match pick_clip(&state, &clip) {
                Some(node) => node,
                None if state.clips.is_empty() => {
                    warn!("ModelAnimation on {}: the model has no clips of its own (another model's clip: \"models/x.fbx#Run\")", name.as_str());
                    continue;
                }
                None => {
                    warn!("ModelAnimation on {}: no clip named '{clip}'", name.as_str());
                    continue;
                }
            },
        };
        if state.playing != Some(node) {
            player.stop_all();
            player.play(node);
            state.playing = Some(node);
        }
        if let Some(active) = player.animation_mut(node) {
            active.set_speed(anim.speed);
            active.set_repeat(if anim.looped { RepeatAnimation::Forever } else { RepeatAnimation::Never });
        }
    }
}

/// Script events: `emit("play_animation", "Name")` or `emit("play_animation", #{ target: "Name", clip: "Spin" })`,
/// `emit("stop_animation", "Name")`.
fn handle_animation_events(mut events: MessageReader<ScriptEvent>, mut q: Query<(Entity, Option<&Name>, &mut ModelAnimationState)>) {
    for ev in events.read() {
        let play = match ev.name.as_str() {
            "play_animation" => true,
            "stop_animation" => false,
            _ => continue,
        };
        let Some(target) = event_target(&ev.data) else { continue };
        for (_, _, mut state) in q.iter_mut().filter(|(e, n, _)| target.matches(*e, *n)) {
            state.script_play = Some(play);
            if let Some(clip) = event_str(&ev.data, "clip") {
                state.script_clip = Some(clip.to_string());
            }
            if play {
                // Restart even if the same clip is already playing.
                state.playing = None;
            }
            state.dirty = true;
        }
    }
}
