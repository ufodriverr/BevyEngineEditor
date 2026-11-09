//! Particles in the gameplay library: the old [`ParticleEmitter`] (kept so
//! older scenes and prefabs load: it turns into a
//! [`ParticleSystem`](editor_runtime::particles::ParticleSystem) as soon as
//! it is added), the scripts' `burst` / `set_emitting` events, and
//! GameObject ▸ Effects ▸ Trail / Line. The particle system itself lives in
//! the runtime (`editor_runtime::particles`, so the editor and scripts reach
//! it too).

use bevy::prelude::*;
use editor_runtime::curves::{AnimCurve, Gradient, MinMaxCurve, MinMaxGradient};
use editor_runtime::particles::{
    Burst, ParticleAction, ParticleBlend, ParticleControl, ParticleShape, ParticleSystem, SimulationSpace,
};
use editor_scripting::ScriptEvent;

use crate::{GameplaySystems, event_f32, event_target};

/// The first particle emitter (before the Particle System). Scenes and
/// prefabs that still have one load as before: it becomes the equivalent
/// [`ParticleSystem`] when it is added (saving writes the new component).
/// Not offered in Add Component any more.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct ParticleEmitter {
    /// Continuous emission on/off (bursts still work when off).
    pub emitting: bool,
    /// Particles per second.
    pub rate: f32,
    /// Particles emitted at once when the emitter starts.
    pub burst_on_start: u32,
    /// Upper limit of live particles.
    pub max_particles: u32,
    /// Seconds a particle lives.
    pub lifetime: f32,
    /// Random variation of the lifetime, 0..1 (0.2 = ±20%).
    pub lifetime_random: f32,
    /// Start speed (units/second).
    pub speed: f32,
    /// Random variation of the speed, 0..1.
    pub speed_random: f32,
    /// Half-angle of the emission cone around local +Y, in degrees (180 = all directions).
    pub spread_degrees: f32,
    /// Acceleration (world space), e.g. (0, -9.8, 0); use +Y for rising smoke.
    pub gravity: Vec3,
    /// Air resistance: velocity loses this fraction per second.
    pub drag: f32,
    /// Size (world units) at birth and at death.
    pub start_size: f32,
    pub end_size: f32,
    /// Colour at birth and at death (alpha fades too).
    pub start_color: Color,
    pub end_color: Color,
    /// Brightness multiplier; > 1 makes particles glow with bloom.
    pub intensity: f32,
    /// Where particles are born.
    pub shape: EmitterShape,
    pub blend: EmitterBlend,
    /// Also run while editing (the Particle System previews while selected instead).
    pub preview: bool,
}

impl Default for ParticleEmitter {
    fn default() -> Self {
        Self {
            emitting: true,
            rate: 50.0,
            burst_on_start: 0,
            max_particles: 1000,
            lifetime: 1.5,
            lifetime_random: 0.2,
            speed: 3.0,
            speed_random: 0.3,
            spread_degrees: 25.0,
            gravity: Vec3::new(0.0, -2.0, 0.0),
            drag: 0.0,
            start_size: 0.15,
            end_size: 0.02,
            start_color: Color::srgb(1.0, 0.75, 0.3),
            end_color: Color::srgba(1.0, 0.2, 0.05, 0.0),
            intensity: 1.0,
            shape: EmitterShape::Point,
            blend: EmitterBlend::Additive,
            preview: false,
        }
    }
}

/// Where the old emitter's particles are born.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum EmitterShape {
    /// From the entity's origin.
    Point,
    /// Anywhere inside a sphere around the origin.
    Sphere { radius: f32 },
    /// Anywhere inside a box (full size, local axes).
    Box { size: Vec3 },
    /// On a horizontal disc (local XZ plane), e.g. a ring of fire.
    Disc { radius: f32 },
}

impl Default for EmitterShape {
    fn default() -> Self {
        EmitterShape::Point
    }
}

/// The old emitter's blending.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum EmitterBlend {
    #[default]
    Additive,
    Alpha,
}

impl ParticleEmitter {
    /// The Particle System that looks and behaves like this emitter: world
    /// space, gravity as Force over Lifetime, drag as Limit Velocity, the
    /// start / end size and colour as Size / Color over Lifetime.
    pub fn to_particle_system(&self) -> ParticleSystem {
        let mut ps = ParticleSystem::default();
        let varied = |v: f32, r: f32| {
            let r = r.clamp(0.0, 1.0);
            if r <= 0.0 { MinMaxCurve::Constant(v) } else { MinMaxCurve::between(v * (1.0 - r), v * (1.0 + r)) }
        };
        ps.main.start_lifetime = varied(self.lifetime.max(0.01), self.lifetime_random);
        ps.main.start_speed = varied(self.speed, self.speed_random);
        let biggest = self.start_size.max(self.end_size).max(0.0);
        ps.main.start_size = MinMaxCurve::Constant(biggest);
        ps.main.simulation_space = SimulationSpace::World;
        ps.main.max_particles = self.max_particles;
        ps.emission.rate_over_time = MinMaxCurve::Constant(if self.emitting { self.rate.max(0.0) } else { 0.0 });
        if self.burst_on_start > 0 {
            ps.emission.bursts =
                vec![Burst { time: 0.0, count: MinMaxCurve::Constant(self.burst_on_start as f32), cycles: 1, interval: 0.01, probability: 1.0 }];
        }
        // The old directions: a cone of `spread_degrees` around +Y from every shape.
        let spread = self.spread_degrees.clamp(0.0, 180.0);
        match self.shape {
            EmitterShape::Point if spread <= 90.0 => {
                ps.shape.shape = ParticleShape::Cone;
                ps.shape.angle = spread;
                ps.shape.radius = 0.0;
            }
            EmitterShape::Point => {
                ps.shape.shape = ParticleShape::Sphere;
                ps.shape.radius = 0.0;
            }
            EmitterShape::Disc { radius } => {
                ps.shape.shape = ParticleShape::Cone;
                ps.shape.angle = spread.min(90.0);
                ps.shape.radius = radius;
            }
            EmitterShape::Sphere { radius } => {
                ps.shape.shape = ParticleShape::Sphere;
                ps.shape.radius = radius;
            }
            EmitterShape::Box { size } => {
                ps.shape.shape = ParticleShape::Box;
                ps.shape.scale = size;
                ps.shape.randomize_direction = spread / 180.0;
            }
        }
        if self.gravity != Vec3::ZERO {
            ps.force_over_lifetime.enabled = true;
            ps.force_over_lifetime.space = SimulationSpace::World;
            ps.force_over_lifetime.force = editor_runtime::particles::MinMaxCurve3::constant(self.gravity);
        }
        if self.drag > 0.0 {
            ps.limit_velocity_over_lifetime.enabled = true;
            ps.limit_velocity_over_lifetime.speed = MinMaxCurve::Constant(1.0e6);
            ps.limit_velocity_over_lifetime.drag = MinMaxCurve::Constant(self.drag);
        }
        if (self.start_size - self.end_size).abs() > 1e-6 && biggest > 0.0 {
            ps.size_over_lifetime.enabled = true;
            ps.size_over_lifetime.size =
                MinMaxCurve::curve(1.0, AnimCurve::linear(0.0, self.start_size.max(0.0) / biggest, 1.0, self.end_size.max(0.0) / biggest));
        }
        if self.start_color != self.end_color {
            ps.color_over_lifetime.enabled = true;
            ps.color_over_lifetime.color = MinMaxGradient::Gradient(Gradient::fade(self.start_color, self.end_color));
        } else {
            ps.main.start_color = MinMaxGradient::Color(self.start_color);
        }
        ps.renderer.blend = match self.blend {
            EmitterBlend::Additive => ParticleBlend::Additive,
            EmitterBlend::Alpha => ParticleBlend::Alpha,
        };
        ps.renderer.intensity = self.intensity;
        ps
    }
}

/// An old emitter was added (a scene or prefab loaded): it becomes a Particle System.
fn convert_old_emitter(ev: On<Add, ParticleEmitter>, q: Query<(&ParticleEmitter, Has<ParticleSystem>)>, mut commands: Commands) {
    let Ok((old, has_new)) = q.get(ev.entity) else { return };
    let mut e = commands.entity(ev.entity);
    if !has_new {
        e.insert(old.to_particle_system());
    }
    e.remove::<ParticleEmitter>();
}

// ---- GameObject > Effects > Trail / Line (Particle System is the runtime's) ----

fn effects_menu(app: &mut App) {
    use editor_runtime::create_menu::{CreateMenuAppExt, CreateMenuItem};
    app.add_create_menu_item(CreateMenuItem { menu: "Effects", label: "Trail", kind: "trail_renderer", spawn: spawn_trail })
        .add_create_menu_item(CreateMenuItem { menu: "Effects", label: "Line", kind: "line_renderer", spawn: spawn_line });
}

/// A new effect object at the origin of the selected (or right-clicked)
/// object, as its child (Unity's GameObject menu does the same).
fn spawn_effect(world: &mut World, context: Option<Entity>, name: &str, bundle: impl Bundle) -> Entity {
    let e = world.spawn((Name::new(name.to_string()), Transform::default(), Visibility::default(), bundle)).id();
    if let Some(parent) = context.filter(|c| world.get_entity(*c).is_ok()) {
        world.entity_mut(e).insert(ChildOf(parent));
    }
    e
}

fn spawn_trail(world: &mut World, context: Option<Entity>) -> Entity {
    spawn_effect(world, context, "Trail", editor_runtime::effects::TrailRenderer::default())
}

fn spawn_line(world: &mut World, context: Option<Entity>) -> Entity {
    // Points relative to the object, so the line sits where the object is.
    let line = editor_runtime::effects::LineRenderer { use_world_space: false, ..default() };
    spawn_effect(world, context, "Line", line)
}

pub(crate) fn build(app: &mut App) {
    effects_menu(app);
    app.add_observer(convert_old_emitter)
        .add_systems(Update, handle_particle_events.in_set(GameplaySystems::ScriptEvents));
}

/// Script events: `emit("burst", #{ target: "Name", count: 50 })`, `emit("set_emitting", #{ target: "Name", on: false })`.
/// The target can also be one entity: `emit("burst", #{ target: this, count: 20 })`.
/// (Scripts can also call `this.particles_emit(20)` and friends directly.)
fn handle_particle_events(
    mut events: MessageReader<ScriptEvent>,
    mut q: Query<(Entity, Option<&Name>, &mut ParticleSystem)>,
    mut controls: MessageWriter<ParticleControl>,
) {
    for ev in events.read() {
        let Some(target) = event_target(&ev.data) else { continue };
        match ev.name.as_str() {
            "burst" => {
                let count = event_f32(&ev.data, "count").unwrap_or(30.0).max(0.0) as u32;
                for (entity, _, _) in q.iter().filter(|(e, n, _)| target.matches(*e, *n)) {
                    controls.write(ParticleControl { entity, action: ParticleAction::Emit(count) });
                }
            }
            "set_emitting" => {
                let on = ev.data.as_object().and_then(|m| m.get("on")).and_then(|v| v.as_bool()).unwrap_or(true);
                for (_, _, mut ps) in q.iter_mut().filter(|(e, n, _)| target.matches(*e, *n)) {
                    ps.emission.enabled = on;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetPath, LoadFromPath, UntypedHandle};
    use bevy::reflect::FromReflect;
    use editor_runtime::particles::{ParticleSim, StepContext};

    struct NoLoads;
    impl LoadFromPath for NoLoads {
        fn load_from_path_erased(&mut self, _: std::any::TypeId, path: AssetPath<'static>) -> UntypedHandle {
            panic!("no asset loads in these tests ({path})")
        }
    }

    #[test]
    fn an_old_emitter_becomes_the_same_particle_system() {
        let old = ParticleEmitter {
            rate: 70.0,
            burst_on_start: 5,
            lifetime: 0.3,
            lifetime_random: 0.3,
            spread_degrees: 180.0,
            gravity: Vec3::new(0.0, 0.5, 0.0),
            start_size: 0.24,
            end_size: 0.0,
            intensity: 2.5,
            ..default()
        };
        let ps = old.to_particle_system();
        assert_eq!(ps.emission.rate_over_time, MinMaxCurve::Constant(70.0));
        assert_eq!(ps.emission.bursts.len(), 1);
        let (lo, hi) = ps.main.start_lifetime.bounds();
        assert!((lo - 0.21).abs() < 1e-5 && (hi - 0.39).abs() < 1e-5, "±30%: {lo} {hi}");
        assert_eq!(ps.shape.shape, ParticleShape::Sphere, "180° of spread: every direction");
        assert!(ps.force_over_lifetime.enabled && ps.size_over_lifetime.enabled && ps.color_over_lifetime.enabled);
        assert_eq!(ps.renderer.blend, ParticleBlend::Additive);
        assert_eq!(ps.renderer.intensity, 2.5);
        // It runs: the burst and the rate make particles.
        let mut sim = ParticleSim::new(&ps, 1);
        sim.apply(&ps, ParticleAction::Play);
        sim.step(&ps, &StepContext::at_origin(&ps), 0.1);
        assert!(sim.alive() >= 5 + 6, "{}", sim.alive());
    }

    #[test]
    fn an_old_scene_still_loads_and_converts() {
        // An emitter as an older scene file has it (arena_brawler's Shot_Ember).
        let ron = r#"(
          emitting: true,
          rate: 70.0,
          burst_on_start: 0,
          max_particles: 300,
          lifetime: 0.3,
          lifetime_random: 0.3,
          speed: 0.3,
          speed_random: 0.5,
          spread_degrees: 180.0,
          gravity: (0.0, 0.5, 0.0),
          drag: 0.0,
          start_size: 0.24,
          end_size: 0.0,
          start_color: Srgba((red: 1.0, green: 0.5, blue: 0.1, alpha: 1.0)),
          end_color: Srgba((red: 1.0, green: 0.15, blue: 0.0, alpha: 0.0)),
          intensity: 2.5,
          shape: Point,
          blend: Additive,
          preview: false,
        )"#;
        let mut app = App::new();
        app.register_type::<ParticleEmitter>();
        let registry = app.world().resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        let reg = registry.get(std::any::TypeId::of::<ParticleEmitter>()).unwrap();
        let mut loader = NoLoads;
        let read = editor_runtime::scene_format::read_value(ron, reg, &registry, &mut loader).expect("reads");
        let old = <ParticleEmitter as FromReflect>::from_reflect(&*read.value).expect("a ParticleEmitter");
        assert_eq!(old.max_particles, 300);
        assert_eq!(old.to_particle_system().main.max_particles, 300);
        drop(registry);
        // Added to an object, it turns into a ParticleSystem.
        app.add_observer(convert_old_emitter);
        let e = app.world_mut().spawn(old).id();
        app.world_mut().flush();
        assert!(app.world().get::<ParticleEmitter>(e).is_none());
        assert_eq!(app.world().get::<ParticleSystem>(e).map(|p| p.main.max_particles), Some(300));
    }
}
