//! The Lights module: which particles carry a point light this frame and
//! how each looks ([`particle_lights`], pure), and the pool of point-light
//! entities that shows them (hidden helper entities under the system's
//! render entity: never saved, despawned with it). The pool only grows, up
//! to Maximum Lights; lights not needed this frame are hidden.

use bevy::prelude::*;

use super::modules::*;
use super::sim::{ParticleSim, SALT_LIGHT, appearance, hash01};
use crate::components::EditorOnly;
use crate::curves::mul_rgba;

/// One particle's light this frame (world space).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParticleLightSlot {
    pub position: Vec3,
    pub color: LinearRgba,
    /// Lumens.
    pub intensity: f32,
    pub range: f32,
}

/// Marks a pooled point light of a particle system (runtime only).
#[derive(Component, Clone, Copy, Debug)]
pub struct ParticleLight {
    /// The particle system's object.
    pub emitter: Entity,
}

/// The lights a system shows now (at most Maximum Lights, oldest particles first).
pub fn particle_lights(sim: &ParticleSim, ps: &ParticleSystem, out: &mut Vec<ParticleLightSlot>) {
    out.clear();
    let l = &ps.lights;
    if !l.enabled {
        return;
    }
    let max = l.max_lights as usize;
    let ratio = l.ratio.clamp(0.0, 1.0);
    let s2w = sim.sim_to_world();
    let template = l.light_color.to_linear();
    for (i, p) in sim.particles().iter().enumerate() {
        if out.len() >= max {
            break;
        }
        if !p.alive() {
            continue;
        }
        let chosen = if l.random_distribution {
            hash01(p.seed, SALT_LIGHT) < ratio
        } else {
            // Evenly: every 1 / ratio-th particle.
            ((i + 1) as f32 * ratio).floor() > (i as f32 * ratio).floor()
        };
        if !chosen {
            continue;
        }
        let (color, size) = appearance(p, ps, sim.luts());
        let t = p.life_t();
        let c = if l.use_particle_color { mul_rgba(template, color) } else { template };
        let mut intensity = l.light_intensity.max(0.0) * l.intensity_multiplier.evaluate(t, hash01(p.seed, SALT_LIGHT + 1)).max(0.0);
        if l.alpha_affects_intensity {
            intensity *= color.alpha.clamp(0.0, 1.0);
        }
        let mut range = l.light_range.max(0.0) * l.range_multiplier.evaluate(t, hash01(p.seed, SALT_LIGHT + 2)).max(0.0);
        if l.size_affects_range {
            range *= size.x.max(size.y);
        }
        out.push(ParticleLightSlot { position: s2w.transform_point3(p.position), color: c.with_alpha(1.0), intensity, range });
    }
}

/// A pooled light showing `slot`.
fn light_for(slot: &ParticleLightSlot, shadows: bool) -> PointLight {
    PointLight {
        color: Color::LinearRgba(slot.color),
        intensity: slot.intensity,
        range: slot.range,
        shadow_maps_enabled: shadows,
        ..default()
    }
}

/// Spawn a pooled light under `parent` (the system's render entity).
pub(crate) fn spawn_light(commands: &mut Commands, parent: Entity, emitter: Entity, slot: &ParticleLightSlot, shadows: bool) -> Entity {
    commands
        .spawn((
            Name::new("Particle Light"),
            light_for(slot, shadows),
            Transform::from_translation(slot.position),
            // (Transforms were propagated this frame already: placed now, not a frame late.)
            GlobalTransform::from_translation(slot.position),
            Visibility::Visible,
            EditorOnly,
            ParticleLight { emitter },
            ChildOf(parent),
        ))
        .id()
}

/// Show `slot` on an existing pooled light.
pub(crate) fn show_light(light: &mut PointLight, transform: &mut Transform, visibility: &mut Visibility, slot: &ParticleLightSlot, shadows: bool) {
    *light = light_for(slot, shadows);
    transform.translation = slot.position;
    if *visibility != Visibility::Visible {
        *visibility = Visibility::Visible;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::MinMaxCurve;
    use crate::particles::sim::{ParticleAction, StepContext};

    fn lit(count: u32) -> (ParticleSystem, ParticleSim) {
        let mut ps = ParticleSystem::default();
        ps.main.random_seed = 1;
        ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
        ps.lights.enabled = true;
        let mut sim = ParticleSim::new(&ps, 1);
        sim.apply(&ps, ParticleAction::Emit(count));
        sim.step(&ps, &StepContext::at_origin(&ps), 0.016);
        (ps, sim)
    }

    #[test]
    fn lights_are_capped_at_maximum_lights() {
        let (mut ps, sim) = lit(50);
        let mut out = Vec::new();
        particle_lights(&sim, &ps, &mut out);
        assert_eq!(out.len(), 20, "the default cap");
        ps.lights.max_lights = 5;
        particle_lights(&sim, &ps, &mut out);
        assert_eq!(out.len(), 5);
        ps.lights.enabled = false;
        particle_lights(&sim, &ps, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn the_ratio_picks_a_share_of_the_particles() {
        let (mut ps, sim) = lit(40);
        ps.lights.max_lights = 100;
        ps.lights.ratio = 0.25;
        ps.lights.random_distribution = false;
        let mut out = Vec::new();
        particle_lights(&sim, &ps, &mut out);
        assert_eq!(out.len(), 10, "every fourth particle");
        ps.lights.random_distribution = true;
        particle_lights(&sim, &ps, &mut out);
        assert!((3..=20).contains(&out.len()), "about a quarter: {}", out.len());
        // Template and particle colour; alpha and size settings.
        ps.lights.ratio = 1.0;
        ps.lights.light_color = Color::linear_rgb(1.0, 0.5, 0.0);
        ps.lights.size_affects_range = true;
        particle_lights(&sim, &ps, &mut out);
        let s = out[0];
        assert!((s.color.green - 0.5).abs() < 1e-5 && s.color.alpha == 1.0, "{:?}", s.color);
        assert!((s.range - 3.0).abs() < 1e-4, "size 1 times range 3: {}", s.range);
        assert!((s.intensity - 50_000.0).abs() < 1.0);
    }
}
