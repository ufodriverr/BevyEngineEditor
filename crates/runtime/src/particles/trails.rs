//! The Trails module: what the simulation keeps (each particle's trail
//! points, while the module is on in Particles mode) and the one ribbon mesh
//! per system built from them (or, in Ribbon mode, through the particles).
//!
//! A trail's points live in [`ParticleTrails`], one trail per particle in the
//! particles' order (the simulation adds and removes them together). A
//! point is added once the particle is Minimum Vertex Distance from the
//! last one and lives Lifetime × the particle's lifetime. With Die with
//! Particles off a dead particle's trail is kept until its last point has
//! aged out. Points are kept in reused buffers: no allocation per frame once
//! they have grown.

use std::collections::VecDeque;

use bevy::math::Affine3A;
use bevy::prelude::*;

use super::modules::*;
use super::sim::{Particle, ParticleLuts, appearance, hash01};
use crate::curves::mul_rgba;
use crate::effects::{LineTextureMode, RibbonBuffers, RibbonFacing, RibbonPoint, append_ribbon};

// Salts of the particles' random numbers for trails.
const SALT_TRAIL: u32 = 50;
const SALT_TRAIL_LIFE: u32 = 51;
const SALT_TRAIL_WIDTH: u32 = 52;
const SALT_TRAIL_COLOR: u32 = 53;

/// Points a trail keeps at most (the oldest go first).
pub const MAX_TRAIL_POINTS: usize = 256;

/// A point a particle left behind, and when (the simulation's clock).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailVertex {
    pub position: Vec3,
    pub born: f32,
}

/// One particle's trail.
#[derive(Clone, Debug, Default)]
pub struct ParticleTrail {
    /// Oldest first.
    pub points: VecDeque<TrailVertex>,
    /// Seconds a point lives.
    pub life: f32,
    /// This particle has a trail (Trails ▸ Ratio).
    pub on: bool,
}

/// The trail of a particle that died (Die with Particles off), with how it
/// looked then; it lives out its points.
#[derive(Clone, Debug)]
pub struct OrphanTrail {
    pub trail: ParticleTrail,
    pub color: LinearRgba,
    pub width: f32,
}

/// Which space trail points are stored in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrailSpace {
    /// The system's simulation space (they move with a Local system).
    Simulation,
    /// The world (World Space on a Local system).
    World,
}

/// The trails of a system's particles.
#[derive(Clone, Debug, Default)]
pub struct ParticleTrails {
    /// One per particle, in the particles' order (only while tracking).
    per_particle: Vec<ParticleTrail>,
    orphans: Vec<OrphanTrail>,
    /// Emptied point lists, to reuse.
    free: Vec<VecDeque<TrailVertex>>,
    /// Where points are kept; None: no trails are kept (the module is off or in Ribbon mode).
    tracking: Option<TrailSpace>,
}

/// Where a system's trails keep their points (None: it keeps none).
pub fn trail_space(ps: &ParticleSystem) -> Option<TrailSpace> {
    let t = &ps.trails;
    if !t.enabled || t.mode != TrailMode::Particles {
        return None;
    }
    Some(if t.world_space && ps.main.simulation_space == SimulationSpace::Local { TrailSpace::World } else { TrailSpace::Simulation })
}

impl ParticleTrails {
    pub fn tracking(&self) -> Option<TrailSpace> {
        self.tracking
    }

    /// The live particles' trails (in their order) and the dead ones' still fading.
    pub fn trails(&self) -> (&[ParticleTrail], &[OrphanTrail]) {
        (&self.per_particle, &self.orphans)
    }

    /// Every point kept.
    pub fn point_count(&self) -> usize {
        self.per_particle.iter().map(|t| t.points.len()).sum::<usize>() + self.orphans.iter().map(|o| o.trail.points.len()).sum::<usize>()
    }

    fn recycle(&mut self, mut points: VecDeque<TrailVertex>) {
        points.clear();
        self.free.push(points);
    }

    /// Forget every trail (keeping the memory).
    pub fn clear(&mut self) {
        let per = std::mem::take(&mut self.per_particle);
        let orphans = std::mem::take(&mut self.orphans);
        for t in per {
            self.recycle(t.points);
        }
        for o in orphans {
            self.recycle(o.trail.points);
        }
    }

    /// The component changed: start over with the module's settings (a trail
    /// for every live particle, from where it is now).
    pub fn reset(&mut self, ps: &ParticleSystem, particles: &[Particle], s2w: Affine3A, clock: f32) {
        self.clear();
        self.tracking = trail_space(ps);
        if self.tracking.is_some() {
            for p in particles {
                let t = self.new_trail(&ps.trails, p, s2w, clock);
                self.per_particle.push(t);
            }
        }
    }

    fn new_trail(&mut self, trails: &TrailsModule, p: &Particle, s2w: Affine3A, clock: f32) -> ParticleTrail {
        let on = hash01(p.seed, SALT_TRAIL) < trails.ratio.clamp(0.0, 1.0);
        let life = trails.lifetime.evaluate(0.0, hash01(p.seed, SALT_TRAIL_LIFE)).max(0.0) * p.lifetime;
        let mut points = self.free.pop().unwrap_or_default();
        if on && let Some(space) = self.tracking {
            points.push_back(TrailVertex { position: stored(space, s2w, p.position), born: clock });
        }
        ParticleTrail { points, life, on }
    }

    /// A particle was born (after the ones before it).
    pub fn push(&mut self, trails: &TrailsModule, p: &Particle, s2w: Affine3A, clock: f32) {
        if self.tracking.is_some() {
            let t = self.new_trail(trails, p, s2w, clock);
            self.per_particle.push(t);
        }
    }

    /// Keep the live particles (and their trails, in the same order); a dead
    /// particle's trail fades on its own when `die_with_particles` is off
    /// (`look` gives its colour and width then).
    pub fn retain_alive(&mut self, particles: &mut Vec<Particle>, die_with_particles: bool, look: impl Fn(&Particle) -> (LinearRgba, f32)) {
        if self.tracking.is_none() {
            particles.retain(Particle::alive);
            return;
        }
        debug_assert_eq!(particles.len(), self.per_particle.len());
        let mut kept = 0;
        for i in 0..particles.len() {
            if particles[i].alive() {
                particles.swap(kept, i);
                self.per_particle.swap(kept, i);
                kept += 1;
            }
        }
        let Self { per_particle, orphans, free, .. } = self;
        for (trail, p) in per_particle.drain(kept..).zip(&particles[kept..]) {
            if !die_with_particles && trail.on && trail.points.len() > 1 {
                let (color, width) = look(p);
                orphans.push(OrphanTrail { trail, color, width });
            } else {
                let mut points = trail.points;
                points.clear();
                free.push(points);
            }
        }
        particles.truncate(kept);
    }

    /// After the particles moved: each trail adds the particle's position when
    /// it is far enough from its last point, and drops the points that aged out.
    pub fn record(&mut self, particles: &[Particle], trails: &TrailsModule, s2w: Affine3A, clock: f32) {
        let Some(space) = self.tracking else { return };
        let min = trails.minimum_vertex_distance.max(1e-4);
        for (p, t) in particles.iter().zip(self.per_particle.iter_mut()) {
            if !t.on || !p.alive() {
                continue;
            }
            age_out(&mut t.points, t.life, clock);
            let at = stored(space, s2w, p.position);
            if t.points.back().is_none_or(|last| last.position.distance(at) >= min) {
                t.points.push_back(TrailVertex { position: at, born: clock });
                if t.points.len() > MAX_TRAIL_POINTS {
                    t.points.pop_front();
                }
            }
        }
        let mut i = 0;
        while i < self.orphans.len() {
            let o = &mut self.orphans[i].trail;
            age_out(&mut o.points, o.life, clock);
            if o.points.len() < 2 {
                let gone = self.orphans.swap_remove(i);
                self.recycle(gone.trail.points);
            } else {
                i += 1;
            }
        }
    }
}

#[inline]
fn stored(space: TrailSpace, s2w: Affine3A, sim_position: Vec3) -> Vec3 {
    match space {
        TrailSpace::Simulation => sim_position,
        TrailSpace::World => s2w.transform_point3(sim_position),
    }
}

fn age_out(points: &mut VecDeque<TrailVertex>, life: f32, clock: f32) {
    while points.front().is_some_and(|p| clock - p.born >= life) {
        points.pop_front();
    }
}

/// What a trail needs to draw itself this frame.
pub struct TrailDrawContext<'a> {
    pub ps: &'a ParticleSystem,
    pub luts: &'a ParticleLuts,
    pub sim_to_world: Affine3A,
    pub clock: f32,
    /// The camera ribbons turn to.
    pub eye: Vec3,
}

impl TrailDrawContext<'_> {
    /// A trail point's colour from its base colour, scaled for the Renderer's
    /// intensity and blend.
    #[inline]
    fn finish(&self, color: LinearRgba) -> LinearRgba {
        let r = &self.ps.renderer;
        let a = color.alpha.clamp(0.0, 1.0);
        let m = if r.blend == ParticleBlend::Premultiplied { r.intensity.max(0.0) * a } else { r.intensity.max(0.0) };
        LinearRgba::new(color.red * m, color.green * m, color.blue * m, a)
    }

    fn texture_mode(&self) -> LineTextureMode {
        match self.ps.trails.texture_mode {
            TrailTextureMode::Stretch => LineTextureMode::Stretch,
            TrailTextureMode::Tile => LineTextureMode::Tile,
        }
    }

    /// A live particle's trail colour (before Color over Trail) and width (before Width over Trail).
    fn particle_look(&self, p: &Particle) -> (LinearRgba, f32) {
        let tr = &self.ps.trails;
        let (color, size) = appearance(p, self.ps, self.luts);
        let base = if tr.inherit_particle_color { color } else { LinearRgba::WHITE };
        let base = mul_rgba(base, self.luts.trail_color_over_lifetime.sample(p.life_t(), hash01(p.seed, SALT_TRAIL_COLOR)));
        let width = if tr.size_affects_width { size.x.max(size.y) } else { 1.0 };
        (base, width)
    }
}

/// How a particle's trail looks when it dies (the colour and width its
/// fading trail keeps).
pub fn dying_look(p: &Particle, ps: &ParticleSystem, luts: &ParticleLuts) -> (LinearRgba, f32) {
    let cx = TrailDrawContext { ps, luts, sim_to_world: Affine3A::IDENTITY, clock: 0.0, eye: Vec3::ZERO };
    cx.particle_look(p)
}

/// Fill `out` with the system's trails (world space); `scratch` is reused.
/// Returns the number of vertices.
pub fn build_trail_mesh(
    cx: &TrailDrawContext,
    particles: &[Particle],
    trails: &ParticleTrails,
    scratch: &mut Vec<RibbonPoint>,
    out: &mut RibbonBuffers,
) -> usize {
    out.clear();
    let tr = &cx.ps.trails;
    if !tr.enabled {
        return 0;
    }
    let facing = RibbonFacing::Camera(cx.eye);
    let texture = cx.texture_mode();
    let width_at = |t: f32, seed: u32| tr.width_over_trail.evaluate(t, hash01(seed, SALT_TRAIL_WIDTH)).max(0.0);
    let color_at = |t: f32, seed: u32| cx.luts.trail_color_over_trail.sample(t, hash01(seed, SALT_TRAIL_COLOR));
    match tr.mode {
        TrailMode::Particles => {
            let Some(space) = trails.tracking else { return 0 };
            let to_world = match space {
                TrailSpace::Simulation => cx.sim_to_world,
                TrailSpace::World => Affine3A::IDENTITY,
            };
            let (live, orphans) = trails.trails();
            for (p, t) in particles.iter().zip(live) {
                if !t.on || !p.alive() {
                    continue;
                }
                let (base, width) = cx.particle_look(p);
                scratch.clear();
                let head = cx.sim_to_world.transform_point3(p.position);
                scratch.push(RibbonPoint { position: head, width: width * width_at(0.0, p.seed), color: cx.finish(mul_rgba(base, color_at(0.0, p.seed))) });
                push_points(scratch, &t.points, t.life, cx.clock, to_world, |u| {
                    (width * width_at(u, p.seed), cx.finish(mul_rgba(base, color_at(u, p.seed))))
                });
                append_ribbon(scratch, false, facing, texture, out);
            }
            for (k, o) in orphans.iter().enumerate() {
                scratch.clear();
                let seed = k as u32;
                push_points(scratch, &o.trail.points, o.trail.life, cx.clock, to_world, |u| {
                    (o.width * width_at(u, seed), cx.finish(mul_rgba(o.color, color_at(u, seed))))
                });
                append_ribbon(scratch, false, facing, texture, out);
            }
        }
        TrailMode::Ribbon => {
            scratch.clear();
            let ratio = tr.ratio.clamp(0.0, 1.0);
            let members = particles.iter().filter(|p| p.alive() && hash01(p.seed, SALT_TRAIL) < ratio);
            let n = members.clone().count();
            if n < 2 {
                return 0;
            }
            for (i, p) in members.enumerate() {
                let u = i as f32 / (n - 1) as f32;
                let (base, width) = cx.particle_look(p);
                scratch.push(RibbonPoint {
                    position: cx.sim_to_world.transform_point3(p.position),
                    width: width * width_at(u, 0),
                    color: cx.finish(mul_rgba(base, color_at(u, 0))),
                });
            }
            append_ribbon(scratch, false, facing, texture, out);
        }
    }
    out.positions.len()
}

/// A trail's points, newest first, with their width and colour by age (`look(age 0..1)`).
fn push_points(
    out: &mut Vec<RibbonPoint>,
    points: &VecDeque<TrailVertex>,
    life: f32,
    clock: f32,
    to_world: Affine3A,
    look: impl Fn(f32) -> (f32, LinearRgba),
) {
    let life = life.max(1e-4);
    for v in points.iter().rev() {
        let u = ((clock - v.born) / life).clamp(0.0, 1.0);
        let (width, color) = look(u);
        let position = to_world.transform_point3(v.position);
        // The newest point on top of the head is not doubled.
        if out.last().is_some_and(|last| last.position.distance_squared(position) < 1e-10) {
            continue;
        }
        out.push(RibbonPoint { position, width, color });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::MinMaxCurve;
    use crate::particles::sim::{ParticleAction, ParticleSim, StepContext};

    fn trail_system() -> ParticleSystem {
        let mut ps = ParticleSystem::default();
        ps.main.random_seed = 3;
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.shape.enabled = false;
        ps.main.start_speed = MinMaxCurve::Constant(1.0);
        ps.main.start_lifetime = MinMaxCurve::Constant(10.0);
        ps.trails.enabled = true;
        ps.trails.minimum_vertex_distance = 0.25;
        ps
    }

    #[test]
    fn trail_points_are_spaced_by_the_minimum_vertex_distance() {
        let ps = trail_system();
        let mut sim = ParticleSim::new(&ps, 1);
        sim.apply(&ps, ParticleAction::Play);
        sim.apply(&ps, ParticleAction::Emit(1));
        let cx = StepContext::at_origin(&ps);
        // 1 unit/s for 2 s in steps of 0.05: 2 units of path.
        for _ in 0..40 {
            sim.step(&ps, &cx, 0.05);
            sim.finish(&ps);
        }
        let (live, _) = sim.trails().trails();
        assert_eq!(live.len(), 1);
        let pts: Vec<Vec3> = live[0].points.iter().map(|v| v.position).collect();
        assert!((6..=9).contains(&pts.len()), "about 1.95 / 0.25 points: {}", pts.len());
        for w in pts.windows(2) {
            let d = w[0].distance(w[1]);
            assert!((0.25 - 1e-4..0.25 + 0.05 + 1e-4).contains(&d), "spacing {d}");
        }
        // The mesh: two vertices per point, head included.
        let mut out = RibbonBuffers::default();
        let draw = TrailDrawContext { ps: &ps, luts: sim.luts(), sim_to_world: sim.sim_to_world(), clock: sim.clock(), eye: Vec3::new(0.0, 0.0, 10.0) };
        let n = build_trail_mesh(&draw, sim.particles(), sim.trails(), &mut Vec::new(), &mut out);
        assert!(n >= pts.len() * 2, "{n}");
        assert!(out.indices.iter().all(|i| (*i as usize) < out.positions.len()));
    }

    #[test]
    fn trail_points_age_out_and_follow_the_ratio_and_the_particle() {
        let mut ps = trail_system();
        ps.trails.lifetime = MinMaxCurve::Constant(0.05); // 0.5 s of a 10 s life
        let mut sim = ParticleSim::new(&ps, 2);
        sim.apply(&ps, ParticleAction::Emit(1));
        let cx = StepContext::at_origin(&ps);
        for _ in 0..40 {
            sim.step(&ps, &cx, 0.05);
            sim.finish(&ps);
        }
        let pts = &sim.trails().trails().0[0].points;
        assert!(pts.iter().all(|v| sim.clock() - v.born < 0.5 + 1e-4), "only the last half second");
        // Ratio 0: no trails at all.
        ps.trails.ratio = 0.0;
        let mut sim = ParticleSim::new(&ps, 2);
        sim.apply(&ps, ParticleAction::Emit(5));
        sim.step(&ps, &cx, 0.05);
        assert!(sim.trails().trails().0.iter().all(|t| !t.on && t.points.is_empty()));
        // A dead particle's trail goes with it, unless Die with Particles is off.
        let mut ps = trail_system();
        ps.main.start_lifetime = MinMaxCurve::Constant(0.5);
        ps.trails.lifetime = MinMaxCurve::Constant(2.0); // points live 1 s
        ps.trails.die_with_particles = false;
        let mut sim = ParticleSim::new(&ps, 4);
        sim.apply(&ps, ParticleAction::Emit(1));
        for _ in 0..12 {
            sim.step(&ps, &cx, 0.05);
            sim.finish(&ps);
        }
        assert_eq!(sim.alive(), 0);
        assert_eq!(sim.trails().trails().1.len(), 1, "the trail fades on its own");
        for _ in 0..20 {
            sim.step(&ps, &cx, 0.05);
            sim.finish(&ps);
        }
        assert!(sim.trails().trails().1.is_empty(), "and goes once its points aged out");
    }

    #[test]
    fn ribbon_mode_connects_the_particles() {
        let mut ps = trail_system();
        ps.trails.mode = TrailMode::Ribbon;
        let mut sim = ParticleSim::new(&ps, 5);
        sim.apply(&ps, ParticleAction::Emit(4));
        sim.step(&ps, &StepContext::at_origin(&ps), 0.05);
        let draw = TrailDrawContext { ps: &ps, luts: sim.luts(), sim_to_world: sim.sim_to_world(), clock: sim.clock(), eye: Vec3::new(0.0, 0.0, 10.0) };
        let mut out = RibbonBuffers::default();
        assert_eq!(build_trail_mesh(&draw, sim.particles(), sim.trails(), &mut Vec::new(), &mut out), 8, "two vertices per particle");
        assert!(sim.trails().tracking().is_none(), "ribbons keep no points");
    }
}
