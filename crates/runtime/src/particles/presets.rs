//! GameObject ▸ Effects ▸ Particle System and ready-made effects (Effects ▸
//! Particle Presets ▸ Fire, Smoke, Sparks, Explosion, Muzzle Flash, Dust
//! Impact, Magic Swirl), also `editor.spawn {kind: 'particle_fire'}`.
//! Each preset is a plain [`ParticleSystem`] value ([`preset`]), so Rust
//! games can use them too.

use bevy::prelude::*;

use super::modules::*;
use crate::create_menu::{CreateMenuAppExt, CreateMenuItem};
use crate::curves::{AnimCurve, Gradient, MinMaxCurve, MinMaxGradient};

/// The presets: (kind for `editor.spawn`, name).
pub const PRESETS: &[(&str, &str)] = &[
    ("particle_system", "Particle System"),
    ("particle_fire", "Fire"),
    ("particle_smoke", "Smoke"),
    ("particle_sparks", "Sparks"),
    ("particle_explosion", "Explosion"),
    ("particle_muzzle_flash", "Muzzle Flash"),
    ("particle_dust_impact", "Dust Impact"),
    ("particle_magic_swirl", "Magic Swirl"),
];

/// A preset's system by its kind (see [`PRESETS`]); the Explosion's sparks
/// child is [`explosion_sparks`].
pub fn preset(kind: &str) -> Option<ParticleSystem> {
    Some(match kind {
        "particle_system" => ParticleSystem::default(),
        "particle_fire" => fire(),
        "particle_smoke" => smoke(),
        "particle_sparks" => sparks(),
        "particle_explosion" => explosion(),
        "particle_muzzle_flash" => muzzle_flash(),
        "particle_dust_impact" => dust_impact(),
        "particle_magic_swirl" => magic_swirl(),
        _ => return None,
    })
}

pub(crate) fn build(app: &mut App) {
    let item = |label: &'static str, kind: &'static str, spawn: crate::create_menu::SpawnFn| CreateMenuItem { menu: "Effects", label, kind, spawn };
    app.add_create_menu_item(item("Particle System", "particle_system", spawn_default))
        .add_create_menu_item(item("Particle Presets/Fire", "particle_fire", spawn_fire))
        .add_create_menu_item(item("Particle Presets/Smoke", "particle_smoke", spawn_smoke))
        .add_create_menu_item(item("Particle Presets/Sparks", "particle_sparks", spawn_sparks))
        .add_create_menu_item(item("Particle Presets/Explosion", "particle_explosion", spawn_explosion))
        .add_create_menu_item(item("Particle Presets/Muzzle Flash", "particle_muzzle_flash", spawn_muzzle_flash))
        .add_create_menu_item(item("Particle Presets/Dust Impact", "particle_dust_impact", spawn_dust_impact))
        .add_create_menu_item(item("Particle Presets/Magic Swirl", "particle_magic_swirl", spawn_magic_swirl));
}

/// A new effect object at the origin of the selected (or right-clicked)
/// object, as its child (Unity's GameObject menu does the same).
fn spawn_system(world: &mut World, context: Option<Entity>, name: &str, ps: ParticleSystem) -> Entity {
    let e = world.spawn((Name::new(name.to_string()), Transform::default(), Visibility::default(), ps)).id();
    if let Some(parent) = context.filter(|c| world.get_entity(*c).is_ok()) {
        world.entity_mut(e).insert(ChildOf(parent));
    }
    e
}

fn spawn_default(world: &mut World, context: Option<Entity>) -> Entity {
    spawn_system(world, context, "Particle System", ParticleSystem::default())
}
fn spawn_fire(world: &mut World, context: Option<Entity>) -> Entity {
    spawn_system(world, context, "Fire", fire())
}
fn spawn_smoke(world: &mut World, context: Option<Entity>) -> Entity {
    spawn_system(world, context, "Smoke", smoke())
}
fn spawn_sparks(world: &mut World, context: Option<Entity>) -> Entity {
    spawn_system(world, context, "Sparks", sparks())
}
fn spawn_explosion(world: &mut World, context: Option<Entity>) -> Entity {
    let e = spawn_system(world, context, "Explosion", explosion());
    world.spawn((Name::new("Explosion Sparks"), Transform::default(), Visibility::default(), explosion_sparks(), ChildOf(e)));
    e
}
fn spawn_muzzle_flash(world: &mut World, context: Option<Entity>) -> Entity {
    spawn_system(world, context, "Muzzle Flash", muzzle_flash())
}
fn spawn_dust_impact(world: &mut World, context: Option<Entity>) -> Entity {
    spawn_system(world, context, "Dust Impact", dust_impact())
}
fn spawn_magic_swirl(world: &mut World, context: Option<Entity>) -> Entity {
    spawn_system(world, context, "Magic Swirl", magic_swirl())
}

fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color::srgb(r, g, b)
}

/// A curve through (time, value) points.
fn curve(points: &[(f32, f32)]) -> MinMaxCurve {
    let mut c = AnimCurve::from_points(points);
    c.set_smooth_tangents();
    MinMaxCurve::curve(1.0, c)
}

fn burst(count: f32) -> Burst {
    Burst { time: 0.0, count: MinMaxCurve::Constant(count), cycles: 1, interval: 0.01, probability: 1.0 }
}

/// A campfire: rising, flickering, fading from yellow to dark red.
pub fn fire() -> ParticleSystem {
    let mut ps = ParticleSystem::default();
    ps.main.start_lifetime = MinMaxCurve::between(0.6, 1.1);
    ps.main.start_speed = MinMaxCurve::between(0.8, 1.6);
    ps.main.start_size = MinMaxCurve::between(0.4, 0.75);
    ps.main.start_rotation = MinMaxCurve::between(0.0, 360.0);
    ps.main.simulation_space = SimulationSpace::World;
    ps.emission.rate_over_time = MinMaxCurve::Constant(45.0);
    ps.shape.angle = 8.0;
    ps.shape.radius = 0.3;
    ps.force_over_lifetime.enabled = true;
    ps.force_over_lifetime.force = MinMaxCurve3::constant(Vec3::new(0.0, 1.2, 0.0));
    ps.force_over_lifetime.space = SimulationSpace::World;
    ps.color_over_lifetime.enabled = true;
    ps.color_over_lifetime.color = MinMaxGradient::Gradient(Gradient::new(
        &[(0.0, rgb(1.0, 0.95, 0.6)), (0.35, rgb(1.0, 0.55, 0.12)), (1.0, rgb(0.6, 0.08, 0.02))],
        &[(0.0, 0.0), (0.1, 1.0), (0.6, 0.8), (1.0, 0.0)],
    ));
    ps.size_over_lifetime.enabled = true;
    ps.size_over_lifetime.size = curve(&[(0.0, 1.0), (1.0, 0.25)]);
    ps.rotation_over_lifetime.enabled = true;
    ps.rotation_over_lifetime.angular_velocity = MinMaxCurve::between(-90.0, 90.0);
    ps.noise.enabled = true;
    ps.noise.strength = MinMaxCurve::Constant(0.4);
    ps.noise.frequency = 1.5;
    ps.noise.scroll_speed = MinMaxCurve::Constant(1.0);
    ps.renderer.blend = ParticleBlend::Additive;
    ps.renderer.intensity = 2.0;
    ps
}

/// Slow grey smoke that rises, grows and fades.
pub fn smoke() -> ParticleSystem {
    let mut ps = ParticleSystem::default();
    ps.main.start_lifetime = MinMaxCurve::between(3.0, 5.0);
    ps.main.start_speed = MinMaxCurve::between(0.4, 0.9);
    ps.main.start_size = MinMaxCurve::between(0.8, 1.4);
    ps.main.start_rotation = MinMaxCurve::between(0.0, 360.0);
    ps.main.start_color = MinMaxGradient::RandomBetweenTwoColors { min: rgb(0.35, 0.35, 0.37), max: rgb(0.6, 0.6, 0.62) };
    ps.main.simulation_space = SimulationSpace::World;
    ps.emission.rate_over_time = MinMaxCurve::Constant(8.0);
    ps.shape.angle = 15.0;
    ps.shape.radius = 0.4;
    ps.force_over_lifetime.enabled = true;
    ps.force_over_lifetime.force = MinMaxCurve3::constant(Vec3::new(0.15, 0.3, 0.0));
    ps.force_over_lifetime.space = SimulationSpace::World;
    ps.color_over_lifetime.enabled = true;
    ps.color_over_lifetime.color =
        MinMaxGradient::Gradient(Gradient::new(&[(0.0, Color::WHITE), (1.0, Color::WHITE)], &[(0.0, 0.0), (0.15, 0.55), (1.0, 0.0)]));
    ps.size_over_lifetime.enabled = true;
    ps.size_over_lifetime.size = curve(&[(0.0, 0.5), (1.0, 2.0)]);
    ps.rotation_over_lifetime.enabled = true;
    ps.rotation_over_lifetime.angular_velocity = MinMaxCurve::between(-20.0, 20.0);
    ps.noise.enabled = true;
    ps.noise.strength = MinMaxCurve::Constant(0.25);
    ps.noise.frequency = 0.6;
    ps.renderer.blend = ParticleBlend::Alpha;
    ps.renderer.sort_mode = SortMode::ByDistance;
    ps
}

/// Bright sparks bursting every second, falling, stretched along their flight.
pub fn sparks() -> ParticleSystem {
    let mut ps = ParticleSystem::default();
    ps.main.duration = 1.0;
    ps.main.start_lifetime = MinMaxCurve::between(0.4, 0.9);
    ps.main.start_speed = MinMaxCurve::between(4.0, 8.0);
    ps.main.start_size = MinMaxCurve::between(0.04, 0.08);
    ps.main.start_color = MinMaxGradient::RandomBetweenTwoColors { min: rgb(1.0, 0.55, 0.15), max: rgb(1.0, 0.9, 0.5) };
    ps.main.gravity_modifier = MinMaxCurve::Constant(1.0);
    ps.main.simulation_space = SimulationSpace::World;
    ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
    ps.emission.bursts = vec![Burst { time: 0.0, count: MinMaxCurve::between(20.0, 40.0), cycles: 1, interval: 0.01, probability: 1.0 }];
    ps.shape.shape = ParticleShape::Hemisphere;
    ps.shape.radius = 0.05;
    ps.limit_velocity_over_lifetime.enabled = true;
    ps.limit_velocity_over_lifetime.speed = MinMaxCurve::Constant(20.0);
    ps.limit_velocity_over_lifetime.drag = MinMaxCurve::Constant(0.6);
    ps.color_over_lifetime.enabled = true;
    ps.color_over_lifetime.color = MinMaxGradient::Gradient(Gradient::new(&[(0.0, Color::WHITE), (1.0, rgb(1.0, 0.3, 0.1))], &[(0.0, 1.0), (0.7, 1.0), (1.0, 0.0)]));
    ps.renderer.render_mode = RenderMode::StretchedBillboard;
    ps.renderer.length_scale = 1.0;
    ps.renderer.speed_scale = 0.04;
    ps.renderer.blend = ParticleBlend::Additive;
    ps.renderer.intensity = 3.0;
    ps
}

/// A fireball: one burst that swells, glows and fades (its child adds sparks).
pub fn explosion() -> ParticleSystem {
    let mut ps = ParticleSystem::default();
    ps.main.duration = 1.5;
    ps.main.looping = true;
    ps.main.start_lifetime = MinMaxCurve::between(0.5, 1.1);
    ps.main.start_speed = MinMaxCurve::between(2.0, 6.0);
    ps.main.start_size = MinMaxCurve::between(0.8, 1.6);
    ps.main.start_rotation = MinMaxCurve::between(0.0, 360.0);
    ps.main.simulation_space = SimulationSpace::World;
    ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
    ps.emission.bursts = vec![burst(50.0)];
    ps.shape.shape = ParticleShape::Sphere;
    ps.shape.radius = 0.3;
    ps.limit_velocity_over_lifetime.enabled = true;
    ps.limit_velocity_over_lifetime.speed = MinMaxCurve::Constant(20.0);
    ps.limit_velocity_over_lifetime.drag = MinMaxCurve::Constant(4.0);
    ps.color_over_lifetime.enabled = true;
    ps.color_over_lifetime.color = MinMaxGradient::Gradient(Gradient::new(
        &[(0.0, rgb(1.0, 0.95, 0.75)), (0.25, rgb(1.0, 0.6, 0.15)), (0.6, rgb(0.6, 0.12, 0.03)), (1.0, rgb(0.15, 0.12, 0.1))],
        &[(0.0, 1.0), (0.5, 0.8), (1.0, 0.0)],
    ));
    ps.size_over_lifetime.enabled = true;
    ps.size_over_lifetime.size = curve(&[(0.0, 0.5), (0.3, 1.0), (1.0, 1.4)]);
    ps.rotation_over_lifetime.enabled = true;
    ps.rotation_over_lifetime.angular_velocity = MinMaxCurve::between(-45.0, 45.0);
    ps.renderer.blend = ParticleBlend::Additive;
    ps.renderer.intensity = 2.5;
    ps
}

/// The Explosion's child: sparks flying out with it.
pub fn explosion_sparks() -> ParticleSystem {
    let mut ps = sparks();
    ps.main.duration = 1.5;
    ps.main.start_speed = MinMaxCurve::between(6.0, 12.0);
    ps.emission.bursts = vec![burst(30.0)];
    ps.shape.shape = ParticleShape::Sphere;
    ps.shape.radius = 0.2;
    ps
}

/// A short flash at a gun's muzzle: plays once when told (`particles_play()`
/// or `particles_emit(6)` in a script), along the object's +Y.
pub fn muzzle_flash() -> ParticleSystem {
    let mut ps = ParticleSystem::default();
    ps.main.duration = 0.1;
    ps.main.looping = false;
    ps.main.play_on_awake = false;
    ps.main.start_lifetime = MinMaxCurve::between(0.05, 0.1);
    ps.main.start_speed = MinMaxCurve::between(1.5, 3.0);
    ps.main.start_size = MinMaxCurve::between(0.2, 0.35);
    ps.main.start_rotation = MinMaxCurve::between(0.0, 360.0);
    ps.main.start_color = MinMaxGradient::RandomBetweenTwoColors { min: rgb(1.0, 0.75, 0.35), max: rgb(1.0, 0.95, 0.7) };
    ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
    ps.emission.bursts = vec![burst(6.0)];
    ps.shape.angle = 15.0;
    ps.shape.radius = 0.02;
    ps.size_over_lifetime.enabled = true;
    ps.size_over_lifetime.size = curve(&[(0.0, 1.0), (1.0, 0.3)]);
    ps.renderer.blend = ParticleBlend::Additive;
    ps.renderer.intensity = 4.0;
    ps
}

/// A puff of dust where something lands or hits the ground.
pub fn dust_impact() -> ParticleSystem {
    let mut ps = ParticleSystem::default();
    ps.main.duration = 1.0;
    ps.main.looping = true;
    ps.main.start_lifetime = MinMaxCurve::between(0.6, 1.2);
    ps.main.start_speed = MinMaxCurve::between(1.0, 3.0);
    ps.main.start_size = MinMaxCurve::between(0.3, 0.6);
    ps.main.start_rotation = MinMaxCurve::between(0.0, 360.0);
    ps.main.start_color = MinMaxGradient::RandomBetweenTwoColors { min: rgb(0.55, 0.47, 0.38), max: rgb(0.72, 0.65, 0.55) };
    ps.main.gravity_modifier = MinMaxCurve::Constant(0.2);
    ps.main.simulation_space = SimulationSpace::World;
    ps.emission.rate_over_time = MinMaxCurve::Constant(0.0);
    ps.emission.bursts = vec![burst(25.0)];
    ps.shape.shape = ParticleShape::Hemisphere;
    ps.shape.radius = 0.2;
    ps.limit_velocity_over_lifetime.enabled = true;
    ps.limit_velocity_over_lifetime.speed = MinMaxCurve::Constant(10.0);
    ps.limit_velocity_over_lifetime.drag = MinMaxCurve::Constant(4.0);
    ps.color_over_lifetime.enabled = true;
    ps.color_over_lifetime.color =
        MinMaxGradient::Gradient(Gradient::new(&[(0.0, Color::WHITE), (1.0, Color::WHITE)], &[(0.0, 0.8), (0.4, 0.6), (1.0, 0.0)]));
    ps.size_over_lifetime.enabled = true;
    ps.size_over_lifetime.size = curve(&[(0.0, 0.6), (1.0, 1.4)]);
    ps.renderer.blend = ParticleBlend::Alpha;
    ps.renderer.sort_mode = SortMode::ByDistance;
    ps
}

/// Glowing motes circling upwards.
pub fn magic_swirl() -> ParticleSystem {
    let mut ps = ParticleSystem::default();
    ps.main.start_lifetime = MinMaxCurve::between(1.5, 2.0);
    ps.main.start_speed = MinMaxCurve::Constant(0.2);
    ps.main.start_size = MinMaxCurve::between(0.06, 0.14);
    ps.main.start_color = MinMaxGradient::RandomBetweenTwoColors { min: rgb(0.3, 0.8, 1.0), max: rgb(0.9, 0.4, 1.0) };
    ps.emission.rate_over_time = MinMaxCurve::Constant(60.0);
    ps.shape.shape = ParticleShape::Circle;
    ps.shape.radius = 1.0;
    ps.shape.radius_thickness = 0.0;
    ps.velocity_over_lifetime.enabled = true;
    ps.velocity_over_lifetime.linear = MinMaxCurve3::constant(Vec3::new(0.0, 0.6, 0.0));
    ps.velocity_over_lifetime.orbital = MinMaxCurve3::constant(Vec3::new(0.0, 180.0, 0.0));
    ps.velocity_over_lifetime.radial = MinMaxCurve::Constant(-0.2);
    ps.color_over_lifetime.enabled = true;
    ps.color_over_lifetime.color =
        MinMaxGradient::Gradient(Gradient::new(&[(0.0, Color::WHITE), (1.0, Color::WHITE)], &[(0.0, 0.0), (0.2, 1.0), (0.8, 1.0), (1.0, 0.0)]));
    ps.noise.enabled = true;
    ps.noise.strength = MinMaxCurve::Constant(0.3);
    ps.noise.frequency = 1.0;
    ps.renderer.blend = ParticleBlend::Additive;
    ps.renderer.intensity = 3.0;
    ps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::particles::sim::{ParticleAction, ParticleSim, StepContext};

    #[test]
    fn every_preset_makes_particles() {
        for (kind, _) in PRESETS {
            let ps = preset(kind).unwrap();
            let mut sim = ParticleSim::new(&ps, 1);
            sim.apply(&ps, ParticleAction::Play);
            let cx = StepContext::at_origin(&ps);
            let mut most = 0;
            for _ in 0..60 {
                sim.step(&ps, &cx, 1.0 / 30.0);
                sim.finish(&ps);
                most = most.max(sim.alive());
            }
            assert!(most > 0, "{kind} made no particles");
        }
        assert!(preset("particle_nope").is_none());
        let ps = explosion_sparks();
        let mut sim = ParticleSim::new(&ps, 2);
        sim.apply(&ps, ParticleAction::Play);
        sim.step(&ps, &StepContext::at_origin(&ps), 0.02);
        assert_eq!(sim.alive(), 30, "the Explosion's sparks burst at once");
    }
}
