//! The simulation of one [`ParticleSystem`], without the ECS: playback (an
//! explicit state machine), emission (rate, distance, bursts), the shapes,
//! the over-lifetime modules, inherited velocity, force fields, plane and
//! world collisions, trails' points, and the events sub emitters and scripts
//! react to. The ECS systems in `mod.rs` feed it the
//! object's transform and the frame's time; unit tests drive it directly.
//!
//! Cost (release build, one core): a particle with no optional module costs
//! about 10 ns a frame to simulate and 25 ns to draw; each enabled module adds
//! a few ns (Noise ~30 ns per octave, World collisions ~1 µs: a ray cast).
//! Nothing is allocated per frame once the buffers have grown.

use std::f32::consts::{PI, TAU};

use bevy::math::{Affine3A, Mat3};
use bevy::prelude::*;

use super::force_field::{ForceFieldSample, MAX_FORCE_FIELDS, field_velocity_change, lets_in};
use super::modules::*;
use super::noise;
use super::trails::{ParticleTrails, dying_look, trail_space};
use crate::curves::{MinMaxGradientLut, mul_rgba};

// ---- random numbers ------------------------------------------------------------

/// A small fast random number generator (xorshift64).
#[derive(Clone, Debug)]
pub struct ParticleRng(u64);

impl ParticleRng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 32) as u32
    }

    /// Uniform in [0, 1).
    #[inline]
    pub fn f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Uniform in [-1, 1).
    #[inline]
    pub fn signed(&mut self) -> f32 {
        self.f32() * 2.0 - 1.0
    }

    /// A uniformly random direction.
    #[inline]
    pub fn unit_vector(&mut self) -> Vec3 {
        let z = self.signed();
        let a = self.f32() * TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();
        Vec3::new(r * a.cos(), z, r * a.sin())
    }
}

/// A particle's own random number 0..1 for one purpose (`salt`): the same
/// every frame, so "random between two curves" picks one curve per particle.
#[inline]
pub fn hash01(seed: u32, salt: u32) -> f32 {
    let mut h = seed ^ salt.wrapping_mul(0x9E37_79B9);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

#[inline]
fn hash3(seed: u32, salt: u32) -> Vec3 {
    Vec3::new(hash01(seed, salt), hash01(seed, salt + 1), hash01(seed, salt + 2))
}

// Salts for the per-particle random numbers (one per purpose).
const SALT_LIFETIME: u32 = 1;
const SALT_SPEED: u32 = 2;
const SALT_SIZE: u32 = 3; // 3, 4, 5
const SALT_ROTATION: u32 = 6;
const SALT_COLOR: u32 = 7;
const SALT_GRAVITY: u32 = 8;
const SALT_FORCE: u32 = 10; // 10..12
const SALT_LIMIT: u32 = 13;
const SALT_DRAG: u32 = 14;
const SALT_VELOCITY: u32 = 15; // 15..17
const SALT_ORBITAL: u32 = 18; // 18..20
const SALT_RADIAL: u32 = 21;
const SALT_SPEED_MOD: u32 = 22;
const SALT_NOISE: u32 = 23;
const SALT_NOISE_AMOUNT: u32 = 24;
const SALT_SPIN: u32 = 25;
pub(crate) const SALT_COLOR_LIFE: u32 = 26;
pub(crate) const SALT_COLOR_SPEED: u32 = 27;
pub(crate) const SALT_SIZE_LIFE: u32 = 28;
pub(crate) const SALT_SIZE_SPEED: u32 = 29;
pub(crate) const SALT_SHEET: u32 = 30;
pub(crate) const SALT_SHEET_ROW: u32 = 31;
pub(crate) const SALT_SHEET_START: u32 = 32;
const SALT_BOUNCE: u32 = 33;
const SALT_DAMPEN: u32 = 34;
const SALT_LIFE_LOSS: u32 = 35;
const SALT_ROTATION_X: u32 = 36;
const SALT_ROTATION_Y: u32 = 37;
const SALT_SPIN_X: u32 = 38;
const SALT_SPIN_Y: u32 = 39;
// 40..53: force fields and trails (force_field.rs, trails.rs).
const SALT_INHERIT: u32 = 54;
/// A Birth sub emitter's offset along its parent (one per sub emitter: + its index).
pub(crate) const SALT_BIRTH_PHASE: u32 = 60;
/// A Birth sub emitter's Emit Probability roll for a parent (+ its index).
pub(crate) const SALT_BIRTH_ROLL: u32 = 80;
/// The Lights module's choice of particles and its curves (100..102).
pub(crate) const SALT_LIGHT: u32 = 100;

// ---- particles ---------------------------------------------------------------------

/// One live particle. Positions and velocities are in the system's
/// simulation space (the object's local space, or the world).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    pub position: Vec3,
    /// Where it was before this frame's move (collisions cast from here).
    pub previous: Vec3,
    /// Its own velocity: start speed, gravity, forces, drag, bounces.
    pub velocity: Vec3,
    /// What it moved with this frame (its velocity plus Velocity over
    /// Lifetime and Noise): Stretched Billboards and speed modules use it.
    pub total_velocity: Vec3,
    pub age: f32,
    pub lifetime: f32,
    /// World units (X, Y, Z).
    pub start_size: Vec3,
    pub start_color: LinearRgba,
    /// Radians around X / Y / Z; a billboard turns by Z (around the view
    /// direction), a mesh by all three.
    pub rotation: Vec3,
    /// Its random numbers come from this.
    pub seed: u32,
}

impl Particle {
    #[inline]
    pub fn alive(&self) -> bool {
        self.age < self.lifetime
    }

    /// 0 at birth, 1 at death.
    #[inline]
    pub fn life_t(&self) -> f32 {
        (self.age / self.lifetime).clamp(0.0, 1.0)
    }

    #[inline]
    fn kill(&mut self) {
        self.age = self.lifetime;
    }
}

// ---- playback -------------------------------------------------------------------------

/// Where a system's playback is (Unity's isPlaying / isPaused / isStopped).
/// [`ParticleSim::transition`] is the one place it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ParticlePlayback {
    /// Nothing emitted (particles made by `emit` still live out their lives).
    #[default]
    Stopped,
    /// Emitting and moving.
    Playing,
    /// Frozen; `emitting` says whether it goes back to Playing or Stopping.
    Paused { emitting: bool },
    /// No more emission; stops when the last particle dies.
    Stopping,
}

impl ParticlePlayback {
    pub fn name(self) -> &'static str {
        match self {
            ParticlePlayback::Stopped => "stopped",
            ParticlePlayback::Playing => "playing",
            ParticlePlayback::Paused { .. } => "paused",
            ParticlePlayback::Stopping => "stopping",
        }
    }
}

/// What can happen to playback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlaybackEvent {
    Play,
    Pause,
    /// Stop emitting; `clear` also removes the live particles at once.
    Stop { clear: bool },
    /// Clear and play from the start.
    Restart,
    /// A non-looping system reached the end of its duration.
    DurationEnded,
    /// The last particle of a stopping system died.
    AllDead,
}

/// What scripts and Rust code can ask of a system (`ParticleControl`, the
/// `editor.particles` API, the Scene view's buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleAction {
    Play,
    Pause,
    /// Stop emitting; `clear` removes the live particles too.
    Stop { clear: bool },
    Restart,
    /// Emit this many particles now (whatever the playback).
    Emit(u32),
    /// Remove the live particles (playback stays).
    Clear,
}

// ---- events -----------------------------------------------------------------------------

/// What happened to a particle this frame, for sub emitters and collision messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleEventKind {
    Collision,
    Death,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParticleEvent {
    pub kind: ParticleEventKind,
    /// World position (a collision: the contact point).
    pub position: Vec3,
    /// World velocity.
    pub velocity: Vec3,
    /// A collision: the surface's normal (world).
    pub normal: Vec3,
    /// A collision: what was hit (a plane's object, a collider).
    pub other: Option<Entity>,
    pub color: LinearRgba,
    /// The particle's size (largest of X and Y).
    pub size: f32,
    /// The particle's rotation (radians, X / Y / Z).
    pub rotation: Vec3,
    /// The particle's lifetime (seconds).
    pub lifetime: f32,
}

/// A collision plane as it is this frame (world space).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldPlane {
    pub point: Vec3,
    pub normal: Vec3,
    pub entity: Entity,
}

/// What a world-collision ray hit (from the physics crate).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldHit {
    pub entity: Entity,
    pub point: Vec3,
    pub normal: Vec3,
}

// ---- the frame's context ------------------------------------------------------------------

/// Where the system is this frame.
#[derive(Clone, Debug)]
pub struct StepContext<'a> {
    /// The object's world transform.
    pub emitter: Affine3A,
    pub emitter_rotation: Quat,
    pub emitter_position: Vec3,
    /// Simulation space → world (identity for World space).
    pub sim_to_world: Affine3A,
    pub world_to_sim: Affine3A,
    /// Directions in the object's local axes → simulation space.
    pub local_dir_to_sim: Mat3,
    /// World directions → simulation space.
    pub world_dir_to_sim: Mat3,
    /// Particle sizes are multiplied by this (Main ▸ Scaling Mode).
    pub size_scale: f32,
    /// The project's gravity, in simulation space.
    pub gravity: Vec3,
    pub planes: &'a [WorldPlane],
    /// The scene's Particle System Force Fields (External Forces picks the
    /// ones that act on this system).
    pub force_fields: &'a [ForceFieldSample<'a>],
}

impl<'a> StepContext<'a> {
    /// `world`: the object's GlobalTransform as an affine; `own_scale`: its
    /// Transform's scale (Scaling Mode Local); `gravity`: world gravity.
    pub fn new(ps: &ParticleSystem, world: Affine3A, own_scale: Vec3, gravity: Vec3, planes: &'a [WorldPlane]) -> Self {
        let (scale, rotation, position) = world.to_scale_rotation_translation();
        let (sim_to_world, local_dir_to_sim, world_dir_to_sim) = match ps.main.simulation_space {
            SimulationSpace::Local => (world, Mat3::IDENTITY, Mat3::from(world.matrix3).inverse()),
            SimulationSpace::World => (Affine3A::IDENTITY, Mat3::from_quat(rotation), Mat3::IDENTITY),
        };
        let size_scale = match ps.main.scaling_mode {
            ScalingMode::Hierarchy => scale.abs().max_element(),
            ScalingMode::Local => own_scale.abs().max_element(),
            ScalingMode::Shape => 1.0,
        };
        Self {
            emitter: world,
            emitter_rotation: rotation,
            emitter_position: position,
            sim_to_world,
            world_to_sim: sim_to_world.inverse(),
            local_dir_to_sim,
            world_dir_to_sim,
            size_scale,
            gravity: world_dir_to_sim * gravity,
            planes,
            force_fields: &[],
        }
    }

    /// At the origin, unrotated, Unity's gravity, no planes (tests).
    pub fn at_origin(ps: &ParticleSystem) -> StepContext<'static> {
        StepContext::new(ps, Affine3A::IDENTITY, Vec3::ONE, Vec3::new(0.0, -9.81, 0.0), &[])
    }
}

// ---- tables built from the component --------------------------------------------------------

/// The system's gradients baked for per-particle use (rebuilt when the
/// component changes).
#[derive(Clone, Debug, Default)]
pub struct ParticleLuts {
    pub start_color: MinMaxGradientLut,
    pub color_over_lifetime: MinMaxGradientLut,
    pub color_by_speed: MinMaxGradientLut,
    pub trail_color_over_lifetime: MinMaxGradientLut,
    pub trail_color_over_trail: MinMaxGradientLut,
}

impl ParticleLuts {
    pub fn new(ps: &ParticleSystem) -> Self {
        Self {
            start_color: MinMaxGradientLut::new(&ps.main.start_color),
            color_over_lifetime: MinMaxGradientLut::new(&ps.color_over_lifetime.color),
            color_by_speed: MinMaxGradientLut::new(&ps.color_by_speed.color),
            trail_color_over_lifetime: MinMaxGradientLut::new(&ps.trails.color_over_lifetime),
            trail_color_over_trail: MinMaxGradientLut::new(&ps.trails.color_over_trail),
        }
    }
}

#[inline]
fn inverse_lerp(range: Vec2, v: f32) -> f32 {
    let span = range.y - range.x;
    if span.abs() < 1e-6 { 0.0 } else { ((v - range.x) / span).clamp(0.0, 1.0) }
}

/// A particle's colour and size (X, Y, Z) now: its start values times the
/// over-lifetime and by-speed modules.
#[inline]
pub fn appearance(p: &Particle, ps: &ParticleSystem, luts: &ParticleLuts) -> (LinearRgba, Vec3) {
    let t = p.life_t();
    let speed = p.total_velocity.length();
    let mut color = p.start_color;
    if ps.color_over_lifetime.enabled {
        color = mul_rgba(color, luts.color_over_lifetime.sample(t, hash01(p.seed, SALT_COLOR_LIFE)));
    }
    if ps.color_by_speed.enabled {
        let f = inverse_lerp(ps.color_by_speed.range, speed);
        color = mul_rgba(color, luts.color_by_speed.sample(f, hash01(p.seed, SALT_COLOR_SPEED)));
    }
    let mut size = p.start_size;
    let sol = &ps.size_over_lifetime;
    if sol.enabled {
        let r = hash01(p.seed, SALT_SIZE_LIFE);
        if sol.separate_axes {
            size *= Vec3::new(sol.size.evaluate(t, r), sol.y.evaluate(t, r), sol.z.evaluate(t, r));
        } else {
            size *= sol.size.evaluate(t, r);
        }
    }
    if ps.size_by_speed.enabled {
        let f = inverse_lerp(ps.size_by_speed.range, speed);
        size *= ps.size_by_speed.size.evaluate(f, hash01(p.seed, SALT_SIZE_SPEED));
    }
    (color, size.max(Vec3::ZERO))
}

// ---- emission ----------------------------------------------------------------------------------

/// How many cycles of `burst` fire in [a, b) (seconds into a cycle of the system).
pub fn burst_fires(burst: &Burst, a: f32, b: f32) -> u32 {
    if b <= burst.time || b <= a {
        return 0;
    }
    let interval = burst.interval.max(1e-4);
    let first = if a <= burst.time { 0.0 } else { ((a - burst.time) / interval).ceil() };
    // Cycles c with time + c * interval < b.
    let end = ((b - burst.time) / interval).ceil();
    let end = if burst.cycles == 0 { end } else { end.min(burst.cycles as f32) };
    (end - first).clamp(0.0, 10_000.0) as u32
}

/// Particles to emit while the system's time goes from `t0` to `t1`
/// (seconds since it started playing; negative while its start delay runs):
/// Rate over Time (`rate_accum` keeps the fraction left over) and Bursts,
/// with Unity's cycles, intervals and probabilities.
pub fn emission_count(em: &EmissionModule, main: &MainModule, t0: f32, t1: f32, rate_accum: &mut f32, rng: &mut ParticleRng) -> u32 {
    if !em.enabled || t1 <= 0.0 || t1 <= t0 {
        return 0;
    }
    let duration = main.duration.max(0.05);
    let start = t0.max(0.0);
    let end = if main.looping { t1 } else { t1.min(duration) };
    let mut total = 0u32;
    let mut cycle = (start / duration).floor();
    let mut guard = 0;
    while guard < 1000 {
        guard += 1;
        let cycle_start = cycle * duration;
        let a = (start.max(cycle_start) - cycle_start).max(0.0);
        let b = (end.min(cycle_start + duration) - cycle_start).min(duration);
        if b > a {
            let norm = (a / duration).clamp(0.0, 1.0);
            let rate = em.rate_over_time.evaluate(norm, rng.f32()).max(0.0);
            *rate_accum += rate * (b - a);
            for burst in &em.bursts {
                for _ in 0..burst_fires(burst, a, b) {
                    if rng.f32() < burst.probability {
                        total = total.saturating_add(burst.count.evaluate(norm, rng.f32()).max(0.0).round() as u32);
                    }
                }
            }
        }
        if cycle_start + duration >= end {
            break;
        }
        cycle += 1.0;
    }
    let whole = rate_accum.floor();
    *rate_accum -= whole;
    total.saturating_add(whole as u32)
}

/// One parent particle's step, for a Birth sub emitter's system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BirthSpan {
    /// The parent's age before and after this step (seconds).
    pub age0: f32,
    pub age1: f32,
    /// The parent's lifetime (seconds; Inherit Duration runs the emission over it).
    pub life: f32,
    pub inherit_duration: bool,
    /// 0..1, the parent's own: where its rate's whole particles fall.
    pub phase: f32,
    /// Units the parent moved this step (Rate over Distance).
    pub moved: f32,
}

/// Particles a Birth sub emitter's system emits along one parent particle
/// during `span`, by its own Emission module: Rate over Time (spread evenly
/// along the parent: `phase` offsets them, so nothing is kept per parent;
/// a rate that changes along the curve is taken at the step's start), Rate
/// over Distance (rounded at random, right on average) and Bursts, over its
/// own duration (looping or not) or, with Inherit Duration, over the parent's life.
pub fn birth_emission_count(em: &EmissionModule, main: &MainModule, span: &BirthSpan, rng: &mut ParticleRng) -> u32 {
    if !em.enabled || span.age1 <= span.age0 {
        return 0;
    }
    let (duration, looping) = if span.inherit_duration { (span.life.max(0.05), false) } else { (main.duration.max(0.05), main.looping) };
    let start = span.age0.max(0.0);
    let end = if looping { span.age1 } else { span.age1.min(duration) };
    let mut total = 0u32;
    if end > start {
        let norm = if looping { (start % duration) / duration } else { start / duration };
        let rate = em.rate_over_time.evaluate(norm.clamp(0.0, 1.0), span.phase).max(0.0);
        let whole = (rate * end + span.phase).floor() - (rate * start + span.phase).floor();
        total = total.saturating_add(whole.clamp(0.0, 1_000_000.0) as u32);
        let mut cycle = (start / duration).floor();
        for _ in 0..1000 {
            let cycle_start = cycle * duration;
            let a = (start - cycle_start).max(0.0);
            let b = (end - cycle_start).min(duration);
            if b > a {
                for burst in &em.bursts {
                    for _ in 0..burst_fires(burst, a, b) {
                        if rng.f32() < burst.probability {
                            total = total.saturating_add(burst.count.evaluate(a / duration, rng.f32()).max(0.0).round() as u32);
                        }
                    }
                }
            }
            if cycle_start + duration >= end {
                break;
            }
            cycle += 1.0;
        }
    }
    let per_unit = em.rate_over_distance.evaluate(0.0, span.phase).max(0.0);
    if per_unit > 0.0 && span.moved > 0.0 {
        total = total.saturating_add((per_unit * span.moved + rng.f32()).floor() as u32);
    }
    total
}

// ---- shapes ----------------------------------------------------------------------------------------

/// A radius fraction uniform over a shell from `1 - thickness` to 1, in 2 or 3 dimensions.
#[inline]
fn shell_fraction(u: f32, thickness: f32, dims: u32) -> f32 {
    let inner = (1.0 - thickness.clamp(0.0, 1.0)).max(0.0);
    if dims == 2 {
        (inner * inner + u * (1.0 - inner * inner)).sqrt()
    } else {
        let i3 = inner * inner * inner;
        (i3 + u * (1.0 - i3)).cbrt()
    }
}

/// Where a particle is born and which way it flies, in the object's local
/// space (the shape's offset, rotation and scale applied).
pub fn sample_shape(shape: &ShapeModule, rng: &mut ParticleRng) -> (Vec3, Vec3) {
    if !shape.enabled {
        return (Vec3::ZERO, Vec3::Y);
    }
    let arc = shape.arc.clamp(0.0, 360.0).to_radians();
    let radius = shape.radius.max(0.0);
    let thickness = shape.radius_thickness;
    let (pos, dir) = match shape.shape {
        ParticleShape::Sphere | ParticleShape::Hemisphere => {
            let mut d = rng.unit_vector();
            if arc < TAU - 1e-4 {
                let phi = rng.f32() * arc;
                let horizontal = (d.x * d.x + d.z * d.z).sqrt();
                d = Vec3::new(horizontal * phi.cos(), d.y, horizontal * phi.sin());
            }
            if shape.shape == ParticleShape::Hemisphere {
                d.y = d.y.abs();
            }
            (d * radius * shell_fraction(rng.f32(), thickness, 3), d)
        }
        ParticleShape::Cone => {
            let phi = rng.f32() * arc;
            let f = shell_fraction(rng.f32(), thickness, 2);
            let base = Vec3::new(phi.cos(), 0.0, phi.sin()) * radius * f;
            let angle = shape.angle.clamp(0.0, 90.0).to_radians();
            // Wider at the rim; a point cone spreads evenly over its cap.
            let theta = if radius > 1e-5 { angle * f } else { (1.0 - rng.f32() * (1.0 - angle.cos())).clamp(-1.0, 1.0).acos() };
            let dir = Vec3::new(theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin());
            let pos = match shape.cone_emit_from {
                ConeEmitFrom::Base => base,
                ConeEmitFrom::Volume => base + dir * shape.length.max(0.0) * rng.f32(),
            };
            (pos, dir)
        }
        ParticleShape::Box => {
            let mut p = Vec3::new(rng.signed(), rng.signed(), rng.signed()) * 0.5;
            let axis = ((rng.f32() * 3.0) as usize).min(2);
            let side = |rng: &mut ParticleRng| if rng.f32() < 0.5 { -0.5 } else { 0.5 };
            match shape.box_emit_from {
                BoxEmitFrom::Volume => {}
                // On one face: that axis at ±0.5.
                BoxEmitFrom::Shell => p[axis] = side(rng),
                // On one edge: the other two axes at ±0.5.
                BoxEmitFrom::Edge => {
                    p[(axis + 1) % 3] = side(rng);
                    p[(axis + 2) % 3] = side(rng);
                }
            }
            (p, Vec3::Y)
        }
        ParticleShape::Circle => {
            let phi = rng.f32() * arc;
            let d = Vec3::new(phi.cos(), 0.0, phi.sin());
            (d * radius * shell_fraction(rng.f32(), thickness, 2), d)
        }
        ParticleShape::Edge => (Vec3::new(rng.signed() * radius, 0.0, 0.0), Vec3::Y),
        ParticleShape::Rectangle => (Vec3::new(rng.signed() * 0.5, 0.0, rng.signed() * 0.5), Vec3::Y),
    };
    let rot = Quat::from_euler(EulerRot::YXZ, shape.rotation.y.to_radians(), shape.rotation.x.to_radians(), shape.rotation.z.to_radians());
    let pos = rot * (pos * shape.scale) + shape.position;
    let mut dir = (rot * (dir * shape.scale)).normalize_or(rot * Vec3::Y);
    let k = shape.randomize_direction.clamp(0.0, 1.0);
    if k > 0.0 {
        dir = dir.lerp(rng.unit_vector(), k).normalize_or(dir);
    }
    let k = shape.spherize_direction.clamp(0.0, 1.0);
    if k > 0.0 {
        let out = (pos - shape.position).normalize_or(dir);
        dir = dir.lerp(out, k).normalize_or(dir);
    }
    (pos, dir)
}

// ---- the simulation ----------------------------------------------------------------------------------

/// What a sub emitter asks of another system: emit here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubEmit {
    pub position: Vec3,
    pub velocity: Vec3,
    pub count: u32,
    pub color: Option<LinearRgba>,
    pub size: Option<f32>,
    /// Inherit Rotation: added to its particles' start rotation (radians).
    pub rotation: Option<Vec3>,
    /// Inherit Lifetime: its particles' lifetime is times this (seconds).
    pub lifetime: Option<f32>,
}

/// One system's particles and playback.
#[derive(Clone, Debug)]
pub struct ParticleSim {
    particles: Vec<Particle>,
    playback: ParticlePlayback,
    /// Seconds since it started playing (negative during the start delay).
    time: f32,
    rate_accum: f32,
    distance_accum: f32,
    /// Where the object was last step (Rate over Distance).
    last_emitter_position: Option<Vec3>,
    pending_emit: u32,
    rng: ParticleRng,
    prewarm_pending: bool,
    /// Another system emits this one (it is a sub emitter): no emission of its own.
    pub driven: bool,
    luts: ParticleLuts,
    /// This frame's births, collisions and deaths (those someone needs).
    events: Vec<ParticleEvent>,
    /// The system stopped this frame (for its stop action).
    just_stopped: bool,
    sim_to_world: Affine3A,
    world_to_sim: Affine3A,
    /// Seconds simulated since it was made (trail points are stamped with it).
    clock: f32,
    /// The time of the last step (seconds, simulation speed applied).
    last_dt: f32,
    /// The object's velocity in the last step (world).
    emitter_velocity: Vec3,
    /// The particles' trails (Trails module, Particles mode), in their order.
    trails: ParticleTrails,
    /// Force fields acting on it in the last step.
    force_fields_in_use: usize,
}

impl ParticleSim {
    pub fn new(ps: &ParticleSystem, seed: u64) -> Self {
        Self {
            particles: Vec::with_capacity(ps.main.max_particles.min(4096) as usize),
            playback: ParticlePlayback::Stopped,
            time: 0.0,
            rate_accum: 0.0,
            distance_accum: 0.0,
            last_emitter_position: None,
            pending_emit: 0,
            rng: ParticleRng::new(seed),
            prewarm_pending: false,
            driven: false,
            luts: ParticleLuts::new(ps),
            events: Vec::new(),
            just_stopped: false,
            sim_to_world: Affine3A::IDENTITY,
            world_to_sim: Affine3A::IDENTITY,
            clock: 0.0,
            last_dt: 0.0,
            emitter_velocity: Vec3::ZERO,
            trails: {
                let mut t = ParticleTrails::default();
                t.reset(ps, &[], Affine3A::IDENTITY, 0.0);
                t
            },
            force_fields_in_use: 0,
        }
    }

    // -- reading ------------------------------------------------------------------------------------

    pub fn particles(&self) -> &[Particle] {
        &self.particles
    }

    /// Live particles.
    pub fn alive(&self) -> usize {
        self.particles.iter().filter(|p| p.alive()).count()
    }

    pub fn playback(&self) -> ParticlePlayback {
        self.playback
    }

    /// Unity's isPlaying: emitting, or stopping with particles left.
    pub fn is_playing(&self) -> bool {
        matches!(self.playback, ParticlePlayback::Playing | ParticlePlayback::Stopping)
    }

    /// Seconds since it started playing (negative during the start delay).
    pub fn time(&self) -> f32 {
        self.time
    }

    pub fn events(&self) -> &[ParticleEvent] {
        &self.events
    }

    pub fn luts(&self) -> &ParticleLuts {
        &self.luts
    }

    /// Simulation space → world, as of the last step.
    pub fn sim_to_world(&self) -> Affine3A {
        self.sim_to_world
    }

    /// Seconds simulated since it was made (the clock trail points are stamped with).
    pub fn clock(&self) -> f32 {
        self.clock
    }

    /// The time of the last step (seconds, simulation speed applied).
    pub fn last_dt(&self) -> f32 {
        self.last_dt
    }

    /// The object's velocity in the last step (world units per second).
    pub fn emitter_velocity(&self) -> Vec3 {
        self.emitter_velocity
    }

    /// The particles' trails (Trails module, Particles mode).
    pub fn trails(&self) -> &ParticleTrails {
        &self.trails
    }

    /// Force fields that acted on it in the last step.
    pub fn force_fields_in_use(&self) -> usize {
        self.force_fields_in_use
    }

    /// The system stopped since this was last asked (its stop action is due).
    pub fn take_stopped(&mut self) -> bool {
        std::mem::take(&mut self.just_stopped)
    }

    /// Time 0..1 through the current cycle (the Main module's curves run over it).
    pub fn cycle_t(&self, main: &MainModule) -> f32 {
        if self.time <= 0.0 {
            return 0.0;
        }
        let d = main.duration.max(0.05);
        if main.looping { (self.time % d) / d } else { (self.time / d).min(1.0) }
    }

    // -- control --------------------------------------------------------------------------------------

    /// The component changed: rebuild the colour tables; trails start over
    /// when where they keep their points changed (the module turned on or
    /// off, its mode or World Space changed).
    pub fn refresh(&mut self, ps: &ParticleSystem) {
        self.luts = ParticleLuts::new(ps);
        if trail_space(ps) != self.trails.tracking() {
            self.trails.reset(ps, &self.particles, self.sim_to_world, self.clock);
        }
    }

    /// A new particle (its trail too).
    fn push_particle(&mut self, ps: &ParticleSystem, p: Particle) {
        self.trails.push(&ps.trails, &p, self.sim_to_world, self.clock);
        self.particles.push(p);
    }

    /// The dead particles go (their trails with them, or fading on their own).
    fn retain_alive(&mut self, ps: &ParticleSystem) {
        let Self { trails, particles, luts, .. } = self;
        let luts: &ParticleLuts = luts;
        trails.retain_alive(particles, ps.trails.die_with_particles, |p| dying_look(p, ps, luts));
    }

    /// Every particle and trail goes.
    fn clear_particles(&mut self) {
        self.particles.clear();
        self.trails.clear();
    }

    /// Playback's one state machine.
    pub fn transition(&mut self, ps: &ParticleSystem, event: PlaybackEvent) {
        use ParticlePlayback as P;
        let next = match (self.playback, event) {
            (_, PlaybackEvent::Restart) => {
                self.clear_particles();
                self.start(ps);
                P::Playing
            }
            (P::Stopped, PlaybackEvent::Play) => {
                self.start(ps);
                P::Playing
            }
            (P::Paused { emitting: true }, PlaybackEvent::Play) => P::Playing,
            (P::Paused { emitting: false }, PlaybackEvent::Play) => P::Stopping,
            (P::Playing, PlaybackEvent::Pause) => P::Paused { emitting: true },
            (P::Stopping, PlaybackEvent::Pause) => P::Paused { emitting: false },
            (P::Stopped, PlaybackEvent::Stop { clear }) => {
                if clear {
                    self.clear_particles();
                }
                P::Stopped
            }
            (_, PlaybackEvent::Stop { clear: true }) => {
                self.clear_particles();
                self.just_stopped = true;
                P::Stopped
            }
            (P::Playing | P::Paused { .. }, PlaybackEvent::Stop { clear: false }) => P::Stopping,
            (P::Playing, PlaybackEvent::DurationEnded) => P::Stopping,
            (P::Stopping, PlaybackEvent::AllDead) => {
                self.just_stopped = true;
                P::Stopped
            }
            (state, _) => state,
        };
        self.playback = next;
    }

    /// Back to the start of the first cycle.
    fn start(&mut self, ps: &ParticleSystem) {
        self.prewarm_pending = ps.main.looping && ps.main.prewarm;
        self.time = if self.prewarm_pending { 0.0 } else { -ps.main.start_delay.evaluate(0.0, self.rng.f32()).max(0.0) };
        self.rate_accum = 0.0;
        self.distance_accum = 0.0;
        self.last_emitter_position = None;
    }

    pub fn apply(&mut self, ps: &ParticleSystem, action: ParticleAction) {
        match action {
            ParticleAction::Play => self.transition(ps, PlaybackEvent::Play),
            ParticleAction::Pause => self.transition(ps, PlaybackEvent::Pause),
            ParticleAction::Stop { clear } => self.transition(ps, PlaybackEvent::Stop { clear }),
            ParticleAction::Restart => self.transition(ps, PlaybackEvent::Restart),
            ParticleAction::Emit(n) => self.pending_emit = self.pending_emit.saturating_add(n),
            ParticleAction::Clear => self.clear_particles(),
        }
    }

    // -- one frame ---------------------------------------------------------------------------------------

    /// Advance by `dt` seconds (already scaled by the simulation speed):
    /// emission, motion, plane collisions. Dead particles stay until
    /// [`ParticleSim::finish`] (world collisions may run in between).
    pub fn step(&mut self, ps: &ParticleSystem, cx: &StepContext, dt: f32) {
        self.events.clear();
        self.sim_to_world = cx.sim_to_world;
        self.world_to_sim = cx.world_to_sim;
        // No time passes unless this step advances (paused: Birth sub emitters wait too).
        self.last_dt = 0.0;
        if matches!(self.playback, ParticlePlayback::Paused { .. }) {
            self.last_emitter_position = Some(cx.emitter_position);
            return;
        }
        if self.prewarm_pending {
            self.prewarm_pending = false;
            let d = ps.main.duration.max(0.05);
            let steps = (d * 30.0).ceil().clamp(1.0, 600.0) as usize;
            for _ in 0..steps {
                self.advance(ps, cx, d / steps as f32);
                self.retain_alive(ps);
            }
            self.events.clear();
        }
        if dt > 0.0 {
            self.advance(ps, cx, dt);
        }
    }

    fn advance(&mut self, ps: &ParticleSystem, cx: &StepContext, dt: f32) {
        let m = &ps.main;
        self.clock += dt;
        self.last_dt = dt;
        // The object's velocity: how far it moved over this step's time. A
        // physical derivative of its position (Inherit Velocity needs it),
        // not a remembered value compared to guess that something happened.
        self.emitter_velocity = match self.last_emitter_position {
            Some(last) if dt > 0.0 => (cx.emitter_position - last) / dt,
            _ => Vec3::ZERO,
        };
        // Emission.
        let mut count = std::mem::take(&mut self.pending_emit);
        let mut along_path = 0u32;
        let moved = self.last_emitter_position.map_or(0.0, |last| last.distance(cx.emitter_position));
        let from = self.last_emitter_position.unwrap_or(cx.emitter_position);
        self.last_emitter_position = Some(cx.emitter_position);
        if matches!(self.playback, ParticlePlayback::Playing | ParticlePlayback::Stopping) {
            let (t0, t1) = (self.time, self.time + dt);
            self.time = t1;
            if self.playback == ParticlePlayback::Playing {
                if !self.driven {
                    count = count.saturating_add(emission_count(&ps.emission, m, t0, t1, &mut self.rate_accum, &mut self.rng));
                    if ps.emission.enabled && t1 > 0.0 {
                        let rate = ps.emission.rate_over_distance.evaluate(self.cycle_t(m), self.rng.f32()).max(0.0);
                        self.distance_accum += rate * moved;
                        along_path = self.distance_accum.floor() as u32;
                        self.distance_accum -= along_path as f32;
                    }
                }
                if !m.looping && t1 >= m.duration.max(0.05) {
                    self.transition(ps, PlaybackEvent::DurationEnded);
                }
            }
        }

        self.update_particles(ps, cx, dt);

        // Births (after the update: new particles start where they are born).
        let room = (m.max_particles.min(1_000_000) as usize).saturating_sub(self.particles.len());
        let sys_t = self.cycle_t(m);
        let births = (count as usize).min(room);
        let path_births = (along_path as usize).min(room - births);
        for i in 0..births + path_births {
            let mut p = self.spawn(ps, cx, sys_t);
            if i >= births && m.simulation_space == SimulationSpace::World {
                // Rate over Distance: spread along the path the object moved.
                let f = (i - births + 1) as f32 / (path_births + 1) as f32;
                let shift = (from - cx.emitter_position) * (1.0 - f);
                p.position += shift;
                p.previous = p.position;
            }
            self.push_particle(ps, p);
        }
        self.trails.record(&self.particles, &ps.trails, cx.sim_to_world, self.clock);
    }

    /// A new particle (start values from the Main module, place and
    /// direction from the Shape module), in simulation space.
    fn spawn(&mut self, ps: &ParticleSystem, cx: &StepContext, sys_t: f32) -> Particle {
        let m = &ps.main;
        let seed = self.rng.next_u32();
        let lifetime = m.start_lifetime.evaluate(sys_t, hash01(seed, SALT_LIFETIME)).max(0.001);
        let speed = m.start_speed.evaluate(sys_t, hash01(seed, SALT_SPEED));
        let size = (if m.start_size_3d {
            Vec3::new(
                m.start_size.evaluate(sys_t, hash01(seed, SALT_SIZE)),
                m.start_size_y.evaluate(sys_t, hash01(seed, SALT_SIZE + 1)),
                m.start_size_z.evaluate(sys_t, hash01(seed, SALT_SIZE + 2)),
            )
        } else {
            Vec3::splat(m.start_size.evaluate(sys_t, hash01(seed, SALT_SIZE)))
        }) * cx.size_scale;
        let z = m.start_rotation.evaluate(sys_t, hash01(seed, SALT_ROTATION)).to_radians();
        let rotation = if m.start_rotation_3d {
            Vec3::new(
                m.start_rotation_x.evaluate(sys_t, hash01(seed, SALT_ROTATION_X)).to_radians(),
                m.start_rotation_y.evaluate(sys_t, hash01(seed, SALT_ROTATION_Y)).to_radians(),
                z,
            )
        } else {
            Vec3::new(0.0, 0.0, z)
        };
        let color = self.luts.start_color.sample(sys_t, hash01(seed, SALT_COLOR));
        let (local_pos, local_dir) = sample_shape(&ps.shape, &mut self.rng);
        let (position, mut velocity) = match m.simulation_space {
            SimulationSpace::Local => (local_pos, local_dir * speed),
            SimulationSpace::World => (cx.emitter.transform_point3(local_pos), cx.emitter_rotation * local_dir * speed),
        };
        let iv = &ps.inherit_velocity;
        if iv.enabled && iv.mode == InheritVelocityMode::Initial && m.simulation_space == SimulationSpace::World {
            velocity += self.emitter_velocity * iv.multiplier.evaluate(0.0, hash01(seed, SALT_INHERIT));
        }
        Particle {
            position,
            previous: position,
            velocity,
            total_velocity: velocity,
            age: 0.0,
            lifetime,
            start_size: size.max(Vec3::ZERO),
            start_color: color,
            rotation,
            seed,
        }
    }

    fn update_particles(&mut self, ps: &ParticleSystem, cx: &StepContext, dt: f32) {
        let m = &ps.main;
        let sys_t = self.cycle_t(m);
        let gravity_on = !m.gravity_modifier.is_zero();
        let force = &ps.force_over_lifetime;
        let force_on = force.enabled && !force.force.is_zero();
        let force_to_sim = match force.space {
            SimulationSpace::Local => cx.local_dir_to_sim,
            SimulationSpace::World => cx.world_dir_to_sim,
        };
        let lim = &ps.limit_velocity_over_lifetime;
        let damp = (1.0 - lim.dampen.clamp(0.0, 1.0)).powf(dt * 30.0);
        let vol = &ps.velocity_over_lifetime;
        let vol_to_sim = match vol.space {
            SimulationSpace::Local => cx.local_dir_to_sim,
            SimulationSpace::World => cx.world_dir_to_sim,
        };
        let orbit_center = match m.simulation_space {
            SimulationSpace::Local => vol.offset,
            SimulationSpace::World => cx.emitter.transform_point3(vol.offset),
        };
        let orbital_on = vol.enabled && !vol.orbital.is_zero();
        let radial_on = vol.enabled && !vol.radial.is_zero();
        let nz = &ps.noise;
        let noise_scroll = Vec3::splat(nz.scroll_speed.evaluate(sys_t, 0.5) * self.time);
        let noise_scale = if nz.damping { nz.frequency } else { 1.0 };
        let spin = &ps.rotation_over_lifetime;
        let col = &ps.collision;
        let planes_on = col.enabled && col.mode == CollisionMode::Planes && !cx.planes.is_empty();
        let collision_events = col.enabled
            && (col.send_collision_messages
                || ps.sub_emitters.enabled && ps.sub_emitters.emitters.iter().any(|s| s.trigger == SubEmitterTrigger::Collision));
        let iv = &ps.inherit_velocity;
        let inherit_current = iv.enabled && iv.mode == InheritVelocityMode::Current && m.simulation_space == SimulationSpace::World;
        let emitter_velocity = self.emitter_velocity;
        // The force fields External Forces lets in (one bit each).
        let ext = &ps.external_forces;
        let mut field_mask = 0u64;
        if ext.enabled {
            for (i, f) in cx.force_fields.iter().take(MAX_FORCE_FIELDS).enumerate() {
                if lets_in(ext, &f.field.layer, f.name) {
                    field_mask |= 1u64 << i;
                }
            }
        }
        self.force_fields_in_use = field_mask.count_ones() as usize;
        let Self { particles, events, luts, .. } = self;
        for p in particles.iter_mut() {
            if !p.alive() {
                continue;
            }
            p.age += dt;
            if !p.alive() {
                continue;
            }
            let t = p.age / p.lifetime;
            let seed = p.seed;
            if gravity_on {
                p.velocity += cx.gravity * m.gravity_modifier.evaluate(sys_t, hash01(seed, SALT_GRAVITY)) * dt;
            }
            if force_on {
                p.velocity += force_to_sim * force.force.evaluate(t, hash3(seed, SALT_FORCE)) * dt;
            }
            if lim.enabled {
                let speed = p.velocity.length();
                let limit = lim.speed.evaluate(t, hash01(seed, SALT_LIMIT)).max(0.0);
                if speed > limit && speed > 1e-6 {
                    p.velocity *= (limit + (speed - limit) * damp) / speed;
                }
                let mut drag = lim.drag.evaluate(t, hash01(seed, SALT_DRAG));
                if drag > 0.0 {
                    if lim.multiply_drag_by_size {
                        drag *= p.start_size.x.max(p.start_size.y);
                    }
                    if lim.multiply_drag_by_velocity {
                        drag *= p.velocity.length();
                    }
                    p.velocity *= (1.0 - drag * dt).max(0.0);
                }
            }
            if field_mask != 0 {
                let world_position = cx.sim_to_world.transform_point3(p.position);
                let world_velocity = cx.sim_to_world.transform_vector3(p.velocity);
                let size = p.start_size.x.max(p.start_size.y);
                let mut change = Vec3::ZERO;
                for (i, f) in cx.force_fields.iter().take(MAX_FORCE_FIELDS).enumerate() {
                    if field_mask & (1u64 << i) != 0 {
                        change += field_velocity_change(f, world_position, world_velocity, size, t, seed, dt);
                    }
                }
                p.velocity += cx.world_dir_to_sim * change * ext.multiplier;
            }
            let mut extra = Vec3::ZERO;
            if inherit_current {
                extra += emitter_velocity * iv.multiplier.evaluate(t, hash01(seed, SALT_INHERIT));
            }
            let mut speed_modifier = 1.0;
            if vol.enabled {
                extra += vol_to_sim * vol.linear.evaluate(t, hash3(seed, SALT_VELOCITY));
                if orbital_on {
                    let w = vol.orbital.evaluate(t, hash3(seed, SALT_ORBITAL)) * (dt * PI / 180.0);
                    let angle = w.length();
                    if angle > 0.0 {
                        let axis = (vol_to_sim * w).normalize_or(Vec3::Y);
                        p.position = orbit_center + Quat::from_axis_angle(axis, angle) * (p.position - orbit_center);
                    }
                }
                if radial_on {
                    extra += (p.position - orbit_center).normalize_or_zero() * vol.radial.evaluate(t, hash01(seed, SALT_RADIAL));
                }
                speed_modifier = vol.speed_modifier.evaluate(t, hash01(seed, SALT_SPEED_MOD));
            }
            if nz.enabled {
                let amount = nz.strength.evaluate(t, hash01(seed, SALT_NOISE)) * nz.position_amount.evaluate(t, hash01(seed, SALT_NOISE_AMOUNT));
                let n = noise::fbm(p.position * nz.frequency + noise_scroll, nz.octaves, nz.octave_multiplier, nz.octave_scale);
                extra += n * amount * noise_scale;
            }
            let total = (p.velocity + extra) * speed_modifier;
            p.previous = p.position;
            p.position += total * dt;
            p.total_velocity = total;
            if spin.enabled {
                let z = spin.angular_velocity.evaluate(t, hash01(seed, SALT_SPIN));
                let (x, y) = if spin.separate_axes {
                    (spin.x.evaluate(t, hash01(seed, SALT_SPIN_X)), spin.y.evaluate(t, hash01(seed, SALT_SPIN_Y)))
                } else {
                    (0.0, 0.0)
                };
                p.rotation += Vec3::new(x, y, z) * (dt * PI / 180.0);
            }
            if planes_on {
                for plane in cx.planes {
                    let world = cx.sim_to_world.transform_point3(p.position);
                    let radius = 0.5 * p.start_size.x.max(p.start_size.y) * col.radius_scale.max(0.0);
                    let d = (world - plane.point).dot(plane.normal);
                    if d >= radius {
                        continue;
                    }
                    let world_velocity = cx.sim_to_world.transform_vector3(p.total_velocity);
                    if world_velocity.dot(plane.normal) >= 0.0 {
                        continue;
                    }
                    p.position = cx.world_to_sim.transform_point3(world + plane.normal * (radius - d));
                    let normal_sim = (cx.world_dir_to_sim * plane.normal).normalize_or(Vec3::Y);
                    respond(p, col, normal_sim);
                    if collision_events {
                        let (color, size) = appearance(p, ps, luts);
                        events.push(ParticleEvent {
                            kind: ParticleEventKind::Collision,
                            position: world - plane.normal * d,
                            velocity: world_velocity,
                            normal: plane.normal,
                            other: Some(plane.entity),
                            color,
                            size: size.x.max(size.y),
                            rotation: p.rotation,
                            lifetime: p.lifetime,
                        });
                    }
                    break;
                }
            }
        }
    }

    /// World collisions (Collision ▸ World): a ray from each particle's last
    /// position to its new one; `raycast(origin, unit direction, max
    /// distance)` is the physics crate's. Runs between [`step`](Self::step)
    /// and [`finish`](Self::finish).
    pub fn collide_world(&mut self, ps: &ParticleSystem, mut raycast: impl FnMut(Vec3, Vec3, f32) -> Option<WorldHit>) {
        let col = &ps.collision;
        if !col.enabled || col.mode != CollisionMode::World || matches!(self.playback, ParticlePlayback::Paused { .. }) {
            return;
        }
        let collision_events = col.send_collision_messages
            || ps.sub_emitters.enabled && ps.sub_emitters.emitters.iter().any(|s| s.trigger == SubEmitterTrigger::Collision);
        let (s2w, w2s) = (self.sim_to_world, self.world_to_sim);
        let world_dir_to_sim = Mat3::from(w2s.matrix3);
        let Self { particles, events, luts, .. } = self;
        for p in particles.iter_mut() {
            if !p.alive() {
                continue;
            }
            let a = s2w.transform_point3(p.previous);
            let b = s2w.transform_point3(p.position);
            let delta = b - a;
            let len = delta.length();
            if len < 1e-6 {
                continue;
            }
            let radius = 0.5 * p.start_size.x.max(p.start_size.y) * col.radius_scale.max(0.0);
            let Some(hit) = raycast(a, delta / len, len + radius) else { continue };
            if hit.normal.length_squared() < 1e-6 {
                continue;
            }
            let world_velocity = s2w.transform_vector3(p.total_velocity);
            p.position = w2s.transform_point3(hit.point + hit.normal * radius);
            respond(p, col, (world_dir_to_sim * hit.normal).normalize_or(Vec3::Y));
            if collision_events {
                let (color, size) = appearance(p, ps, luts);
                events.push(ParticleEvent {
                    kind: ParticleEventKind::Collision,
                    position: hit.point,
                    velocity: world_velocity,
                    normal: hit.normal,
                    other: Some(hit.entity),
                    color,
                    size: size.x.max(size.y),
                    rotation: p.rotation,
                    lifetime: p.lifetime,
                });
            }
        }
    }

    /// End of the frame's simulation: dead particles go (their Death events
    /// recorded), and a stopping system with none left stops.
    pub fn finish(&mut self, ps: &ParticleSystem) {
        let record = ps.sub_emitters.enabled && ps.sub_emitters.emitters.iter().any(|s| s.trigger == SubEmitterTrigger::Death);
        if record {
            let s2w = self.sim_to_world;
            for p in self.particles.iter().filter(|p| !p.alive()) {
                let (color, size) = appearance(p, ps, &self.luts);
                self.events.push(ParticleEvent {
                    kind: ParticleEventKind::Death,
                    position: s2w.transform_point3(p.position),
                    velocity: s2w.transform_vector3(p.total_velocity),
                    normal: Vec3::ZERO,
                    other: None,
                    color,
                    size: size.x.max(size.y),
                    rotation: p.rotation,
                    lifetime: p.lifetime,
                });
            }
        }
        self.retain_alive(ps);
        if self.playback == ParticlePlayback::Stopping && self.particles.is_empty() && self.pending_emit == 0 {
            self.transition(ps, PlaybackEvent::AllDead);
        }
    }

    /// Another system's sub emitter fired here: `emit.count` particles from
    /// this system's shape around `emit.position` (world), with what they inherit.
    pub fn emit_at(&mut self, ps: &ParticleSystem, cx: &StepContext, emit: &SubEmit, inherit_velocity: f32) {
        let room = (ps.main.max_particles.min(1_000_000) as usize).saturating_sub(self.particles.len());
        let sys_t = self.cycle_t(&ps.main);
        let offset_world = emit.position - cx.emitter_position;
        let offset = match ps.main.simulation_space {
            SimulationSpace::Local => cx.world_to_sim.transform_vector3(offset_world),
            SimulationSpace::World => offset_world,
        };
        let inherited = cx.world_dir_to_sim * emit.velocity * inherit_velocity;
        for _ in 0..(emit.count as usize).min(room) {
            let mut p = self.spawn(ps, cx, sys_t);
            p.position += offset;
            p.previous = p.position;
            p.velocity += inherited;
            p.total_velocity = p.velocity;
            if let Some(c) = emit.color {
                p.start_color = mul_rgba(p.start_color, c);
            }
            if let Some(s) = emit.size {
                p.start_size *= s;
            }
            if let Some(r) = emit.rotation {
                p.rotation += r;
            }
            if let Some(l) = emit.lifetime {
                p.lifetime = (p.lifetime * l).max(0.001);
            }
            self.push_particle(ps, p);
        }
    }

    /// A Birth sub emitter: this system follows a parent particle of another
    /// system for one step and emits by its own Emission module (`span`),
    /// at the parent's position, with what it inherits (`emit.count` is not used).
    pub fn emit_along(&mut self, ps: &ParticleSystem, cx: &StepContext, emit: &SubEmit, span: &BirthSpan, inherit_velocity: f32) {
        let count = birth_emission_count(&ps.emission, &ps.main, span, &mut self.rng);
        if count > 0 {
            self.emit_at(ps, cx, &SubEmit { count, ..*emit }, inherit_velocity);
        }
    }
}

/// A particle hit a surface with normal `n` (simulation space): bounce,
/// dampen, lose lifetime, maybe die.
#[inline]
fn respond(p: &mut Particle, col: &CollisionModule, n: Vec3) {
    let t = p.life_t();
    let bounce = col.bounce.evaluate(t, hash01(p.seed, SALT_BOUNCE)).max(0.0);
    let dampen = col.dampen.evaluate(t, hash01(p.seed, SALT_DAMPEN)).clamp(0.0, 1.0);
    let into = p.velocity.dot(n);
    let normal_part = n * into.min(0.0);
    let tangent = p.velocity - n * into;
    p.velocity = tangent * (1.0 - dampen) - normal_part * bounce;
    if into > 0.0 {
        // Already moving away: keep that part.
        p.velocity += n * into;
    }
    let loss = col.lifetime_loss.evaluate(t, hash01(p.seed, SALT_LIFE_LOSS)).clamp(0.0, 1.0);
    if loss > 0.0 {
        p.lifetime -= p.lifetime * loss;
    }
    let speed = p.velocity.length();
    if speed < col.min_kill_speed || speed > col.max_kill_speed {
        p.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::{Gradient, MinMaxCurve, MinMaxGradient};

    fn system() -> ParticleSystem {
        let mut ps = ParticleSystem::default();
        ps.main.random_seed = 7;
        ps
    }

    /// Run `seconds` in steps of `dt`, finishing each frame.
    fn run(sim: &mut ParticleSim, ps: &ParticleSystem, seconds: f32, dt: f32) {
        let cx = StepContext::at_origin(ps);
        let steps = (seconds / dt).round() as usize;
        for _ in 0..steps {
            sim.step(ps, &cx, dt);
            sim.finish(ps);
        }
    }

    #[test]
    fn rate_over_time_emits_its_rate() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(10.0);
        let mut rng = ParticleRng::new(1);
        let mut acc = 0.0;
        let mut n = 0;
        let mut t = 0.0;
        for _ in 0..60 {
            let t1 = t + 1.0 / 60.0;
            n += emission_count(&ps.emission, &ps.main, t, t1, &mut acc, &mut rng);
            t = t1;
        }
        assert!((9..=10).contains(&n), "10 a second for one second: {n}");
        // The start delay: nothing before 0.
        assert_eq!(emission_count(&ps.emission, &ps.main, -1.0, -0.5, &mut acc, &mut rng), 0);
        // A non-looping system stops emitting at its duration.
        ps.main.looping = false;
        ps.main.duration = 1.0;
        let mut acc = 0.0;
        assert_eq!(emission_count(&ps.emission, &ps.main, 0.5, 3.0, &mut acc, &mut rng), 5);
    }

    #[test]
    fn bursts_fire_their_cycles_at_their_intervals() {
        let burst = Burst { time: 0.5, count: MinMaxCurve::Constant(5.0), cycles: 3, interval: 0.25, probability: 1.0 };
        assert_eq!(burst_fires(&burst, 0.0, 0.5), 0, "not yet");
        assert_eq!(burst_fires(&burst, 0.0, 0.51), 1, "at 0.5");
        assert_eq!(burst_fires(&burst, 0.5, 1.0), 2, "0.5 and 0.75");
        assert_eq!(burst_fires(&burst, 0.0, 5.0), 3, "three cycles only");
        assert_eq!(burst_fires(&burst, 0.76, 5.0), 1, "the last one at 1.0");
        let forever = Burst { cycles: 0, interval: 1.0, time: 0.0, ..burst.clone() };
        assert_eq!(burst_fires(&forever, 0.0, 4.5), 5, "0, 1, 2, 3, 4");

        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.emission.bursts = vec![burst];
        ps.main.duration = 2.0;
        let mut rng = ParticleRng::new(3);
        let mut acc = 0.0;
        let mut n = 0;
        let mut t = 0.0;
        // Two loops of the system, frame by frame: the bursts fire again in the second loop.
        for _ in 0..240 {
            let t1 = t + 1.0 / 60.0;
            n += emission_count(&ps.emission, &ps.main, t, t1, &mut acc, &mut rng);
            t = t1;
        }
        assert_eq!(n, 2 * 3 * 5);
    }

    #[test]
    fn burst_probability_is_seeded_and_about_right() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.emission.bursts = vec![Burst { time: 0.0, count: MinMaxCurve::Constant(1.0), cycles: 0, interval: 0.01, probability: 0.25 }];
        ps.main.duration = 100.0;
        fn count(ps: &ParticleSystem, seed: u64) -> u32 {
            let mut rng = ParticleRng::new(seed);
            let mut acc = 0.0;
            emission_count(&ps.emission, &ps.main, 0.0, 40.0, &mut acc, &mut rng)
        }
        let a = count(&ps, 11);
        assert_eq!(a, count(&ps, 11), "the same seed gives the same bursts");
        // 4000 tries at 25%.
        assert!((850..=1150).contains(&a), "{a}");
        // Random counts stay between their constants.
        ps.emission.bursts[0] = Burst { probability: 1.0, cycles: 100, count: MinMaxCurve::between(2.0, 4.0), ..ps.emission.bursts[0].clone() };
        let n = count(&ps, 5);
        assert!((200..=400).contains(&n) && n != 200 && n != 400, "{n}");
    }

    #[test]
    fn shapes_stay_inside_their_volume_and_arc() {
        let mut rng = ParticleRng::new(9);
        let base = ShapeModule { radius: 2.0, ..default() };
        for shape in [ParticleShape::Sphere, ParticleShape::Hemisphere, ParticleShape::Cone, ParticleShape::Box, ParticleShape::Circle, ParticleShape::Edge, ParticleShape::Rectangle] {
            let s = ShapeModule { shape, ..base.clone() };
            for _ in 0..500 {
                let (p, d) = sample_shape(&s, &mut rng);
                assert!((d.length() - 1.0).abs() < 1e-4, "{shape:?}: direction {d}");
                match shape {
                    ParticleShape::Sphere => assert!(p.length() <= 2.0 + 1e-4, "{p}"),
                    ParticleShape::Hemisphere => assert!(p.length() <= 2.0 + 1e-4 && p.y >= -1e-6 && d.y >= 0.0, "{p}"),
                    ParticleShape::Cone => {
                        assert!(p.y.abs() < 1e-5 && Vec2::new(p.x, p.z).length() <= 2.0 + 1e-4, "on the base: {p}");
                        assert!(d.angle_between(Vec3::Y) <= 25f32.to_radians() + 1e-4, "within the angle: {d}");
                    }
                    ParticleShape::Box => assert!(p.abs().max_element() <= 0.5 + 1e-5 && d == Vec3::Y, "{p}"),
                    ParticleShape::Circle => assert!(p.y.abs() < 1e-5 && p.length() <= 2.0 + 1e-4, "{p}"),
                    ParticleShape::Edge => assert!(p.y == 0.0 && p.z == 0.0 && p.x.abs() <= 2.0, "{p}"),
                    ParticleShape::Rectangle => assert!(p.y == 0.0 && p.x.abs() <= 0.5 && p.z.abs() <= 0.5 && d == Vec3::Y, "{p}"),
                }
            }
        }
        // A quarter arc: the circle's points stay in its first quadrant.
        let quarter = ShapeModule { shape: ParticleShape::Circle, arc: 90.0, ..base.clone() };
        for _ in 0..300 {
            let (p, _) = sample_shape(&quarter, &mut rng);
            assert!(p.x >= -1e-4 && p.z >= -1e-4, "{p}");
        }
        // Thickness 0: on the rim.
        let rim = ShapeModule { shape: ParticleShape::Sphere, radius_thickness: 0.0, ..base.clone() };
        for _ in 0..100 {
            assert!((sample_shape(&rim, &mut rng).0.length() - 2.0).abs() < 1e-3);
        }
        // Box shell and edge: on the surface / an edge.
        let shell = ShapeModule { shape: ParticleShape::Box, box_emit_from: BoxEmitFrom::Shell, ..base.clone() };
        let edge = ShapeModule { shape: ParticleShape::Box, box_emit_from: BoxEmitFrom::Edge, ..base.clone() };
        for _ in 0..200 {
            let p = sample_shape(&shell, &mut rng).0;
            assert!((p.abs().max_element() - 0.5).abs() < 1e-6, "{p}");
            let p = sample_shape(&edge, &mut rng).0;
            assert!(p.abs().to_array().iter().filter(|c| (**c - 0.5).abs() < 1e-6).count() >= 2, "{p}");
        }
        // The shape's offset and scale move it.
        let moved = ShapeModule { shape: ParticleShape::Box, position: Vec3::new(10.0, 0.0, 0.0), scale: Vec3::splat(2.0), ..base };
        for _ in 0..100 {
            let p = sample_shape(&moved, &mut rng).0;
            assert!((p - Vec3::new(10.0, 0.0, 0.0)).abs().max_element() <= 1.0 + 1e-5, "{p}");
        }
    }

    #[test]
    fn particles_live_their_lifetime_then_die() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.main.start_lifetime = MinMaxCurve::Constant(1.0);
        ps.main.gravity_modifier = MinMaxCurve::Constant(1.0);
        let mut sim = ParticleSim::new(&ps, 1);
        sim.apply(&ps, ParticleAction::Play);
        sim.apply(&ps, ParticleAction::Emit(20));
        run(&mut sim, &ps, 0.5, 0.05);
        assert_eq!(sim.alive(), 20);
        let p = sim.particles()[0];
        assert!(p.velocity.y < 1.0, "gravity pulls them down: {}", p.velocity);
        run(&mut sim, &ps, 0.6, 0.05);
        assert_eq!(sim.alive(), 0, "a second later they are gone");
        // Max particles caps the count.
        ps.main.max_particles = 5;
        sim.apply(&ps, ParticleAction::Emit(20));
        run(&mut sim, &ps, 0.05, 0.05);
        assert_eq!(sim.alive(), 5);
    }

    #[test]
    fn playback_runs_through_its_states() {
        let mut ps = system();
        ps.main.looping = false;
        ps.main.duration = 1.0;
        ps.main.start_lifetime = MinMaxCurve::Constant(0.5);
        ps.emission.rate_over_time = MinMaxCurve::Constant(20.0);
        let mut sim = ParticleSim::new(&ps, 2);
        assert_eq!(sim.playback(), ParticlePlayback::Stopped);
        sim.apply(&ps, ParticleAction::Play);
        run(&mut sim, &ps, 0.5, 0.05);
        assert!(sim.alive() > 0 && sim.is_playing());
        sim.apply(&ps, ParticleAction::Pause);
        let before = sim.particles().to_vec();
        run(&mut sim, &ps, 0.5, 0.05);
        assert_eq!(sim.particles(), &before[..], "paused: frozen");
        sim.apply(&ps, ParticleAction::Play);
        run(&mut sim, &ps, 0.6, 0.05);
        assert_eq!(sim.playback(), ParticlePlayback::Stopping, "the duration ended; the last particles live on");
        assert!(!sim.take_stopped());
        run(&mut sim, &ps, 0.6, 0.05);
        assert_eq!(sim.playback(), ParticlePlayback::Stopped);
        assert!(sim.take_stopped(), "stopped by itself: the stop action is due");
        assert!(!sim.take_stopped(), "once");
        // Stop with clear: at once.
        sim.apply(&ps, ParticleAction::Restart);
        run(&mut sim, &ps, 0.3, 0.05);
        assert!(sim.alive() > 0);
        sim.apply(&ps, ParticleAction::Stop { clear: true });
        assert_eq!((sim.alive(), sim.playback()), (0, ParticlePlayback::Stopped));
    }

    #[test]
    fn particles_bounce_off_planes_and_record_the_hit() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.shape.enabled = false;
        ps.main.start_speed = MinMaxCurve::Constant(0.0);
        ps.main.start_size = MinMaxCurve::Constant(0.2);
        ps.main.gravity_modifier = MinMaxCurve::Constant(1.0);
        ps.collision.enabled = true;
        ps.collision.bounce = MinMaxCurve::Constant(0.5);
        ps.collision.send_collision_messages = true;
        let floor = Entity::from_raw_u32(42).unwrap();
        let planes = [WorldPlane { point: Vec3::new(0.0, -1.0, 0.0), normal: Vec3::Y, entity: floor }];
        let cx = StepContext::new(&ps, Affine3A::IDENTITY, Vec3::ONE, Vec3::new(0.0, -9.81, 0.0), &planes);
        let mut sim = ParticleSim::new(&ps, 4);
        sim.apply(&ps, ParticleAction::Play);
        sim.apply(&ps, ParticleAction::Emit(1));
        let mut hits = 0;
        let mut lowest = f32::INFINITY;
        for _ in 0..120 {
            sim.step(&ps, &cx, 1.0 / 60.0);
            hits += sim.events().iter().filter(|e| e.kind == ParticleEventKind::Collision && e.other == Some(floor)).count();
            sim.finish(&ps);
            lowest = lowest.min(sim.particles()[0].position.y);
        }
        assert!(hits >= 1, "it hit the floor");
        assert!(lowest >= -1.0 + 0.1 - 1e-3, "never below the floor (plus its radius): {lowest}");
        // Lifetime loss 1: dies on the first hit.
        ps.collision.lifetime_loss = MinMaxCurve::Constant(1.0);
        let mut sim = ParticleSim::new(&ps, 4);
        sim.apply(&ps, ParticleAction::Emit(1));
        for _ in 0..120 {
            sim.step(&ps, &cx, 1.0 / 60.0);
            sim.finish(&ps);
        }
        assert_eq!(sim.alive(), 0);
    }

    #[test]
    fn world_collisions_use_the_ray_they_are_given() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.shape.enabled = false;
        ps.main.start_speed = MinMaxCurve::Constant(-10.0);
        ps.main.start_size = MinMaxCurve::Constant(0.0);
        ps.collision.enabled = true;
        ps.collision.mode = CollisionMode::World;
        ps.collision.bounce = MinMaxCurve::Constant(1.0);
        ps.collision.send_collision_messages = true;
        let wall = Entity::from_raw_u32(7).unwrap();
        let cx = StepContext::at_origin(&ps);
        let mut sim = ParticleSim::new(&ps, 5);
        sim.apply(&ps, ParticleAction::Play);
        sim.apply(&ps, ParticleAction::Emit(1));
        let mut hit = false;
        for _ in 0..30 {
            sim.step(&ps, &cx, 1.0 / 30.0);
            // The ground at y = -1.
            sim.collide_world(&ps, |origin, dir, max| {
                (dir.y < 0.0 && origin.y > -1.0 && origin.y + dir.y * max <= -1.0).then(|| {
                    let d = (origin.y + 1.0) / -dir.y;
                    WorldHit { entity: wall, point: origin + dir * d, normal: Vec3::Y }
                })
            });
            hit |= sim.events().iter().any(|e| e.other == Some(wall));
            sim.finish(&ps);
        }
        assert!(hit);
        let p = sim.particles()[0];
        assert!(p.position.y >= -1.0 - 1e-4 && p.velocity.y > 0.0, "bounced up: {p:?}");
    }

    #[test]
    fn deaths_are_recorded_for_sub_emitters() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.main.start_lifetime = MinMaxCurve::Constant(0.1);
        ps.main.start_color = MinMaxGradient::Color(Color::linear_rgb(1.0, 0.0, 0.0));
        ps.sub_emitters.enabled = true;
        ps.sub_emitters.emitters = vec![
            SubEmitter { emitter: "Sparks".into(), trigger: SubEmitterTrigger::Death, ..default() },
            SubEmitter { emitter: "Puff".into(), trigger: SubEmitterTrigger::Birth, ..default() },
        ];
        let cx = StepContext::at_origin(&ps);
        let mut sim = ParticleSim::new(&ps, 6);
        sim.apply(&ps, ParticleAction::Play);
        sim.apply(&ps, ParticleAction::Emit(3));
        sim.step(&ps, &cx, 0.05);
        assert!(sim.events().is_empty(), "births make no events: Birth sub emitters follow the live particles");
        sim.finish(&ps);
        let mut deaths = 0;
        for _ in 0..4 {
            sim.step(&ps, &cx, 0.05);
            sim.finish(&ps);
            deaths += sim.events().iter().filter(|e| e.kind == ParticleEventKind::Death).count();
        }
        assert_eq!(deaths, 3);
        // The sub emitter's system emits there, inheriting colour.
        let mut child = system();
        child.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        let mut sub = ParticleSim::new(&child, 8);
        sub.driven = true;
        sub.apply(&child, ParticleAction::Play);
        let at = Vec3::new(3.0, 2.0, 1.0);
        let ccx = StepContext::at_origin(&child);
        sub.step(&child, &ccx, 0.01);
        let emit = SubEmit {
            position: at,
            velocity: Vec3::ZERO,
            count: 4,
            color: Some(LinearRgba::RED),
            size: Some(0.5),
            rotation: Some(Vec3::new(0.0, 0.0, 1.0)),
            lifetime: Some(2.0),
        };
        sub.emit_at(&child, &ccx, &emit, 0.0);
        assert_eq!(sub.alive(), 4);
        for p in sub.particles() {
            assert!(p.position.distance(at) <= 1.0 + 1e-4, "around the point (cone radius 1): {}", p.position);
            assert_eq!(p.start_color, LinearRgba::RED);
            assert!((p.start_size.x - 0.5).abs() < 1e-6);
            assert!((p.rotation.z - 1.0).abs() < 1e-6, "inherits the rotation");
            assert!((p.lifetime - 10.0).abs() < 1e-4, "5 s times the parent's 2 s");
        }
    }

    #[test]
    fn a_birth_sub_emitter_emits_by_its_own_rate_along_the_parent() {
        let mut child = system();
        child.emission.rate_over_time = MinMaxCurve::Constant(20.0);
        let mut rng = ParticleRng::new(1);
        // A parent living 2 s, stepped at 60 fps: 20 a second, 40 in all.
        let mut n = 0;
        let dt = 1.0 / 60.0;
        for k in 0..120 {
            let span = BirthSpan { age0: k as f32 * dt, age1: (k + 1) as f32 * dt, life: 2.0, inherit_duration: false, phase: 0.37, moved: 0.0 };
            n += birth_emission_count(&child.emission, &child.main, &span, &mut rng);
        }
        assert!((39..=41).contains(&n), "{n}");
        // Bursts fire at their time along the parent; a non-looping child stops after its duration.
        child.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        child.emission.bursts = vec![Burst { time: 0.5, count: MinMaxCurve::Constant(5.0), cycles: 1, interval: 0.1, probability: 1.0 }];
        child.main.looping = false;
        child.main.duration = 1.0;
        let span = |a: f32, b: f32| BirthSpan { age0: a, age1: b, life: 4.0, inherit_duration: false, phase: 0.0, moved: 0.0 };
        assert_eq!(birth_emission_count(&child.emission, &child.main, &span(0.0, 0.4), &mut rng), 0);
        assert_eq!(birth_emission_count(&child.emission, &child.main, &span(0.4, 0.6), &mut rng), 5);
        // Inherit Duration: the cycle is the parent's life (the burst at 0.5 s of a 4 s life).
        let long = BirthSpan { inherit_duration: true, ..span(0.45, 0.55) };
        assert_eq!(birth_emission_count(&child.emission, &child.main, &long, &mut rng), 5);
        // Rate over Distance: per unit moved, right on average.
        child.emission.bursts.clear();
        child.emission.rate_over_distance = MinMaxCurve::Constant(4.0);
        let total: u32 = (0..100).map(|_| birth_emission_count(&child.emission, &child.main, &BirthSpan { moved: 0.1, ..span(0.0, 0.01) }, &mut rng)).sum();
        assert!((25..=55).contains(&total), "0.4 a step over 100 steps: {total}");
        // Off: nothing.
        child.emission.enabled = false;
        assert_eq!(birth_emission_count(&child.emission, &child.main, &span(0.0, 1.0), &mut rng), 0);
    }

    #[test]
    fn particles_inherit_the_emitters_velocity() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.shape.enabled = false;
        ps.main.start_speed = MinMaxCurve::Constant(0.0);
        ps.main.simulation_space = SimulationSpace::World;
        ps.inherit_velocity.enabled = true;
        ps.inherit_velocity.multiplier = MinMaxCurve::Constant(0.5);
        let mut sim = ParticleSim::new(&ps, 3);
        sim.apply(&ps, ParticleAction::Play);
        // The object moves 1 unit along X every 0.1 s: 10 units/s.
        fn at(ps: &ParticleSystem, x: f32) -> StepContext<'static> {
            StepContext::new(ps, Affine3A::from_translation(Vec3::new(x, 0.0, 0.0)), Vec3::ONE, Vec3::ZERO, &[])
        }
        sim.step(&ps, &at(&ps, 0.0), 0.1);
        sim.step(&ps, &at(&ps, 1.0), 0.1);
        assert!((sim.emitter_velocity() - Vec3::new(10.0, 0.0, 0.0)).length() < 1e-3, "{}", sim.emitter_velocity());
        sim.apply(&ps, ParticleAction::Emit(1));
        sim.step(&ps, &at(&ps, 2.0), 0.1);
        assert!((sim.particles()[0].velocity - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-3, "Initial: half of it once");
        // Current: every frame, not kept.
        ps.inherit_velocity.mode = InheritVelocityMode::Current;
        let mut sim = ParticleSim::new(&ps, 3);
        sim.step(&ps, &at(&ps, 0.0), 0.1);
        sim.apply(&ps, ParticleAction::Emit(1));
        sim.step(&ps, &at(&ps, 1.0), 0.1);
        sim.step(&ps, &at(&ps, 2.0), 0.1);
        let p = sim.particles()[0];
        assert_eq!(p.velocity, Vec3::ZERO, "its own velocity stays");
        assert!((p.total_velocity - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-3, "it moves with half the emitter's: {}", p.total_velocity);
        // Local space: no effect (the particles move with the object already).
        ps.main.simulation_space = SimulationSpace::Local;
        ps.inherit_velocity.mode = InheritVelocityMode::Initial;
        let mut sim = ParticleSim::new(&ps, 3);
        sim.step(&ps, &at(&ps, 0.0), 0.1);
        sim.apply(&ps, ParticleAction::Emit(1));
        sim.step(&ps, &at(&ps, 1.0), 0.1);
        assert_eq!(sim.particles()[0].velocity, Vec3::ZERO);
    }

    #[test]
    fn three_d_rotation_starts_and_spins_per_axis() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.main.start_rotation_3d = true;
        ps.main.start_rotation_x = MinMaxCurve::Constant(90.0);
        ps.main.start_rotation = MinMaxCurve::Constant(45.0);
        ps.rotation_over_lifetime.enabled = true;
        ps.rotation_over_lifetime.separate_axes = true;
        ps.rotation_over_lifetime.angular_velocity = MinMaxCurve::Constant(0.0);
        ps.rotation_over_lifetime.y = MinMaxCurve::Constant(180.0);
        let mut sim = ParticleSim::new(&ps, 1);
        sim.apply(&ps, ParticleAction::Emit(1));
        let cx = StepContext::at_origin(&ps);
        sim.step(&ps, &cx, 0.01);
        let r0 = sim.particles()[0].rotation;
        assert!((r0 - Vec3::new(PI / 2.0, 0.0, PI / 4.0)).length() < 1e-4, "{r0}");
        sim.step(&ps, &cx, 0.5);
        let r1 = sim.particles()[0].rotation;
        assert!((r1.y - PI / 2.0).abs() < 1e-4 && (r1.x - r0.x).abs() < 1e-6, "{r1}");
    }

    #[test]
    fn force_fields_act_on_systems_with_external_forces() {
        use crate::particles::force_field::{ForceFieldSample, ParticleSystemForceField};
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.shape.enabled = false;
        ps.main.start_speed = MinMaxCurve::Constant(0.0);
        let field = ParticleSystemForceField { direction: MinMaxCurve3::constant(Vec3::new(4.0, 0.0, 0.0)), ..default() };
        let fields = [ForceFieldSample {
            entity: Entity::PLACEHOLDER,
            name: Some("Wind"),
            field: &field,
            world_to_local: Affine3A::IDENTITY,
            rotation: Quat::IDENTITY,
        }];
        let cx = StepContext { force_fields: &fields, ..StepContext::new(&ps, Affine3A::IDENTITY, Vec3::ONE, Vec3::ZERO, &[]) };
        let mut sim = ParticleSim::new(&ps, 2);
        sim.apply(&ps, ParticleAction::Emit(1));
        sim.step(&ps, &cx, 0.1);
        sim.step(&ps, &cx, 0.5);
        assert_eq!(sim.particles()[0].velocity, Vec3::ZERO, "External Forces off: no effect");
        assert_eq!(sim.force_fields_in_use(), 0);
        ps.external_forces.enabled = true;
        ps.external_forces.multiplier = 0.5;
        sim.step(&ps, &cx, 0.5);
        assert!((sim.particles()[0].velocity - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-4, "4 x 0.5 x 0.5 s: {}", sim.particles()[0].velocity);
        assert_eq!(sim.force_fields_in_use(), 1);
        // The filter: not on the listed layer.
        ps.external_forces.influence_mask = vec!["Water".into()];
        sim.step(&ps, &cx, 0.5);
        assert_eq!(sim.force_fields_in_use(), 0);
    }

    #[test]
    fn modules_shape_colour_and_size_over_life() {
        let mut ps = system();
        ps.color_over_lifetime.enabled = true;
        ps.color_over_lifetime.color = MinMaxGradient::Gradient(Gradient::fade(Color::WHITE, Color::WHITE.with_alpha(0.0)));
        ps.size_over_lifetime.enabled = true;
        let luts = ParticleLuts::new(&ps);
        let p = Particle {
            position: Vec3::ZERO,
            previous: Vec3::ZERO,
            velocity: Vec3::ZERO,
            total_velocity: Vec3::ZERO,
            age: 0.5,
            lifetime: 1.0,
            start_size: Vec3::splat(2.0),
            start_color: LinearRgba::WHITE,
            rotation: Vec3::ZERO,
            seed: 1,
        };
        let (c, s) = appearance(&p, &ps, &luts);
        assert!((c.alpha - 0.5).abs() < 0.02, "{c:?}");
        assert!((s.x - 1.0).abs() < 1e-4, "half way up the 0..1 size curve: {s}");
    }

    #[test]
    fn local_space_particles_follow_the_object() {
        let mut ps = system();
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.shape.enabled = false;
        ps.main.start_speed = MinMaxCurve::Constant(1.0);
        let mut sim = ParticleSim::new(&ps, 3);
        sim.apply(&ps, ParticleAction::Play);
        sim.apply(&ps, ParticleAction::Emit(1));
        let at = Affine3A::from_translation(Vec3::new(5.0, 0.0, 0.0));
        let cx = StepContext::new(&ps, at, Vec3::ONE, Vec3::ZERO, &[]);
        sim.step(&ps, &cx, 0.1);
        sim.step(&ps, &cx, 0.1);
        let world = sim.sim_to_world().transform_point3(sim.particles()[0].position);
        assert!((world - Vec3::new(5.0, 0.1, 0.0)).length() < 1e-4, "{world}");
        // World space: born at the object, then left behind.
        ps.main.simulation_space = SimulationSpace::World;
        let mut sim = ParticleSim::new(&ps, 3);
        sim.apply(&ps, ParticleAction::Emit(1));
        let cx = StepContext::new(&ps, at, Vec3::ONE, Vec3::ZERO, &[]);
        sim.step(&ps, &cx, 0.1);
        assert!((sim.particles()[0].position - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-4);
    }
}
