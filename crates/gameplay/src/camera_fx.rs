//! [`CameraEffects`]: post-processing and fog for a game camera, and its
//! impulse listener: [`CameraImpulse`]s (Cinemachine Impulse) shake it.

use bevy::camera::{Exposure, Hdr};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::view::Msaa;
use editor_runtime::camera_rig::{CameraRigAction, CameraRigRequest};
use editor_runtime::lighting::probe::ProbeCaptureView;
use editor_runtime::{EditorOnly, GameCamera, SimulationState};
use editor_scripting::ScriptEvent;

use crate::{GameplaySystems, event_f32, event_target, event_vec3};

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
    /// Impulse listener (Cinemachine Impulse Listener): how strongly
    /// [`CameraImpulse`]s shake this camera. 1 = as strong as they ask,
    /// 0 = never shakes.
    #[reflect(default = "one")]
    pub impulse_gain: f32,
}

fn one() -> f32 {
    1.0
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
            impulse_gain: one(),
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

// ---- Camera impulses (Cinemachine Impulse) ----------------------------------

/// Metres the camera jitters (at most, each axis) for an impulse of strength 1.
pub const SHAKE_METRES_PER_STRENGTH: f32 = 0.08;
/// Degrees the camera turns (at most, each axis) for an impulse of strength 1.
pub const SHAKE_DEGREES_PER_STRENGTH: f32 = 1.2;
/// How fast the shake jitters, in cycles per second.
pub const SHAKE_FREQUENCY: f32 = 16.0;

/// A camera shake: every game camera whose [`CameraEffects`] listens
/// (`impulse_gain` > 0) shakes for `duration` seconds, strongest at the start.
/// Write it from game code (`MessageWriter<CameraImpulse>`), fire a
/// [`CameraImpulseSource`], or call `camera_impulse(strength, duration)` from
/// a script. Works on any camera, the `ThirdPersonCamera` included: the shake
/// goes on top of where the camera is put, after transforms are propagated.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct CameraImpulse {
    /// Where it happens: cameras farther than `impact_radius` from it shake
    /// less, none beyond `impact_radius + dissipation_distance`. `None`:
    /// every camera at full strength (an explosion felt everywhere, a hit on
    /// the player).
    pub origin: Option<Vec3>,
    /// 1 = a firm hit (see [`SHAKE_METRES_PER_STRENGTH`]).
    pub strength: f32,
    /// Seconds it lasts.
    pub duration: f32,
    pub impact_radius: f32,
    pub dissipation_distance: f32,
}

impl CameraImpulse {
    /// Felt by every camera at full strength.
    pub fn global(strength: f32, duration: f32) -> Self {
        let source = CameraImpulseSource::default();
        Self { origin: None, strength, duration, impact_radius: source.impact_radius, dissipation_distance: source.dissipation_distance }
    }

    /// From a point, with [`CameraImpulseSource`]'s default radii.
    pub fn at(origin: Vec3, strength: f32, duration: f32) -> Self {
        Self { origin: Some(origin), ..Self::global(strength, duration) }
    }

    /// How strongly a camera at `listener` feels it, 0..strength.
    pub fn strength_at(&self, listener: Vec3) -> f32 {
        match self.origin {
            Some(o) => self.strength * impulse_falloff(listener.distance(o), self.impact_radius, self.dissipation_distance),
            None => self.strength,
        }
    }
}

/// Makes camera impulses from an object (Cinemachine Impulse Source): an
/// explosion, a landing, a gun. Code calls [`CameraImpulseSource::impulse_at`]
/// and writes the result; a script calls `generate_impulse(this)`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct CameraImpulseSource {
    /// 1 = a firm hit.
    pub strength: f32,
    /// Seconds the shake lasts.
    pub duration: f32,
    /// Cameras within this distance feel it fully.
    pub impact_radius: f32,
    /// Beyond the impact radius it fades out over this distance.
    pub dissipation_distance: f32,
}

impl Default for CameraImpulseSource {
    fn default() -> Self {
        Self { strength: 1.0, duration: 0.3, impact_radius: 4.0, dissipation_distance: 20.0 }
    }
}

impl CameraImpulseSource {
    /// This source's impulse from `origin` (usually the object's position).
    pub fn impulse_at(&self, origin: Vec3) -> CameraImpulse {
        CameraImpulse {
            origin: Some(origin),
            strength: self.strength,
            duration: self.duration,
            impact_radius: self.impact_radius,
            dissipation_distance: self.dissipation_distance,
        }
    }
}

/// How much of an impulse reaches `distance` from it: all of it within
/// `impact_radius`, fading smoothly to nothing over `dissipation_distance`.
pub fn impulse_falloff(distance: f32, impact_radius: f32, dissipation_distance: f32) -> f32 {
    let over = distance - impact_radius.max(0.0);
    if over <= 0.0 {
        return 1.0;
    }
    if dissipation_distance <= 0.0 {
        return 0.0;
    }
    let left = (1.0 - over / dissipation_distance).clamp(0.0, 1.0);
    left * left * (3.0 - 2.0 * left)
}

/// An impulse's strength `age` seconds in: full at the start, easing out to
/// nothing at `duration`.
pub fn impulse_envelope(age: f32, duration: f32) -> f32 {
    if duration <= 0.0 || age >= duration {
        return 0.0;
    }
    let left = 1.0 - (age / duration).max(0.0);
    left * left
}

/// A smooth jitter per axis in -1..1 (sums of sines; `seed` decorrelates
/// impulses).
pub fn shake_noise(t: f32, seed: f32) -> Vec3 {
    let w = SHAKE_FREQUENCY * std::f32::consts::TAU * t;
    let wave = |a: f32, b: f32, s: f32| 0.6 * (w * a + seed * s).sin() + 0.4 * (w * b + seed * s * 1.7 + 1.3).sin();
    Vec3::new(wave(1.0, 2.13, 1.0), wave(1.11, 2.71, 2.3), wave(0.93, 1.87, 3.1))
}

/// One impulse shaking a camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveImpulse {
    /// Strength at this camera (falloff and gain applied).
    pub strength: f32,
    pub duration: f32,
    /// Seconds since it started.
    pub age: f32,
    pub seed: f32,
}

/// Runtime: the impulses shaking a camera now. Added by the first impulse
/// that reaches it, removed (with the camera put back exactly) when the
/// last one ends.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct CameraShake {
    pub impulses: Vec<ActiveImpulse>,
}

impl CameraShake {
    /// The camera's offset now, in its own space (sideways / up / back and a
    /// small turn).
    pub fn offset(&self) -> Transform {
        let (mut pos, mut turn) = (Vec3::ZERO, Vec3::ZERO);
        for i in &self.impulses {
            let s = i.strength * impulse_envelope(i.age, i.duration);
            pos += shake_noise(i.age, i.seed) * s * SHAKE_METRES_PER_STRENGTH;
            turn += shake_noise(i.age, i.seed + 17.0) * s * SHAKE_DEGREES_PER_STRENGTH;
        }
        let rotation = Quat::from_euler(EulerRot::YXZ, turn.y.to_radians(), turn.x.to_radians(), turn.z.to_radians() * 0.5);
        Transform::from_translation(pos).with_rotation(rotation)
    }
}

/// Impulses → the cameras that feel them (Update, while playing).
#[allow(clippy::type_complexity)]
fn receive_camera_impulses(
    mut commands: Commands,
    mut impulses: MessageReader<CameraImpulse>,
    mut cameras: Query<(Entity, &CameraEffects, &GlobalTransform, Option<&mut CameraShake>), With<GameCamera>>,
    mut count: Local<u32>,
) {
    let impulses: Vec<CameraImpulse> = impulses.read().copied().collect();
    if impulses.is_empty() {
        return;
    }
    let mut felt = false;
    for (e, fx, at, shake) in &mut cameras {
        let mut new = Vec::new();
        for imp in &impulses {
            let strength = imp.strength_at(at.translation()) * fx.impulse_gain.max(0.0);
            if strength > 0.0 && imp.duration > 0.0 {
                *count = count.wrapping_add(1);
                new.push(ActiveImpulse { strength, duration: imp.duration, age: 0.0, seed: *count as f32 * 1.618 });
            }
        }
        felt |= fx.impulse_gain > 0.0;
        if new.is_empty() {
            continue;
        }
        match shake {
            Some(mut s) => s.impulses.extend(new),
            None => {
                commands.entity(e).insert(CameraShake { impulses: new });
            }
        }
    }
    if !felt {
        warn_once!("Camera impulse: no game camera listens (add CameraEffects to the camera; its impulse_gain sets how much it shakes)");
    }
}

/// PostUpdate, after transforms are propagated: a shaking camera's world
/// placement is its own (from its Transform and parent) plus the shake. When
/// the last impulse ends it is written once more without the shake and the
/// shake goes. (Computed from the Transform each frame, so nothing builds up.)
#[allow(clippy::type_complexity)]
pub(crate) fn apply_camera_shake(
    mut commands: Commands,
    time: Res<Time>,
    mut cameras: Query<(Entity, &Transform, Option<&ChildOf>, &mut GlobalTransform, &mut CameraShake)>,
    parents: Query<&GlobalTransform, Without<CameraShake>>,
) {
    let dt = time.delta_secs();
    for (e, transform, child_of, mut global, mut shake) in &mut cameras {
        for i in &mut shake.impulses {
            i.age += dt;
        }
        shake.impulses.retain(|i| i.age < i.duration);
        let base = match child_of.and_then(|p| parents.get(p.parent()).ok()) {
            Some(parent) => parent.mul_transform(*transform),
            None => GlobalTransform::from(*transform),
        };
        if shake.impulses.is_empty() {
            *global = base;
            commands.entity(e).remove::<CameraShake>();
        } else {
            *global = base.mul_transform(shake.offset());
        }
    }
}

/// Stop: a camera stopped mid-shake gets its own placement back next frame.
fn stop_camera_shake(world: &mut World) {
    let shaking: Vec<Entity> = world.query_filtered::<Entity, With<CameraShake>>().iter(world).collect();
    for e in shaking {
        let mut entity = world.entity_mut(e);
        entity.remove::<CameraShake>();
        if let Some(mut t) = entity.get_mut::<Transform>() {
            t.set_changed();
        }
    }
}

/// Script events for cameras: `camera_impulse`, `generate_impulse` (shake)
/// and `camera_aim`, `camera_look`, `camera_face`, `camera_reset` (the
/// `ThirdPersonCamera`, through `editor_runtime::camera_rig`).
fn handle_camera_events(
    mut events: MessageReader<ScriptEvent>,
    mut impulses: MessageWriter<CameraImpulse>,
    mut rig: MessageWriter<CameraRigRequest>,
    sources: Query<(Entity, Option<&Name>, &CameraImpulseSource, &GlobalTransform)>,
) {
    for ev in events.read() {
        let data = &ev.data;
        match ev.name.as_str() {
            "camera_impulse" => {
                let strength = event_f32(data, "strength").unwrap_or(1.0);
                let duration = event_f32(data, "duration").unwrap_or(0.3);
                impulses.write(match event_vec3(data, "position") {
                    Some(p) => CameraImpulse::at(p, strength, duration),
                    None => CameraImpulse::global(strength, duration),
                });
            }
            "generate_impulse" => {
                let Some(target) = event_target(data) else { continue };
                let mut found = false;
                for (_, _, source, at) in sources.iter().filter(|(e, n, _, _)| target.matches(*e, *n)) {
                    found = true;
                    impulses.write(source.impulse_at(at.translation()));
                }
                if !found {
                    warn_once!("generate_impulse: no CameraImpulseSource {target}");
                }
            }
            "camera_aim" => {
                let on = data.as_object().and_then(|m| m.get("on")).and_then(|v| v.as_bool()).unwrap_or(false);
                rig.write(CameraRigRequest::all(CameraRigAction::Aim(on)));
            }
            "camera_look" | "camera_face" => {
                let Some(dir) = event_vec3(data, "direction") else { continue };
                let action = if ev.name == "camera_look" { CameraRigAction::Look(dir) } else { CameraRigAction::Face(dir) };
                rig.write(CameraRigRequest::all(action));
            }
            "camera_reset" => {
                rig.write(CameraRigRequest::all(CameraRigAction::Reset));
            }
            _ => {}
        }
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<EditorLook>()
        .add_message::<CameraImpulse>()
        // (editor_physics registers it too: the ThirdPersonCamera reads it)
        .add_message::<CameraRigRequest>()
        .add_systems(Update, (apply_camera_effects, remove_camera_effects, sync_editor_camera_look))
        .add_systems(Update, handle_camera_events.in_set(GameplaySystems::ScriptEvents))
        .add_systems(
            Update,
            receive_camera_impulses.after(GameplaySystems::ScriptEvents).run_if(not(in_state(SimulationState::Editing))),
        )
        .add_systems(
            PostUpdate,
            apply_camera_shake
                .after(bevy::transform::TransformSystems::Propagate)
                // The view's frustum (culling) is computed from the shaken placement.
                .before(bevy::camera::visibility::VisibilitySystems::UpdateFrusta)
                .run_if(not(in_state(SimulationState::Editing))),
        );
    editor_runtime::play::StopCleanup::add(app, stop_camera_shake);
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
    // `editor_runtime::HiddenFromGame`); this is editor code. Reflection
    // probe captures keep their own linear look.
    editor_cams: Query<
        (Entity, Has<Hdr>),
        (
            With<Camera3d>,
            With<EditorOnly>,
            Without<GameCamera>,
            Without<ProbeCaptureView>,
            bevy::ecs::query::Allow<editor_runtime::HiddenFromGame>,
        ),
    >,
    new_cams: Query<
        (),
        (
            Added<Camera3d>,
            With<EditorOnly>,
            Without<GameCamera>,
            Without<ProbeCaptureView>,
            bevy::ecs::query::Allow<editor_runtime::HiddenFromGame>,
        ),
    >,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impulses_fall_off_with_distance() {
        // Full strength inside the impact radius, nothing past the dissipation distance.
        assert_eq!(impulse_falloff(0.0, 4.0, 20.0), 1.0);
        assert_eq!(impulse_falloff(4.0, 4.0, 20.0), 1.0);
        assert_eq!(impulse_falloff(24.0, 4.0, 20.0), 0.0);
        assert_eq!(impulse_falloff(100.0, 4.0, 20.0), 0.0);
        let half = impulse_falloff(14.0, 4.0, 20.0);
        assert!((half - 0.5).abs() < 1e-5, "halfway out is half: {half}");
        assert!(impulse_falloff(8.0, 4.0, 20.0) > impulse_falloff(12.0, 4.0, 20.0), "fades with distance");
        assert_eq!(impulse_falloff(5.0, 4.0, 0.0), 0.0, "no dissipation: a hard edge");
        // A global impulse ignores distance; a placed one uses the falloff.
        assert_eq!(CameraImpulse::global(2.0, 0.3).strength_at(Vec3::splat(1000.0)), 2.0);
        let at = CameraImpulse::at(Vec3::ZERO, 2.0, 0.3);
        assert_eq!(at.strength_at(Vec3::X), 2.0);
        assert_eq!(at.strength_at(Vec3::X * 100.0), 0.0);
        let src = CameraImpulseSource { strength: 0.5, ..default() }.impulse_at(Vec3::Y);
        assert_eq!((src.origin, src.strength), (Some(Vec3::Y), 0.5));
    }

    #[test]
    fn a_shake_is_strongest_at_the_start_and_ends_at_its_duration() {
        assert_eq!(impulse_envelope(0.0, 0.4), 1.0);
        assert!(impulse_envelope(0.1, 0.4) > impulse_envelope(0.3, 0.4));
        assert_eq!(impulse_envelope(0.4, 0.4), 0.0);
        assert_eq!(impulse_envelope(0.1, 0.0), 0.0);
        for t in [0.0, 0.013, 0.2, 1.7] {
            let n = shake_noise(t, 3.0);
            assert!(n.abs().max_element() <= 1.0 + 1e-5, "{n}");
        }
        assert_ne!(shake_noise(0.05, 1.0), shake_noise(0.05, 2.0), "seeds differ");
        // No impulses (or spent ones): no offset at all.
        assert_eq!(CameraShake::default().offset(), Transform::IDENTITY);
        let spent = CameraShake { impulses: vec![ActiveImpulse { strength: 1.0, duration: 0.3, age: 0.3, seed: 1.0 }] };
        assert_eq!(spent.offset(), Transform::IDENTITY);
        let live = CameraShake { impulses: vec![ActiveImpulse { strength: 1.0, duration: 0.3, age: 0.02, seed: 1.0 }] };
        let off = live.offset();
        assert!(off.translation.length() > 0.0 && off.translation.abs().max_element() <= SHAKE_METRES_PER_STRENGTH * 1.001);
    }

    #[test]
    fn old_scenes_listen_at_full_strength() {
        assert_eq!(CameraEffects::default().impulse_gain, 1.0);
    }
}
