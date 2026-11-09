//! Scene lighting like Unity's Lighting window: the sky (procedural, a cube
//! map, a panorama or six images), the sun, ambient light from the sky, a
//! gradient or a colour, reflections from the sky or a custom cube map, and
//! reflection probes (`probe.rs`). Design and units: docs/LIGHTING.md.
//!
//! **How the sky lights the scene.** The settings live in the scene's
//! [`Environment`]. When they change (or the sun moves, or a sky texture
//! finishes loading, or someone asks with [`RegenerateEnvironment`]) the sky
//! is made again on a worker thread: the sky cube for the background
//! (`Skybox`), its GGX-filtered mips for reflections and its irradiance for
//! ambient light (`filter.rs`), as Bevy's `EnvironmentMapLight`. Every
//! camera with an [`EnvironmentView`] gets them (game cameras get one on
//! their own, the editor gives its Scene view camera one). Nothing is
//! recomputed per frame.
//!
//! **Units.** Maps hold radiance divided by [`LUMINANCE_UNIT`] and are shown
//! with that brightness / intensity, so 1.0 in a sky texture (or Unity's
//! procedural sky) shows as white at Bevy's default exposure, as in Unity.

pub mod cubemap;
pub mod filter;
pub mod probe;
pub mod sky;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use bevy::asset::{AssetEvent, LoadState};
use bevy::ecs::query::Allow;
use bevy::light::{EnvironmentMapLight, Skybox};
use bevy::prelude::*;

use crate::components::{EditorOnly, Environment, GameCamera, HiddenFromGame};
use cubemap::{CubeMap, Equirect, FACE_COUNT, cube_image, face_uv, sample_face_image};
use sky::{ProceduralParams, SunDiskMode, SunInput};

/// cd/m² of 1.0 in the sky and probe maps (Bevy's default exposure, EV100
/// 9.7, shows about that as white).
pub const LUMINANCE_UNIT: f32 = 1000.0;

/// The exposure (EV100) at which a rendered pixel value of 1.0 is
/// [`LUMINANCE_UNIT`] cd/m²: what probe captures render with, so their
/// pixels are map values directly (Bevy: exposure = 2^-ev100 / 1.2).
pub fn capture_ev100() -> f32 {
    (LUMINANCE_UNIT / 1.2).log2()
}

/// Face size of the procedural sky's cube.
pub const PROCEDURAL_SKY_SIZE: u32 = 256;
/// Largest face size a texture sky is resampled to.
pub const MAX_SKY_SIZE: u32 = 1024;

pub(crate) fn one() -> f32 {
    1.0
}

// ---------------------------------------------------------------------------
// The settings (fields of `Environment`)
// ---------------------------------------------------------------------------

/// What the sky is (Unity's Skybox shaders).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum SkyKind {
    /// No sky: the background is the Environment's clear colour.
    #[default]
    None,
    /// Unity's Skybox/Procedural: sky and sun from the sun's direction.
    Procedural,
    /// A cube map file with six layers (.ktx2).
    Cubemap,
    /// A latitude-longitude panorama (.hdr, .png, .jpg), 2:1.
    Panoramic,
    /// Six images, one per side (Unity's 6 Sided).
    SixSided,
}

/// The procedural sky's sun disk (Unity's Sun setting).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum SunDisk {
    None,
    Simple,
    #[default]
    HighQuality,
}

/// Unity's Skybox/Procedural settings (its defaults).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct ProceduralSky {
    pub sun_disk: SunDisk,
    /// Size of the sun disk, 0..1.
    pub sun_size: f32,
    /// How sharp the High Quality disk's edge is, 1..10.
    pub sun_size_convergence: f32,
    /// How much air scatters light, 0..5 (0: black sky, 1: Earth).
    pub atmosphere_thickness: f32,
    /// Tints the sky's scattering (mid grey: none).
    pub sky_tint: Color,
    /// Colour of the ground under the horizon.
    pub ground: Color,
    /// Brightness of sky and ground, 0..8.
    pub exposure: f32,
}

impl Default for ProceduralSky {
    fn default() -> Self {
        Self {
            sun_disk: SunDisk::HighQuality,
            sun_size: 0.04,
            sun_size_convergence: 5.0,
            atmosphere_thickness: 1.0,
            sky_tint: Color::srgb(0.5, 0.5, 0.5),
            ground: Color::srgb(0.369, 0.349, 0.341),
            exposure: 1.3,
        }
    }
}

impl ProceduralSky {
    pub fn params(&self) -> ProceduralParams {
        let tint = self.sky_tint.to_srgba();
        let ground = self.ground.to_linear();
        ProceduralParams {
            sun_disk: match self.sun_disk {
                SunDisk::None => SunDiskMode::None,
                SunDisk::Simple => SunDiskMode::Simple,
                SunDisk::HighQuality => SunDiskMode::HighQuality,
            },
            sun_size: self.sun_size.clamp(0.0, 1.0),
            sun_size_convergence: self.sun_size_convergence.clamp(1.0, 10.0),
            atmosphere_thickness: self.atmosphere_thickness.clamp(0.0, 5.0),
            sky_tint_gamma: Vec3::new(tint.red, tint.green, tint.blue),
            ground_linear: Vec3::new(ground.red, ground.green, ground.blue),
            exposure: self.exposure.clamp(0.0, 8.0),
        }
    }
}

/// Unity's 6 Sided skybox images (paths in assets/). Unity's names, in
/// Bevy's axes: front looks toward -Z (where a Bevy camera looks), back
/// +Z, left +X, right -X, up +Y, down -Y. Each image is the view from the
/// middle toward its side with +Y up (up: its top toward +Z; down: its top
/// toward -Z), as Unity's skybox packs are.
#[derive(Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Default, Debug, Clone)]
pub struct SixSidedFaces {
    #[reflect(@crate::AssetField::Image)]
    pub front: String,
    #[reflect(@crate::AssetField::Image)]
    pub back: String,
    #[reflect(@crate::AssetField::Image)]
    pub left: String,
    #[reflect(@crate::AssetField::Image)]
    pub right: String,
    #[reflect(@crate::AssetField::Image)]
    pub up: String,
    #[reflect(@crate::AssetField::Image)]
    pub down: String,
}

impl SixSidedFaces {
    /// The paths in cube layer order (+X, -X, +Y, -Y, -Z world, +Z world).
    pub fn in_layer_order(&self) -> [&str; FACE_COUNT] {
        [&self.left, &self.right, &self.up, &self.down, &self.front, &self.back].map(|s| s.trim())
    }
}

/// The sky (Unity's Skybox Material).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct Sky {
    pub kind: SkyKind,
    /// Kind Procedural.
    pub procedural: ProceduralSky,
    /// Kind Cubemap: a 6-layer cube file; kind Panoramic: a 2:1 image.
    #[reflect(@crate::AssetField::Image)]
    pub texture: String,
    /// Kind Six Sided.
    pub faces: SixSidedFaces,
    /// Texture skies: multiplies the image (white: as it is).
    pub tint: Color,
    /// Texture skies: brightness (Unity's Exposure).
    pub exposure: f32,
    /// Texture skies: degrees round the up axis.
    pub rotation: f32,
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            kind: SkyKind::None,
            procedural: default(),
            texture: String::new(),
            faces: default(),
            tint: Color::WHITE,
            exposure: 1.0,
            rotation: 0.0,
        }
    }
}

impl Sky {
    /// Unity's default sky.
    pub fn procedural() -> Self {
        Self { kind: SkyKind::Procedural, ..default() }
    }

    /// The rotation texture skies are shown with (procedural skies follow
    /// the sun and don't rotate).
    pub fn rotation_quat(&self) -> Quat {
        match self.kind {
            SkyKind::Cubemap | SkyKind::Panoramic | SkyKind::SixSided => Quat::from_rotation_y(self.rotation.to_radians()),
            SkyKind::None | SkyKind::Procedural => Quat::IDENTITY,
        }
    }

    /// The image files this sky reads.
    pub fn texture_paths(&self) -> Vec<String> {
        match self.kind {
            SkyKind::Cubemap | SkyKind::Panoramic => vec![self.texture.trim().to_string()],
            SkyKind::SixSided => self.faces.in_layer_order().iter().map(|s| s.to_string()).collect(),
            SkyKind::None | SkyKind::Procedural => Vec::new(),
        }
    }
}

/// Where ambient light comes from (Unity's Environment Lighting Source).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum AmbientSource {
    /// The sky's light from every direction, times `ambient_intensity`.
    Skybox,
    /// Sky / equator / ground colours (`ambient_gradient`), times `ambient_brightness`.
    Gradient,
    /// One colour (`ambient_color`, `ambient_brightness`).
    #[default]
    Color,
}

/// Unity's Gradient ambient colours (its defaults).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct AmbientGradient {
    pub sky: Color,
    pub equator: Color,
    pub ground: Color,
}

impl Default for AmbientGradient {
    fn default() -> Self {
        Self {
            sky: Color::srgb(0.212, 0.227, 0.259),
            equator: Color::srgb(0.114, 0.125, 0.133),
            ground: Color::srgb(0.047, 0.043, 0.035),
        }
    }
}

/// Where reflections come from (Unity's Environment Reflections Source).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum ReflectionSource {
    /// The sky, filtered (rough surfaces get blurrier reflections).
    #[default]
    Skybox,
    /// A cube map file that is already filtered (mip levels by roughness,
    /// e.g. a baked probe's `.ktx2`).
    Custom,
}

/// Face size of a reflection cube (Unity's Resolution).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum CubemapResolution {
    R16,
    R32,
    R64,
    #[default]
    R128,
    R256,
    R512,
    R1024,
}

impl CubemapResolution {
    pub const ALL: [CubemapResolution; 7] = [Self::R16, Self::R32, Self::R64, Self::R128, Self::R256, Self::R512, Self::R1024];

    pub fn pixels(self) -> u32 {
        match self {
            Self::R16 => 16,
            Self::R32 => 32,
            Self::R64 => 64,
            Self::R128 => 128,
            Self::R256 => 256,
            Self::R512 => 512,
            Self::R1024 => 1024,
        }
    }

    pub fn from_pixels(px: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.pixels() == px)
    }
}

/// Environment Reflections (Unity's Lighting window section).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct Reflections {
    pub source: ReflectionSource,
    /// Source Custom: the cube map file.
    #[reflect(@crate::AssetField::Image)]
    pub cubemap: String,
    /// Source Skybox: face size of the filtered sky.
    pub resolution: CubemapResolution,
    /// Unity's Intensity Multiplier.
    pub intensity: f32,
}

impl Default for Reflections {
    fn default() -> Self {
        Self { source: ReflectionSource::Skybox, cubemap: String::new(), resolution: CubemapResolution::R128, intensity: 1.0 }
    }
}

/// The global ambient light an Environment asks for: its colour for the
/// Color source; the other sources light through the environment map, so
/// the flat ambient is off.
pub fn global_ambient(env: &Environment) -> (Color, f32) {
    match env.ambient_source {
        AmbientSource::Color => (env.ambient_color, env.ambient_brightness),
        AmbientSource::Skybox | AmbientSource::Gradient => (env.ambient_color, 0.0),
    }
}

// ---------------------------------------------------------------------------
// Cameras
// ---------------------------------------------------------------------------

/// A camera that shows the scene's sky and is lit by its environment
/// (runtime only, never saved). Game cameras get one when they are added;
/// the editor puts one on its Scene view camera, whose `skybox` is the
/// Scene view's Skybox toggle (Unity's Scene view effects menu).
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component)]
pub struct EnvironmentView {
    /// Draw the sky behind the scene (the lighting applies either way).
    pub skybox: bool,
}

impl Default for EnvironmentView {
    fn default() -> Self {
        Self { skybox: true }
    }
}

/// Make the environment maps again now (the Lighting window's Generate
/// Lighting, `editor.lighting_bake`); edits to the Environment, the sun or
/// its textures do it on their own.
#[derive(Message, Clone, Copy, Debug, Default)]
pub struct RegenerateEnvironment;

/// What the cameras get: the sky to show and the environment light.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentMaps {
    pub skybox: Option<Handle<Image>>,
    pub light: Option<EnvironmentLight>,
    pub rotation: Quat,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentLight {
    pub diffuse: Handle<Image>,
    pub specular: Handle<Image>,
    pub intensity: f32,
}

/// The made maps, and where making them stands.
#[derive(Resource, Default)]
pub struct EnvironmentLighting {
    /// What cameras show now (None: no Environment, or it needs no maps).
    pub maps: Option<EnvironmentMaps>,
    /// How many times the maps were made (the API waits on it).
    pub generated: u32,
    /// How long the last one took on its worker thread.
    pub last_milliseconds: f32,
    /// Why the last one failed (a sky texture that can't be read...).
    pub error: Option<String>,
    state: GenerationState,
}

/// Where making the maps stands: one enum, its transitions all in
/// [`run_environment_generation`].
#[derive(Default)]
enum GenerationState {
    #[default]
    Idle,
    /// Sky textures are still loading; their `AssetEvent`s start it again.
    Waiting { paths: Vec<String> },
    /// A worker thread is making them; `again`: the settings changed since
    /// it started, so it runs once more when it is done.
    Running { job: Arc<Mutex<Option<Result<GeneratedMaps, String>>>>, again: bool, rotation: Quat },
}

/// For the API and the Lighting window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GenerationStatus {
    Idle,
    Waiting(Vec<String>),
    Running,
}

impl EnvironmentLighting {
    pub fn status(&self) -> GenerationStatus {
        match &self.state {
            GenerationState::Idle => GenerationStatus::Idle,
            GenerationState::Waiting { paths } => GenerationStatus::Waiting(paths.clone()),
            GenerationState::Running { .. } => GenerationStatus::Running,
        }
    }
}

// ---------------------------------------------------------------------------
// Making the maps (pure; runs on a worker thread)
// ---------------------------------------------------------------------------

/// The sky as the worker gets it.
pub enum SkyInput {
    None,
    Procedural(ProceduralParams, Option<SunInput>),
    /// A 2:1 panorama.
    Panoramic(Image),
    /// A six-layer cube image.
    Cubemap(Image),
    /// Six images in cube layer order.
    SixSided(Vec<Image>),
}

/// Where the diffuse (ambient) map comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AmbientInput {
    /// The sky's irradiance times this.
    Skybox(f32),
    /// Gradient colours, already in map units.
    Gradient { sky: Vec3, equator: Vec3, ground: Vec3 },
    /// None (the flat ambient light does it).
    Color,
}

pub struct GenerationInput {
    pub sky: SkyInput,
    /// Texture skies: tint × exposure.
    pub texture_scale: Vec3,
    /// Face size of the filtered reflection cube.
    pub reflection_size: u32,
    pub ambient: AmbientInput,
    /// Some(intensity): reflections from the sky; None: none from it (a
    /// custom cube map, or no sky).
    pub specular_from_sky: Option<f32>,
}

/// What the worker made (images ready to add).
pub struct GeneratedMaps {
    pub skybox: Option<Image>,
    pub specular: Option<Image>,
    pub diffuse: Option<Image>,
    pub milliseconds: f32,
}

/// The sky as a cube map at its display size (None: no sky).
pub fn sky_cube(sky: &SkyInput, scale: Vec3) -> Result<Option<CubeMap>, String> {
    let cube = match sky {
        SkyInput::None => return Ok(None),
        SkyInput::Procedural(params, sun) => {
            CubeMap::from_fn(PROCEDURAL_SKY_SIZE, |d| sky::procedural_sky(params, sun.as_ref(), d))
        }
        SkyInput::Panoramic(image) => {
            let (w, h, texels) = cubemap::image_layer(image, 0).map_err(|e| format!("the panorama can't be read: {e}"))?;
            let pano = Equirect { width: w, height: h, texels };
            let size = (w / 4).max(16).next_power_of_two().min(MAX_SKY_SIZE);
            CubeMap::from_fn(size, |d| pano.sample(d) * scale)
        }
        SkyInput::Cubemap(image) => {
            let layers = image.texture_descriptor.size.depth_or_array_layers;
            if layers != FACE_COUNT as u32 {
                return Err(format!(
                    "the cube map has {layers} layer(s), not 6: use a cube .ktx2, or Panoramic for a 2:1 image"
                ));
            }
            let mut faces = Vec::with_capacity(FACE_COUNT);
            for layer in 0..FACE_COUNT as u32 {
                faces.push(cubemap::image_layer(image, layer).map_err(|e| format!("the cube map can't be read: {e}"))?);
            }
            let size = faces[0].0;
            let mut cube = CubeMap::new(size);
            for (face, (_, _, texels)) in faces.iter().enumerate() {
                let len = (size * size) as usize;
                cube.texels[face * len..(face + 1) * len].copy_from_slice(&texels[..len]);
            }
            let cube = cube.scaled(scale);
            if size > MAX_SKY_SIZE { cube.resized(MAX_SKY_SIZE) } else { cube }
        }
        SkyInput::SixSided(images) => {
            let mut faces = Vec::with_capacity(FACE_COUNT);
            for (i, image) in images.iter().enumerate() {
                faces.push(cubemap::image_layer(image, 0).map_err(|e| format!("six-sided face {i} can't be read: {e}"))?);
            }
            let size = faces.first().map_or(16, |f| f.0).max(16).next_power_of_two().min(MAX_SKY_SIZE);
            CubeMap::from_fn(size, |d| {
                let (face, u, v) = face_uv(d);
                let (w, h, texels) = &faces[face];
                sample_face_image(*w, *h, texels, u, v) * scale
            })
        }
    };
    Ok(Some(cube))
}

/// Make the sky, reflection and ambient maps (the worker's job).
pub fn generate(input: &GenerationInput) -> Result<GeneratedMaps, String> {
    let started = Instant::now();
    let sky = sky_cube(&input.sky, input.texture_scale)?;
    let reflection = sky.as_ref().map(|s| s.resized(input.reflection_size.max(1)));
    let diffuse = match input.ambient {
        AmbientInput::Skybox(k) => reflection.as_ref().map(|r| filter::diffuse_cube(r).scaled(Vec3::splat(k.max(0.0)))),
        AmbientInput::Gradient { sky, equator, ground } => Some(filter::gradient_diffuse(sky, equator, ground)),
        AmbientInput::Color => None,
    };
    let specular = match (input.specular_from_sky, &reflection) {
        (Some(k), Some(r)) => {
            let levels: Vec<CubeMap> =
                filter::specular_levels(r, filter::SPECULAR_SAMPLES).into_iter().map(|l| l.scaled(Vec3::splat(k.max(0.0)))).collect();
            Some(cube_image(&levels))
        }
        _ => None,
    };
    Ok(GeneratedMaps {
        skybox: sky.map(|s| cube_image(&[s])),
        specular,
        diffuse: diffuse.map(|d| cube_image(&[d])),
        milliseconds: started.elapsed().as_secs_f32() * 1000.0,
    })
}

// ---------------------------------------------------------------------------
// Systems
// ---------------------------------------------------------------------------

pub fn build(app: &mut App) {
    app.register_type::<EnvironmentView>()
        .init_resource::<EnvironmentLighting>()
        .add_message::<RegenerateEnvironment>()
        .add_observer(give_game_cameras_a_view)
        .add_systems(
            PostUpdate,
            (detect_environment_changes, run_environment_generation, apply_environment_to_cameras)
                .chain()
                .after(bevy::transform::TransformSystems::Propagate),
        );
    probe::build(app);
}

/// Game cameras show the sky and get its light.
fn give_game_cameras_a_view(ev: On<Add, GameCamera>, mut commands: Commands) {
    if let Ok(mut ec) = commands.get_entity(ev.entity) {
        ec.insert_if_new(EnvironmentView::default());
    }
}

/// The scene's Environment (the first one; a scene has one).
fn scene_environment<'a>(envs: impl Iterator<Item = &'a Environment>) -> Option<&'a Environment> {
    envs.into_iter().next()
}

type SunQuery<'w, 's> = Query<'w, 's, (&'static DirectionalLight, &'static GlobalTransform, Option<&'static Name>), Without<EditorOnly>>;

/// The sun: the directional light named by `env.sun`, else the brightest.
fn find_sun(env: &Environment, lights: &SunQuery) -> Option<SunInput> {
    let name = env.sun.trim();
    let pick = if name.is_empty() {
        lights.iter().max_by(|a, b| a.0.illuminance.total_cmp(&b.0.illuminance))
    } else {
        lights.iter().find(|(_, _, n)| n.is_some_and(|n| n.as_str() == name))
    };
    pick.map(|(light, gt, _)| {
        let c = light.color.to_linear();
        SunInput { to_sun: gt.back().as_vec3(), color: Vec3::new(c.red, c.green, c.blue) }
    })
}

/// Explicit changes that need new maps: the Environment edited, added or
/// removed; for a procedural sky its sun moved, recoloured, renamed, added
/// or removed; a sky texture loaded or changed on disk.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn detect_environment_changes(
    envs: Query<&Environment>,
    changed: Query<(), Changed<Environment>>,
    mut removed: RemovedComponents<Environment>,
    lights_changed: Query<(), (With<DirectionalLight>, Without<EditorOnly>, Or<(Changed<GlobalTransform>, Changed<DirectionalLight>, Changed<Name>)>)>,
    mut lights_removed: RemovedComponents<DirectionalLight>,
    mut image_events: MessageReader<AssetEvent<Image>>,
    mut failed: MessageReader<bevy::asset::AssetLoadFailedEvent<Image>>,
    asset_server: Res<AssetServer>,
    lighting: Res<EnvironmentLighting>,
    mut regenerate: MessageWriter<RegenerateEnvironment>,
) {
    let env = scene_environment(envs.iter());
    let mut needed = !changed.is_empty() || removed.read().count() > 0;
    if env.is_some_and(|e| e.sky.kind == SkyKind::Procedural)
        && (!lights_changed.is_empty() || lights_removed.read().count() > 0)
    {
        needed = true;
    }
    // A sky texture that finished loading (or changed on disk).
    let watched: Vec<String> = match &lighting.state {
        GenerationState::Waiting { paths } => paths.clone(),
        _ => env.map(|e| e.sky.texture_paths()).unwrap_or_default(),
    };
    for ev in image_events.read() {
        let id = match ev {
            AssetEvent::LoadedWithDependencies { id } | AssetEvent::Modified { id } => *id,
            _ => continue,
        };
        let Some(path) = asset_server.get_path(id) else { continue };
        let path = path.path().to_string_lossy().replace('\\', "/");
        if watched.iter().any(|w| *w == path) {
            needed = true;
        }
    }
    // A sky texture that can't load: say so instead of waiting for it.
    for ev in failed.read() {
        let path = ev.path.path().to_string_lossy().replace('\\', "/");
        if watched.iter().any(|w| *w == path) {
            needed = true;
        }
    }
    if needed {
        regenerate.write(RegenerateEnvironment);
    }
}

/// What the worker needs, or the texture paths still loading.
enum Prepared {
    Ready(GenerationInput, Quat),
    Waiting(Vec<String>),
    /// No maps needed (no sky, flat ambient, no custom reflections).
    Nothing,
}

fn prepare(env: &Environment, sun: Option<SunInput>, images: &Assets<Image>, asset_server: &AssetServer) -> Result<Prepared, String> {
    let paths = env.sky.texture_paths();
    if paths.iter().any(|p| p.is_empty()) {
        return Err(match env.sky.kind {
            SkyKind::SixSided => "the six-sided sky needs all six images".to_string(),
            _ => "the sky has no texture: pick an image".to_string(),
        });
    }
    let mut loaded = Vec::new();
    let mut waiting = Vec::new();
    for p in &paths {
        let handle: Handle<Image> = asset_server.load(p.clone());
        match images.get(&handle) {
            Some(image) => loaded.push(image.clone()),
            None => {
                if matches!(asset_server.load_state(handle.id()), LoadState::Failed(_)) {
                    return Err(format!("can't load assets/{p}"));
                }
                waiting.push(p.clone());
            }
        }
    }
    if !waiting.is_empty() {
        return Ok(Prepared::Waiting(waiting));
    }
    let tint = env.sky.tint.to_linear();
    let texture_scale = Vec3::new(tint.red, tint.green, tint.blue) * env.sky.exposure.max(0.0);
    let sky = match env.sky.kind {
        SkyKind::None => SkyInput::None,
        SkyKind::Procedural => SkyInput::Procedural(env.sky.procedural.params(), sun),
        SkyKind::Panoramic => SkyInput::Panoramic(loaded.remove(0)),
        SkyKind::Cubemap => SkyInput::Cubemap(loaded.remove(0)),
        SkyKind::SixSided => SkyInput::SixSided(loaded),
    };
    let has_sky = !matches!(sky, SkyInput::None);
    let ambient = match env.ambient_source {
        AmbientSource::Skybox => AmbientInput::Skybox(env.ambient_intensity),
        AmbientSource::Gradient => {
            let k = env.ambient_brightness.max(0.0) / LUMINANCE_UNIT;
            let lin = |c: Color| {
                let l = c.to_linear();
                Vec3::new(l.red, l.green, l.blue) * k
            };
            AmbientInput::Gradient {
                sky: lin(env.ambient_gradient.sky),
                equator: lin(env.ambient_gradient.equator),
                ground: lin(env.ambient_gradient.ground),
            }
        }
        AmbientSource::Color => AmbientInput::Color,
    };
    let specular_from_sky = (env.reflections.source == ReflectionSource::Skybox).then_some(env.reflections.intensity);
    let custom = env.reflections.source == ReflectionSource::Custom && !env.reflections.cubemap.trim().is_empty();
    let ambient_from_map = matches!(ambient, AmbientInput::Gradient { .. }) || (has_sky && matches!(ambient, AmbientInput::Skybox(_)));
    if !has_sky && !ambient_from_map && !custom {
        return Ok(Prepared::Nothing);
    }
    let input = GenerationInput {
        sky,
        texture_scale,
        reflection_size: env.reflections.resolution.pixels(),
        ambient,
        specular_from_sky: specular_from_sky.filter(|_| has_sky),
    };
    Ok(Prepared::Ready(input, env.sky.rotation_quat()))
}

/// The environment light's maps and intensity from what was made. A custom
/// reflection cube map is shown at its own values times the intensity
/// multiplier; Bevy has one intensity for both maps, so the made diffuse
/// map was divided by it.
fn environment_light(
    env: &Environment,
    made: &GeneratedMaps,
    images: &mut Assets<Image>,
    asset_server: &AssetServer,
    previous: Option<&EnvironmentLight>,
) -> Option<EnvironmentLight> {
    let custom = (env.reflections.source == ReflectionSource::Custom)
        .then(|| env.reflections.cubemap.trim().to_string())
        .filter(|p| !p.is_empty());
    let custom_intensity = env.reflections.intensity.max(0.0);
    let diffuse_image = made.diffuse.clone().map(|mut d| {
        if custom.is_some() && custom_intensity > 0.0 {
            scale_rgba16f(&mut d, 1.0 / custom_intensity);
        }
        d
    });
    if diffuse_image.is_none() && made.specular.is_none() && custom.is_none() {
        return None;
    }
    let diffuse = put_map(images, asset_server, previous.map(|l| &l.diffuse), diffuse_image.unwrap_or_else(cubemap::black_cube_image));
    match custom {
        Some(path) if custom_intensity > 0.0 => {
            Some(EnvironmentLight { diffuse, specular: asset_server.load(path), intensity: LUMINANCE_UNIT * custom_intensity })
        }
        _ => {
            let made_specular = made.specular.clone().unwrap_or_else(cubemap::black_cube_image);
            let specular = put_map(images, asset_server, previous.map(|l| &l.specular), made_specular);
            Some(EnvironmentLight { diffuse, specular, intensity: LUMINANCE_UNIT })
        }
    }
}

/// Put a made map where the cameras already look for it: into the image
/// they use now when that one was made here too (not a file, such as a
/// custom reflection cube map), so the GPU keeps drawing the old map until
/// the new one is uploaded. A new image each time left the views without an
/// environment map for a frame, and reflections flashed black while the sun
/// moved.
fn put_map(images: &mut Assets<Image>, asset_server: &AssetServer, old: Option<&Handle<Image>>, image: Image) -> Handle<Image> {
    if let Some(handle) = old.filter(|h| asset_server.get_path(h.id()).is_none()) {
        if let Some(mut slot) = images.get_mut(handle.id()) {
            *slot = image;
            return handle.clone();
        }
    }
    images.add(image)
}

/// Multiply an Rgba16Float image's colours.
fn scale_rgba16f(image: &mut Image, k: f32) {
    if let Some(data) = image.data.as_mut() {
        for px in data.chunks_exact_mut(8) {
            for c in 0..3 {
                let v = cubemap::f16_to_f32(u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]));
                px[c * 2..c * 2 + 2].copy_from_slice(&cubemap::f32_to_f16(v * k).to_le_bytes());
            }
        }
    }
}

/// Start, finish and restart making the maps: every transition of
/// [`GenerationState`] is here.
#[allow(clippy::too_many_arguments)]
fn run_environment_generation(
    mut requests: MessageReader<RegenerateEnvironment>,
    envs: Query<&Environment>,
    lights: SunQuery,
    mut images: ResMut<Assets<Image>>,
    asset_server: Res<AssetServer>,
    mut lighting: ResMut<EnvironmentLighting>,
) {
    let requested = requests.read().count() > 0;
    // A finished job (a worker thread sends no ECS event: its slot is
    // checked each frame while it runs).
    let finished = match &lighting.bypass_change_detection().state {
        GenerationState::Running { job, again, rotation } => {
            job.lock().ok().and_then(|mut slot| slot.take()).map(|result| (result, *again, *rotation))
        }
        _ => None,
    };
    let env = scene_environment(envs.iter()).cloned();
    if let Some((result, again, rotation)) = finished {
        lighting.state = GenerationState::Idle;
        match (result, &env) {
            (Ok(made), Some(env)) => {
                let previous = lighting.maps.take();
                let light = environment_light(env, &made, &mut images, &asset_server, previous.as_ref().and_then(|m| m.light.as_ref()));
                let old_sky = previous.as_ref().and_then(|m| m.skybox.as_ref());
                let skybox = made.skybox.map(|s| put_map(&mut images, &asset_server, old_sky, s));
                lighting.maps = Some(EnvironmentMaps { skybox, light, rotation });
                lighting.generated += 1;
                lighting.last_milliseconds = made.milliseconds;
                lighting.error = None;
            }
            (Ok(_), None) => lighting.maps = None,
            (Err(e), _) => {
                warn!("Lighting: {e}");
                lighting.error = Some(e);
            }
        }
        if !again && !requested {
            return;
        }
    } else if !requested {
        return;
    }
    if let GenerationState::Running { again, .. } = &mut lighting.state {
        *again = true;
        return;
    }
    // Start (or start over).
    let Some(env) = env else {
        lighting.state = GenerationState::Idle;
        lighting.maps = None;
        lighting.error = None;
        return;
    };
    let sun = find_sun(&env, &lights);
    match prepare(&env, sun, &images, &asset_server) {
        Err(e) => {
            warn!("Lighting: {e}");
            lighting.state = GenerationState::Idle;
            lighting.error = Some(e);
            // Keep lighting what can be lit: the sky's light goes, the rest stays.
            lighting.maps = None;
        }
        Ok(Prepared::Waiting(paths)) => lighting.state = GenerationState::Waiting { paths },
        Ok(Prepared::Nothing) => {
            lighting.state = GenerationState::Idle;
            lighting.maps = None;
            lighting.error = None;
            lighting.generated += 1;
        }
        Ok(Prepared::Ready(input, rotation)) => {
            let slot: Arc<Mutex<Option<Result<GeneratedMaps, String>>>> = Arc::new(Mutex::new(None));
            let out = slot.clone();
            let spawned = std::thread::Builder::new().name("sky-lighting".into()).spawn(move || {
                let result = generate(&input);
                if let Ok(mut s) = out.lock() {
                    *s = Some(result);
                }
            });
            match spawned {
                Ok(_) => lighting.state = GenerationState::Running { job: slot, again: false, rotation },
                Err(e) => {
                    lighting.state = GenerationState::Idle;
                    lighting.error = Some(format!("could not start the sky's worker thread: {e}"));
                }
            }
        }
    }
}

/// Give every environment view the maps: all of them when the maps
/// changed; else views that are new or whose skybox toggle changed, and
/// views something else took the sky or light from (Stop removes
/// components added while playing).
#[allow(clippy::type_complexity)]
fn apply_environment_to_cameras(
    mut commands: Commands,
    lighting: Res<EnvironmentLighting>,
    views: Query<(Entity, &EnvironmentView), Allow<HiddenFromGame>>,
    changed_views: Query<Entity, (Changed<EnvironmentView>, Allow<HiddenFromGame>)>,
    mut skybox_removed: RemovedComponents<Skybox>,
    mut light_removed: RemovedComponents<EnvironmentMapLight>,
) {
    let mut targets: Vec<Entity> = if lighting.is_changed() {
        views.iter().map(|(e, _)| e).collect()
    } else {
        changed_views.iter().collect()
    };
    for e in skybox_removed.read().chain(light_removed.read()) {
        if views.contains(e) && !targets.contains(&e) {
            targets.push(e);
        }
    }
    for e in targets {
        let Ok((_, view)) = views.get(e) else { continue };
        let Ok(mut ec) = commands.get_entity(e) else { continue };
        let maps = lighting.maps.as_ref();
        match maps.and_then(|m| m.skybox.clone().filter(|_| view.skybox).map(|h| (h, m.rotation))) {
            Some((image, rotation)) => {
                ec.insert(Skybox { image: Some(image), brightness: LUMINANCE_UNIT, rotation });
            }
            None => {
                ec.remove::<Skybox>();
            }
        }
        match maps.and_then(|m| m.light.clone().map(|l| (l, m.rotation))) {
            Some((light, rotation)) => {
                ec.insert(EnvironmentMapLight {
                    diffuse_map: light.diffuse,
                    specular_map: light.specular,
                    intensity: light.intensity,
                    rotation,
                    affects_lightmapped_mesh_diffuse: true,
                });
            }
            None => {
                ec.remove::<EnvironmentMapLight>();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_scenes_keep_their_look_and_new_ones_get_unitys_defaults() {
        // A field the file lacks takes its type's default: no sky, flat ambient.
        assert_eq!(Sky::default().kind, SkyKind::None);
        assert_eq!(AmbientSource::default(), AmbientSource::Color);
        let old = Environment::solid(Color::BLACK, Color::WHITE, 300.0);
        assert_eq!(global_ambient(&old), (Color::WHITE, 300.0));
        // A new Environment: procedural sky lighting the scene.
        let new = Environment::default();
        assert_eq!((new.sky.kind, new.ambient_source), (SkyKind::Procedural, AmbientSource::Skybox));
        assert_eq!(global_ambient(&new).1, 0.0, "the sky lights it, not the flat ambient");
        assert_eq!(new.reflections.resolution.pixels(), 128);
        assert_eq!(CubemapResolution::from_pixels(512), Some(CubemapResolution::R512));
        assert_eq!(CubemapResolution::from_pixels(100), None);
    }

    #[test]
    fn settings_round_trip_through_reflection_and_ron() {
        use bevy::reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
        use serde::de::DeserializeSeed;
        let mut registry = bevy::reflect::TypeRegistry::default();
        registry.register::<Environment>();
        let mut env = Environment::default();
        env.sky.kind = SkyKind::SixSided;
        env.sky.faces.front = "sky/front.png".into();
        env.sky.procedural.atmosphere_thickness = 2.5;
        env.sun = "Sun".into();
        env.ambient_source = AmbientSource::Gradient;
        env.ambient_gradient.ground = Color::srgb(0.5, 0.25, 0.0);
        env.reflections = Reflections { source: ReflectionSource::Custom, cubemap: "lighting/x.ktx2".into(), resolution: CubemapResolution::R256, intensity: 0.5 };
        let text = ron::to_string(&TypedReflectSerializer::new(&env, &registry)).unwrap();
        let mut de = ron::Deserializer::from_str(&text).unwrap();
        let value = TypedReflectDeserializer::of::<Environment>(&registry).deserialize(&mut de).unwrap();
        let back = <Environment as FromReflect>::from_reflect(value.as_partial_reflect()).unwrap();
        assert_eq!(back, env);
        // An older scene's Environment (three fields) still reads, as before.
        let old = "(clear_color: Srgba((red: 0.1, green: 0.2, blue: 0.3, alpha: 1.0)), ambient_color: LinearRgba((red: 1.0, green: 1.0, blue: 1.0, alpha: 1.0)), ambient_brightness: 250.0)";
        let mut de = ron::Deserializer::from_str(old).unwrap();
        let value = TypedReflectDeserializer::of::<Environment>(&registry).deserialize(&mut de).unwrap();
        let back = <Environment as FromReflect>::from_reflect(value.as_partial_reflect()).unwrap();
        assert_eq!((back.sky.kind, back.ambient_source, back.ambient_brightness), (SkyKind::None, AmbientSource::Color, 250.0));
        assert_eq!(back.ambient_intensity, 1.0);
    }

    #[test]
    fn procedural_sky_maps_are_made_with_mips_and_light() {
        let params = ProceduralSky::default().params();
        let sun = SunInput { to_sun: Vec3::new(0.2, 0.8, 0.3).normalize(), color: Vec3::ONE };
        let input = GenerationInput {
            sky: SkyInput::Procedural(params, Some(sun)),
            texture_scale: Vec3::ONE,
            reflection_size: 16,
            ambient: AmbientInput::Skybox(1.0),
            specular_from_sky: Some(1.0),
        };
        let made = generate(&input).unwrap();
        let skybox = made.skybox.unwrap();
        assert_eq!((skybox.width(), skybox.texture_descriptor.size.depth_or_array_layers), (PROCEDURAL_SKY_SIZE, 6));
        let spec = made.specular.unwrap();
        assert_eq!((spec.width(), spec.texture_descriptor.mip_level_count), (16, 5));
        let diffuse = made.diffuse.unwrap();
        let (_, _, up) = cubemap::image_layer(&diffuse, 2).unwrap();
        let (_, _, down) = cubemap::image_layer(&diffuse, 3).unwrap();
        let avg = |t: &[Vec3]| t.iter().copied().sum::<Vec3>() / t.len() as f32;
        assert!(avg(&up).z > avg(&up).x, "the sky above is blue");
        assert!(avg(&up).length() > 0.0 && avg(&down).length() > 0.0);
        // No sky and a flat colour: nothing to make.
        let none = GenerationInput { sky: SkyInput::None, texture_scale: Vec3::ONE, reflection_size: 16, ambient: AmbientInput::Color, specular_from_sky: None };
        let made = generate(&none).unwrap();
        assert!(made.skybox.is_none() && made.specular.is_none() && made.diffuse.is_none());
    }

    #[test]
    fn captures_render_map_values() {
        // exposure = 2^-ev100 / 1.2 = 1 / LUMINANCE_UNIT
        let exposure = 2f32.powf(-capture_ev100()) / 1.2;
        assert!((exposure * LUMINANCE_UNIT - 1.0).abs() < 1e-4);
    }

    #[test]
    fn new_maps_go_into_the_images_the_cameras_already_use() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default())).init_asset::<Image>();
        let world = app.world_mut();
        world.resource_scope(|world, mut images: Mut<Assets<Image>>| {
            let server = world.resource::<AssetServer>();
            // The first map gets an image; the next one replaces its pixels under the same handle.
            let first = put_map(&mut images, server, None, cubemap::cube_image(&[CubeMap::new(2)]));
            let again = put_map(&mut images, server, Some(&first), cubemap::cube_image(&[CubeMap::new(4)]));
            assert_eq!(again, first, "the same image, so the GPU never draws without a map");
            assert_eq!(images.get(&first).map(|i| i.width()), Some(4), "with the new map");
            // A file's image (a custom reflection cube map) is never written over.
            let file: Handle<Image> = server.load("sky/custom.ktx2");
            let made = put_map(&mut images, server, Some(&file), cubemap::black_cube_image());
            assert_ne!(made, file);
        });
    }
}
