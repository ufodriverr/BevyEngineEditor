//! Reflection probes (Unity's Reflection Probe component): a box in which
//! objects reflect what the probe saw from its position instead of the sky.
//!
//! - **Baked** probes light from two files the editor's bake writes into
//!   `assets/lighting/<scene>/` (`probe_<n>.ktx2`: the filtered reflection
//!   cube with its roughness mips, `probe_<n>_diffuse.ktx2`: its irradiance),
//!   named in the component, so a built game loads them like any asset.
//! - **Realtime** probes render their surroundings while the game runs:
//!   once when they appear (On Awake), when a script calls
//!   `probe_render(probe)` (Via Scripting), or continuously (Every Frame,
//!   optionally one face per frame: Time Slicing). Bevy filters the result
//!   on the GPU (`GeneratedEnvironmentMapLight`).
//!
//! A capture renders six 90° cameras from the probe's position into six
//! Rgba16Float images (`cubemap::FACE_FORWARD` / `FACE_UP`, so each is one
//! cube layer), reads them back ([`Readback`]) and assembles the cube. Bevy
//! compiles the shaders a new view needs in the background and sends no
//! event when they are ready, so a one-shot capture is taken once the
//! render world reports no pipeline waiting for a few frames and two
//! read-backs of each face in a row are identical (at most
//! [`MAX_CAPTURE_FRAMES`]).
//!
//! The box: a runtime child of the probe ([`ProbeVolume`], `EditorOnly`,
//! never saved) with Bevy's `LightProbe` scaled to `size`, moved by
//! `offset`. Bevy blends overlapping probes by their falloff (Unity's Blend
//! Distance); it has no Importance.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::camera::{ClearColorConfig, Exposure, Hdr, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::ecs::query::Allow;
use bevy::light::{EnvironmentMapLight, GeneratedEnvironmentMapLight, LightProbe, ParallaxCorrection};
use bevy::prelude::*;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{PipelineCache, TextureFormat, TextureUsages};
use bevy::render::view::Msaa;
use bevy::render::{ExtractSchedule, MainWorld, RenderApp};

use super::cubemap::{self, CubeMap, FACE_COUNT, FACE_FORWARD, FACE_UP};
use super::{CubemapResolution, EnvironmentView, LUMINANCE_UNIT, capture_ev100};
use crate::components::{EditorOnly, EditorView, HiddenFromGame};
use crate::play::SimulationState;

/// When a probe's reflection is made (Unity's Type).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum ProbeMode {
    /// Rendered by the editor's bake (Generate Lighting / Bake) and saved.
    #[default]
    Baked,
    /// Rendered while the game runs (see `refresh`).
    Realtime,
}

/// When a Realtime probe renders (Unity's Refresh Mode).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum ProbeRefresh {
    /// Once, when it appears and when Play starts.
    #[default]
    OnAwake,
    /// Continuously while playing.
    EveryFrame,
    /// When a script calls `probe_render(probe)`.
    ViaScripting,
}

/// A reflection probe (GameObject ▸ Light ▸ Reflection Probe).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct ReflectionProbe {
    pub mode: ProbeMode,
    /// Realtime: when it renders.
    pub refresh: ProbeRefresh,
    /// Realtime Every Frame: one face per frame (six frames per update).
    pub time_slicing: bool,
    /// The box it lights, in metres (the object's scale and rotation apply too).
    pub size: Vec3,
    /// The box's centre from the object (the capture point stays the object's).
    pub offset: Vec3,
    /// Metres inside the box over which it fades in (Unity's Blend Distance).
    pub blend_distance: f32,
    /// Brightness multiplier.
    pub intensity: f32,
    /// Reflections as if the surroundings were on the box's walls (good
    /// for rooms); off: infinitely far away.
    pub box_projection: bool,
    /// Face size of the captured cube.
    pub resolution: CubemapResolution,
    /// The capture's near and far clip planes.
    pub near: f32,
    pub far: f32,
    /// Baked: the filtered reflection cube the bake wrote (assets path).
    #[reflect(@crate::AssetField::Image)]
    pub baked: String,
    /// Baked: its irradiance cube (assets path).
    #[reflect(@crate::AssetField::Image)]
    pub baked_diffuse: String,
}

impl Default for ReflectionProbe {
    fn default() -> Self {
        Self {
            mode: ProbeMode::Baked,
            refresh: ProbeRefresh::OnAwake,
            time_slicing: false,
            size: Vec3::splat(10.0),
            offset: Vec3::ZERO,
            blend_distance: 1.0,
            intensity: 1.0,
            box_projection: false,
            resolution: CubemapResolution::R128,
            near: 0.3,
            far: 1000.0,
            baked: String::new(),
            baked_diffuse: String::new(),
        }
    }
}

impl ReflectionProbe {
    /// Bevy's falloff (a fraction of the box per axis) for the blend distance.
    pub fn falloff(&self) -> Vec3 {
        let size = self.size.abs().max(Vec3::splat(1e-3));
        (Vec3::splat(2.0 * self.blend_distance.max(0.0)) / size).clamp(Vec3::ZERO, Vec3::ONE)
    }

    pub fn is_baked(&self) -> bool {
        !self.baked.trim().is_empty() && !self.baked_diffuse.trim().is_empty()
    }
}

/// GameObject ▸ Light ▸ Reflection Probe (`editor.spawn {kind: "reflection_probe"}`).
pub fn spawn_reflection_probe(world: &mut World, _context: Option<Entity>) -> Entity {
    world.spawn((Name::new("Reflection Probe"), ReflectionProbe::default(), Transform::default(), Visibility::default())).id()
}

/// Render a probe's surroundings now: a Realtime probe updates from it
/// (`probe_render` from scripts), a `Bake` capture is handed to the editor
/// as [`ProbeCaptured`].
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct ProbeRenderRequest {
    pub probe: Entity,
    pub purpose: CapturePurpose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapturePurpose {
    /// For the editor's bake: the cube goes out as [`ProbeCaptured`].
    Bake,
    /// A Realtime probe's update.
    Realtime,
}

/// A finished bake capture: what the probe sees, in map units (radiance /
/// `LUMINANCE_UNIT`), not yet filtered.
#[derive(Message, Clone, Debug)]
pub struct ProbeCaptured {
    pub probe: Entity,
    pub cube: CubeMap,
    /// The capture didn't settle within [`MAX_CAPTURE_FRAMES`] (shaders
    /// still compiling, or the scene moving): it is the last frame's.
    pub unsettled: bool,
}

/// The probe's box: a runtime child carrying Bevy's light probe.
#[derive(Component, Clone, Copy, Debug)]
pub struct ProbeVolume(pub Entity);

/// Marks the box child.
#[derive(Component, Clone, Copy, Debug)]
pub struct ProbeVolumeOf(pub Entity);

/// A Realtime probe's last capture (the image Bevy filters).
#[derive(Component, Clone, Debug)]
pub struct RealtimeProbeImage(pub Handle<Image>);

/// Marks the cameras of a capture (left out of the editor's own camera
/// look and of picking).
#[derive(Component, Clone, Copy, Debug)]
pub struct ProbeCaptureView {
    pub probe: Entity,
    pub face: usize,
}

/// Whether the render world has shaders compiling (copied out of it every
/// frame; Bevy sends no event when they finish).
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct RenderPipelinesBusy(pub bool);

/// Frames without compiling shaders before a face may settle.
pub const QUIET_FRAMES: u32 = 3;
/// A one-shot capture is taken after this many frames even if unsettled.
pub const MAX_CAPTURE_FRAMES: u32 = 120;
/// Camera order of capture cameras (before every game camera).
const CAPTURE_ORDER: isize = -100;

/// One running capture.
struct Capture {
    purpose: CapturePurpose,
    /// Every Frame: keeps running, each full set of faces updates the probe.
    continuous: bool,
    time_slicing: bool,
    size: u32,
    cameras: [Entity; FACE_COUNT],
    /// Last read-back of each face (rows unpadded).
    faces: [Option<Vec<u8>>; FACE_COUNT],
    settled: [bool; FACE_COUNT],
    /// Faces read since the last update (Every Frame).
    fresh: [bool; FACE_COUNT],
    frames: u32,
    quiet: u32,
    /// Asked again while running: capture once more when done.
    again: bool,
}

/// The running captures, by probe.
#[derive(Resource, Default)]
pub struct ProbeCaptures {
    running: HashMap<Entity, Capture>,
}

impl ProbeCaptures {
    pub fn is_capturing(&self, probe: Entity) -> bool {
        self.running.contains_key(&probe)
    }

    pub fn count(&self) -> usize {
        self.running.len()
    }
}

pub fn build(app: &mut App) {
    app.register_type::<ReflectionProbe>()
        .init_resource::<ProbeCaptures>()
        .init_resource::<RenderPipelinesBusy>()
        .add_message::<ProbeRenderRequest>()
        .add_message::<ProbeCaptured>()
        .add_observer(on_face_read)
        .add_observer(drop_volume)
        // PreUpdate: cameras switch on and off before PostUpdate (see
        // `sync::update_game_camera_activity`), and before the editor hides
        // its views from game code.
        .add_systems(PreUpdate, (request_realtime_captures, start_captures, advance_captures).chain())
        .add_systems(OnEnter(SimulationState::Playing), capture_realtime_on_play)
        .add_systems(OnEnter(SimulationState::Editing), end_continuous_captures)
        .add_systems(PostUpdate, sync_probe_volumes.in_set(crate::RuntimeSystems::Sync));
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app.add_systems(ExtractSchedule, report_pipelines_busy);
    }
}

/// Render world → main world: are shaders compiling?
fn report_pipelines_busy(cache: Res<PipelineCache>, mut main: ResMut<MainWorld>) {
    let busy = cache.waiting_pipelines().next().is_some();
    if let Some(mut flag) = main.get_resource_mut::<RenderPipelinesBusy>()
        && flag.0 != busy
    {
        flag.0 = busy;
    }
}

/// The box child follows the component: size, offset, falloff, parallax,
/// and the light (the baked files, or the realtime capture).
#[allow(clippy::type_complexity)]
fn sync_probe_volumes(
    mut commands: Commands,
    probes: Query<(Entity, &ReflectionProbe, Option<&ProbeVolume>, Option<&RealtimeProbeImage>), Or<(Changed<ReflectionProbe>, Changed<RealtimeProbeImage>)>>,
    volumes: Query<(), With<ProbeVolumeOf>>,
    asset_server: Res<AssetServer>,
) {
    for (probe, settings, volume, realtime) in &probes {
        let volume = match volume.map(|v| v.0).filter(|v| volumes.contains(*v)) {
            Some(v) => v,
            None => {
                let v = commands
                    .spawn((Name::new("Reflection Probe Volume"), EditorOnly, ProbeVolumeOf(probe), ChildOf(probe), Transform::default(), Visibility::Inherited))
                    .id();
                commands.entity(probe).try_insert(ProbeVolume(v));
                v
            }
        };
        let mut ec = commands.entity(volume);
        ec.insert((
            Transform::from_translation(settings.offset).with_scale(settings.size.abs().max(Vec3::splat(1e-3))),
            LightProbe { falloff: settings.falloff() },
            if settings.box_projection { ParallaxCorrection::Auto } else { ParallaxCorrection::None },
        ));
        let intensity = LUMINANCE_UNIT * settings.intensity.max(0.0);
        match settings.mode {
            ProbeMode::Baked if settings.is_baked() => {
                ec.remove::<GeneratedEnvironmentMapLight>().insert(EnvironmentMapLight {
                    diffuse_map: asset_server.load(settings.baked_diffuse.trim().to_string()),
                    specular_map: asset_server.load(settings.baked.trim().to_string()),
                    intensity,
                    ..default()
                });
            }
            ProbeMode::Realtime if realtime.is_some() => {
                let image = realtime.map(|r| r.0.clone()).unwrap_or_default();
                // Bevy makes the EnvironmentMapLight from it once (with
                // this intensity); a new image or intensity makes it again.
                ec.remove::<EnvironmentMapLight>().insert(GeneratedEnvironmentMapLight {
                    environment_map: image,
                    intensity,
                    ..default()
                });
            }
            // Not baked yet / not captured yet: no light from it.
            _ => {
                ec.remove::<(EnvironmentMapLight, GeneratedEnvironmentMapLight)>();
            }
        }
    }
}

/// A probe lost its component (or was despawned): its box goes too.
fn drop_volume(ev: On<Remove, ReflectionProbe>, volumes: Query<&ProbeVolume>, mut commands: Commands) {
    if let Ok(volume) = volumes.get(ev.entity) {
        // (A despawned probe takes its children along first.)
        if let Ok(mut ec) = commands.get_entity(volume.0) {
            ec.try_despawn();
        }
        if let Ok(mut ec) = commands.get_entity(ev.entity) {
            ec.try_remove::<(ProbeVolume, RealtimeProbeImage)>();
        }
    }
}

/// Realtime probes render when they appear or change (in the editor too,
/// so it shows them).
#[allow(clippy::type_complexity)]
fn request_realtime_captures(
    probes: Query<(Entity, &ReflectionProbe), (Changed<ReflectionProbe>, Without<EditorOnly>)>,
    mut requests: MessageWriter<ProbeRenderRequest>,
) {
    for (probe, settings) in &probes {
        if settings.mode == ProbeMode::Realtime {
            requests.write(ProbeRenderRequest { probe, purpose: CapturePurpose::Realtime });
        }
    }
}

/// Play started: On Awake and Every Frame probes render (Every Frame keeps going).
fn capture_realtime_on_play(probes: Query<(Entity, &ReflectionProbe), Without<EditorOnly>>, mut requests: MessageWriter<ProbeRenderRequest>) {
    for (probe, settings) in &probes {
        if settings.mode == ProbeMode::Realtime && settings.refresh != ProbeRefresh::ViaScripting {
            requests.write(ProbeRenderRequest { probe, purpose: CapturePurpose::Realtime });
        }
    }
}

/// Back to editing: continuous captures stop (they end when their next set is in).
fn end_continuous_captures(mut captures: ResMut<ProbeCaptures>) {
    for capture in captures.running.values_mut() {
        capture.continuous = false;
    }
}

/// The capture image of one face.
fn face_image(size: u32) -> Image {
    let mut image = Image::new_target_texture(size, size, TextureFormat::Rgba16Float, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    image.asset_usage = RenderAssetUsages::RENDER_WORLD;
    image
}

/// Start the asked-for captures (one per probe at a time; asking again
/// while one runs captures once more after it).
#[allow(clippy::too_many_arguments)]
fn start_captures(
    mut commands: Commands,
    mut requests: MessageReader<ProbeRenderRequest>,
    probes: Query<(&ReflectionProbe, &GlobalTransform)>,
    state: Res<State<SimulationState>>,
    mut captures: ResMut<ProbeCaptures>,
    mut images: ResMut<Assets<Image>>,
) {
    for req in requests.read() {
        let Ok((settings, at)) = probes.get(req.probe) else { continue };
        if let Some(running) = captures.running.get_mut(&req.probe) {
            match req.purpose {
                // The running capture becomes the bake's (and ends when it settles).
                CapturePurpose::Bake => {
                    running.purpose = CapturePurpose::Bake;
                    running.continuous = false;
                }
                CapturePurpose::Realtime => running.again |= !running.continuous,
            }
            continue;
        }
        let size = settings.resolution.pixels();
        let continuous = req.purpose == CapturePurpose::Realtime
            && settings.refresh == ProbeRefresh::EveryFrame
            && *state.get() != SimulationState::Editing;
        let position = at.translation();
        let near = settings.near.max(0.001);
        let far = settings.far.max(near + 0.01);
        let cameras = std::array::from_fn(|face| {
            let image = images.add(face_image(size));
            commands
                .spawn((
                    Name::new(format!("Probe Capture {face}")),
                    EditorView,
                    ProbeCaptureView { probe: req.probe, face },
                    Camera3d::default(),
                    Camera {
                        order: CAPTURE_ORDER + face as isize,
                        clear_color: ClearColorConfig::Custom(Color::BLACK),
                        ..default()
                    },
                    RenderTarget::Image(image.clone().into()),
                    Projection::Perspective(PerspectiveProjection {
                        fov: std::f32::consts::FRAC_PI_2,
                        aspect_ratio: 1.0,
                        near,
                        far,
                        ..default()
                    }),
                    (Hdr, Tonemapping::None, DebandDither::Disabled, Msaa::Off, Exposure { ev100: capture_ev100() }),
                    EnvironmentView { skybox: true },
                    Transform::from_translation(position).looking_to(FACE_FORWARD[face], FACE_UP[face]),
                    Readback::texture(image),
                ))
                .id()
        });
        captures.running.insert(
            req.probe,
            Capture {
                purpose: req.purpose,
                continuous,
                time_slicing: settings.time_slicing,
                size,
                cameras,
                faces: Default::default(),
                settled: [false; FACE_COUNT],
                fresh: [false; FACE_COUNT],
                frames: 0,
                quiet: 0,
                again: false,
            },
        );
    }
}

/// A face's pixels arrived (during extraction, from the GPU copy).
fn on_face_read(ev: On<ReadbackComplete>, views: Query<&ProbeCaptureView, Allow<HiddenFromGame>>, mut captures: ResMut<ProbeCaptures>) {
    let read: &ReadbackComplete = &ev;
    let Ok(view) = views.get(read.entity) else { return };
    let Some(capture) = captures.running.get_mut(&view.probe) else { return };
    let Some(bytes) = cubemap::unpad_rows(&read.data, capture.size) else { return };
    let face = view.face;
    // Settled: the same pixels twice in a row once no shader is compiling.
    capture.settled[face] = capture.quiet >= QUIET_FRAMES && capture.faces[face].as_ref() == Some(&bytes);
    capture.faces[face] = Some(bytes);
    capture.fresh[face] = true;
}

/// Count frames, hand finished captures on and end them.
#[allow(clippy::too_many_arguments)]
fn advance_captures(
    mut commands: Commands,
    mut captures: ResMut<ProbeCaptures>,
    busy: Res<RenderPipelinesBusy>,
    probes: Query<(), With<ReflectionProbe>>,
    mut cameras: Query<&mut Camera, (With<ProbeCaptureView>, Allow<HiddenFromGame>)>,
    mut images: ResMut<Assets<Image>>,
    mut realtime: Query<Option<&mut RealtimeProbeImage>, With<ReflectionProbe>>,
    mut captured: MessageWriter<ProbeCaptured>,
    mut requests: MessageWriter<ProbeRenderRequest>,
) {
    if captures.running.is_empty() {
        return;
    }
    let mut ended: Vec<Entity> = Vec::new();
    for (&probe, capture) in captures.running.iter_mut() {
        if !probes.contains(probe) {
            ended.push(probe);
            continue;
        }
        capture.frames += 1;
        capture.quiet = if busy.0 { 0 } else { capture.quiet + 1 };
        if capture.continuous {
            // Time Slicing: one face renders per frame.
            if capture.time_slicing {
                let on = capture.frames as usize % FACE_COUNT;
                for (face, cam) in capture.cameras.iter().enumerate() {
                    if let Ok(mut c) = cameras.get_mut(*cam)
                        && c.is_active != (face == on)
                    {
                        c.is_active = face == on;
                    }
                }
            }
            if capture.fresh.iter().all(|f| *f) {
                capture.fresh = [false; FACE_COUNT];
                update_realtime(&mut commands, probe, capture, &mut images, &mut realtime);
            }
            continue;
        }
        let complete = capture.faces.iter().all(Option::is_some);
        let settled = capture.settled.iter().all(|s| *s);
        let out_of_time = capture.frames >= MAX_CAPTURE_FRAMES;
        if !(complete && (settled || out_of_time)) {
            continue;
        }
        match capture.purpose {
            CapturePurpose::Bake => {
                let faces: Vec<Vec<u8>> = capture.faces.iter().map(|f| f.clone().unwrap_or_default()).collect();
                captured.write(ProbeCaptured { probe, cube: cubemap::cube_from_rgba16f_faces(capture.size, &faces), unsettled: !settled });
            }
            CapturePurpose::Realtime => update_realtime(&mut commands, probe, capture, &mut images, &mut realtime),
        }
        if capture.again {
            requests.write(ProbeRenderRequest { probe, purpose: capture.purpose });
        }
        ended.push(probe);
    }
    for probe in ended {
        if let Some(capture) = captures.running.remove(&probe) {
            for cam in capture.cameras {
                if let Ok(mut ec) = commands.get_entity(cam) {
                    ec.try_despawn();
                }
            }
        }
    }
}

/// Put a capture into a Realtime probe's image (Bevy filters it on the GPU).
fn update_realtime(
    commands: &mut Commands,
    probe: Entity,
    capture: &Capture,
    images: &mut Assets<Image>,
    realtime: &mut Query<Option<&mut RealtimeProbeImage>, With<ReflectionProbe>>,
) {
    let mut data = Vec::with_capacity(capture.faces.iter().flatten().map(Vec::len).sum());
    for f in capture.faces.iter() {
        match f {
            Some(bytes) => data.extend_from_slice(bytes),
            None => return,
        }
    }
    let image = cubemap::cube_image_from_bytes(capture.size, 1, data, RenderAssetUsages::RENDER_WORLD);
    match realtime.get_mut(probe) {
        Ok(Some(existing)) if images.get(&existing.0).is_some_and(|i| i.width() == capture.size) => {
            // Same size: the same texture takes the new pixels.
            let _ = images.insert(&existing.0, image);
        }
        Ok(_) => {
            let handle = images.add(image);
            commands.entity(probe).try_insert(RealtimeProbeImage(handle));
        }
        Err(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_distance_becomes_bevys_falloff() {
        let p = ReflectionProbe { size: Vec3::new(10.0, 4.0, 1.0), blend_distance: 1.0, ..default() };
        let f = p.falloff();
        assert!((f - Vec3::new(0.2, 0.5, 1.0)).abs().max_element() < 1e-6, "{f}");
        assert_eq!(ReflectionProbe { blend_distance: 0.0, ..default() }.falloff(), Vec3::ZERO);
        assert!(!ReflectionProbe::default().is_baked());
    }
}
