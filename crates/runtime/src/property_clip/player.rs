//! Playing property clips: Unity's (legacy) `Animation` component, and the
//! one system that writes every playing clip into the world.
//!
//! Who plays: an [`Animation`] component (its runtime, [`AnimationRuntime`],
//! advances the clip it plays while the game runs), and the gameplay crate's
//! Animator for states whose Motion is a property clip. Both fill the root's
//! [`ClipDrive`] each frame with [`ClipPose`]s (clip, time, weight, layer).
//! [`apply_property_clips`] (PostUpdate, before transforms propagate and the
//! authoring components sync) samples them through the root's bindings
//! (`binding.rs`) and fires the clips' events as `AnimationEventFired`
//! (scripts get `fn on_anim_event(name, arg)`).
//!
//! Bindings are made the first time a clip plays on a root and kept in
//! [`PropertyClipBindings`]; they are dropped (and made again when next
//! needed) on explicit events only: a clip file loaded or changed, a `Name`
//! or parent changed on the root or below it, an object they write lost its
//! parent. A track that can't bind is said once in the log and skipped.

use bevy::ecs::entity::EntityHashMap;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;

use super::binding::{PoseRef, RootBindings};
use super::clip::{PropertyClip, PropertyClipAsset, WrapMode, is_property_clip, wrap_time};
use crate::SimulationState;
use crate::animator::events::AnimationEventFired;
use crate::components::ReflectLiveState;

/// The Animation component's wrap mode: the clip's own, or one for every clip.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Debug, PartialEq, Clone, Default)]
pub enum AnimationWrapMode {
    /// Each clip's own wrap mode (set in the Animation window).
    #[default]
    Default,
    Once,
    Loop,
    PingPong,
    ClampForever,
}

impl AnimationWrapMode {
    pub fn resolve(self, clip: WrapMode) -> WrapMode {
        match self {
            AnimationWrapMode::Default => clip,
            AnimationWrapMode::Once => WrapMode::Once,
            AnimationWrapMode::Loop => WrapMode::Loop,
            AnimationWrapMode::PingPong => WrapMode::PingPong,
            AnimationWrapMode::ClampForever => WrapMode::ClampForever,
        }
    }
}

/// Unity's Animation component: plays property clips (`*.anim.ron`, made in
/// the Animation window) on this object and its children: a door that
/// opens, a light that pulses, a platform that moves.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(AnimationLive, ClipDrive)]
pub struct Animation {
    /// The default clip: what Play Automatically plays, and a script's
    /// `anim_clip_play()` without a name.
    #[reflect(@crate::AssetField::PropertyClip)]
    pub clip: String,
    /// More clips a script can play by name (`anim_clip_play("door_close")`).
    pub clips: Vec<String>,
    /// Play the default clip when the game starts (or the object is spawned).
    pub play_automatically: bool,
    /// Default: each clip's own wrap mode.
    pub wrap_mode: AnimationWrapMode,
    /// 1 = normal speed.
    pub speed: f32,
}

impl Default for Animation {
    fn default() -> Self {
        Self { clip: String::new(), clips: Vec::new(), play_automatically: true, wrap_mode: AnimationWrapMode::Default, speed: 1.0 }
    }
}

impl Animation {
    /// Every clip it has: the default one first, no repeats or empty ones.
    pub fn all_clips(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in std::iter::once(&self.clip).chain(&self.clips) {
            let c = c.trim().replace('\\', "/");
            if !c.is_empty() && !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }

    /// The clip a name means: a path, a file name ("door_open.anim.ron") or
    /// the name without the extension ("door_open"), any case. "" is the
    /// default clip.
    pub fn find_clip(&self, name: &str) -> Option<String> {
        let all = self.all_clips();
        let n = name.trim().replace('\\', "/").to_ascii_lowercase();
        if n.is_empty() {
            return all.into_iter().next();
        }
        let stem = |p: &str| {
            let file = p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
            file.strip_suffix(".anim.ron").map(str::to_string).unwrap_or(file)
        };
        all.iter()
            .find(|c| c.to_ascii_lowercase() == n)
            .or_else(|| all.iter().find(|c| c.rsplit('/').next().unwrap_or(c).eq_ignore_ascii_case(&n)))
            .or_else(|| all.iter().find(|c| stem(c) == n))
            .cloned()
    }
}

/// What an Animation plays now (shown in the Inspector, read-only).
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, LiveState)]
pub struct AnimationLive {
    /// The clip playing (its file), "" when stopped.
    pub clip: String,
    /// Seconds into it.
    pub time: f32,
    pub playing: bool,
}

/// One clip a root plays this frame.
#[derive(Clone, Debug)]
pub struct ClipPose {
    pub clip: Handle<PropertyClipAsset>,
    /// The clip's file (its key in the bindings).
    pub path: String,
    /// Seconds into the clip (wrapped).
    pub time: f32,
    /// Its share (crossfades, blend trees); 0 writes nothing.
    pub weight: f32,
    /// The Animator layer (0: the Base Layer, and the Animation component).
    pub layer: usize,
    /// The Animator state it plays in ("" for the Animation component), for events.
    pub state: String,
    pub events: EventSpan,
}

/// Which of a clip's events this frame passes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EventSpan {
    /// None (a sampled pose).
    None,
    /// The clip just started: its events at 0 and up to `to` (play seconds).
    FromStart { to: f32, wrap: WrapMode },
    /// Play time went from `from` to `to` seconds (unwrapped).
    Passed { from: f32, to: f32, wrap: WrapMode },
}

/// The clips a root plays this frame (filled by the Animation component
/// and the Animator, written and cleared by [`apply_property_clips`]).
#[derive(Component, Clone, Debug, Default)]
pub struct ClipDrive {
    pub poses: Vec<ClipPose>,
}

/// A script's (or game code's) request to an Animation component.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct PropertyClipRequest {
    pub entity: Entity,
    pub command: PropertyClipCommand,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PropertyClipCommand {
    /// Play a clip from its start ("" = the default clip); Unity's Animation.Play.
    Play(String),
    /// Stop; the values stay where they are (Unity's Animation.Stop).
    Stop,
    /// Jump to this time (seconds) of the clip playing, or show the default
    /// clip at that time once when stopped (Unity's state.time + Sample()).
    Sample(f32),
}

/// An Animation component's playback (one explicit state per object).
#[derive(Clone, Debug, PartialEq, Default)]
pub enum ClipPlayback {
    #[default]
    Stopped,
    /// Asked to play; its first frame fires the events at 0.
    Starting { clip: String },
    Playing { clip: String, time: f32 },
    /// Show this time of a clip once, then stop.
    Sampled { clip: String, time: f32 },
}

/// The runtime of an Animation component: the clips it keeps loaded and
/// what it plays.
#[derive(Component, Default)]
pub struct AnimationRuntime {
    handles: HashMap<String, Handle<PropertyClipAsset>>,
    pub playback: ClipPlayback,
}

impl AnimationRuntime {
    fn handle(&mut self, server: &AssetServer, path: &str) -> Handle<PropertyClipAsset> {
        self.handles.entry(path.to_string()).or_insert_with(|| server.load(path.to_string())).clone()
    }
}

/// Every animated root's bindings (see the module docs), and the problems
/// already said in the log.
#[derive(Resource, Default)]
pub struct PropertyClipBindings {
    pub roots: EntityHashMap<RootBindings>,
    warned: HashSet<String>,
}

impl PropertyClipBindings {
    /// Forget the bindings of `root` (they are made again when next played).
    pub fn forget(&mut self, root: Entity) {
        self.roots.remove(&root);
    }
}

pub(crate) fn build(app: &mut App) {
    app.register_type::<AnimationLive>()
        .register_type::<AnimationWrapMode>()
        .init_resource::<PropertyClipBindings>()
        .add_message::<PropertyClipRequest>()
        .add_observer(start_spawned)
        .add_observer(forget_removed_drive)
        .add_systems(OnTransition { exited: SimulationState::Editing, entered: SimulationState::Playing }, start_on_play)
        .add_systems(OnEnter(SimulationState::Editing), stop_all)
        .add_systems(Update, run_animations.in_set(crate::RuntimeSystems::Behaviours))
        .add_systems(
            PostUpdate,
            (invalidate_bindings, apply_property_clips)
                .chain()
                .before(crate::RuntimeSystems::Sync)
                .before(bevy::transform::TransformSystems::Propagate),
        );
}

/// The state an Animation starts the game in.
fn initial_playback(a: &Animation) -> ClipPlayback {
    match a.find_clip("") {
        Some(clip) if a.play_automatically => ClipPlayback::Starting { clip },
        _ => ClipPlayback::Stopped,
    }
}

/// Play started: every Animation starts (Play Automatically) or waits.
fn start_on_play(mut commands: Commands, q: Query<(Entity, &Animation)>) {
    for (e, a) in &q {
        commands.entity(e).insert(AnimationRuntime { handles: HashMap::new(), playback: initial_playback(a) });
    }
}

/// An object with an Animation spawned while the game runs (a prefab, a
/// pooled object): it starts like the ones that were there at Play.
fn start_spawned(ev: On<Add, Animation>, sim: Option<Res<State<SimulationState>>>, mut commands: Commands, q: Query<&Animation>) {
    if sim.is_none_or(|s| *s.get() == SimulationState::Editing) {
        return;
    }
    if let Ok(a) = q.get(ev.entity) {
        commands.entity(ev.entity).insert(AnimationRuntime { handles: HashMap::new(), playback: initial_playback(a) });
    }
}

/// Back to editing: nothing plays (Stop puts the scene back itself).
fn stop_all(mut commands: Commands, q: Query<Entity, With<AnimationRuntime>>, mut live: Query<&mut AnimationLive>, mut drives: Query<&mut ClipDrive>) {
    for e in &q {
        commands.entity(e).remove::<AnimationRuntime>();
    }
    for mut l in &mut live {
        *l = AnimationLive::default();
    }
    for mut d in &mut drives {
        d.poses.clear();
    }
}

/// A root's drive went away (its Animation / Animator removed, or it was
/// despawned): its bindings go too.
fn forget_removed_drive(ev: On<Remove, ClipDrive>, mut bindings: ResMut<PropertyClipBindings>) {
    bindings.forget(ev.entity);
}

/// While playing: scripts' requests, then each Animation's clip advances
/// and is put on its root's drive.
fn run_animations(
    time: Res<Time>,
    server: Res<AssetServer>,
    clips: Res<Assets<PropertyClipAsset>>,
    mut requests: MessageReader<PropertyClipRequest>,
    mut q: Query<(Entity, &Animation, &mut AnimationRuntime, &mut AnimationLive, &mut ClipDrive, Option<&Name>)>,
) {
    for r in requests.read() {
        let Ok((_, a, mut rt, ..)) = q.get_mut(r.entity) else {
            warn!("anim_clip: {:?} has no Animation component (Add Component > Animation > Animation)", r.entity);
            continue;
        };
        match &r.command {
            PropertyClipCommand::Play(name) => match a.find_clip(name) {
                Some(clip) => rt.playback = ClipPlayback::Starting { clip },
                None => warn!("anim_clip_play: the Animation has no clip '{name}' (it has: {})", a.all_clips().join(", ")),
            },
            PropertyClipCommand::Stop => rt.playback = ClipPlayback::Stopped,
            PropertyClipCommand::Sample(t) => {
                rt.playback = match std::mem::take(&mut rt.playback) {
                    ClipPlayback::Playing { clip, .. } | ClipPlayback::Starting { clip } => ClipPlayback::Playing { clip, time: t.max(0.0) },
                    ClipPlayback::Stopped | ClipPlayback::Sampled { .. } => match a.find_clip("") {
                        Some(clip) => ClipPlayback::Sampled { clip, time: t.max(0.0) },
                        None => ClipPlayback::Stopped,
                    },
                };
            }
        }
    }
    let dt = time.delta_secs();
    for (_, a, mut rt, mut live, mut drive, name) in &mut q {
        let rt = &mut *rt;
        let (path, from) = match &rt.playback {
            ClipPlayback::Stopped => {
                if live.playing {
                    live.playing = false;
                }
                continue;
            }
            ClipPlayback::Starting { clip } => (clip.clone(), None),
            ClipPlayback::Playing { clip, time } | ClipPlayback::Sampled { clip, time } => (clip.clone(), Some(*time)),
        };
        if !is_property_clip(&path) {
            warn!("Animation on {}: '{path}' is not a property clip (*.anim.ron)", name.map_or("?", |n| n.as_str()));
            rt.playback = ClipPlayback::Stopped;
            continue;
        }
        let handle = rt.handle(&server, &path);
        // Waits for the clip to load (it knows its length and wrap mode).
        let Some(clip) = clips.get(&handle).map(|c| &c.0) else { continue };
        let wrap = a.wrap_mode.resolve(clip.wrap_mode);
        let speed = a.speed;
        let (time, events, next) = match std::mem::take(&mut rt.playback) {
            ClipPlayback::Starting { clip: c } => {
                let to = dt * speed;
                (to, EventSpan::FromStart { to, wrap }, ClipPlayback::Playing { clip: c, time: to })
            }
            ClipPlayback::Playing { clip: c, time: t } => {
                let to = t + dt * speed;
                // Once: the last frame is shown, then it stops.
                let next = if wrap == WrapMode::Once && to >= clip.length { ClipPlayback::Stopped } else { ClipPlayback::Playing { clip: c, time: to } };
                (to, EventSpan::Passed { from: from.unwrap_or(t), to, wrap }, next)
            }
            ClipPlayback::Sampled { time: t, .. } => (t, EventSpan::None, ClipPlayback::Stopped),
            ClipPlayback::Stopped => continue,
        };
        rt.playback = next;
        let clip_time = wrap_time(wrap, time, clip.length);
        drive.poses.push(ClipPose { clip: handle, path: path.clone(), time: clip_time, weight: 1.0, layer: 0, state: String::new(), events });
        let playing = matches!(rt.playback, ClipPlayback::Playing { .. });
        if live.clip != path || live.time != clip_time || live.playing != playing {
            *live = AnimationLive { clip: path, time: clip_time, playing };
        }
    }
}

/// Bindings that may be out of date are dropped (see the module docs):
/// clip files loaded or changed, names or parents changed below a root,
/// an object a binding writes lost its parent (moved or despawned).
#[allow(clippy::type_complexity)]
fn invalidate_bindings(
    mut bindings: ResMut<PropertyClipBindings>,
    mut clip_events: MessageReader<AssetEvent<PropertyClipAsset>>,
    changed: Query<Entity, Or<(Changed<Name>, Changed<ChildOf>)>>,
    mut lost_parent: RemovedComponents<ChildOf>,
    mut lost_name: RemovedComponents<Name>,
    parents: Query<&ChildOf>,
) {
    if clip_events.read().count() > 0 {
        bindings.roots.clear();
    }
    if bindings.roots.is_empty() {
        lost_parent.clear();
        lost_name.clear();
        return;
    }
    let gone: Vec<Entity> = lost_parent.read().chain(lost_name.read()).collect();
    if !gone.is_empty() {
        bindings.roots.retain(|root, b| !gone.contains(root) && !b.targets().any(|t| gone.contains(&t)));
    }
    for e in &changed {
        let mut at = Some(e);
        while let Some(x) = at {
            bindings.roots.remove(&x);
            at = parents.get(x).ok().map(|p| p.parent());
        }
    }
}

/// Write every root's poses (see the module docs) and fire the clips'
/// events; the poses are cleared for the next frame.
pub fn apply_property_clips(world: &mut World) {
    let mut q = world.query::<(Entity, &mut ClipDrive)>();
    let mut work: Vec<(Entity, Vec<ClipPose>)> = Vec::new();
    for (e, mut d) in q.iter_mut(world) {
        if !d.poses.is_empty() {
            work.push((e, std::mem::take(&mut d.poses)));
        }
    }
    if work.is_empty() || !world.contains_resource::<Assets<PropertyClipAsset>>() {
        return;
    }
    world.resource_scope::<Assets<PropertyClipAsset>, _>(|world, assets| {
        let mut all = std::mem::take(&mut *world.resource_mut::<PropertyClipBindings>());
        let mut fired: Vec<AnimationEventFired> = Vec::new();
        for (root, poses) in work {
            let root_bindings = all.roots.entry(root).or_default();
            // Clips not bound on this root yet (first play, or after an invalidation).
            for p in &poses {
                if root_bindings.clip(&p.path).is_none()
                    && let Some(clip) = assets.get(&p.clip)
                {
                    let before = root_bindings.problems.len();
                    root_bindings.add_clip(world, root, &p.path, &clip.0);
                    let who = world.get::<Name>(root).map_or_else(|| format!("{root:?}"), |n| n.as_str().to_string());
                    for problem in &root_bindings.problems[before..] {
                        let key = format!("{who}: {problem}");
                        if all.warned.insert(key.clone()) {
                            warn!("Animation on {key} (skipped)");
                        }
                    }
                }
            }
            let refs: Vec<PoseRef> = poses
                .iter()
                .filter_map(|p| {
                    let clip = &assets.get(&p.clip)?.0;
                    let tracks = root_bindings.clip(&p.path)?;
                    Some(PoseRef { clip, tracks, time: p.time, weight: p.weight, layer: p.layer })
                })
                .collect();
            let values = root_bindings.evaluate(&refs);
            root_bindings.write(world, &values);
            for p in &poses {
                let Some(clip) = assets.get(&p.clip).map(|c| &c.0) else { continue };
                for i in pose_events(clip, p.events) {
                    let e = &clip.events[i];
                    fired.push(AnimationEventFired {
                        entity: root,
                        layer: p.layer,
                        state: if p.state.is_empty() { clip.name.clone() } else { p.state.clone() },
                        function: e.function.clone(),
                        argument: e.argument.clone(),
                    });
                }
            }
        }
        *world.resource_mut::<PropertyClipBindings>() = all;
        for f in fired {
            world.write_message(f);
        }
    });
}

/// The events a pose passes this frame, in order.
pub fn pose_events(clip: &PropertyClip, span: EventSpan) -> Vec<usize> {
    match span {
        EventSpan::None => Vec::new(),
        EventSpan::FromStart { to, wrap } => {
            let mut out = clip.events_at_start();
            out.extend(clip.events_between(0.0, to, wrap));
            out
        }
        EventSpan::Passed { from, to, wrap } => clip.events_between(from, to, wrap),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animator::events::EventArgument;
    use crate::property_clip::clip::PropertyClip;

    #[test]
    fn clips_are_found_by_name() {
        let a = Animation {
            clip: "animations/door_open.anim.ron".into(),
            clips: vec!["animations/door_close.anim.ron".into(), "animations\\door_open.anim.ron".into(), " ".into()],
            ..default()
        };
        assert_eq!(a.all_clips(), vec!["animations/door_open.anim.ron", "animations/door_close.anim.ron"]);
        assert_eq!(a.find_clip("").as_deref(), Some("animations/door_open.anim.ron"));
        assert_eq!(a.find_clip("Door_Close").as_deref(), Some("animations/door_close.anim.ron"));
        assert_eq!(a.find_clip("door_close.anim.ron").as_deref(), Some("animations/door_close.anim.ron"));
        assert_eq!(a.find_clip("animations/door_open.anim.ron").as_deref(), Some("animations/door_open.anim.ron"));
        assert_eq!(a.find_clip("nope"), None);
        assert_eq!(AnimationWrapMode::Default.resolve(WrapMode::PingPong), WrapMode::PingPong);
        assert_eq!(AnimationWrapMode::Loop.resolve(WrapMode::Once), WrapMode::Loop);
    }

    #[test]
    fn events_fire_once_per_loop_while_playing() {
        let mut clip = PropertyClip::new("pulse", 1.0, 30.0);
        clip.add_event(0.0, "Start", EventArgument::None);
        clip.add_event(0.5, "Half", EventArgument::Int(2));
        let wrap = WrapMode::Loop;
        // The first frame: the event at 0, then nothing until 0.5.
        assert_eq!(pose_events(&clip, EventSpan::FromStart { to: 0.016, wrap }), vec![0]);
        let mut fired = Vec::new();
        let mut t = 0.016f32;
        // Up to just before 3.0 (a step passing 3.0 would fire a third Start).
        while t + 0.016 < 3.0 {
            let to = t + 0.016;
            fired.extend(pose_events(&clip, EventSpan::Passed { from: t, to, wrap }));
            t = to;
        }
        let halves = fired.iter().filter(|i| **i == 1).count();
        let starts = fired.iter().filter(|i| **i == 0).count();
        assert_eq!((halves, starts), (3, 2), "Half at 0.5, 1.5, 2.5; Start at 1 and 2: {fired:?}");
        assert!(pose_events(&clip, EventSpan::None).is_empty());
    }

    /// A headless app: the Animation plays its clip on Play, writes the
    /// light's intensity, and stops at the end of a Once clip.
    #[test]
    fn an_animation_plays_its_clip_on_a_child() {
        use crate::property_clip::clip::PropertyClipLoader;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default(), bevy::state::app::StatesPlugin))
            .init_state::<SimulationState>()
            .configure_sets(Update, crate::RuntimeSystems::Behaviours.run_if(in_state(SimulationState::Playing)))
            .configure_sets(PostUpdate, crate::RuntimeSystems::Sync)
            .init_asset::<PropertyClipAsset>()
            .init_asset_loader::<PropertyClipLoader>()
            .add_message::<AnimationEventFired>()
            .register_type::<PointLight>()
            .register_type::<Transform>();
        build(&mut app);
        let mut clip = PropertyClip::new("pulse", 0.5, 30.0);
        let t = clip.add_track("Lamp", "PointLight", "intensity", false);
        clip.set_key(t, 0.0, 0.0);
        clip.set_key(t, 0.5, 50.0);
        clip.add_event(0.25, "Mid", EventArgument::None);
        let handle = app.world_mut().resource_mut::<Assets<PropertyClipAsset>>().add(PropertyClipAsset(clip));
        let root = app.world_mut().spawn((Name::new("Door"), Transform::default(), Animation { clip: "pulse.anim.ron".into(), ..default() })).id();
        let lamp = app.world_mut().spawn((Name::new("Lamp"), Transform::default(), PointLight { intensity: 1.0, ..default() }, ChildOf(root))).id();
        app.update();
        app.world_mut().resource_mut::<NextState<SimulationState>>().set(SimulationState::Playing);
        app.update();
        // The runtime loads by path; this test hands it the clip made above.
        app.world_mut().get_mut::<AnimationRuntime>(root).unwrap().handles.insert("pulse.anim.ron".into(), handle);
        for _ in 0..500 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(4));
            if matches!(app.world().get::<AnimationRuntime>(root).unwrap().playback, ClipPlayback::Stopped) {
                break;
            }
        }
        assert!(matches!(app.world().get::<AnimationRuntime>(root).unwrap().playback, ClipPlayback::Stopped), "a Once clip stops");
        assert!((app.world().get::<PointLight>(lamp).unwrap().intensity - 50.0).abs() < 1e-3, "it ends on the last key");
        assert_eq!(app.world().get::<AnimationLive>(root).map(|l| l.playing), Some(false));
        assert!(app.world().resource::<PropertyClipBindings>().roots.contains_key(&root), "bound once, kept");
    }
}
