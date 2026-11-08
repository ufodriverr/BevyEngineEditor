//! [`Animator`]: Unity's Animator. Runs an Animator Controller file
//! (`*.animator.ron`, see `editor_runtime::animator`) on the object's glTF
//! model: parameters, states that play the model's clips, and transitions
//! that crossfade between them (Bevy's `AnimationTransitions`).
//!
//! Scripts set the parameters (`anim_set_float("Speed", 3.0)`,
//! `anim_trigger("Jump")`): the scripting crate sends `AnimatorRequest`s,
//! applied here the same frame before the transitions are checked. Editing
//! the controller file (in the Inspector or another program) reloads it,
//! also while playing: the state and the parameter values that still fit
//! are kept.
//!
//! A state's clip is a reference `"<model path>#<clip>"` (the editor stores
//! every clip it picks so; a plain name is a clip of the object's own
//! model). A reference to the model file the object shows plays its own
//! clip directly (`retarget::own_model_clip`); another model's clip is
//! retargeted: the Animator asks for every such clip of its controller with
//! a `RetargetRequest` before it starts, and starts once all are answered.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use bevy::animation::RepeatAnimation;
use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex};
use bevy::animation::transition::AnimationTransitions;
use bevy::gltf::Gltf;
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use editor_runtime::animator::{
    AnimatorCommand, AnimatorController, AnimatorControllerAsset, AnimatorLive, AnimatorMachine, AnimatorParams, AnimatorPhase,
    AnimatorRequest, EnterState,
};
use editor_runtime::retarget::{self, ClipRef, ModelAssetsDir, RetargetDone, RetargetRequest, RigSettingsChanged};
use editor_runtime::{GltfModel, SimulationState};

use crate::animation::{ExternalClip, add_player_or, clip_graph, find_clip, restore_pose};
use crate::ModelAnimation;

/// Unity's Animator: plays the object's glTF model ([`GltfModel`]) as an
/// Animator Controller file says. Use it or [`ModelAnimation`], not both.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(AnimatorLive)]
pub struct Animator {
    /// The Animator Controller file (`*.animator.ron`): parameters, states, transitions.
    #[reflect(@editor_runtime::AssetField::AnimatorController)]
    pub controller: String,
    /// Multiplies every state's speed (Unity's Animator.speed).
    pub speed: f32,
    /// Also run while editing (from the default state, with the parameters'
    /// defaults), as a preview in the Scene view.
    pub preview: bool,
}

impl Default for Animator {
    fn default() -> Self {
        Self { controller: String::new(), speed: 1.0, preview: false }
    }
}

/// The model's animation player, ready for the Animator.
struct ModelRig {
    /// The entity with the `AnimationPlayer` inside the spawned model.
    player: Entity,
    /// Every clip of the model (name, graph node, clip), in file order.
    clips: Vec<(String, AnimationNodeIndex, Handle<AnimationClip>)>,
    /// The model's node transforms before any animation ran, restored on stop.
    rest_pose: Vec<(Entity, Transform)>,
    /// The player's animation graph (other models' clips are added to it).
    graph: Handle<AnimationGraph>,
    /// The model file the object shows (its `GltfModel` path), to tell a
    /// reference to its own model from another model's.
    model_file: String,
    /// The clips the controller names by reference ("models/wolf.fbx#run"):
    /// other models' (retargeted) and its own model's (played directly).
    external: HashMap<String, ExternalClip>,
}

impl ModelRig {
    /// The clip a state names (its name in any case, or its number; or
    /// another model's clip once it is retargeted): its graph node and clip.
    fn clip(&self, name: &str) -> Option<(AnimationNodeIndex, &Handle<AnimationClip>)> {
        if let ClipRef::Other { .. } = retarget::parse_clip_ref(name) {
            return match self.external.get(name.trim()) {
                Some(ExternalClip::Ready { node, clip } | ExternalClip::Own { node, clip }) => Some((*node, clip)),
                _ => None,
            };
        }
        self.own_clip(name)
    }

    /// A clip of the model's own, by name or number.
    fn own_clip(&self, name: &str) -> Option<(AnimationNodeIndex, &Handle<AnimationClip>)> {
        let names: Vec<&str> = self.clips.iter().map(|(n, ..)| n.as_str()).collect();
        find_clip(&names, name).map(|i| (self.clips[i].1, &self.clips[i].2))
    }

    /// Resolve the controller's clip references not seen yet: one to the
    /// object's own model plays its own clip directly; another model's is
    /// asked for (retargeting). Returns whether some are still on their way.
    fn request_external(
        &mut self,
        c: &AnimatorController,
        model: Entity,
        assets: Option<&Path>,
        who: &str,
        requests: &mut MessageWriter<RetargetRequest>,
    ) -> bool {
        for state in &c.states {
            let reference = state.clip.trim();
            if !matches!(retarget::parse_clip_ref(reference), ClipRef::Other { .. }) || self.external.contains_key(reference) {
                continue;
            }
            if let Some(own) = retarget::own_model_clip(reference, assets, &self.model_file) {
                let answer = match self.own_clip(own) {
                    Some((node, clip)) => ExternalClip::Own { node, clip: clip.clone() },
                    None => {
                        warn!("Animator on {who}: '{reference}': the model has no clip '{own}' (it has: {})", self.clip_names());
                        ExternalClip::Failed
                    }
                };
                self.external.insert(reference.to_string(), answer);
                continue;
            }
            self.external.insert(reference.to_string(), ExternalClip::Waiting);
            requests.write(RetargetRequest { requester: model, target_root: model, reference: reference.to_string() });
        }
        self.external.values().any(|e| matches!(e, ExternalClip::Waiting))
    }

    fn clip_names(&self) -> String {
        self.clips.iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>().join(", ")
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

/// Whether the Animator runs.
#[derive(Debug)]
enum Playback {
    /// Editing without preview: the model is in its rest pose.
    Stopped,
    /// Asked to start; starts once the model and the controller have loaded.
    Starting,
    Running(AnimatorMachine),
}

/// Runtime state of an [`Animator`] (not saved).
#[derive(Component)]
pub struct AnimatorRuntime {
    gltf: Handle<Gltf>,
    controller: Handle<AnimatorControllerAsset>,
    /// The controller path `controller` was loaded from.
    controller_path: String,
    rig: Rig,
    playback: Playback,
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
    app.add_message::<AnimatorRequest>()
        .add_observer(on_model_respawned)
        .add_observer(on_runtime_removed)
        // Play starts from the default state; Stop puts the model back (or restarts the preview).
        .add_systems(OnTransition { exited: SimulationState::Editing, entered: SimulationState::Playing }, restart_animators)
        .add_systems(OnEnter(SimulationState::Editing), restart_animators)
        .add_systems(
            Update,
            (restart_on_rig_change, setup_animators, receive_retargeted, animator_changed, reload_controllers, run_animators)
                .chain()
                // Script requests are sent when the scripts have run.
                .after(editor_scripting::RunScripts),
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

/// Stop what the Animator plays and put the model in its rest pose; the
/// live view starts over (parameters set from now on are kept for the start).
fn stop(
    rt: &mut AnimatorRuntime,
    live: &mut AnimatorLive,
    players: &mut Query<(&mut AnimationPlayer, &mut AnimationTransitions)>,
    transforms: &mut Query<&mut Transform>,
) {
    if let Rig::Ready(rig) = &rt.rig {
        if let Ok((mut player, mut transitions)) = players.get_mut(rig.player) {
            player.stop_all();
            *transitions = AnimationTransitions::new();
        }
        restore_pose(&rig.rest_pose, transforms);
    }
    rt.playback = Playback::Stopped;
    *live = AnimatorLive::default();
}

/// Play a state's clip, crossfading from what plays now.
fn play_state(
    rig: &ModelRig,
    c: &AnimatorController,
    enter: EnterState,
    animator_speed: f32,
    player: &mut AnimationPlayer,
    transitions: &mut AnimationTransitions,
) -> Result<(), String> {
    let state = c.states.get(enter.state).ok_or("no such state")?;
    if state.clip.trim().is_empty() {
        return Err(format!("state '{}' has no clip", state.name));
    }
    let Some((node, _)) = rig.clip(&state.clip) else {
        if let ClipRef::Other { .. } = retarget::parse_clip_ref(&state.clip) {
            let why = match rig.external.get(state.clip.trim()) {
                Some(ExternalClip::Waiting) => "is still being retargeted",
                _ => "can't play (see the log)",
            };
            return Err(format!("state '{}': '{}' {why}", state.name, state.clip));
        }
        return Err(format!("state '{}': the model has no clip '{}' (it has: {})", state.name, state.clip, rig.clip_names()));
    };
    let fade = Duration::try_from_secs_f32(enter.fade).unwrap_or(Duration::ZERO);
    let active = transitions.play(player, node, fade);
    active
        .set_speed(state.speed * animator_speed)
        .set_repeat(if state.looped { RepeatAnimation::Forever } else { RepeatAnimation::Never });
    Ok(())
}

/// How far the current state's clip has played (0 = start, 1 = end, 2.5 =
/// halfway through the third loop).
fn state_time(rig: &ModelRig, c: &AnimatorController, current: usize, player: &AnimationPlayer, clips: &Assets<AnimationClip>) -> f32 {
    let Some((node, handle)) = c.states.get(current).and_then(|s| rig.clip(&s.clip)) else { return 0.0 };
    let Some(active) = player.animation(node) else { return 0.0 };
    if active.is_finished() {
        return active.completions() as f32;
    }
    match clips.get(handle).map(|clip| clip.duration()) {
        Some(d) if d > 0.0 => active.elapsed() * active.speed().abs() / d,
        _ => 1.0,
    }
}

/// Start a `Starting` Animator once its model, its controller and the
/// other models' clips it names are there.
#[allow(clippy::too_many_arguments)]
fn try_start(
    entity: Entity,
    rt: &mut AnimatorRuntime,
    animator: &Animator,
    live: &mut AnimatorLive,
    controllers: &Assets<AnimatorControllerAsset>,
    players: &mut Query<(&mut AnimationPlayer, &mut AnimationTransitions)>,
    requests: &mut MessageWriter<RetargetRequest>,
    assets: Option<&Path>,
    name: Option<&Name>,
) {
    let (Playback::Starting, Rig::Ready(rig)) = (&rt.playback, &mut rt.rig) else { return };
    let Some(c) = controllers.get(&rt.controller).map(|a| &a.0) else { return };
    // Other models' clips: asked for now; their answers come in later frames.
    if rig.request_external(c, entity, assets, label(name), requests) {
        return;
    }
    // The graph and the transitions go on the player with commands: next frame.
    let Ok((mut player, mut transitions)) = players.get_mut(rig.player) else { return };
    let (machine, enter) = match AnimatorMachine::start(c) {
        Ok(started) => started,
        Err(e) => {
            warn!("Animator on {}: {}: {e}", label(name), animator.controller);
            rt.playback = Playback::Stopped;
            return;
        }
    };
    player.stop_all();
    *transitions = AnimationTransitions::new();
    if let Err(e) = play_state(rig, c, enter, animator.speed, &mut player, &mut transitions) {
        warn!("Animator on {}: {e}", label(name));
    }
    live.parameters = AnimatorParams::for_controller(c, &live.parameters);
    live.state = c.states[machine.current].name.clone();
    live.state_time = 0.0;
    live.crossfading = false;
    live.ready = true;
    rt.playback = Playback::Running(machine);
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
            rig: Rig::Loading,
            playback: if should_run(*sim.get(), animator) { Playback::Starting } else { Playback::Stopped },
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
        let (graph, clips) = clip_graph(gltf);
        let rest_pose = children.iter_descendants(entity).filter_map(|d| transforms.get(d).ok().map(|t| (d, *t))).collect();
        let graph = graphs.add(graph);
        commands.entity(player).insert((AnimationGraphHandle(graph.clone()), AnimationTransitions::new()));
        let model_file = model.map(|m| m.path.trim().to_string()).unwrap_or_default();
        rt.rig = Rig::Ready(ModelRig { player, clips, rest_pose, graph, model_file, external: HashMap::new() });
    }
}

/// A model's rig settings changed (Rig tab ▸ Apply): Animators playing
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

/// Answers to `RetargetRequest`s: another model's clip joins the player's
/// graph. A `Starting` Animator starts once all its clips are answered.
fn receive_retargeted(
    mut done: MessageReader<RetargetDone>,
    mut q: Query<(&mut AnimatorRuntime, Option<&Name>)>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
) {
    for d in done.read() {
        let Ok((mut rt, name)) = q.get_mut(d.requester) else { continue };
        let Rig::Ready(rig) = &mut rt.rig else { continue };
        if !matches!(rig.external.get(&d.reference), Some(ExternalClip::Waiting)) {
            continue;
        }
        let answer = match (&d.result, graphs.get_mut(&rig.graph)) {
            (Ok(clip), Some(mut graph)) => {
                let root = graph.root;
                ExternalClip::Ready { node: graph.add_clip(clip.clone(), 1.0, root), clip: clip.clone() }
            }
            (Ok(_), None) => ExternalClip::Failed,
            (Err(e), _) => {
                warn!("Animator on {}: '{}': {e}", label(name), d.reference);
                ExternalClip::Failed
            }
        };
        rig.external.insert(d.reference.clone(), answer);
    }
}

/// The Inspector (or a script, or undo) changed an Animator: another
/// controller file sets it up again; otherwise it starts or stops as its
/// preview flag says, and takes its new speed.
#[allow(clippy::type_complexity)]
fn animator_changed(
    mut commands: Commands,
    sim: Res<State<SimulationState>>,
    controllers: Res<Assets<AnimatorControllerAsset>>,
    mut q: Query<(Entity, &Animator, &mut AnimatorRuntime, &mut AnimatorLive), Changed<Animator>>,
    mut players: Query<(&mut AnimationPlayer, &mut AnimationTransitions)>,
    mut transforms: Query<&mut Transform>,
) {
    for (entity, animator, mut rt, mut live) in &mut q {
        let rt = &mut *rt;
        if rt.controller_path != animator.controller.trim() {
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
            continue;
        }
        // Running: a new speed for the clip that plays.
        if let Playback::Running(machine) = &rt.playback
            && let (Rig::Ready(rig), Some(c)) = (&rt.rig, controllers.get(&rt.controller))
            && let Some(state) = c.0.states.get(machine.current)
            && let Some((node, _)) = rig.clip(&state.clip)
            && let Ok((mut player, _)) = players.get_mut(rig.player)
            && let Some(active) = player.animation_mut(node)
        {
            active.set_speed(state.speed * animator.speed);
        }
    }
}

/// Play started or stopped: every Animator starts over (from the default
/// state and the parameters' defaults) or stops.
fn restart_animators(
    sim: Res<State<SimulationState>>,
    mut q: Query<(&Animator, &mut AnimatorRuntime, &mut AnimatorLive)>,
    mut players: Query<(&mut AnimationPlayer, &mut AnimationTransitions)>,
    mut transforms: Query<&mut Transform>,
) {
    for (animator, mut rt, mut live) in &mut q {
        stop(&mut rt, &mut live, &mut players, &mut transforms);
        if should_run(*sim.get(), animator) {
            rt.playback = Playback::Starting;
        }
    }
}

/// A controller file loaded or changed (Bevy's asset events; hot reload
/// too): running Animators keep their state (by name) and the parameter
/// values that still fit; a state that is gone restarts the default one.
#[allow(clippy::type_complexity)]
fn reload_controllers(
    mut events: MessageReader<AssetEvent<AnimatorControllerAsset>>,
    controllers: Res<Assets<AnimatorControllerAsset>>,
    assets: Option<Res<ModelAssetsDir>>,
    mut requests: MessageWriter<RetargetRequest>,
    mut q: Query<(Entity, &Animator, &mut AnimatorRuntime, &mut AnimatorLive, Option<&Name>)>,
    mut players: Query<(&mut AnimationPlayer, &mut AnimationTransitions)>,
) {
    let modified: Vec<AssetId<AnimatorControllerAsset>> = events
        .read()
        .filter_map(|ev| match ev {
            AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    if modified.is_empty() {
        return;
    }
    for (entity, animator, mut rt, mut live, name) in &mut q {
        let rt = &mut *rt;
        if !modified.contains(&rt.controller.id()) {
            continue;
        }
        let (Playback::Running(machine), Rig::Ready(rig), Some(c)) = (&mut rt.playback, &mut rt.rig, controllers.get(&rt.controller)) else {
            continue;
        };
        let c = &c.0;
        // Clips the edited controller names now. One still being retargeted
        // (a Motion was just set to it): the Animator starts over once every
        // clip is there (Starting waits for them).
        if rig.request_external(c, entity, assets.as_deref().map(|a| a.0.as_path()), label(name), &mut requests) {
            rt.playback = Playback::Starting;
            continue;
        }
        let rig = &*rig;
        live.parameters = AnimatorParams::for_controller(c, &live.parameters);
        let Ok((mut player, mut transitions)) = players.get_mut(rig.player) else { continue };
        match c.state_index(&live.state) {
            Some(i) => {
                machine.current = i;
                let state = &c.states[i];
                match rig.clip(&state.clip) {
                    // Its clip plays: it takes the new speed and loop.
                    Some((node, _)) if player.animation(node).is_some() => {
                        if let Some(active) = player.animation_mut(node) {
                            active
                                .set_speed(state.speed * animator.speed)
                                .set_repeat(if state.looped { RepeatAnimation::Forever } else { RepeatAnimation::Never });
                        }
                    }
                    // Its Motion is another clip now: that one plays.
                    Some(_) => {
                        if let Err(e) = play_state(rig, c, EnterState { state: i, fade: 0.0 }, animator.speed, &mut player, &mut transitions) {
                            warn!("Animator on {}: {e}", label(name));
                        }
                    }
                    None => {}
                }
            }
            None => match AnimatorMachine::start(c) {
                Ok((started, enter)) => {
                    *machine = started;
                    if let Err(e) = play_state(rig, c, enter, animator.speed, &mut player, &mut transitions) {
                        warn!("Animator on {}: {e}", label(name));
                    }
                    live.state = c.states[enter.state].name.clone();
                }
                Err(e) => warn!("Animator on {}: {}: {e}", label(name), animator.controller),
            },
        }
    }
}

/// Every frame: apply the scripts' requests, start Animators whose model and
/// controller are ready, then step each running state machine (its
/// transitions crossfade with Bevy's `AnimationTransitions`).
#[allow(clippy::too_many_arguments)]
fn run_animators(
    time: Res<Time>,
    mut requests: MessageReader<AnimatorRequest>,
    mut retarget_requests: MessageWriter<RetargetRequest>,
    assets: Option<Res<ModelAssetsDir>>,
    controllers: Res<Assets<AnimatorControllerAsset>>,
    clips: Res<Assets<AnimationClip>>,
    mut q: Query<(Entity, &Animator, &mut AnimatorRuntime, &mut AnimatorLive, Option<&Name>)>,
    mut players: Query<(&mut AnimationPlayer, &mut AnimationTransitions)>,
) {
    // Scripts' requests, in order. Parameters set before the controller has
    // loaded are kept for its start.
    let mut plays: Vec<(Entity, String, f32)> = Vec::new();
    for r in requests.read() {
        let Ok((_, _, _, mut live, name)) = q.get_mut(r.entity) else { continue };
        match &r.command {
            AnimatorCommand::Set { parameter, value } if live.ready => {
                if let Err(e) = live.parameters.set(parameter, *value) {
                    warn!("Animator on {}: {e}", label(name));
                }
            }
            AnimatorCommand::Set { parameter, value } => live.parameters.set_unchecked(parameter, *value),
            AnimatorCommand::Play { state, fade } => plays.push((r.entity, state.clone(), *fade)),
        }
    }
    let dt = time.delta_secs();
    let assets = assets.as_deref().map(|a| a.0.as_path());
    for (entity, animator, mut rt, mut live, name) in &mut q {
        let rt = &mut *rt;
        let live = &mut *live;
        try_start(entity, rt, animator, live, &controllers, &mut players, &mut retarget_requests, assets, name);
        let (Playback::Running(machine), Rig::Ready(rig)) = (&mut rt.playback, &rt.rig) else { continue };
        let Some(c) = controllers.get(&rt.controller).map(|a| &a.0) else { continue };
        let Ok((mut player, mut transitions)) = players.get_mut(rig.player) else { continue };
        let forced = plays.iter().rev().find(|(e, ..)| *e == entity);
        let enter = match forced {
            Some((_, state, fade)) => match c.state_index(state) {
                Some(i) => Some(machine.enter(i, *fade)),
                None => {
                    warn!("anim_play: the Animator on {} has no state '{state}'", label(name));
                    None
                }
            },
            None => {
                let t = state_time(rig, c, machine.current, &player, &clips);
                machine.step(c, &mut live.parameters, t, dt)
            }
        };
        if let Some(enter) = enter {
            if let Err(e) = play_state(rig, c, enter, animator.speed, &mut player, &mut transitions) {
                warn!("Animator on {}: {e}", label(name));
            }
            live.state = c.states[enter.state].name.clone();
        }
        live.state_time = if enter.is_some() { 0.0 } else { state_time(rig, c, machine.current, &player, &clips) };
        live.crossfading = matches!(machine.phase, AnimatorPhase::Crossfading { .. });
        live.transition = machine.transition_in_progress();
    }
}
