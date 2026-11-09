//! [`ParticleEmitter`]: simple, fast CPU particles.
//!
//! Each emitter simulates its particles in world space on the CPU and draws
//! them as camera-facing quads in **one mesh** (rebuilt each frame, buffers
//! reused) with **one material**: one draw call per emitter, no per-particle
//! entities. A couple of thousand particles cost well under a millisecond.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use editor_runtime::{EditorOnly, SimulationState};
use editor_scripting::ScriptEvent;

use crate::{GameplaySystems, Rng, event_f32, event_target};

/// Emits particles (sparks, smoke, magic, fire…) while the game is playing.
/// Particles leave from the entity along its local +Y axis.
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
    pub blend: ParticleBlend,
    /// Also run while editing, as a preview in the Scene view.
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
            blend: ParticleBlend::Additive,
            preview: false,
        }
    }
}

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

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
pub enum ParticleBlend {
    /// Colours add up (fire, sparks, magic). Order independent.
    #[default]
    Additive,
    /// Normal transparency (smoke, dust). Particles are sorted back to front.
    Alpha,
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
}

/// Runtime state of a [`ParticleEmitter`] (not saved). Removing it despawns the particle mesh.
#[derive(Component)]
pub struct ParticleEmitterState {
    particles: Vec<Particle>,
    spawn_accum: f32,
    pending_burst: u32,
    rng: Rng,
    /// The entity drawing the particles.
    pub render: Entity,
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    blend: ParticleBlend,
    /// Scratch buffer for sorting (alpha blend).
    order: Vec<(f32, u32)>,
}

impl ParticleEmitterState {
    pub fn live_particles(&self) -> usize {
        self.particles.len()
    }
}

/// Runtime marker on the entity that draws an emitter's particles.
#[derive(Component, Clone, Copy, Debug)]
pub struct ParticleRenderMesh {
    pub emitter: Entity,
}

/// Shared soft round particle texture.
#[derive(Resource)]
struct ParticleTexture(Handle<Image>);

/// How far around an emitter the Scene view's Ctrl+click finds it (metres,
/// times its scale): an emitter has no mesh to click.
const EMITTER_PICK_RADIUS: f32 = 0.5;

/// The Scene view's Ctrl+click: the nearest emitter the ray passes.
fn pick_emitters(world: &mut World, ray: Ray3d) -> Option<(Entity, f32)> {
    let mut q = world.query_filtered::<(Entity, &GlobalTransform), (With<ParticleEmitter>, Without<EditorOnly>)>();
    q.iter(world)
        .filter_map(|(e, gt)| {
            let radius = EMITTER_PICK_RADIUS * gt.scale().abs().max_element();
            editor_runtime::scene_pick::ray_sphere(ray, gt.translation(), radius).map(|t| (e, t))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

// ---- GameObject > Effects (in Unity's order) ------------------------------

fn effects_menu(app: &mut App) {
    use editor_runtime::create_menu::{CreateMenuAppExt, CreateMenuItem};
    app.add_create_menu_item(CreateMenuItem { menu: "Effects", label: "Particle System", kind: "particle_system", spawn: spawn_particle_system })
        .add_create_menu_item(CreateMenuItem { menu: "Effects", label: "Trail", kind: "trail_renderer", spawn: spawn_trail })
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

fn spawn_particle_system(world: &mut World, context: Option<Entity>) -> Entity {
    // Running in the Scene view at once, as Unity's selected particle systems do.
    spawn_effect(world, context, "Particle System", ParticleEmitter { preview: true, ..default() })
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
    editor_runtime::scene_pick::VolumePickerAppExt::add_volume_picker(app, "particle emitters", pick_emitters);
    effects_menu(app);
    app.add_observer(despawn_particle_mesh)
        .add_systems(Startup, create_particle_texture)
        .add_systems(
            PostUpdate,
            (start_stop_emitters, simulate_particles)
                .chain()
                .after(TransformSystems::Propagate)
                .before(bevy::camera::visibility::VisibilitySystems::CheckVisibility),
        )
        .add_systems(Update, handle_particle_events.in_set(GameplaySystems::ScriptEvents))
        .add_systems(OnTransition { exited: SimulationState::Editing, entered: SimulationState::Playing }, reset_emitters)
        .add_systems(OnEnter(SimulationState::Editing), reset_emitters);
}

fn create_particle_texture(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    const N: u32 = 64;
    let mut data = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let dx = (x as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let d = (dx * dx + dy * dy).sqrt();
            let a = (1.0 - d).clamp(0.0, 1.0);
            let a = a * a * (3.0 - 2.0 * a); // smoothstep: soft edge
            data.extend_from_slice(&[255, 255, 255, (a * 255.0) as u8]);
        }
    }
    let image = Image::new(
        Extent3d { width: N, height: N, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    commands.insert_resource(ParticleTexture(images.add(image)));
}

fn particle_material(blend: ParticleBlend, texture: &Handle<Image>) -> StandardMaterial {
    StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(texture.clone()),
        unlit: true,
        double_sided: true,
        cull_mode: None,
        alpha_mode: match blend {
            ParticleBlend::Additive => AlphaMode::Add,
            ParticleBlend::Alpha => AlphaMode::Blend,
        },
        ..default()
    }
}

fn empty_mesh() -> Mesh {
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 4])
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; 4])
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32; 2]; 4])
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0f32; 4]; 4])
        .with_inserted_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3]))
}

/// Create / drop emitter states depending on Play mode and the `preview` flag.
#[allow(clippy::too_many_arguments)]
fn start_stop_emitters(
    mut commands: Commands,
    sim: Res<State<SimulationState>>,
    texture: Option<Res<ParticleTexture>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    new: Query<(Entity, &ParticleEmitter, Option<&Name>), Without<ParticleEmitterState>>,
    mut existing: Query<(Entity, Ref<ParticleEmitter>, &mut ParticleEmitterState)>,
) {
    let Some(texture) = texture else { return };
    let editing = *sim.get() == SimulationState::Editing;
    for (entity, emitter, name) in &new {
        if editing && !emitter.preview {
            continue;
        }
        let mesh = meshes.add(empty_mesh());
        let material = materials.add(particle_material(emitter.blend, &texture.0));
        let label = name.map(|n| n.as_str()).unwrap_or("Emitter");
        let render = commands
            .spawn((
                Name::new(format!("{label} (particles)")),
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
                Transform::IDENTITY,
                Visibility::Hidden,
                NoFrustumCulling,
                NotShadowCaster,
                NotShadowReceiver,
                EditorOnly,
                ParticleRenderMesh { emitter: entity },
            ))
            .id();
        commands.entity(entity).insert(ParticleEmitterState {
            particles: Vec::with_capacity(emitter.max_particles.min(4096) as usize),
            spawn_accum: 0.0,
            pending_burst: emitter.burst_on_start,
            rng: Rng::new(entity.to_bits()),
            render,
            mesh,
            material,
            blend: emitter.blend,
            order: Vec::new(),
        });
    }
    for (entity, emitter, mut state) in &mut existing {
        if editing && !emitter.preview {
            commands.entity(entity).remove::<ParticleEmitterState>();
            continue;
        }
        if emitter.is_changed() && emitter.blend != state.blend {
            state.blend = emitter.blend;
            if let Some(mut m) = materials.get_mut(&state.material) {
                *m = particle_material(emitter.blend, &texture.0);
            }
        }
    }
}

fn reset_emitters(mut commands: Commands, q: Query<Entity, With<ParticleEmitterState>>) {
    for e in &q {
        commands.entity(e).remove::<ParticleEmitterState>();
    }
}

fn despawn_particle_mesh(ev: On<Remove, ParticleEmitterState>, q: Query<&ParticleEmitterState>, mut commands: Commands) {
    if let Ok(state) = q.get(ev.entity) {
        commands.entity(state.render).try_despawn();
    }
}

fn spawn_particle(e: &ParticleEmitter, rng: &mut Rng, xf: &GlobalTransform) -> Particle {
    let local = match e.shape {
        EmitterShape::Point => Vec3::ZERO,
        EmitterShape::Sphere { radius } => rng.in_unit_sphere() * radius,
        EmitterShape::Box { size } => Vec3::new(rng.signed(), rng.signed(), rng.signed()) * size * 0.5,
        EmitterShape::Disc { radius } => {
            let a = rng.f32() * std::f32::consts::TAU;
            let r = rng.f32().sqrt() * radius;
            Vec3::new(a.cos() * r, 0.0, a.sin() * r)
        }
    };
    // Direction in a cone around +Y (uniform over the spherical cap).
    let spread = e.spread_degrees.clamp(0.0, 180.0).to_radians();
    let cos_t = 1.0 - rng.f32() * (1.0 - spread.cos());
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    let phi = rng.f32() * std::f32::consts::TAU;
    let dir_local = Vec3::new(sin_t * phi.cos(), cos_t, sin_t * phi.sin());
    let (_, rot, _) = xf.to_scale_rotation_translation();
    let speed = e.speed * (1.0 + e.speed_random * rng.signed());
    let life = (e.lifetime * (1.0 + e.lifetime_random.clamp(0.0, 1.0) * rng.signed())).max(0.01);
    Particle { pos: xf.transform_point(local), vel: rot * dir_local * speed, age: 0.0, life }
}

#[allow(clippy::type_complexity)]
fn simulate_particles(
    time: Res<Time>,
    sim: Res<State<SimulationState>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut emitters: Query<(&ParticleEmitter, &GlobalTransform, &mut ParticleEmitterState)>,
    mut vis: Query<&mut Visibility, With<ParticleRenderMesh>>,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
) {
    let paused = *sim.get() == SimulationState::Paused;
    let dt = if paused { 0.0 } else { time.delta_secs().min(0.1) };
    // Billboards face the camera that is drawing (highest order active 3D camera).
    let cam = cameras.iter().filter(|(c, _)| c.is_active).max_by_key(|(c, _)| c.order);
    let Some((_, cam_xf)) = cam else { return };
    let cam_rot = cam_xf.rotation();
    let cam_pos = cam_xf.translation();
    let right = cam_rot * Vec3::X;
    let up = cam_rot * Vec3::Y;
    let normal = (cam_rot * Vec3::Z).to_array();

    for (e, xf, mut state) in &mut emitters {
        let state = &mut *state;
        let max = e.max_particles.min(100_000) as usize;

        // --- simulate ---------------------------------------------------
        if dt > 0.0 {
            let drag = (1.0 - e.drag.max(0.0) * dt).max(0.0);
            state.particles.retain_mut(|p| {
                p.age += dt;
                if p.age >= p.life {
                    return false;
                }
                p.vel = (p.vel + e.gravity * dt) * drag;
                p.pos += p.vel * dt;
                true
            });
            let mut to_spawn = std::mem::take(&mut state.pending_burst) as usize;
            if e.emitting && e.rate > 0.0 {
                state.spawn_accum += e.rate * dt;
                let n = state.spawn_accum.floor();
                state.spawn_accum -= n;
                to_spawn += n as usize;
            }
            let room = max.saturating_sub(state.particles.len());
            for _ in 0..to_spawn.min(room) {
                let p = spawn_particle(e, &mut state.rng, xf);
                state.particles.push(p);
            }
        }

        // --- build the mesh -----------------------------------------------
        if let Ok(mut v) = vis.get_mut(state.render) {
            let want = if state.particles.is_empty() { Visibility::Hidden } else { Visibility::Visible };
            if *v != want {
                *v = want;
            }
        }
        // Nothing to draw: the mesh is hidden. (Paused emitters still rebuild so
        // that billboards keep facing a moving camera.)
        if state.particles.is_empty() {
            continue;
        }
        let Some(mut mesh) = meshes.get_mut(&state.mesh) else { continue };

        let n = state.particles.len();
        // Sort back to front for normal alpha blending.
        state.order.clear();
        state.order.extend(state.particles.iter().enumerate().map(|(i, p)| ((p.pos - cam_pos).length_squared(), i as u32)));
        if e.blend == ParticleBlend::Alpha {
            state.order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        }

        let start_c = e.start_color.to_linear();
        let end_c = e.end_color.to_linear();
        let k = e.intensity.max(0.0);

        if let Some(VertexAttributeValues::Float32x3(pos)) = mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
            pos.clear();
            pos.reserve(n * 4);
            for &(_, i) in &state.order {
                let p = &state.particles[i as usize];
                let t = p.age / p.life;
                let s = (e.start_size + (e.end_size - e.start_size) * t) * 0.5;
                let (r, u) = (right * s, up * s);
                pos.push((p.pos - r - u).to_array());
                pos.push((p.pos + r - u).to_array());
                pos.push((p.pos + r + u).to_array());
                pos.push((p.pos - r + u).to_array());
            }
        }
        if let Some(VertexAttributeValues::Float32x4(col)) = mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR) {
            col.clear();
            col.reserve(n * 4);
            for &(_, i) in &state.order {
                let p = &state.particles[i as usize];
                let c = start_c.mix(&end_c, p.age / p.life);
                let rgba = [c.red * k, c.green * k, c.blue * k, c.alpha];
                col.extend_from_slice(&[rgba; 4]);
            }
        }
        if let Some(VertexAttributeValues::Float32x3(nrm)) = mesh.attribute_mut(Mesh::ATTRIBUTE_NORMAL) {
            nrm.clear();
            nrm.resize(n * 4, normal);
        }
        if let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_0)
            && uv.len() != n * 4
        {
            uv.clear();
            for _ in 0..n {
                uv.extend_from_slice(&[[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]);
            }
        }
        if let Some(Indices::U32(idx)) = mesh.indices_mut()
            && idx.len() != n * 6
        {
            idx.clear();
            for q in 0..n as u32 {
                let b = q * 4;
                idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
            }
        }
    }
}

/// Script events: `emit("burst", #{ target: "Name", count: 50 })`, `emit("set_emitting", #{ target: "Name", on: false })`.
/// The target can also be one entity: `emit("burst", #{ target: this, count: 20 })`.
fn handle_particle_events(
    mut events: MessageReader<ScriptEvent>,
    mut q: Query<(Entity, Option<&Name>, &mut ParticleEmitter, Option<&mut ParticleEmitterState>)>,
) {
    for ev in events.read() {
        let Some(target) = event_target(&ev.data) else { continue };
        match ev.name.as_str() {
            "burst" => {
                let count = event_f32(&ev.data, "count").unwrap_or(30.0).max(0.0) as u32;
                for (_, _, _, state) in q.iter_mut().filter(|(e, n, _, _)| target.matches(*e, *n)) {
                    if let Some(mut state) = state {
                        state.pending_burst += count;
                    }
                }
            }
            "set_emitting" => {
                let on = ev.data.as_object().and_then(|m| m.get("on")).and_then(|v| v.as_bool()).unwrap_or(true);
                for (_, _, mut emitter, _) in q.iter_mut().filter(|(e, n, _, _)| target.matches(*e, *n)) {
                    emitter.emitting = on;
                }
            }
            _ => {}
        }
    }
}
