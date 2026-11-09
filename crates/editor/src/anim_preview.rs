//! The Animation window's Preview and Record modes (Unity's).
//!
//! **Preview** samples a property clip onto its object while editing (the
//! playhead, or the window's Play). When it starts, the value of every
//! property the clip animates is copied ([`Binding::snapshot`]); when it
//! ends the copies are put back exactly, so the scene is as it was. While
//! it is on, everything that takes the scene's state goes [`around`] it:
//! undo steps ([`commit`], undo / redo), saving the scene, Play, are made
//! from the scene without the preview's values, which come back after.
//!
//! **Record**: while previewing with Record on, a change to the object or
//! its children (Inspector, gizmo, API: anything that makes an undo step)
//! becomes keys at the playhead. Before each sample the scene components of
//! the root and its children are copied (the pose); when an undo step is
//! made, what differs from the pose (`multi_edit::changed_paths`) is keyed:
//! every channel of a vector, rotation (Euler, near the curve's angle) or
//! colour that changed, numbers, bools and enums. The keys are one undo
//! step of the clip file; the changed values themselves go back to what
//! they were before (they are the clip's now, as in Unity).
//!
//! The state is one explicit enum ([`PreviewState`]); a session is taken
//! out of it while the scene is restored and put back after.

use std::any::TypeId;

use bevy::prelude::*;
use bevy::reflect::PartialReflect;
use editor_runtime::SimulationState;
use editor_runtime::property_clip::binding::{self, Binding, PropertyKind, element, read_channel, resolve_field};
use editor_runtime::property_clip::{PropertyClip, RootBindings, WrapMode};
use editor_runtime::scene::SceneComponentRegistry;

use crate::anim_clip_ops;
use crate::state::set_status;

pub fn plugin(app: &mut App) {
    app.init_resource::<AnimPreview>().add_systems(Update, advance_playing);
}

/// The scene components of one object as they were after the last sample.
struct PoseEntry {
    entity: Entity,
    component: ReflectComponent,
    type_id: TypeId,
    /// Its short type name, as tracks store it.
    name: String,
    value: Box<dyn PartialReflect>,
}

/// A preview going on.
pub struct PreviewSession {
    /// The object the clip animates (its paths start here).
    pub root: Entity,
    /// The clip, relative to assets/.
    pub clip: String,
    /// The playhead, seconds.
    pub time: f32,
    /// Record mode: changes become keys.
    pub recording: bool,
    /// The window's Play: the playhead moves every frame.
    pub playing: bool,
    bindings: RootBindings,
    /// Each animated property's value before the preview.
    originals: Vec<(Binding, Box<dyn PartialReflect>)>,
    /// Record mode: the components after the last sample.
    pose: Vec<PoseEntry>,
}

impl PreviewSession {
    /// Tracks that could not be bound (missing objects or fields).
    pub fn problems(&self) -> &[String] {
        &self.bindings.problems
    }

    pub fn bindings(&self) -> &RootBindings {
        &self.bindings
    }
}

/// Whether the Animation window previews a clip.
#[derive(Default)]
pub enum PreviewState {
    #[default]
    Off,
    On(Box<PreviewSession>),
}

#[derive(Resource, Default)]
pub struct AnimPreview {
    pub state: PreviewState,
}

/// The session, when previewing.
pub fn session(world: &World) -> Option<&PreviewSession> {
    match &world.get_resource::<AnimPreview>()?.state {
        PreviewState::On(s) => Some(s),
        PreviewState::Off => None,
    }
}

fn session_mut(world: &mut World) -> Option<&mut PreviewSession> {
    match &mut world.get_resource_mut::<AnimPreview>()?.into_inner().state {
        PreviewState::On(s) => Some(s),
        PreviewState::Off => None,
    }
}

fn take(world: &mut World) -> Option<Box<PreviewSession>> {
    let mut p = world.get_resource_mut::<AnimPreview>()?;
    match std::mem::take(&mut p.state) {
        PreviewState::On(s) => Some(s),
        PreviewState::Off => None,
    }
}

fn put(world: &mut World, s: Box<PreviewSession>) {
    world.get_resource_or_insert_with(AnimPreview::default).state = PreviewState::On(s);
}

fn editing(world: &World) -> bool {
    world.resource::<crate::state::EditorState>().mode.is_standalone()
        && world.get_resource::<State<SimulationState>>().is_none_or(|s| *s.get() == SimulationState::Editing)
}

/// Bind the clip on the root, copy the values of properties not copied
/// yet (`pending`: values from before a recorded change), sample at the
/// playhead and, recording, copy the pose.
fn resume(world: &mut World, mut s: Box<PreviewSession>, pending: Vec<(Entity, TypeId, String, Box<dyn PartialReflect>)>) -> Option<Box<PreviewSession>> {
    if world.get_entity(s.root).is_err() {
        return None;
    }
    let clip = match anim_clip_ops::current(world, &s.clip) {
        Ok(c) => c,
        Err(e) => {
            set_status(world, e);
            return None;
        }
    };
    s.bindings = RootBindings::build(world, s.root, &[(s.clip.as_str(), &clip)]);
    for b in &s.bindings.bindings {
        let known = s.originals.iter().any(|(o, _)| same_property(o, b));
        if known {
            continue;
        }
        let from_pending = pending.iter().find(|(e, t, p, _)| *e == b.target && *t == b.type_id && *p == b.property_text).map(|(.., v)| clone_value(v.as_ref()));
        if let Some(v) = from_pending.or_else(|| b.snapshot(world)) {
            s.originals.push((b.clone(), v));
        }
    }
    sample(world, &mut s, &clip);
    Some(s)
}

fn same_property(a: &Binding, b: &Binding) -> bool {
    a.target == b.target && a.type_id == b.type_id && a.property_text == b.property_text
}

fn clone_value(v: &dyn PartialReflect) -> Box<dyn PartialReflect> {
    v.reflect_clone().map(|b| b.into_partial_reflect()).unwrap_or_else(|_| v.to_dynamic())
}

/// Write the clip at the playhead; recording, copy the pose after it.
fn sample(world: &mut World, s: &mut PreviewSession, clip: &PropertyClip) {
    let t = s.time.clamp(0.0, clip.length.max(0.0));
    s.bindings.sample(world, &s.clip, clip, t);
    if s.recording {
        s.pose = capture_pose(world, s.root);
    }
}

/// Put every copied value back.
fn restore(world: &mut World, s: &PreviewSession) {
    for (b, v) in &s.originals {
        b.restore(world, v.as_ref());
    }
}

/// The scene components of the root and everything below it.
fn capture_pose(world: &World, root: Entity) -> Vec<PoseEntry> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let scene = world.resource::<SceneComponentRegistry>();
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
        if world.get::<editor_runtime::EditorOnly>(e).is_some() {
            continue;
        }
        let Ok(er) = world.get_entity(e) else { continue };
        for info in &scene.entries {
            if info.name == "Name" || info.name == "ChildOf" {
                continue;
            }
            let Some(rc) = registry.get(info.type_id).and_then(|r| r.data::<ReflectComponent>()) else { continue };
            let Some(value) = rc.reflect(er) else { continue };
            out.push(PoseEntry { entity: e, component: rc.clone(), type_id: info.type_id, name: info.name.clone(), value: clone_value(value.as_partial_reflect()) });
        }
    }
    out
}

/// Start previewing `clip` on `root` at `time` (another preview ends first).
pub fn start(world: &mut World, root: Entity, clip: &str, time: f32) -> Result<(), String> {
    if !editing(world) {
        return Err("Preview works while editing (stop Play first)".into());
    }
    let clip = anim_clip_ops::normalize(clip);
    anim_clip_ops::current(world, &clip)?;
    if let Some(s) = session(world)
        && s.root == root
        && s.clip == clip
    {
        set_time(world, time);
        return Ok(());
    }
    stop(world);
    // An edit still waiting for its undo step is made now, without the preview in it.
    crate::history::commit(world, "edit");
    let s = Box::new(PreviewSession {
        root,
        clip: clip.clone(),
        time: time.max(0.0),
        recording: false,
        playing: false,
        bindings: RootBindings::default(),
        originals: Vec::new(),
        pose: Vec::new(),
    });
    match resume(world, s, Vec::new()) {
        Some(s) => {
            put(world, s);
            Ok(())
        }
        None => Err(format!("can't preview {clip}")),
    }
}

/// End the preview: every animated value goes back to what it was.
pub fn stop(world: &mut World) {
    if let Some(s) = take(world) {
        restore(world, &s);
    }
}

/// Move the playhead (and sample there).
pub fn set_time(world: &mut World, time: f32) {
    let Some(mut s) = take(world) else { return };
    s.time = time.max(0.0);
    if let Ok(clip) = anim_clip_ops::current(world, &s.clip) {
        sample(world, &mut s, &clip);
    }
    put(world, s);
}

/// Record mode on or off (only while previewing).
pub fn set_recording(world: &mut World, on: bool) -> Result<(), String> {
    let Some(mut s) = take(world) else { return Err("Record works while previewing a clip".into()) };
    s.recording = on;
    s.pose = if on { capture_pose(world, s.root) } else { Vec::new() };
    put(world, s);
    Ok(())
}

/// The window's Play button.
pub fn set_playing(world: &mut World, on: bool) {
    if let Some(s) = session_mut(world) {
        s.playing = on;
    }
}

/// The clip file changed (an edit, undo): sample it again.
pub fn clip_changed(world: &mut World, rel: &str) {
    if session(world).is_none_or(|s| s.clip != rel) {
        return;
    }
    let Some(s) = take(world) else { return };
    if let Some(s) = resume(world, s, Vec::new()) {
        put(world, s);
    }
}

/// Run `f` on the scene without the preview's values (taking a snapshot,
/// undo, save): they go back before and are sampled again after.
pub fn around<R>(world: &mut World, f: impl FnOnce(&mut World) -> R) -> R {
    let Some(s) = take(world) else { return f(world) };
    restore(world, &s);
    let out = f(world);
    if let Some(s) = resume(world, s, Vec::new()) {
        put(world, s);
    }
    out
}

/// An undo step is being made (`history::commit`): recording, the changes
/// since the last sample become keys first; then the step is made without
/// the preview's values.
pub fn commit(world: &mut World, label: &str, inner: fn(&mut World, &str)) {
    let Some(mut s) = take(world) else { return inner(world, label) };
    let pending = if s.recording { record_changes(world, &mut s) } else { Vec::new() };
    restore(world, &s);
    // Properties keyed for the first time go back to their value from before the change too.
    for (e, t, prop, v) in &pending {
        if let Some(b) = s.bindings.bindings.iter().find(|b| b.target == *e && b.type_id == *t && b.property_text == *prop) {
            b.restore(world, v.as_ref());
        }
    }
    inner(world, label);
    if let Some(s) = resume(world, s, pending) {
        put(world, s);
    }
}

/// The changes since the last sample, as keys at the playhead (one undo
/// step of the clip). Returns the changed properties' values from before
/// the change (they become the originals of properties keyed for the first time).
fn record_changes(world: &mut World, s: &mut PreviewSession) -> Vec<(Entity, TypeId, String, Box<dyn PartialReflect>)> {
    struct NewKey {
        path: String,
        component: String,
        field: String,
        value: f32,
        stepped: bool,
        euler: bool,
    }
    let mut keys: Vec<NewKey> = Vec::new();
    let mut before: Vec<(Entity, TypeId, String, Box<dyn PartialReflect>)> = Vec::new();
    for entry in &s.pose {
        let Ok(er) = world.get_entity(entry.entity) else { continue };
        let Some(now) = entry.component.reflect(er) else { continue };
        let now = now.as_partial_reflect();
        let changed = crate::multi_edit::changed_paths(entry.value.as_ref(), now);
        if changed.is_empty() {
            continue;
        }
        let Some(path) = binding::path_from(world, s.root, entry.entity) else { continue };
        let mut fields: Vec<(String, PropertyKind)> = Vec::new();
        for c in &changed {
            for f in anim_clip_ops::fields_for_change(now, c) {
                if !fields.contains(&f) {
                    fields.push(f);
                }
            }
        }
        for (field, kind) in fields {
            let Ok(r) = resolve_field(now, &field) else { continue };
            let Some(v) = element(now, &r.property).and_then(|p| read_channel(r.kind, p, r.channel)) else { continue };
            if let Some(old) = element(entry.value.as_ref(), &r.property)
                && !before.iter().any(|(e, t, p, _)| *e == entry.entity && *t == entry.type_id && *p == r.property)
            {
                before.push((entry.entity, entry.type_id, r.property.clone(), clone_value(old)));
            }
            keys.push(NewKey { path: path.clone(), component: entry.name.clone(), field, value: v, stepped: kind.stepped(), euler: kind == PropertyKind::Euler });
        }
    }
    if keys.is_empty() {
        return before;
    }
    let time = s.time;
    let result = anim_clip_ops::edit(world, &s.clip, "Record Key", |clip| {
        for k in &keys {
            let t = clip.add_track(&k.path, &k.component, &k.field, k.stepped);
            let value = if k.euler { anim_clip_ops::near_angle(k.value, clip.tracks[t].sample(time)) } else { k.value };
            clip.set_key(t, time, value);
        }
        Ok(())
    });
    if let Err(e) = result {
        set_status(world, format!("Record: {e}"));
    }
    // The new tracks' bindings (their originals are `before`).
    if let Ok(clip) = anim_clip_ops::current(world, &s.clip) {
        s.bindings = RootBindings::build(world, s.root, &[(s.clip.as_str(), &clip)]);
    }
    before
}

/// While the window's Play is on: the playhead moves with time (the clip's
/// wrap mode at its end; Once stops there).
fn advance_playing(world: &mut World) {
    let Some(s) = session(world) else { return };
    if !s.playing {
        return;
    }
    let dt = world.resource::<Time<Real>>().delta_secs();
    let Some(mut s) = take(world) else { return };
    match anim_clip_ops::current(world, &s.clip) {
        Ok(clip) => {
            let t = s.time + dt;
            s.time = if t < clip.length {
                t
            } else {
                match clip.wrap_mode {
                    WrapMode::Once | WrapMode::ClampForever => {
                        s.playing = false;
                        clip.length
                    }
                    // (The playhead loops; Ping Pong shows the same frames as a loop.)
                    WrapMode::Loop | WrapMode::PingPong => t.rem_euclid(clip.length.max(1e-6)),
                }
            };
            sample(world, &mut s, &clip);
        }
        Err(_) => s.playing = false,
    }
    put(world, s);
}
