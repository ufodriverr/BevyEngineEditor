//! The [`ParticleSystem`] component and its modules (Unity's names and
//! defaults, see `docs/EFFECTS.md`). Plain scene data: what the simulation
//! does with it is in `sim.rs`.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::curves::{AnimCurve, Gradient, MinMaxCurve, MinMaxGradient};

/// A particle system (Unity's Particle System / Shuriken): CPU particles
/// drawn as camera-facing quads in one mesh with one material (one draw call,
/// no entity per particle). The modules are Unity's; each one but Main,
/// Emission, Shape and Renderer has an `enabled` switch.
///
/// It plays while the game is playing (Main ▸ Play On Awake), and in the
/// editor's Scene view while it (or its parent system) is selected. Scripts:
/// `this.particles_play()`, `particles_stop(true)`, `particles_emit(20)`…;
/// Rust: [`ParticleControl`](super::ParticleControl) messages or
/// [`ParticleSystemState`](super::ParticleSystemState)'s methods.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[reflect(Component, Default, Debug, Clone, PartialEq)]
#[require(Transform, Visibility)]
#[serde(default)]
pub struct ParticleSystem {
    pub main: MainModule,
    pub emission: EmissionModule,
    pub shape: ShapeModule,
    pub velocity_over_lifetime: VelocityOverLifetimeModule,
    pub limit_velocity_over_lifetime: LimitVelocityOverLifetimeModule,
    pub inherit_velocity: InheritVelocityModule,
    pub force_over_lifetime: ForceOverLifetimeModule,
    pub color_over_lifetime: ColorOverLifetimeModule,
    pub color_by_speed: ColorBySpeedModule,
    pub size_over_lifetime: SizeOverLifetimeModule,
    pub size_by_speed: SizeBySpeedModule,
    pub rotation_over_lifetime: RotationOverLifetimeModule,
    pub external_forces: ExternalForcesModule,
    pub noise: NoiseModule,
    pub collision: CollisionModule,
    pub sub_emitters: SubEmittersModule,
    pub texture_sheet_animation: TextureSheetAnimationModule,
    pub lights: LightsModule,
    pub trails: TrailsModule,
    pub renderer: RendererModule,
}

impl ParticleSystem {
    /// The modules' names and whether each is on (Main, Emission, Shape and
    /// Renderer always count as on, as their foldouts have no switch;
    /// Emission and Shape do have one).
    pub fn modules_enabled(&self) -> Vec<(&'static str, bool)> {
        vec![
            ("main", true),
            ("emission", self.emission.enabled),
            ("shape", self.shape.enabled),
            ("velocity_over_lifetime", self.velocity_over_lifetime.enabled),
            ("limit_velocity_over_lifetime", self.limit_velocity_over_lifetime.enabled),
            ("inherit_velocity", self.inherit_velocity.enabled),
            ("force_over_lifetime", self.force_over_lifetime.enabled),
            ("color_over_lifetime", self.color_over_lifetime.enabled),
            ("color_by_speed", self.color_by_speed.enabled),
            ("size_over_lifetime", self.size_over_lifetime.enabled),
            ("size_by_speed", self.size_by_speed.enabled),
            ("rotation_over_lifetime", self.rotation_over_lifetime.enabled),
            ("external_forces", self.external_forces.enabled),
            ("noise", self.noise.enabled),
            ("collision", self.collision.enabled),
            ("sub_emitters", self.sub_emitters.enabled),
            ("texture_sheet_animation", self.texture_sheet_animation.enabled),
            ("lights", self.lights.enabled),
            ("trails", self.trails.enabled),
            ("renderer", true),
        ]
    }
}

// ---- Main ----------------------------------------------------------------------

/// Where particles live once born.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum SimulationSpace {
    /// They move with the object (a candle flame on a moving torch).
    #[default]
    Local,
    /// They stay where they were born (smoke left behind a car).
    World,
}

/// What the object's scale does to the particles.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum ScalingMode {
    /// The whole hierarchy's scale (parents too) scales the shape and the particles.
    Hierarchy,
    /// Only the object's own scale scales the particles' size (the shape follows the whole hierarchy).
    #[default]
    Local,
    /// Scale changes the shape only, never the particles' size.
    Shape,
}

/// What happens when the system has finished (non-looping, every particle gone) or is stopped.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum StopAction {
    #[default]
    None,
    /// The object is hidden.
    Disable,
    /// The object (and its children) is destroyed: one-shot effects clean up after themselves.
    Destroy,
    /// Its script's `on_particle_system_stopped()` runs.
    Callback,
}

/// Main module: the system's timing and every particle's start values.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct MainModule {
    /// Seconds one cycle of the system lasts (its curves run over it).
    pub duration: f32,
    /// Start again after `duration`.
    pub looping: bool,
    /// Start as if it had already run one cycle (looping only).
    pub prewarm: bool,
    /// Seconds before it starts emitting.
    pub start_delay: MinMaxCurve,
    /// Seconds a particle lives.
    pub start_lifetime: MinMaxCurve,
    /// Units per second, along the shape's direction.
    pub start_speed: MinMaxCurve,
    /// Separate X / Y / Z start sizes.
    pub start_size_3d: bool,
    /// Size in world units (X with 3D start size).
    pub start_size: MinMaxCurve,
    pub start_size_y: MinMaxCurve,
    pub start_size_z: MinMaxCurve,
    /// Degrees, around the view direction (a mesh particle: around its Z axis).
    pub start_rotation: MinMaxCurve,
    /// Separate X / Y / Z start rotations (mesh particles; `start_rotation` is Z).
    pub start_rotation_3d: bool,
    /// Degrees around X (3D start rotation).
    pub start_rotation_x: MinMaxCurve,
    /// Degrees around Y (3D start rotation).
    pub start_rotation_y: MinMaxCurve,
    pub start_color: MinMaxGradient,
    /// Times the project's gravity (Project Settings ▸ Physics).
    pub gravity_modifier: MinMaxCurve,
    pub simulation_space: SimulationSpace,
    /// Time scale of this system.
    pub simulation_speed: f32,
    pub scaling_mode: ScalingMode,
    /// Starts by itself when the game starts.
    pub play_on_awake: bool,
    /// Live particles at most.
    pub max_particles: u32,
    pub stop_action: StopAction,
    /// Seed of the random numbers; 0 = a new one each play.
    pub random_seed: u32,
}

impl Default for MainModule {
    fn default() -> Self {
        Self {
            duration: 5.0,
            looping: true,
            prewarm: false,
            start_delay: MinMaxCurve::Constant(0.0),
            start_lifetime: MinMaxCurve::Constant(5.0),
            start_speed: MinMaxCurve::Constant(5.0),
            start_size_3d: false,
            start_size: MinMaxCurve::Constant(1.0),
            start_size_y: MinMaxCurve::Constant(1.0),
            start_size_z: MinMaxCurve::Constant(1.0),
            start_rotation: MinMaxCurve::Constant(0.0),
            start_rotation_3d: false,
            start_rotation_x: MinMaxCurve::Constant(0.0),
            start_rotation_y: MinMaxCurve::Constant(0.0),
            start_color: MinMaxGradient::Color(Color::WHITE),
            gravity_modifier: MinMaxCurve::Constant(0.0),
            simulation_space: SimulationSpace::Local,
            simulation_speed: 1.0,
            scaling_mode: ScalingMode::Local,
            play_on_awake: true,
            max_particles: 1000,
            stop_action: StopAction::None,
            random_seed: 0,
        }
    }
}

// ---- Emission --------------------------------------------------------------------

/// Many particles at once, at a time of each cycle (Unity's Burst).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Burst {
    /// Seconds into the cycle.
    pub time: f32,
    /// How many (a constant, or random between two).
    pub count: MinMaxCurve,
    /// How many times it fires in a cycle (0 = every interval, forever).
    pub cycles: u32,
    /// Seconds between its cycles.
    pub interval: f32,
    /// Chance 0..1 that a cycle fires.
    pub probability: f32,
}

impl Default for Burst {
    fn default() -> Self {
        Self { time: 0.0, count: MinMaxCurve::Constant(30.0), cycles: 1, interval: 0.01, probability: 1.0 }
    }
}

/// Emission module: how many particles are born.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct EmissionModule {
    pub enabled: bool,
    /// Particles per second (a curve runs over the duration).
    pub rate_over_time: MinMaxCurve,
    /// Particles per unit the object moves (trails of dust behind a runner).
    pub rate_over_distance: MinMaxCurve,
    pub bursts: Vec<Burst>,
}

impl Default for EmissionModule {
    fn default() -> Self {
        Self { enabled: true, rate_over_time: MinMaxCurve::Constant(10.0), rate_over_distance: MinMaxCurve::Constant(0.0), bursts: Vec::new() }
    }
}

// ---- Shape -----------------------------------------------------------------------

/// The volume or surface particles are born in. Shapes open along the
/// object's local +Y (Unity's along +Z with the object turned -90° on X).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum ParticleShape {
    /// Outwards from a ball.
    Sphere,
    /// Outwards from the upper half of a ball.
    Hemisphere,
    /// Up from a disc, spreading by the angle.
    #[default]
    Cone,
    /// Up from a box (`scale` is its size).
    Box,
    /// Outwards in the flat XZ disc.
    Circle,
    /// Up from a line along X, `radius` long each way.
    Edge,
    /// Up from a flat 1 x 1 square in XZ (`scale` sizes it).
    Rectangle,
}

/// Where in the cone particles start.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum ConeEmitFrom {
    /// On the base disc.
    #[default]
    Base,
    /// Anywhere inside the cone, up to `length`.
    Volume,
}

/// Where in the box particles start.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum BoxEmitFrom {
    #[default]
    Volume,
    Shell,
    Edge,
}

/// Shape module: where particles are born and which way they fly.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct ShapeModule {
    /// Off: from the object's origin, straight up (+Y).
    pub enabled: bool,
    pub shape: ParticleShape,
    /// The cone's opening, degrees from its axis (0..90).
    pub angle: f32,
    pub radius: f32,
    /// 0 = the surface (rim) only, 1 = the whole volume.
    pub radius_thickness: f32,
    /// Degrees of the circle used (360 = all around).
    pub arc: f32,
    /// The cone's height (emit from Volume).
    pub length: f32,
    pub cone_emit_from: ConeEmitFrom,
    pub box_emit_from: BoxEmitFrom,
    /// Offset of the shape from the object (local units).
    pub position: Vec3,
    /// Rotation of the shape, degrees (X, Y, Z).
    pub rotation: Vec3,
    pub scale: Vec3,
    /// 0..1: blend the direction towards a random one.
    pub randomize_direction: f32,
    /// 0..1: blend the direction towards straight out from the shape's centre.
    pub spherize_direction: f32,
}

impl Default for ShapeModule {
    fn default() -> Self {
        Self {
            enabled: true,
            shape: ParticleShape::Cone,
            angle: 25.0,
            radius: 1.0,
            radius_thickness: 1.0,
            arc: 360.0,
            length: 5.0,
            cone_emit_from: ConeEmitFrom::Base,
            box_emit_from: BoxEmitFrom::Volume,
            position: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
            randomize_direction: 0.0,
            spherize_direction: 0.0,
        }
    }
}

// ---- Over lifetime -----------------------------------------------------------------

/// Three curves, one per axis.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct MinMaxCurve3 {
    pub x: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
}

impl Default for MinMaxCurve3 {
    fn default() -> Self {
        Self { x: MinMaxCurve::Constant(0.0), y: MinMaxCurve::Constant(0.0), z: MinMaxCurve::Constant(0.0) }
    }
}

impl MinMaxCurve3 {
    pub fn constant(v: Vec3) -> Self {
        Self { x: MinMaxCurve::Constant(v.x), y: MinMaxCurve::Constant(v.y), z: MinMaxCurve::Constant(v.z) }
    }

    #[inline]
    pub fn evaluate(&self, t: f32, r: Vec3) -> Vec3 {
        Vec3::new(self.x.evaluate(t, r.x), self.y.evaluate(t, r.y), self.z.evaluate(t, r.z))
    }

    pub fn is_zero(&self) -> bool {
        self.x.is_zero() && self.y.is_zero() && self.z.is_zero()
    }
}

/// Velocity over Lifetime: extra motion on top of the particle's own velocity.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct VelocityOverLifetimeModule {
    pub enabled: bool,
    /// Units per second along X / Y / Z.
    pub linear: MinMaxCurve3,
    /// Axes `linear` and `orbital` are in.
    pub space: SimulationSpace,
    /// Degrees per second around the X / Y / Z axes through `offset`.
    pub orbital: MinMaxCurve3,
    /// The orbit's centre, from the object (local units).
    pub offset: Vec3,
    /// Units per second away from the centre (negative: towards it).
    pub radial: MinMaxCurve,
    /// Times the particle's whole velocity.
    pub speed_modifier: MinMaxCurve,
}

impl Default for VelocityOverLifetimeModule {
    fn default() -> Self {
        Self {
            enabled: false,
            linear: MinMaxCurve3::default(),
            space: SimulationSpace::Local,
            orbital: MinMaxCurve3::default(),
            offset: Vec3::ZERO,
            radial: MinMaxCurve::Constant(0.0),
            speed_modifier: MinMaxCurve::Constant(1.0),
        }
    }
}

/// Limit Velocity over Lifetime: a speed limit and drag.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct LimitVelocityOverLifetimeModule {
    pub enabled: bool,
    /// Units per second.
    pub speed: MinMaxCurve,
    /// 0..1: how much of the speed above the limit is taken away (1 = at once).
    pub dampen: f32,
    /// Air resistance: the velocity loses this fraction per second.
    pub drag: MinMaxCurve,
    /// Bigger particles slow down more.
    pub multiply_drag_by_size: bool,
    /// Faster particles slow down more (drag times speed).
    pub multiply_drag_by_velocity: bool,
}

impl Default for LimitVelocityOverLifetimeModule {
    fn default() -> Self {
        Self {
            enabled: false,
            speed: MinMaxCurve::Constant(1.0),
            dampen: 1.0,
            drag: MinMaxCurve::Constant(0.0),
            multiply_drag_by_size: false,
            multiply_drag_by_velocity: false,
        }
    }
}

/// Force over Lifetime: an acceleration (units per second²).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct ForceOverLifetimeModule {
    pub enabled: bool,
    pub force: MinMaxCurve3,
    pub space: SimulationSpace,
}

impl Default for ForceOverLifetimeModule {
    fn default() -> Self {
        Self { enabled: false, force: MinMaxCurve3::default(), space: SimulationSpace::Local }
    }
}

/// Color over Lifetime: multiplies the start colour over the particle's life.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct ColorOverLifetimeModule {
    pub enabled: bool,
    pub color: MinMaxGradient,
}

impl Default for ColorOverLifetimeModule {
    fn default() -> Self {
        Self { enabled: false, color: MinMaxGradient::Gradient(Gradient::default()) }
    }
}

/// Color by Speed: multiplies the colour by speed (`range` maps to 0..1).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct ColorBySpeedModule {
    pub enabled: bool,
    pub color: MinMaxGradient,
    /// Speeds (units per second) at the gradient's start and end.
    pub range: Vec2,
}

impl Default for ColorBySpeedModule {
    fn default() -> Self {
        Self { enabled: false, color: MinMaxGradient::Gradient(Gradient::default()), range: Vec2::new(0.0, 1.0) }
    }
}

/// Size over Lifetime: multiplies the start size over the particle's life.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct SizeOverLifetimeModule {
    pub enabled: bool,
    /// Separate X and Y curves (Z: for 3D sizes).
    pub separate_axes: bool,
    pub size: MinMaxCurve,
    pub y: MinMaxCurve,
    pub z: MinMaxCurve,
}

impl Default for SizeOverLifetimeModule {
    fn default() -> Self {
        let up = || MinMaxCurve::curve(1.0, AnimCurve::linear(0.0, 0.0, 1.0, 1.0));
        Self { enabled: false, separate_axes: false, size: up(), y: up(), z: up() }
    }
}

/// Size by Speed: multiplies the size by speed (`range` maps to the curve's 0..1).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct SizeBySpeedModule {
    pub enabled: bool,
    pub size: MinMaxCurve,
    pub range: Vec2,
}

impl Default for SizeBySpeedModule {
    fn default() -> Self {
        Self { enabled: false, size: MinMaxCurve::curve(1.0, AnimCurve::linear(0.0, 0.0, 1.0, 1.0)), range: Vec2::new(0.0, 1.0) }
    }
}

/// Rotation over Lifetime: spin, degrees per second.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct RotationOverLifetimeModule {
    pub enabled: bool,
    /// Around the view direction (a mesh particle: its Z axis).
    pub angular_velocity: MinMaxCurve,
    /// Separate X / Y / Z spins (mesh particles; `angular_velocity` is Z).
    pub separate_axes: bool,
    /// Degrees per second around X (separate axes).
    pub x: MinMaxCurve,
    /// Degrees per second around Y (separate axes).
    pub y: MinMaxCurve,
}

impl Default for RotationOverLifetimeModule {
    fn default() -> Self {
        Self {
            enabled: false,
            angular_velocity: MinMaxCurve::Constant(45.0),
            separate_axes: false,
            x: MinMaxCurve::Constant(0.0),
            y: MinMaxCurve::Constant(0.0),
        }
    }
}

/// Noise: turbulence (smooth 3D noise added to the motion).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct NoiseModule {
    pub enabled: bool,
    /// Units per second of drift.
    pub strength: MinMaxCurve,
    /// Bumps per unit (higher: finer, faster changes).
    pub frequency: f32,
    /// How fast the noise field moves (units per second).
    pub scroll_speed: MinMaxCurve,
    /// Strength in proportion to frequency (the look stays when changing frequency).
    pub damping: bool,
    /// Layers of finer noise (1..4; each costs as much as the first).
    pub octaves: u32,
    /// Strength of each next layer.
    pub octave_multiplier: f32,
    /// Frequency of each next layer.
    pub octave_scale: f32,
    /// Times the noise moves the particles.
    pub position_amount: MinMaxCurve,
}

impl Default for NoiseModule {
    fn default() -> Self {
        Self {
            enabled: false,
            strength: MinMaxCurve::Constant(1.0),
            frequency: 0.5,
            scroll_speed: MinMaxCurve::Constant(0.0),
            damping: true,
            octaves: 1,
            octave_multiplier: 0.5,
            octave_scale: 2.0,
            position_amount: MinMaxCurve::Constant(1.0),
        }
    }
}

// ---- Collision ----------------------------------------------------------------------

/// What particles collide with.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum CollisionMode {
    /// The listed objects' planes (their local XZ plane, facing +Y): cheap.
    #[default]
    Planes,
    /// The scene's colliders (a ray from the particle's last position to the
    /// new one, while playing): about a microsecond per particle.
    World,
}

/// An object whose plane particles bounce off (its local XZ plane, facing +Y).
#[derive(Reflect, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct CollisionPlane {
    /// The object's name (its children are looked at first).
    #[reflect(@crate::AssetField::Object)]
    pub object: String,
}

/// Collision module.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct CollisionModule {
    pub enabled: bool,
    pub mode: CollisionMode,
    /// Planes mode: the objects.
    pub planes: Vec<CollisionPlane>,
    /// 0..1: speed lost along the surface on each hit.
    pub dampen: MinMaxCurve,
    /// 0..1+: speed kept bouncing off (1 = a perfect bounce).
    pub bounce: MinMaxCurve,
    /// 0..1: part of its lifetime a particle loses on each hit (1 = dies).
    pub lifetime_loss: MinMaxCurve,
    /// Particles slower than this after a hit die.
    pub min_kill_speed: f32,
    /// Particles faster than this after a hit die.
    pub max_kill_speed: f32,
    /// Collision radius, times half the particle's size.
    pub radius_scale: f32,
    /// World mode: the layers hit (Project Settings ▸ Physics ▸ Layers); empty = every layer but Ignore Raycast.
    pub collides_with: Vec<String>,
    /// Tell scripts: `on_particle_collision(other, point)` on both objects
    /// (at most 64 a frame per system), and `ParticleCollision` messages.
    pub send_collision_messages: bool,
}

impl Default for CollisionModule {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: CollisionMode::Planes,
            planes: Vec::new(),
            dampen: MinMaxCurve::Constant(0.0),
            bounce: MinMaxCurve::Constant(1.0),
            lifetime_loss: MinMaxCurve::Constant(0.0),
            min_kill_speed: 0.0,
            max_kill_speed: 10000.0,
            radius_scale: 1.0,
            collides_with: Vec::new(),
            send_collision_messages: false,
        }
    }
}

// ---- Sub emitters ---------------------------------------------------------------------

/// When a sub emitter fires.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum SubEmitterTrigger {
    /// All its life: the other system follows each particle and emits by its
    /// own Emission module (rate over time and distance, bursts) for as long
    /// as the particle lives (firework trails).
    Birth,
    /// When a particle hits something (Collision module).
    Collision,
    /// When a particle dies.
    #[default]
    Death,
}

/// Another particle system that emits along this one's particles (Birth),
/// where they hit something or where they die (fireworks, sparks on impact).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct SubEmitter {
    /// The other system's object name (usually a child; children are looked at first).
    #[reflect(@crate::AssetField::Object)]
    pub emitter: String,
    pub trigger: SubEmitterTrigger,
    /// Particles it emits each time (Collision and Death; a Birth sub
    /// emitter emits by its own Emission module instead).
    pub emit_count: u32,
    /// Chance 0..1 each time.
    pub probability: f32,
    /// Its particles take the particle's colour (times their own).
    pub inherit_color: bool,
    /// Its particles take the particle's size (times their own).
    pub inherit_size: bool,
    /// Its particles start turned as the particle is (plus their own rotation).
    pub inherit_rotation: bool,
    /// Its particles' lifetime is times the particle's lifetime (seconds).
    pub inherit_lifetime: bool,
    /// Birth: the other system's duration is the particle's life (its
    /// emission curves run over the particle's life, once).
    pub inherit_duration: bool,
    /// 0..1: part of the particle's velocity its particles get.
    pub inherit_velocity: f32,
}

impl Default for SubEmitter {
    fn default() -> Self {
        Self {
            emitter: String::new(),
            trigger: SubEmitterTrigger::Death,
            emit_count: 10,
            probability: 1.0,
            inherit_color: false,
            inherit_size: false,
            inherit_rotation: false,
            inherit_lifetime: false,
            inherit_duration: false,
            inherit_velocity: 0.0,
        }
    }
}

/// Sub Emitters module. A system named here doesn't emit by itself.
#[derive(Reflect, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct SubEmittersModule {
    pub enabled: bool,
    pub emitters: Vec<SubEmitter>,
}

// ---- Texture sheet animation -------------------------------------------------------------

/// Which frames of the sheet play.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum SheetAnimation {
    /// Every tile, row by row.
    #[default]
    WholeSheet,
    /// One row (random per particle, or `row_index`).
    SingleRow,
}

/// Texture Sheet Animation: the texture is a grid of frames (flipbook).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct TextureSheetAnimationModule {
    pub enabled: bool,
    pub tiles_x: u32,
    pub tiles_y: u32,
    pub animation: SheetAnimation,
    /// Single Row: a random row per particle.
    pub random_row: bool,
    /// Single Row without random: the row (0 = top).
    pub row_index: u32,
    /// 0..1 over the frames, over the particle's life.
    pub frame_over_time: MinMaxCurve,
    /// The first frame (a frame number).
    pub start_frame: MinMaxCurve,
    /// Times the frames play in a life.
    pub cycles: f32,
}

impl Default for TextureSheetAnimationModule {
    fn default() -> Self {
        Self {
            enabled: false,
            tiles_x: 1,
            tiles_y: 1,
            animation: SheetAnimation::WholeSheet,
            random_row: true,
            row_index: 0,
            frame_over_time: MinMaxCurve::curve(1.0, AnimCurve::linear(0.0, 0.0, 1.0, 1.0)),
            start_frame: MinMaxCurve::Constant(0.0),
            cycles: 1.0,
        }
    }
}

// ---- Renderer --------------------------------------------------------------------------------

/// How each particle's quad is turned.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum RenderMode {
    /// Faces the camera.
    #[default]
    Billboard,
    /// Faces the camera, stretched along its motion (sparks, rain).
    StretchedBillboard,
    /// Lies flat, facing up (ripples, ground decals).
    HorizontalBillboard,
    /// Stands upright, turned to the camera (grass, fire on the ground).
    VerticalBillboard,
    /// A mesh per particle (`mesh`), lit, turned by its 3D rotation (debris, leaves, coins).
    Mesh,
}

/// The mesh of Render Mode Mesh.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum ParticleMeshKind {
    /// A 1 x 1 x 1 cube.
    #[default]
    Cube,
    /// A ball 1 across.
    Sphere,
    /// A 1 x 1 square facing +Z.
    Quad,
    /// A capsule 2 tall, 1 across (Unity's).
    Capsule,
    /// A model's mesh: `mesh_path`.
    Asset,
}

/// How particles blend with what is behind them.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum ParticleBlend {
    /// Colours add up (fire, sparks, magic): order doesn't matter.
    Additive,
    /// Normal transparency (smoke, dust): sort them (Sort Mode).
    #[default]
    Alpha,
    /// Premultiplied alpha: between the two (bright cores that also darken).
    Premultiplied,
}

/// Which particles draw on top (with Alpha or Premultiplied blending).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum SortMode {
    /// Birth order (no sorting cost): the youngest on top.
    #[default]
    None,
    /// Back to front from the camera (sorted every frame).
    ByDistance,
    OldestInFront,
    YoungestInFront,
}

/// Renderer: how particles look.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct RendererModule {
    pub render_mode: RenderMode,
    /// Stretched Billboard: extra length per unit of speed.
    pub speed_scale: f32,
    /// Stretched Billboard: length times the size.
    pub length_scale: f32,
    /// Render Mode Mesh: which mesh.
    pub mesh: ParticleMeshKind,
    /// Mesh Asset: a model file (its first mesh) or a glTF mesh label such as
    /// `models/rock.glb#Mesh0/Primitive0`.
    #[reflect(@crate::AssetField::Model)]
    pub mesh_path: String,
    /// An image; empty: a soft round dot (Render Mode Mesh: no texture). With
    /// Texture Sheet Animation, a grid of frames.
    #[reflect(@crate::AssetField::Image)]
    pub texture: String,
    pub blend: ParticleBlend,
    pub sort_mode: SortMode,
    /// Smallest on screen, a fraction of the view's height.
    pub min_particle_size: f32,
    /// Largest on screen, a fraction of the view's height.
    pub max_particle_size: f32,
    /// Brightness: above 1 glows with bloom (HDR).
    pub intensity: f32,
}

impl Default for RendererModule {
    fn default() -> Self {
        Self {
            render_mode: RenderMode::Billboard,
            speed_scale: 0.0,
            length_scale: 2.0,
            mesh: ParticleMeshKind::Cube,
            mesh_path: String::new(),
            texture: String::new(),
            blend: ParticleBlend::Alpha,
            sort_mode: SortMode::None,
            min_particle_size: 0.0,
            max_particle_size: 0.5,
            intensity: 1.0,
        }
    }
}

// ---- Inherit Velocity ------------------------------------------------------------------------

/// How particles take the emitter's velocity.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum InheritVelocityMode {
    /// Once, when born (sparks thrown from a moving wheel).
    #[default]
    Initial,
    /// Every frame, the emitter's velocity now (they keep up with it).
    Current,
}

/// Inherit Velocity: particles take the emitting object's velocity (World
/// simulation space only: Local particles already move with the object).
/// The object's velocity is how far it moved since the last frame.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct InheritVelocityModule {
    pub enabled: bool,
    pub mode: InheritVelocityMode,
    /// Times the emitter's velocity (over the particle's life).
    pub multiplier: MinMaxCurve,
}

impl Default for InheritVelocityModule {
    fn default() -> Self {
        Self { enabled: false, mode: InheritVelocityMode::Initial, multiplier: MinMaxCurve::Constant(1.0) }
    }
}

// ---- External Forces -----------------------------------------------------------------------------

/// Which Particle System Force Fields act on a system.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum InfluenceFilter {
    /// The fields on the layers in `influence_mask` (empty: every field).
    #[default]
    LayerMask,
    /// The fields named in `influence_list`.
    List,
    /// Both: the layers' fields and the listed ones.
    LayerMaskAndList,
}

/// A force field named in External Forces' list.
#[derive(Reflect, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct ForceFieldTarget {
    /// The force field's object name.
    #[reflect(@crate::AssetField::Object)]
    pub object: String,
}

/// External Forces: Particle System Force Fields in the scene push, pull,
/// swirl and slow these particles (GameObject > Effects > Particle System
/// Force Field).
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct ExternalForcesModule {
    pub enabled: bool,
    /// Times every field's forces.
    pub multiplier: f32,
    pub influence_filter: InfluenceFilter,
    /// Layer Mask: the fields' layers (each field's Layer); empty = all of them.
    pub influence_mask: Vec<String>,
    /// List: the fields, by object name.
    pub influence_list: Vec<ForceFieldTarget>,
}

impl Default for ExternalForcesModule {
    fn default() -> Self {
        Self { enabled: false, multiplier: 1.0, influence_filter: InfluenceFilter::LayerMask, influence_mask: Vec::new(), influence_list: Vec::new() }
    }
}

// ---- Lights ----------------------------------------------------------------------------------------

/// Lights: a real point light on some of the particles (sparks that light
/// the walls, a torch's flicker). The lights are pooled and capped at
/// `max_lights`; each costs as much as any point light.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct LightsModule {
    pub enabled: bool,
    /// 0..1: the share of particles that get a light.
    pub ratio: f32,
    /// On: each particle gets a light by chance (`ratio`); off: every
    /// 1 / ratio-th particle does.
    pub random_distribution: bool,
    /// The template light's colour.
    pub light_color: Color,
    /// The template light's brightness (lumens, as a Point Light's).
    pub light_intensity: f32,
    /// The template light's range (units).
    pub light_range: f32,
    /// The lights cast shadows (costly: one shadow map each).
    pub light_shadows: bool,
    /// The light takes the particle's colour (times the template's).
    pub use_particle_color: bool,
    /// The range is times the particle's size.
    pub size_affects_range: bool,
    /// The intensity is times the particle's alpha (lights fade with it).
    pub alpha_affects_intensity: bool,
    /// Times the range, over the particle's life.
    pub range_multiplier: MinMaxCurve,
    /// Times the intensity, over the particle's life.
    pub intensity_multiplier: MinMaxCurve,
    /// Lights at most (the rest of the particles get none).
    pub max_lights: u32,
}

impl Default for LightsModule {
    fn default() -> Self {
        Self {
            enabled: false,
            ratio: 1.0,
            random_distribution: true,
            light_color: Color::WHITE,
            light_intensity: 50_000.0,
            light_range: 3.0,
            light_shadows: false,
            use_particle_color: true,
            size_affects_range: false,
            alpha_affects_intensity: true,
            range_multiplier: MinMaxCurve::Constant(1.0),
            intensity_multiplier: MinMaxCurve::Constant(1.0),
            max_lights: 20,
        }
    }
}

// ---- Trails -------------------------------------------------------------------------------------------

/// What the Trails module draws.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum TrailMode {
    /// Each particle leaves a ribbon behind it.
    #[default]
    Particles,
    /// One ribbon through the particles, oldest to youngest.
    Ribbon,
}

/// How a trail's texture runs along it.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
pub enum TrailTextureMode {
    /// Once over the whole trail.
    #[default]
    Stretch,
    /// Once per world unit.
    Tile,
}

/// Trails: ribbons behind the particles (or through them), drawn as one
/// more mesh per system.
#[derive(Reflect, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct TrailsModule {
    pub enabled: bool,
    pub mode: TrailMode,
    /// 0..1: the share of particles with a trail (Ribbon: in the ribbon).
    pub ratio: f32,
    /// Particles: how long a point of the trail lives, a fraction of the particle's lifetime.
    pub lifetime: MinMaxCurve,
    /// Particles: a new point once the particle is this far from the last (units).
    pub minimum_vertex_distance: f32,
    /// Particles: the trail's points stay where they were left in the world,
    /// even with Local simulation space.
    pub world_space: bool,
    /// Particles: a trail disappears with its particle (off: it lives out its points).
    pub die_with_particles: bool,
    pub texture_mode: TrailTextureMode,
    /// The width is times the particle's size.
    pub size_affects_width: bool,
    /// The trail takes the particle's colour.
    pub inherit_particle_color: bool,
    /// The whole trail's colour over the particle's life.
    pub color_over_lifetime: MinMaxGradient,
    /// The width along the trail (0 = at the particle, 1 = its end), times the size.
    pub width_over_trail: MinMaxCurve,
    /// The colour along the trail (0 = at the particle, 1 = its end).
    pub color_over_trail: MinMaxGradient,
    /// An image along the trail (Unity's Renderer > Trail Material); empty: plain.
    #[reflect(@crate::AssetField::Image)]
    pub texture: String,
}

impl Default for TrailsModule {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: TrailMode::Particles,
            ratio: 1.0,
            lifetime: MinMaxCurve::Constant(1.0),
            minimum_vertex_distance: 0.2,
            world_space: false,
            die_with_particles: true,
            texture_mode: TrailTextureMode::Stretch,
            size_affects_width: true,
            inherit_particle_color: true,
            color_over_lifetime: MinMaxGradient::Color(Color::WHITE),
            width_over_trail: MinMaxCurve::Constant(1.0),
            color_over_trail: MinMaxGradient::Color(Color::WHITE),
            texture: String::new(),
        }
    }
}
