//! [`CameraEffects`]: post-processing and fog for a game camera.

use bevy::camera::{Exposure, Hdr};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::view::Msaa;
use editor_runtime::{EditorOnly, GameCamera};

/// Look of a camera: HDR, bloom, tonemapping, exposure, anti-aliasing and
/// distance fog. Put it on an entity with a `GameCamera`.
///
/// Applied in the editor too, so the Game view shows the final look.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct CameraEffects {
    /// Render in high dynamic range (needed for bloom; forced on when bloom > 0).
    pub hdr: bool,
    /// Glow around bright pixels (emissive materials, bright particles). 0 = off, ~0.15 = natural, 0.5 = strong.
    pub bloom_intensity: f32,
    pub tonemapping: CameraTonemapping,
    /// Exposure value at ISO 100. Higher = darker image. Bevy's default is 9.7.
    pub exposure_ev100: f32,
    pub msaa: CameraMsaa,
    pub fog: FogMode,
    /// Fog colour (alpha scales the fog's strength).
    pub fog_color: Color,
    /// Linear fog: distance where fog starts.
    pub fog_start: f32,
    /// Linear fog: distance where fog is fully opaque.
    pub fog_end: f32,
    /// Exponential fog: density (try 0.02 – 0.2).
    pub fog_density: f32,
    /// Colour of the glow when looking toward a directional light through the fog
    /// (transparent = off).
    pub fog_sun_color: Color,
    /// Primary camera only: give the editor's Scene-view camera the same HDR,
    /// bloom, tonemapping and exposure (not fog), so emissive / glowing things
    /// look the same while editing.
    pub editor_camera: bool,
}

impl CameraEffects {
    /// HDR is on when asked for, and for bloom.
    pub fn wants_hdr(&self) -> bool {
        self.hdr || self.bloom_intensity > 0.0
    }
}

impl Default for CameraEffects {
    fn default() -> Self {
        Self {
            hdr: true,
            bloom_intensity: 0.15,
            tonemapping: CameraTonemapping::TonyMcMapface,
            exposure_ev100: Exposure::EV100_BLENDER,
            msaa: CameraMsaa::Sample4,
            fog: FogMode::Off,
            fog_color: Color::srgba(0.35, 0.42, 0.52, 1.0),
            fog_start: 10.0,
            fog_end: 60.0,
            fog_density: 0.05,
            fog_sun_color: Color::NONE,
            editor_camera: true,
        }
    }
}

/// Tonemapping operator (how HDR colours are mapped to the screen).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum CameraTonemapping {
    None,
    Reinhard,
    ReinhardLuminance,
    AcesFitted,
    AgX,
    SomewhatBoringDisplayTransform,
    #[default]
    TonyMcMapface,
    BlenderFilmic,
}

impl CameraTonemapping {
    fn to_bevy(self) -> Tonemapping {
        match self {
            CameraTonemapping::None => Tonemapping::None,
            CameraTonemapping::Reinhard => Tonemapping::Reinhard,
            CameraTonemapping::ReinhardLuminance => Tonemapping::ReinhardLuminance,
            CameraTonemapping::AcesFitted => Tonemapping::AcesFitted,
            CameraTonemapping::AgX => Tonemapping::AgX,
            CameraTonemapping::SomewhatBoringDisplayTransform => Tonemapping::SomewhatBoringDisplayTransform,
            CameraTonemapping::TonyMcMapface => Tonemapping::TonyMcMapface,
            CameraTonemapping::BlenderFilmic => Tonemapping::BlenderFilmic,
        }
    }
}

/// Multisample anti-aliasing.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum CameraMsaa {
    Off,
    Sample2,
    #[default]
    Sample4,
    Sample8,
}

impl CameraMsaa {
    fn to_bevy(self) -> Msaa {
        match self {
            CameraMsaa::Off => Msaa::Off,
            CameraMsaa::Sample2 => Msaa::Sample2,
            CameraMsaa::Sample4 => Msaa::Sample4,
            CameraMsaa::Sample8 => Msaa::Sample8,
        }
    }
}

/// Distance fog falloff.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum FogMode {
    #[default]
    Off,
    /// Grows linearly from `fog_start` to `fog_end`.
    Linear,
    /// Uses `fog_density`; natural looking.
    Exponential,
    /// Uses `fog_density`; clear near the camera, thick further away.
    ExponentialSquared,
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<EditorLook>()
        .add_systems(Update, (apply_camera_effects, remove_camera_effects, sync_editor_camera_look));
}

/// What the editor camera currently has applied (None = Bevy defaults).
#[derive(Resource, Default)]
struct EditorLook(Option<(bool, f32, CameraTonemapping, f32)>);

/// Mirror the primary game camera's look onto editor cameras (`EditorOnly` 3D
/// cameras without a `GameCamera`). Only does work when something changed.
fn sync_editor_camera_look(
    mut commands: Commands,
    mut applied: ResMut<EditorLook>,
    fx: Query<(&CameraEffects, &GameCamera)>,
    // The editor's cameras are hidden from game code during Update (see
    // `editor_runtime::HiddenFromGame`); this is editor code.
    editor_cams: Query<
        (Entity, Has<Hdr>),
        (With<Camera3d>, With<EditorOnly>, Without<GameCamera>, bevy::ecs::query::Allow<editor_runtime::HiddenFromGame>),
    >,
    new_cams: Query<(), (Added<Camera3d>, With<EditorOnly>, Without<GameCamera>, bevy::ecs::query::Allow<editor_runtime::HiddenFromGame>)>,
) {
    let want = fx
        .iter()
        .find(|(_, cam)| cam.primary)
        .map(|(fx, _)| fx)
        .filter(|fx| fx.editor_camera)
        .map(|fx| (fx.hdr || fx.bloom_intensity > 0.0, fx.bloom_intensity, fx.tonemapping, fx.exposure_ev100));
    if want == applied.0 && new_cams.is_empty() {
        return;
    }
    for (cam, has_hdr) in &editor_cams {
        let mut ec = commands.entity(cam);
        match want {
            Some((hdr, bloom, tonemapping, ev100)) => {
                if hdr {
                    ec.insert(Hdr);
                } else if has_hdr {
                    ec.remove::<Hdr>();
                }
                if bloom > 0.0 {
                    ec.insert(Bloom { intensity: bloom, ..Bloom::NATURAL });
                } else {
                    ec.remove::<Bloom>();
                }
                ec.insert((tonemapping.to_bevy(), Exposure { ev100 }));
            }
            None => {
                ec.remove::<(Hdr, Bloom)>().insert((Tonemapping::default(), Exposure::default()));
            }
        }
    }
    applied.0 = want;
}

/// Runs in `Update`: changing camera components in `PostUpdate` is unsafe for the renderer.
fn apply_camera_effects(mut commands: Commands, q: Query<(Entity, &CameraEffects), Changed<CameraEffects>>) {
    for (entity, fx) in &q {
        let mut ec = commands.entity(entity);
        let bloom = fx.bloom_intensity > 0.0;
        if fx.wants_hdr() {
            ec.insert(Hdr);
        } else {
            ec.remove::<Hdr>();
        }
        if bloom {
            ec.insert(Bloom { intensity: fx.bloom_intensity, ..Bloom::NATURAL });
        } else {
            ec.remove::<Bloom>();
        }
        ec.insert((fx.tonemapping.to_bevy(), Exposure { ev100: fx.exposure_ev100 }, fx.msaa.to_bevy()));
        let falloff = match fx.fog {
            FogMode::Off => None,
            FogMode::Linear => Some(FogFalloff::Linear { start: fx.fog_start, end: fx.fog_end.max(fx.fog_start + 0.01) }),
            FogMode::Exponential => Some(FogFalloff::Exponential { density: fx.fog_density.max(0.0) }),
            FogMode::ExponentialSquared => Some(FogFalloff::ExponentialSquared { density: fx.fog_density.max(0.0) }),
        };
        match falloff {
            Some(falloff) => {
                ec.insert(DistanceFog {
                    color: fx.fog_color,
                    directional_light_color: fx.fog_sun_color,
                    directional_light_exponent: 30.0,
                    falloff,
                });
            }
            None => {
                ec.remove::<DistanceFog>();
            }
        }
    }
}

fn remove_camera_effects(
    mut commands: Commands,
    mut removed: RemovedComponents<CameraEffects>,
    still_has: Query<(), With<CameraEffects>>,
) {
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.remove::<(Hdr, Bloom, DistanceFog)>()
                .insert((Tonemapping::default(), Exposure::default(), Msaa::default()));
        }
    }
}
