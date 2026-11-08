//! Live 3D preview of a model file in the Inspector, like Unity's model
//! preview and animation clip preview: the model, a light and a ground grid
//! on their own render layer, far below the scene, rendered by their own
//! camera into an image the Inspector's preview pane shows. Left-drag
//! orbits, the wheel zooms; with a clip it plays, scrubs and loops.
//!
//! How it is driven (nothing is guessed from remembered values):
//! - each frame the Inspector draws the pane it calls [`request`] with what
//!   the pane shows (model, clip, image size); [`update_model_preview`] takes
//!   that request, so the camera renders only in frames that asked for it;
//! - the stage is made to match the request: another model file is spawned
//!   in place of the old one; a clip is bound once the model's instance is
//!   ready, which Bevy says with `WorldInstanceReady` ([`on_instance_ready`]
//!   also puts the preview's render layer on every spawned entity: a glTF
//!   scene's children don't inherit the root's);
//! - the instance goes away when the Inspector stops showing that model
//!   file: Bevy's change flag on [`InspectedAsset`] is the event;
//! - play / pause, scrubbing, speed, orbit and zoom are calls from the pane.
//!
//! A clip of another model (a model dropped on the clip preview) is
//! retargeted by `editor_runtime::retarget::retarget_onto_instance` (tried again when a glTF finishes loading).

use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex};
use bevy::asset::LoadState;
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::gltf::{Gltf, GltfAssetLabel};
use bevy::light::AmbientLight;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureFormat};
use bevy::world_serialization::{WorldAssetRoot, WorldInstanceReady};
use bevy_egui::egui;
use editor_runtime::EditorView;
use serde_json::{Value, json};

use crate::ui::inspector::InspectedAsset;

/// Render layer of the model preview stage (the material preview uses 29,
/// the editor's overlays 31). The Scene view camera leaves it out.
pub const MODEL_PREVIEW_LAYER: usize = 28;
/// Far below any scene (and away from the material preview's stage).
const ORIGIN: Vec3 = Vec3::new(0.0, -6000.0, 0.0);
const CLEAR: Color = Color::srgb(0.19, 0.19, 0.2);
/// Grid cells along each side of the ground.
const GRID_CELLS: u32 = 20;
/// The camera's vertical field of view.
const FOV: f32 = 0.6;
/// Smallest / largest image side in pixels.
const MIN_SIDE: u32 = 32;
const MAX_SIDE: u32 = 2048;
/// The speed slider's range.
pub const MIN_SPEED: f32 = 0.1;
pub const MAX_SPEED: f32 = 3.0;

/// What the Inspector's preview pane shows this frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewRequest {
    /// The model file the Inspector shows (relative to assets/): the pane belongs to it.
    pub inspected: String,
    /// The model file shown: `inspected`, or a model dropped on the clip preview.
    pub model: String,
    /// The clip played (the Animation tab's selected clip).
    pub clip: Option<ClipRequest>,
    /// The image size in pixels.
    pub size: UVec2,
}

/// A clip to play in the preview.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipRequest {
    /// The model file the clip is in (relative to assets/).
    pub source_model: String,
    pub name: String,
    /// Loop Time (the pending value while edited, as in Unity's preview).
    pub looped: bool,
    /// The clip's frame rate, for the frame readout.
    pub fps: f32,
}

impl ClipRequest {
    fn key(&self) -> ClipKey {
        ClipKey { source_model: self.source_model.clone(), name: self.name.clone() }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ClipKey {
    source_model: String,
    name: String,
}

/// The camera's place around the model.
#[derive(Clone, Copy, Debug)]
pub struct Orbit {
    /// Around the model (radians).
    pub yaw: f32,
    /// Above the ground (radians, positive = looking down).
    pub pitch: f32,
    /// Distance as a multiple of the distance that fits the whole model.
    pub zoom: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self { yaw: 0.6, pitch: 0.3, zoom: 1.0 }
    }
}

/// The clip preview's playback.
#[derive(Clone, Copy, Debug)]
pub struct Playback {
    /// Seconds into the clip.
    pub time: f32,
    pub playing: bool,
    pub speed: f32,
}

impl Default for Playback {
    fn default() -> Self {
        Self { time: 0.0, playing: true, speed: 1.0 }
    }
}

/// The camera, light and ground, made on first use and kept.
struct Stage {
    camera: Entity,
    light: Entity,
    grid: Entity,
    ground: Entity,
    image: Handle<Image>,
    texture: egui::TextureId,
    size: UVec2,
}

/// The model the stage shows.
struct Shown {
    inspected: String,
    model: String,
    state: ShownState,
}

enum ShownState {
    /// The model can't be shown (not imported, failed to load).
    Error(String),
    Spawned(Spawned),
}

struct Spawned {
    root: Entity,
    gltf: Handle<Gltf>,
    phase: Phase,
    /// The model's size, once its meshes have bounds.
    framing: Option<Framing>,
    clip: ClipState,
}

/// Whether the model's scene has been spawned under the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Loading,
    Ready,
}

/// The stage before (or without) a model's bounds.
const DEFAULT_FRAMING: Framing = Framing { center: Vec3::new(0.0, 0.5, 0.0), radius: 1.0, floor: 0.0 };

#[derive(Clone, Copy, Debug)]
struct Framing {
    /// Bounds center, relative to the stage origin.
    center: Vec3,
    radius: f32,
    /// The lowest point (where the ground goes).
    floor: f32,
}

enum ClipState {
    None,
    Bound { key: ClipKey, player: Entity, node: AnimationNodeIndex, clip: Handle<AnimationClip> },
    Failed { key: ClipKey, error: String },
    /// Another model's clip whose model is still loading: tried again when
    /// Bevy says a glTF finished loading (the dropped model or the clip's
    /// source), not every frame.
    Waiting { key: ClipKey, why: String },
}

#[derive(Resource, Default)]
pub struct ModelPreview {
    /// What the Inspector asked for this frame; taken by [`update_model_preview`].
    request: Option<PreviewRequest>,
    /// The request the last frame that had one used (for `editor.preview_state`).
    last: Option<PreviewRequest>,
    /// The camera renders this frame.
    active: bool,
    stage: Option<Stage>,
    shown: Option<Shown>,
    pub orbit: Orbit,
    pub playback: Playback,
    /// Reads Bevy's glTF asset events for [`ClipState::Waiting`].
    gltf_events: bevy::ecs::message::MessageCursor<AssetEvent<Gltf>>,
}

impl ModelPreview {
    fn spawned(&self) -> Option<&Spawned> {
        match &self.shown {
            Some(Shown { state: ShownState::Spawned(s), .. }) => Some(s),
            _ => None,
        }
    }

    fn spawned_mut(&mut self) -> Option<&mut Spawned> {
        match &mut self.shown {
            Some(Shown { state: ShownState::Spawned(s), .. }) => Some(s),
            _ => None,
        }
    }
}

/// The Inspector draws the preview pane this frame and wants this shown.
pub fn request(world: &mut World, req: PreviewRequest) {
    world.get_resource_or_insert_with(ModelPreview::default).request = Some(req);
}

/// What the pane draws.
pub struct PreviewView {
    pub texture: Option<egui::TextureId>,
    /// The image shows `model` (else it is still being prepared).
    pub ready: bool,
    /// Why the model or the clip can't be shown.
    pub error: Option<String>,
    pub clip: Option<ClipView>,
}

pub struct ClipView {
    pub time: f32,
    pub duration: f32,
    pub playing: bool,
    pub speed: f32,
}

/// The preview's state for the pane that shows `model`.
pub fn view(world: &World, model: &str) -> PreviewView {
    let Some(p) = world.get_resource::<ModelPreview>() else {
        return PreviewView { texture: None, ready: false, error: None, clip: None };
    };
    let texture = p.stage.as_ref().map(|s| s.texture);
    let Some(shown) = p.shown.as_ref().filter(|s| s.model == model) else {
        return PreviewView { texture, ready: false, error: None, clip: None };
    };
    match &shown.state {
        ShownState::Error(e) => PreviewView { texture, ready: false, error: Some(e.clone()), clip: None },
        ShownState::Spawned(s) => {
            let (error, clip) = match &s.clip {
                ClipState::None => (None, None),
                ClipState::Failed { error, .. } => (Some(error.clone()), None),
                ClipState::Waiting { why, .. } => (Some(format!("Loading: {why}")), None),
                ClipState::Bound { clip, .. } => {
                    let duration = clip_duration(world, clip);
                    let pb = p.playback;
                    (None, Some(ClipView { time: pb.time, duration, playing: pb.playing, speed: pb.speed }))
                }
            };
            PreviewView { texture, ready: s.phase == Phase::Ready && s.framing.is_some(), error, clip }
        }
    }
}

fn clip_duration(world: &World, clip: &Handle<AnimationClip>) -> f32 {
    world.get_resource::<Assets<AnimationClip>>().and_then(|a| a.get(clip)).map_or(0.0, |c| c.duration())
}

/// Left-drag on the image: turn around the model (`delta` in points).
pub fn orbit_by(world: &mut World, delta: Vec2) {
    let mut p = world.get_resource_or_insert_with(ModelPreview::default);
    p.orbit.yaw -= delta.x * 0.01;
    p.orbit.pitch = (p.orbit.pitch + delta.y * 0.01).clamp(-1.4, 1.4);
}

/// Mouse wheel on the image: `steps` > 0 comes closer.
pub fn zoom_by(world: &mut World, steps: f32) {
    let mut p = world.get_resource_or_insert_with(ModelPreview::default);
    p.orbit.zoom = (p.orbit.zoom * (-steps * 0.1).exp()).clamp(0.05, 20.0);
}

/// The play / pause button. Playing again at the end of a clip that does
/// not loop starts it over.
pub fn toggle_play(world: &mut World) {
    let duration = world
        .get_resource::<ModelPreview>()
        .and_then(|p| match p.spawned().map(|s| &s.clip) {
            Some(ClipState::Bound { clip, .. }) => Some(clip.clone()),
            _ => None,
        })
        .map_or(0.0, |c| clip_duration(world, &c));
    let mut p = world.get_resource_or_insert_with(ModelPreview::default);
    p.playback.playing = !p.playback.playing;
    if p.playback.playing && duration > 0.0 && p.playback.time >= duration {
        p.playback.time = 0.0;
    }
}

/// Scrubbing the timeline: jump to `time` and pause (as Unity's preview does).
pub fn seek(world: &mut World, time: f32) {
    let mut p = world.get_resource_or_insert_with(ModelPreview::default);
    p.playback.time = time.max(0.0);
    p.playback.playing = false;
}

pub fn set_speed(world: &mut World, speed: f32) {
    world.get_resource_or_insert_with(ModelPreview::default).playback.speed = speed.clamp(MIN_SPEED, MAX_SPEED);
}

/// Unity's readout under the clip preview: "0:12 (50.4%) Frame 12" (whole
/// seconds : frame within that second, percent of the clip, frame number).
pub fn time_readout(time: f32, duration: f32, fps: f32) -> String {
    let fps = if fps.is_finite() && fps > 0.0 { fps } else { crate::model_import::info::ASSUMED_FPS };
    let frame = (time * fps + 1e-3).floor().max(0.0) as u32;
    let per_second = fps.round().max(1.0) as u32;
    let percent = if duration > 0.0 { (time / duration * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    format!("{}:{:02} ({percent:.1}%) Frame {frame}", frame / per_second, frame % per_second)
}

/// Where a looping or one-shot clip is after `dt` more seconds; the bool
/// says it is still playing (a one-shot clip stops at its end).
pub fn advance(time: f32, dt: f32, duration: f32, looped: bool) -> (f32, bool) {
    if duration <= 0.0 {
        // A single pose: nothing to play.
        return (0.0, false);
    }
    let t = time + dt;
    if looped {
        (t.rem_euclid(duration), true)
    } else if t >= duration {
        (duration, false)
    } else {
        (t.max(0.0), true)
    }
}

/// The model's scene was spawned (or respawned): put the preview's layer on
/// all of it, keep it out of the game's and the editor's lists, and bind the
/// clip again.
pub fn on_instance_ready(
    ev: On<WorldInstanceReady>,
    mut commands: Commands,
    mut preview: Option<ResMut<ModelPreview>>,
    children: Query<&Children>,
    mut cameras: Query<&mut Camera>,
) {
    let Some(preview) = preview.as_deref_mut() else { return };
    let Some(spawned) = preview.spawned_mut().filter(|s| s.root == ev.entity) else { return };
    for e in children.iter_descendants(ev.entity) {
        commands.entity(e).insert((RenderLayers::layer(MODEL_PREVIEW_LAYER), EditorView));
        // A camera stored in the file must not render into the editor window.
        if let Ok(mut camera) = cameras.get_mut(e) {
            camera.is_active = false;
        }
    }
    spawned.phase = Phase::Ready;
    spawned.framing = None;
    spawned.clip = ClipState::None;
}

/// EditorUpdate: take the Inspector's request and make the stage match it.
pub fn update_model_preview(world: &mut World) {
    if !world.contains_resource::<ModelPreview>() {
        return;
    }
    // The Inspector shows another file (or an object): the model goes away.
    if world.get_resource_ref::<InspectedAsset>().is_some_and(|r| r.is_changed()) {
        let inspected = world.resource::<InspectedAsset>().0.clone();
        let belongs = world.resource::<ModelPreview>().shown.as_ref().is_some_and(|s| Some(&s.inspected) == inspected.as_ref());
        if !belongs {
            close_model(world);
        }
    }
    let request = world.resource_mut::<ModelPreview>().request.take();
    set_camera_active(world, request.is_some());
    let Some(req) = request else { return };
    ensure_stage(world, req.size);
    let needs_spawn = {
        let p = world.resource::<ModelPreview>();
        match &p.shown {
            None => true,
            Some(s) => {
                s.model != req.model
                    || s.inspected != req.inspected
                    // Back to the plain model: a fresh instance in its rest pose.
                    || (req.clip.is_none() && matches!(&s.state, ShownState::Spawned(sp) if matches!(sp.clip, ClipState::Bound { .. })))
            }
        }
    };
    if needs_spawn {
        close_model(world);
        spawn_model(world, &req);
    }
    poll_loading(world);
    frame_model(world);
    bind_clip(world, req.clip.as_ref());
    play(world);
    place_camera(world);
    world.resource_mut::<ModelPreview>().last = Some(req);
}

fn set_camera_active(world: &mut World, active: bool) {
    let mut p = world.resource_mut::<ModelPreview>();
    p.active = active;
    let Some(camera) = p.stage.as_ref().map(|s| s.camera) else { return };
    if let Some(mut cam) = world.get_mut::<Camera>(camera)
        && cam.is_active != active
    {
        cam.is_active = active;
    }
}

fn clamp_size(size: UVec2) -> UVec2 {
    size.clamp(UVec2::splat(MIN_SIDE), UVec2::splat(MAX_SIDE))
}

fn ensure_stage(world: &mut World, size: UVec2) {
    let size = clamp_size(size);
    if let Some((image, old)) = world.resource::<ModelPreview>().stage.as_ref().map(|s| (s.image.clone(), s.size)) {
        if old != size {
            if let Some(mut img) = world.resource_mut::<Assets<Image>>().get_mut(&image) {
                img.resize(Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 });
            }
            if let Some(stage) = world.resource_mut::<ModelPreview>().stage.as_mut() {
                stage.size = size;
            }
        }
        return;
    }
    let image = world
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(size.x, size.y, TextureFormat::Rgba8UnormSrgb, None));
    let texture = world
        .resource_mut::<bevy_egui::EguiUserTextures>()
        .add_image(bevy_egui::EguiTextureHandle::Strong(image.clone()));
    let layer = RenderLayers::layer(MODEL_PREVIEW_LAYER);
    let camera = world
        .spawn((
            Name::new("Model Preview Camera"),
            EditorView,
            Camera3d::default(),
            Camera { order: -21, is_active: false, clear_color: ClearColorConfig::Custom(CLEAR), ..default() },
            RenderTarget::Image(image.clone().into()),
            Projection::Perspective(PerspectiveProjection { fov: FOV, ..default() }),
            AmbientLight { color: Color::WHITE, brightness: 400.0, affects_lightmapped_meshes: true },
            Transform::from_translation(ORIGIN + Vec3::new(0.0, 1.0, 4.0)).looking_at(ORIGIN, Vec3::Y),
            layer.clone(),
        ))
        .id();
    let light = world
        .spawn((
            Name::new("Model Preview Light"),
            EditorView,
            DirectionalLight { illuminance: 8000.0, shadow_maps_enabled: false, ..default() },
            Transform::from_translation(ORIGIN).looking_to(Vec3::new(-0.4, -0.7, -0.6), Vec3::Y),
            layer.clone(),
        ))
        .id();
    // The grid: GRID_CELLS unit cells in the XZ plane, scaled to the model.
    let mut g = GizmoAsset::new();
    g.grid(
        Isometry3d::new(Vec3::ZERO, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
        UVec2::splat(GRID_CELLS),
        Vec2::ONE,
        Color::srgba(0.75, 0.75, 0.75, 0.35),
    );
    let grid_asset = world.resource_mut::<Assets<GizmoAsset>>().add(g);
    let grid = world
        .spawn((
            Name::new("Model Preview Grid"),
            EditorView,
            Gizmo { handle: grid_asset, line_config: GizmoLineConfig { width: 1.0, ..default() }, depth_bias: 0.0 },
            Transform::from_translation(ORIGIN),
            layer.clone(),
        ))
        .id();
    let plane = world.resource_mut::<Assets<Mesh>>().add(Plane3d::default().mesh().size(1.0, 1.0));
    let material = world
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial { base_color: Color::srgb(0.27, 0.27, 0.28), unlit: true, ..default() });
    let ground = world
        .spawn((
            Name::new("Model Preview Ground"),
            EditorView,
            Mesh3d(plane),
            MeshMaterial3d(material),
            Transform::from_translation(ORIGIN),
            bevy::light::NotShadowCaster,
            layer,
        ))
        .id();
    world.resource_mut::<ModelPreview>().stage = Some(Stage { camera, light, grid, ground, image, texture, size });
}

/// Despawn the shown model (the stage stays, inactive).
fn close_model(world: &mut World) {
    let Some(shown) = world.resource_mut::<ModelPreview>().shown.take() else { return };
    if let ShownState::Spawned(s) = shown.state
        && let Ok(e) = world.get_entity_mut(s.root)
    {
        e.despawn();
    }
}

fn spawn_model(world: &mut World, req: &PreviewRequest) {
    let assets = world.resource::<crate::state::EditorState>().mode.assets_dir();
    let load = match &assets {
        None => Err("the model preview needs a project".to_string()),
        Some(dir) if crate::model_import::is_fbx(&req.model) => crate::model_import::generated_for(dir, &req.model)
            .filter(|g| dir.join(g).is_file())
            .ok_or_else(|| format!("{} is not imported yet: press Reimport in its Inspector", req.model)),
        Some(dir) if dir.join(&req.model).is_file() => Ok(req.model.clone()),
        Some(_) => Err(format!("{} was not found under assets/", req.model)),
    };
    let state = match load {
        Err(e) => ShownState::Error(e),
        Ok(path) => {
            let server = world.resource::<AssetServer>();
            let gltf: Handle<Gltf> = server.load(path.clone());
            let scene = server.load(GltfAssetLabel::Scene(0).from_asset(path));
            let root = world
                .spawn((
                    Name::new("Model Preview"),
                    EditorView,
                    WorldAssetRoot(scene),
                    Transform::from_translation(ORIGIN),
                    Visibility::default(),
                    RenderLayers::layer(MODEL_PREVIEW_LAYER),
                ))
                .id();
            ShownState::Spawned(Spawned { root, gltf, phase: Phase::Loading, framing: None, clip: ClipState::None })
        }
    };
    let mut p = world.resource_mut::<ModelPreview>();
    p.shown = Some(Shown { inspected: req.inspected.clone(), model: req.model.clone(), state });
    p.orbit.zoom = 1.0;
}

/// While the model loads: a failed load becomes the pane's message.
/// (Asked of the asset server while loading, as `ModelAnimation` does.)
fn poll_loading(world: &mut World) {
    let Some(gltf) = world.resource::<ModelPreview>().spawned().filter(|s| s.phase == Phase::Loading).map(|s| s.gltf.clone()) else {
        return;
    };
    if let Some(LoadState::Failed(err)) = world.resource::<AssetServer>().get_load_state(&gltf) {
        let message = format!("Could not load the model: {err}");
        let Some(shown) = world.resource_mut::<ModelPreview>().shown.take() else { return };
        if let ShownState::Spawned(s) = &shown.state
            && let Ok(e) = world.get_entity_mut(s.root)
        {
            e.despawn();
        }
        // Kept as this model's state, so the same request does not load it again.
        world.resource_mut::<ModelPreview>().shown =
            Some(Shown { inspected: shown.inspected, model: shown.model, state: ShownState::Error(message) });
    }
}

/// Every entity under `root` (and `root`).
fn descendants(world: &World, root: Entity) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        out.push(e);
        if let Some(c) = world.get::<Children>(e) {
            stack.extend(c.iter());
        }
    }
    out
}

/// Once the spawned meshes have bounds (Bevy computes them in the frame
/// after the spawn), fit the camera and the ground to the model.
fn frame_model(world: &mut World) {
    let Some(root) = world.resource::<ModelPreview>().spawned().filter(|s| s.phase == Phase::Ready && s.framing.is_none()).map(|s| s.root)
    else {
        return;
    };
    let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let mut meshes = 0;
    for e in descendants(world, root) {
        if world.get::<Mesh3d>(e).is_none() {
            continue;
        }
        meshes += 1;
        let (Some(aabb), Some(gt)) = (world.get::<Aabb>(e), world.get::<GlobalTransform>(e)) else { continue };
        let (c, h) = (Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
        for corner in 0..8 {
            let sign = Vec3::new(
                if corner & 1 == 0 { -1.0 } else { 1.0 },
                if corner & 2 == 0 { -1.0 } else { 1.0 },
                if corner & 4 == 0 { -1.0 } else { 1.0 },
            );
            let p = gt.transform_point(c + h * sign) - ORIGIN;
            min = min.min(p);
            max = max.max(p);
        }
    }
    let framing = if min.x <= max.x {
        Framing { center: (min + max) * 0.5, radius: ((max - min).length() * 0.5).max(0.01), floor: min.y }
    } else if meshes == 0 {
        // Nothing to see (a file with only a skeleton or clips): a 1 m stage.
        DEFAULT_FRAMING
    } else {
        // The meshes have no bounds yet: the next frame has them.
        return;
    };
    let stage = world.resource::<ModelPreview>().stage.as_ref().map(|s| (s.grid, s.ground));
    if let Some((grid, ground)) = stage {
        let cell = grid_cell(framing.radius);
        let at = ORIGIN + Vec3::new(framing.center.x, framing.floor, framing.center.z);
        if let Some(mut t) = world.get_mut::<Transform>(grid) {
            *t = Transform::from_translation(at + Vec3::Y * framing.radius * 0.002).with_scale(Vec3::splat(cell));
        }
        if let Some(mut t) = world.get_mut::<Transform>(ground) {
            *t = Transform::from_translation(at).with_scale(Vec3::splat(cell * GRID_CELLS as f32));
        }
    }
    if let Some(s) = world.resource_mut::<ModelPreview>().spawned_mut() {
        s.framing = Some(framing);
    }
}

/// A round grid spacing (1, 2 or 5 × a power of ten) for a model this big.
pub fn grid_cell(radius: f32) -> f32 {
    let raw = (radius / 4.0).max(1e-4);
    let power = 10f32.powf(raw.log10().floor());
    let step = raw / power;
    let nice = if step < 1.5 {
        1.0
    } else if step < 3.5 {
        2.0
    } else if step < 7.5 {
        5.0
    } else {
        10.0
    };
    nice * power
}

/// Bind the requested clip to the model once its instance is ready.
fn bind_clip(world: &mut World, wanted: Option<&ClipRequest>) {
    // Read every frame so old events don't pile up; they matter only to a waiting clip.
    let gltf_loaded = world.resource_scope(|world, mut p: Mut<ModelPreview>| {
        let events = world.resource::<Messages<AssetEvent<Gltf>>>();
        p.gltf_events.read(events).any(|e| matches!(e, AssetEvent::LoadedWithDependencies { .. }))
    });
    let Some((root, gltf, current)) = world.resource::<ModelPreview>().spawned().filter(|s| s.phase == Phase::Ready).map(|s| {
        let current = match &s.clip {
            ClipState::None => None,
            // A model finished loading: try the waiting clip again.
            ClipState::Waiting { .. } if gltf_loaded => None,
            ClipState::Bound { key, .. } | ClipState::Failed { key, .. } | ClipState::Waiting { key, .. } => Some(key.clone()),
        };
        (s.root, s.gltf.clone(), current)
    }) else {
        return;
    };
    let Some(wanted) = wanted else {
        if current.is_some()
            && let Some(s) = world.resource_mut::<ModelPreview>().spawned_mut()
        {
            s.clip = ClipState::None;
        }
        return;
    };
    let key = wanted.key();
    if current.as_ref() == Some(&key) {
        return;
    }
    let shown_model = world.resource::<ModelPreview>().shown.as_ref().map(|s| s.model.clone()).unwrap_or_default();
    let handle = if key.source_model == shown_model {
        // The model's own clip.
        let Some(gltf) = world.resource::<Assets<Gltf>>().get(&gltf) else { return };
        gltf.named_animations
            .get(key.name.as_str())
            .cloned()
            .ok_or_else(|| format!("The model has no clip named '{}'", key.name))
    } else {
        // Another model's clip, matched to this model's bones.
        match editor_runtime::retarget::retarget_onto_instance(world, &key.source_model, &key.name, root) {
            Ok(retargeted) => Ok(retargeted.clip),
            Err(editor_runtime::retarget::RetargetWait::Failed(error)) => Err(error),
            Err(editor_runtime::retarget::RetargetWait::Loading(why)) => {
                if let Some(s) = world.resource_mut::<ModelPreview>().spawned_mut() {
                    s.clip = ClipState::Waiting { key, why };
                }
                return;
            }
        }
    };
    let state = match handle.and_then(|clip| start_clip(world, root, clip)) {
        Ok((player, node, clip)) => ClipState::Bound { key, player, node, clip },
        Err(error) => ClipState::Failed { key, error },
    };
    let mut p = world.resource_mut::<ModelPreview>();
    p.playback.time = 0.0;
    p.playback.playing = true;
    if let Some(s) = p.spawned_mut() {
        s.clip = state;
    }
}

/// Play `clip` on the model's animation player (paused: the preview sets
/// its time each frame).
fn start_clip(world: &mut World, root: Entity, clip: Handle<AnimationClip>) -> Result<(Entity, AnimationNodeIndex, Handle<AnimationClip>), String> {
    let player = descendants(world, root)
        .into_iter()
        .find(|e| world.get::<AnimationPlayer>(*e).is_some())
        .ok_or("This model has no AnimationPlayer (its file has no animation and nothing was retargeted onto it)")?;
    let (graph, node) = AnimationGraph::from_clip(clip.clone());
    let graph = world.resource_mut::<Assets<AnimationGraph>>().add(graph);
    world.entity_mut(player).insert(AnimationGraphHandle(graph));
    let mut p = world.get_mut::<AnimationPlayer>(player).ok_or("the animation player went away")?;
    p.stop_all();
    p.play(node).pause().set_seek_time(0.0);
    Ok((player, node, clip))
}

/// Advance the clip by this frame's real time and pose the model. Like
/// Unity's clip preview it repeats whatever the clip's Loop Time says (a
/// half-second one-shot clip that played once and stood still read as
/// broken); Loop Time is what the clip does in the game.
fn play(world: &mut World) {
    let Some((player, node, clip)) = world.resource::<ModelPreview>().spawned().and_then(|s| match &s.clip {
        ClipState::Bound { player, node, clip, .. } => Some((*player, *node, clip.clone())),
        _ => None,
    }) else {
        return;
    };
    let duration = clip_duration(world, &clip);
    let dt = world.resource::<Time<Real>>().delta_secs();
    let time = {
        let mut p = world.resource_mut::<ModelPreview>();
        let pb = &mut p.playback;
        if pb.playing {
            let (t, still) = advance(pb.time, dt * pb.speed, duration, true);
            pb.time = t;
            pb.playing = still;
        } else if duration > 0.0 {
            pb.time = pb.time.min(duration);
        }
        pb.time
    };
    // Written only when it moves (a paused preview leaves the player alone).
    let moved = world.get::<AnimationPlayer>(player).and_then(|p| p.animation(node)).is_some_and(|a| a.seek_time() != time);
    if moved
        && let Some(mut p) = world.get_mut::<AnimationPlayer>(player)
        && let Some(active) = p.animation_mut(node)
    {
        active.set_seek_time(time);
    }
}

/// The camera (and the light, which turns with it) around the model.
fn place_camera(world: &mut World) {
    let p = world.resource::<ModelPreview>();
    let Some(stage) = p.stage.as_ref() else { return };
    let framing = p.spawned().and_then(|s| s.framing).unwrap_or(DEFAULT_FRAMING);
    let (camera, light, orbit) = (stage.camera, stage.light, p.orbit);
    let fit = framing.radius / (FOV * 0.5).tan() * 1.1;
    let distance = fit * orbit.zoom;
    let rotation = Quat::from_euler(EulerRot::YXZ, orbit.yaw, -orbit.pitch, 0.0);
    let target = ORIGIN + framing.center;
    let camera_t = Transform::from_translation(target + rotation * Vec3::Z * distance).with_rotation(rotation);
    if let Some(mut t) = world.get_mut::<Transform>(camera)
        && *t != camera_t
    {
        *t = camera_t;
    }
    let near = (distance - framing.radius * 2.0).max(distance * 0.01).max(0.001);
    let far = distance + framing.radius * 20.0;
    let clip_planes_moved = matches!(world.get::<Projection>(camera), Some(Projection::Perspective(pp)) if pp.near != near || pp.far != far);
    if clip_planes_moved
        && let Some(mut proj) = world.get_mut::<Projection>(camera)
        && let Projection::Perspective(pp) = &mut *proj
    {
        pp.near = near;
        pp.far = far;
    }
    // Light from above, over the viewer's left shoulder.
    let light_t = Transform::from_translation(target).with_rotation(rotation * Quat::from_euler(EulerRot::YXZ, 0.5, -0.8, 0.0));
    if let Some(mut t) = world.get_mut::<Transform>(light)
        && *t != light_t
    {
        *t = light_t;
    }
}

/// `editor.preview_state`: what the Inspector's model preview shows.
pub fn m_preview_state(world: &mut World, _params: Option<Value>) -> Result<Value, String> {
    let Some(p) = world.get_resource::<ModelPreview>() else {
        return Ok(json!({ "shown": false, "note": "no model has been previewed yet: inspect a model file (editor.inspect_asset)" }));
    };
    let last = p.last.clone();
    let mut out = json!({
        "shown": p.active,
        "inspected": last.as_ref().map(|r| r.inspected.clone()),
        "model": p.shown.as_ref().map(|s| s.model.clone()),
        "size": last.as_ref().map(|r| [r.size.x, r.size.y]),
        "orbit": { "yaw": p.orbit.yaw, "pitch": p.orbit.pitch, "zoom": p.orbit.zoom },
    });
    let model = p.shown.as_ref().map(|s| s.model.clone()).unwrap_or_default();
    let v = view(world, &model);
    out["ready"] = json!(v.ready);
    out["error"] = json!(v.error);
    if let Some(clip) = last.as_ref().and_then(|r| r.clip.clone()) {
        let pb = world.resource::<ModelPreview>().playback;
        let duration = v.clip.as_ref().map_or(0.0, |c| c.duration);
        out["clip"] = json!({
            "name": clip.name,
            "source_model": clip.source_model,
            "retargeted": clip.source_model != model,
            "bound": v.clip.is_some(),
            "time": pb.time,
            "duration": duration,
            "playing": pb.playing,
            "speed": pb.speed,
            "looped": clip.looped,
            "fps": clip.fps,
            "readout": time_readout(pb.time, duration, clip.fps),
        });
    } else {
        out["clip"] = Value::Null;
    }
    Ok(out)
}

/// `editor.inspect_asset`: select a file in the Assets panel and show it in
/// the Inspector (as a click on it does).
pub fn m_inspect_asset(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let rel = crate::remote::p_str(&params, "path").ok_or("missing 'path' (a file relative to assets/)")?;
    let rel = rel.trim().trim_start_matches("assets/").replace('\\', "/");
    let assets = world.resource::<crate::state::EditorState>().mode.assets_dir().ok_or("no project is open")?;
    if rel.is_empty() || rel.contains("..") || !assets.join(&rel).is_file() {
        return Err(format!("'{rel}' is not a file under assets/ (see editor.list_assets)"));
    }
    world.resource_mut::<crate::state::Selection>().clear();
    world.resource_mut::<InspectedAsset>().0 = Some(rel.clone());
    world.resource_mut::<crate::ui::EditorUiState>().open_tab(crate::ui::EditorTab::Inspector);
    Ok(json!({ "inspected": rel, "model": crate::model_import::is_model_file(&rel) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readout_matches_unitys() {
        // 0.4 s into a 0.8 s clip at 30 fps: frame 12.
        assert_eq!(time_readout(0.4, 0.8, 30.0), "0:12 (50.0%) Frame 12");
        assert_eq!(time_readout(1.5, 1.5, 30.0), "1:15 (100.0%) Frame 45");
        assert_eq!(time_readout(0.0, 0.0, 0.0), "0:00 (0.0%) Frame 0");
    }

    #[test]
    fn looping_wraps_and_one_shots_stop_at_the_end() {
        assert!(advance(0.9, 0.2, 1.0, true).1);
        assert!((advance(0.9, 0.2, 1.0, true).0 - 0.1).abs() < 1e-5);
        assert_eq!(advance(0.9, 0.2, 1.0, false), (1.0, false));
        assert_eq!(advance(0.2, 0.2, 1.0, false), (0.4, true));
        assert_eq!(advance(0.5, 0.1, 0.0, true), (0.0, false));
    }

    #[test]
    fn grid_cells_are_round_numbers() {
        let near = |a: f32, b: f32| (a - b).abs() < b * 1e-4;
        assert!(near(grid_cell(4.0), 1.0));
        assert!(near(grid_cell(1.0), 0.2));
        assert!(near(grid_cell(200.0), 50.0));
        assert!(near(grid_cell(0.4), 0.1));
    }
}
