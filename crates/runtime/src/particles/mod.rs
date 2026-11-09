//! Particle systems (Unity's Particle System, "Shuriken"): the
//! [`ParticleSystem`] component and its modules, simulated on the CPU and
//! drawn as one mesh with one material per system (one draw call, no entity
//! per particle; buffers reused, nothing allocated per frame).
//!
//! - While the game plays, every system runs (Main ▸ Play On Awake starts it).
//! - While editing, a system runs only with a [`ParticlePreview`] (the editor
//!   adds it to the selected system and its child systems when the selection
//!   changes, as Unity simulates the selected effect in the Scene view). Its
//!   runtime state ([`ParticleSystemState`]) is never saved and touches
//!   nothing that is, so previewing never marks the scene changed.
//! - Control: [`ParticleControl`] messages, [`control`] (with `&mut World`:
//!   scripts, the `editor.particles` API, the Scene view's buttons) or
//!   [`ParticleSystemState`]'s simulation directly.
//! - What happens: [`ParticleCollision`] (Collision ▸ Send Collision
//!   Messages) and [`ParticleSystemStopped`] messages; scripts get
//!   `on_particle_collision(other, point)` and `on_particle_system_stopped()`.
//! - World collisions need the physics crate: it adds its ray casts in
//!   [`ParticleSystems::Collide`] (`editor_physics::particle_collision`).
//! - Trails (one more mesh per system, `trails.rs`), mesh particles
//!   (`mesh_particles.rs`), Lights (pooled point lights, `lights.rs`) and
//!   [`ParticleSystemForceField`]s for External Forces (`force_field.rs`).
//!
//! The frame (PostUpdate, after transforms): `Simulate` (new states,
//! component changes, control messages, emission and motion), `Collide`
//! (world collisions), `Finish` (deaths, sub emitters, messages, stop
//! actions), `Render` (the meshes and lights).

pub mod force_field;
pub mod lights;
pub mod mesh_particles;
pub mod modules;
pub mod noise;
pub mod presets;
pub mod render;
pub mod sim;
pub mod trails;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::{NoFrustumCulling, VisibilitySystems};
use bevy::ecs::system::SystemParam;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

pub use force_field::{ForceFieldSample, ForceFieldShape, ParticleSystemForceField};
pub use lights::{ParticleLight, ParticleLightSlot};
pub use mesh_particles::ParticleMeshSource;
pub use modules::*;
pub use render::{ParticleCamera, build_particle_mesh};
pub use sim::{
    BirthSpan, ParticleAction, ParticleEvent, ParticleEventKind, ParticlePlayback, ParticleSim, PlaybackEvent, StepContext, SubEmit,
    WorldHit, WorldPlane,
};

use crate::components::EditorOnly;
use crate::effects::{RibbonBuffers, RibbonPoint, empty_ribbon_mesh, show_ribbon, write_ribbon_mesh};
use crate::instantiate::InPool;
use crate::play::SimulationState;
use crate::project::GameSettings;
use crate::scene::SceneAppExt;
use lights::{particle_lights, show_light, spawn_light};
use mesh_particles::{build_mesh_particles, mesh_asset_path};
use trails::{TrailDrawContext, build_trail_mesh};

/// The steps of a frame of particles (PostUpdate), in this order.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParticleSystems {
    /// New runtime states, component changes, control messages, emission and motion.
    Simulate,
    /// World collisions (the physics crate's ray casts).
    Collide,
    /// Deaths, sub emitters, collision messages, stop actions.
    Finish,
    /// The meshes.
    Render,
}

/// Ask a system to play, pause, stop, restart, emit or clear (applied in
/// [`ParticleSystems::Simulate`], to systems that are running: every
/// system while playing, previewed ones while editing).
#[derive(Message, Clone, Copy, Debug)]
pub struct ParticleControl {
    pub entity: Entity,
    pub action: ParticleAction,
}

/// A particle hit something (Collision ▸ Send Collision Messages; at most
/// [`MAX_COLLISION_MESSAGES`] a frame per system). Only while playing.
#[derive(Message, Clone, Copy, Debug)]
pub struct ParticleCollision {
    /// The particle system's object.
    pub system: Entity,
    /// What it hit: a collider's object, or a collision plane's.
    pub other: Entity,
    pub point: Vec3,
    pub normal: Vec3,
    /// The particle's velocity when it hit.
    pub velocity: Vec3,
}

/// A system stopped: a non-looping one finished, or one was stopped and its
/// last particle died (or it was stopped and cleared). Only while playing.
#[derive(Message, Clone, Copy, Debug)]
pub struct ParticleSystemStopped {
    pub entity: Entity,
    /// Its Main ▸ Stop Action (already carried out).
    pub action: StopAction,
}

/// Collision messages a system sends at most per frame.
pub const MAX_COLLISION_MESSAGES: usize = 64;

/// Simulate this system while editing (the Scene view's preview), at this
/// speed. Not saved; the editor adds and removes it.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct ParticlePreview {
    pub speed: f32,
}

impl Default for ParticlePreview {
    fn default() -> Self {
        Self { speed: 1.0 }
    }
}

/// Runtime marker on the entity that draws a system's particles.
#[derive(Component, Clone, Copy, Debug)]
pub struct ParticleRenderMesh {
    pub emitter: Entity,
}

/// What a system's material is made from (it is remade when this changes).
#[derive(Clone, Debug, PartialEq)]
struct MaterialKey {
    blend: ParticleBlend,
    texture: String,
    /// Render Mode Mesh: lit, no default dot texture.
    mesh: bool,
}

impl MaterialKey {
    fn of(r: &RendererModule) -> Self {
        Self { blend: r.blend, texture: r.texture.trim().to_string(), mesh: r.render_mode == RenderMode::Mesh }
    }
}

/// The Trails module's mesh: a second helper entity, made when the module
/// is first turned on.
struct TrailDraw {
    render: Entity,
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    /// (blend, texture) the material was made from.
    material_key: (ParticleBlend, String),
    buffers: RibbonBuffers,
    scratch: Vec<RibbonPoint>,
    /// Vertices drawn this frame.
    vertices: usize,
}

/// Runtime state of a [`ParticleSystem`] (not saved): its particles and
/// playback, and the entities drawing them (particles, trails, lights).
/// Removing it despawns those entities.
#[derive(Component)]
pub struct ParticleSystemState {
    /// The particles and playback (play, pause, emit… through its `apply`).
    pub sim: ParticleSim,
    /// The entity drawing the particles (the lights are its children).
    pub render: Entity,
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    material_key: MaterialKey,
    buffers: RibbonBuffers,
    order: Vec<(f32, u32)>,
    /// Vertices of the particles' mesh drawn this frame.
    vertices: usize,
    trail: Option<TrailDraw>,
    /// Render Mode Mesh: the mesh it was read from (kind, path); None in the other modes.
    mesh_key: Option<(ParticleMeshKind, String)>,
    /// That mesh's vertices (None while a model's mesh loads, or when it can't be used).
    mesh_source: Option<ParticleMeshSource>,
    /// A model's mesh being loaded (or watched for changes).
    mesh_handle: Option<Handle<Mesh>>,
    /// The pooled point lights (Lights module) and how many show now.
    lights: Vec<Entity>,
    lights_active: usize,
    /// The sub emitters' and collision planes' objects (by name; refreshed when the component changes).
    sub_targets: Vec<Option<Entity>>,
    plane_targets: Vec<Option<Entity>>,
    planes: Vec<WorldPlane>,
}

impl ParticleSystemState {
    fn new(ps: &ParticleSystem, seed: u64, render: Entity, mesh: Handle<Mesh>, material: Handle<StandardMaterial>) -> Self {
        Self {
            sim: ParticleSim::new(ps, seed),
            render,
            mesh,
            material,
            material_key: MaterialKey::of(&ps.renderer),
            buffers: RibbonBuffers::default(),
            order: Vec::new(),
            vertices: 0,
            trail: None,
            mesh_key: None,
            mesh_source: None,
            mesh_handle: None,
            lights: Vec::new(),
            lights_active: 0,
            sub_targets: Vec::new(),
            plane_targets: Vec::new(),
            planes: Vec::new(),
        }
    }

    /// Vertices of the particles' mesh this frame (4 a billboard, the mesh's
    /// count a mesh particle).
    pub fn vertex_count(&self) -> usize {
        self.vertices
    }

    /// Vertices of the trails' mesh this frame.
    pub fn trail_vertex_count(&self) -> usize {
        self.trail.as_ref().map_or(0, |t| t.vertices)
    }

    /// Point lights showing now (Lights module).
    pub fn lights_active(&self) -> usize {
        self.lights_active
    }

    /// Render Mode Mesh: the mesh is read and particles draw as it.
    pub fn mesh_ready(&self) -> bool {
        self.mesh_source.is_some()
    }

    pub fn alive(&self) -> usize {
        self.sim.alive()
    }

    pub fn playback(&self) -> ParticlePlayback {
        self.sim.playback()
    }

    pub fn is_playing(&self) -> bool {
        self.sim.is_playing()
    }

    /// Seconds since it started playing.
    pub fn time(&self) -> f32 {
        self.sim.time()
    }
}

/// The built-in soft round particle texture.
#[derive(Resource, Clone)]
pub struct ParticleTexture(pub Handle<Image>);

/// Hands out seeds for systems with Main ▸ Random Seed 0 (a new one each play).
#[derive(Resource, Default)]
struct ParticleSeeds(u64);

impl ParticleSeeds {
    fn next(&mut self, ps: &ParticleSystem, entity: Entity) -> u64 {
        if ps.main.random_seed != 0 {
            return ps.main.random_seed as u64;
        }
        self.0 = self.0.wrapping_add(1);
        entity.to_bits() ^ self.0.wrapping_mul(0xA24B_AED4_963E_E407)
    }
}

/// How far around a system the Scene view's Ctrl+click finds it (metres,
/// times its scale): a particle system has no mesh to click.
const PICK_RADIUS: f32 = 0.5;

/// The Scene view's Ctrl+click: the nearest particle system the ray passes.
fn pick_particle_systems(world: &mut World, ray: Ray3d) -> Option<(Entity, f32)> {
    let mut q = world.query_filtered::<(Entity, &GlobalTransform), (With<ParticleSystem>, Without<EditorOnly>)>();
    q.iter(world)
        .filter_map(|(e, gt)| {
            let radius = PICK_RADIUS * gt.scale().abs().max_element();
            crate::scene_pick::ray_sphere(ray, gt.translation(), radius).map(|t| (e, t))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

pub(crate) fn build(app: &mut App) {
    app.register_scene_component::<ParticleSystem>("Effects")
        .init_resource::<ParticleSeeds>()
        .add_message::<ParticleControl>()
        .add_message::<ParticleCollision>()
        .add_message::<ParticleSystemStopped>()
        .add_observer(remove_state_with_component)
        .add_observer(despawn_particle_mesh)
        .add_observer(end_preview)
        .add_observer(restart_taken_from_pool)
        .add_systems(Startup, create_particle_texture)
        .configure_sets(
            PostUpdate,
            (ParticleSystems::Simulate, ParticleSystems::Collide, ParticleSystems::Finish, ParticleSystems::Render)
                .chain()
                .after(TransformSystems::Propagate)
                .after(VisibilitySystems::VisibilityPropagate)
                .before(VisibilitySystems::CheckVisibility),
        )
        .add_systems(
            PostUpdate,
            (create_states, refresh_changed, load_particle_meshes, apply_controls, simulate).chain().in_set(ParticleSystems::Simulate),
        )
        .add_systems(PostUpdate, finish_frame.in_set(ParticleSystems::Finish))
        .add_systems(PostUpdate, (draw_particles, update_particle_lights).chain().in_set(ParticleSystems::Render))
        // Systems start afresh when Play starts and when it stops (Unity too).
        .add_systems(OnTransition { exited: SimulationState::Editing, entered: SimulationState::Playing }, reset_states)
        .add_systems(OnEnter(SimulationState::Editing), reset_states);
    crate::scene_pick::VolumePickerAppExt::add_volume_picker(app, "particle systems", pick_particle_systems);
    presets::build(app);
    force_field::build(app);
}

fn create_particle_texture(mut commands: Commands, images: Option<ResMut<Assets<Image>>>) {
    // (Apps without rendering draw no particles.)
    let Some(mut images) = images else { return };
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

fn alpha_mode(blend: ParticleBlend) -> AlphaMode {
    match blend {
        ParticleBlend::Additive => AlphaMode::Add,
        ParticleBlend::Alpha => AlphaMode::Blend,
        ParticleBlend::Premultiplied => AlphaMode::Premultiplied,
    }
}

/// The particles' material: unlit with the texture (or the soft dot), or,
/// for Render Mode Mesh, lit with the texture (or none).
fn particle_material(r: &RendererModule, server: &AssetServer, dot: &Handle<Image>) -> StandardMaterial {
    let mesh = r.render_mode == RenderMode::Mesh;
    let path = r.texture.trim();
    let texture = if !path.is_empty() {
        Some(server.load(path.to_string()))
    } else if mesh {
        None
    } else {
        Some(dot.clone())
    };
    StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: texture,
        unlit: !mesh,
        double_sided: true,
        cull_mode: None,
        alpha_mode: alpha_mode(r.blend),
        ..default()
    }
}

/// The trails' material: unlit, the Renderer's blend, the Trails module's texture (or none).
fn trail_material(blend: ParticleBlend, texture: &str, server: &AssetServer) -> StandardMaterial {
    let texture = texture.trim();
    StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: (!texture.is_empty()).then(|| server.load(texture.to_string())),
        unlit: true,
        double_sided: true,
        cull_mode: None,
        alpha_mode: alpha_mode(blend),
        ..default()
    }
}

fn render_name(label: Option<&str>, what: &str) -> Name {
    Name::new(format!("{} ({what})", label.unwrap_or("Particle System")))
}

fn render_bundle(name: Name, emitter: Entity, mesh: Handle<Mesh>, material: Handle<StandardMaterial>) -> impl Bundle {
    (
        name,
        Mesh3d(mesh),
        MeshMaterial3d(material),
        Transform::IDENTITY,
        Visibility::Hidden,
        NoFrustumCulling,
        NotShadowCaster,
        NotShadowReceiver,
        EditorOnly,
        ParticleRenderMesh { emitter },
    )
}

#[derive(SystemParam)]
struct ParticleAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    server: Res<'w, AssetServer>,
    texture: Option<Res<'w, ParticleTexture>>,
    seeds: ResMut<'w, ParticleSeeds>,
}

/// Runtime states for the systems that should run: all of them while
/// playing, previewed ones while editing.
fn create_states(
    mut commands: Commands,
    sim_state: Res<State<SimulationState>>,
    mut assets: ParticleAssets,
    new: Query<(Entity, &ParticleSystem, Option<&Name>, Has<ParticlePreview>), (Without<ParticleSystemState>, Without<EditorOnly>)>,
) {
    let Some(texture) = assets.texture.as_ref().map(|t| t.0.clone()) else { return };
    let editing = *sim_state.get() == SimulationState::Editing;
    for (entity, ps, name, preview) in &new {
        if editing && !preview {
            continue;
        }
        let mesh = assets.meshes.add(empty_ribbon_mesh());
        let material = assets.materials.add(particle_material(&ps.renderer, &assets.server, &texture));
        let render = commands.spawn(render_bundle(render_name(name.map(|n| n.as_str()), "particles"), entity, mesh.clone(), material.clone())).id();
        let seed = assets.seeds.next(ps, entity);
        let mut state = ParticleSystemState::new(ps, seed, render, mesh, material);
        // A previewed system plays at once (Unity's Scene view); in a game, if it plays on awake.
        if editing || ps.main.play_on_awake {
            state.sim.transition(ps, PlaybackEvent::Play);
        }
        commands.entity(entity).insert(state);
    }
}

/// The object named `name`: below `from` first, then anywhere.
fn find_named(name: &str, from: Entity, children: &Query<&Children>, names: &Query<(Entity, &Name)>) -> Option<Entity> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    children
        .iter_descendants(from)
        .find(|d| names.get(*d).is_ok_and(|(_, n)| n.as_str() == name))
        .or_else(|| names.iter().find(|(_, n)| n.as_str() == name).map(|(e, _)| e))
}

/// A component changed (or a state is new): colour tables, the objects its
/// sub emitters and planes name, its material, the mesh of Render Mode
/// Mesh, the trails' mesh entity (made when Trails is first on); which
/// systems are sub emitters (driven by another).
#[allow(clippy::too_many_arguments)]
fn refresh_changed(
    mut commands: Commands,
    mut systems: Query<(Entity, Ref<ParticleSystem>, &mut ParticleSystemState)>,
    names: Query<(Entity, &Name)>,
    children: Query<&Children>,
    mut assets: ParticleAssets,
    mut targets: Local<Vec<Entity>>,
) {
    // A new state (just added) needs its first refresh too.
    // (iter_mut for the change ticks; nothing is written here.)
    let any = systems.iter_mut().any(|(_, ps, state)| ps.is_changed() || state.is_added());
    if !any {
        return;
    }
    let Some(texture) = assets.texture.as_ref().map(|t| t.0.clone()) else { return };
    targets.clear();
    for (entity, ps, mut state) in &mut systems {
        if ps.is_changed() || state.is_added() {
            let state = &mut *state;
            state.sim.refresh(&ps);
            state.sub_targets = ps.sub_emitters.emitters.iter().map(|s| find_named(&s.emitter, entity, &children, &names)).collect();
            state.plane_targets = ps.collision.planes.iter().map(|p| find_named(&p.object, entity, &children, &names)).collect();
            let key = MaterialKey::of(&ps.renderer);
            if key != state.material_key {
                if let Some(mut m) = assets.materials.get_mut(&state.material) {
                    *m = particle_material(&ps.renderer, &assets.server, &texture);
                }
                state.material_key = key;
            }
            let mesh_key = (ps.renderer.render_mode == RenderMode::Mesh).then(|| (ps.renderer.mesh, ps.renderer.mesh_path.trim().to_string()));
            if mesh_key != state.mesh_key {
                resolve_mesh(state, mesh_key.as_ref(), &assets.server, &assets.meshes);
                state.mesh_key = mesh_key;
            }
            if ps.trails.enabled && state.trail.is_none() {
                let mesh = assets.meshes.add(empty_ribbon_mesh());
                let material = assets.materials.add(trail_material(ps.renderer.blend, &ps.trails.texture, &assets.server));
                let label = names.get(entity).ok().map(|(_, n)| n.as_str());
                let render = commands.spawn(render_bundle(render_name(label, "trails"), entity, mesh.clone(), material.clone())).id();
                state.trail = Some(TrailDraw {
                    render,
                    mesh,
                    material,
                    material_key: (ps.renderer.blend, ps.trails.texture.trim().to_string()),
                    buffers: RibbonBuffers::default(),
                    scratch: Vec::new(),
                    vertices: 0,
                });
            }
            if let Some(trail) = &mut state.trail {
                let key = (ps.renderer.blend, ps.trails.texture.trim().to_string());
                if key != trail.material_key {
                    if let Some(mut m) = assets.materials.get_mut(&trail.material) {
                        *m = trail_material(ps.renderer.blend, &ps.trails.texture, &assets.server);
                    }
                    trail.material_key = key;
                }
            }
        }
        if ps.sub_emitters.enabled {
            targets.extend(state.sub_targets.iter().flatten().filter(|t| **t != entity));
        }
    }
    for (entity, _, mut state) in &mut systems {
        let driven = targets.contains(&entity);
        if state.sim.driven != driven {
            state.sim.driven = driven;
        }
    }
}

/// Render Mode Mesh's mesh changed: read a primitive now, or load a model's
/// mesh (read now when it is already loaded, else when it arrives:
/// [`load_particle_meshes`]).
fn resolve_mesh(state: &mut ParticleSystemState, key: Option<&(ParticleMeshKind, String)>, server: &AssetServer, meshes: &Assets<Mesh>) {
    state.mesh_source = None;
    state.mesh_handle = None;
    match key {
        None => {}
        Some((ParticleMeshKind::Asset, path)) => {
            if path.is_empty() {
                return;
            }
            let handle: Handle<Mesh> = server.load(mesh_asset_path(path));
            if let Some(mesh) = meshes.get(&handle) {
                state.mesh_source = read_mesh(mesh, path);
            }
            state.mesh_handle = Some(handle);
        }
        Some((kind, _)) => state.mesh_source = ParticleMeshSource::primitive(*kind),
    }
}

fn read_mesh(mesh: &Mesh, path: &str) -> Option<ParticleMeshSource> {
    ParticleMeshSource::from_mesh(mesh).map_err(|e| warn!("particle system: can't use the mesh '{path}' for mesh particles: {e}")).ok()
}

/// A model's mesh for mesh particles finished loading (or changed on disk):
/// read its vertices (Bevy's asset events, nothing polled).
fn load_particle_meshes(mut events: MessageReader<AssetEvent<Mesh>>, meshes: Res<Assets<Mesh>>, mut systems: Query<&mut ParticleSystemState>) {
    if systems.iter().all(|s| s.mesh_handle.is_none()) {
        events.clear();
        return;
    }
    for event in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id }) = event else { continue };
        for mut state in &mut systems {
            if !state.mesh_handle.as_ref().is_some_and(|h| h.id() == *id) {
                continue;
            }
            let path = state.mesh_key.as_ref().map(|(_, p)| p.clone()).unwrap_or_default();
            if let Some(mesh) = meshes.get(*id) {
                state.mesh_source = read_mesh(mesh, &path);
            }
        }
    }
}

fn apply_controls(mut reader: MessageReader<ParticleControl>, mut systems: Query<(&ParticleSystem, &mut ParticleSystemState)>) {
    for c in reader.read() {
        match systems.get_mut(c.entity) {
            Ok((ps, mut state)) => state.sim.apply(ps, c.action),
            Err(_) => debug!("ParticleControl for {}: no running particle system there", c.entity),
        }
    }
}

fn world_gravity(settings: Option<&GameSettings>) -> Vec3 {
    settings.map_or(Vec3::new(0.0, -9.81, 0.0), |s| Vec3::from_array(s.physics.gravity.map(|g| g as f32)))
}

#[allow(clippy::type_complexity)]
fn simulate(
    time: Res<Time>,
    sim_state: Res<State<SimulationState>>,
    settings: Option<Res<GameSettings>>,
    mut systems: Query<(&ParticleSystem, &GlobalTransform, &Transform, &mut ParticleSystemState, Option<&ParticlePreview>, Has<InPool>)>,
    transforms: Query<&GlobalTransform>,
    fields: Query<(Entity, &ParticleSystemForceField, &GlobalTransform, Option<&Name>), Without<EditorOnly>>,
) {
    let state = *sim_state.get();
    let dt = if state == SimulationState::Paused { 0.0 } else { time.delta_secs().min(0.1) };
    let gravity = world_gravity(settings.as_deref());
    // The force fields as they are this frame, when a system takes them (a
    // small list, made only then).
    let samples: Vec<ForceFieldSample> = if systems.iter().any(|(ps, ..)| ps.external_forces.enabled) {
        fields
            .iter()
            .map(|(entity, field, gt, name)| ForceFieldSample {
                entity,
                name: name.map(|n| n.as_str()),
                field,
                world_to_local: gt.affine().inverse(),
                rotation: gt.rotation(),
            })
            .collect()
    } else {
        Vec::new()
    };
    for (ps, gt, tf, mut st, preview, in_pool) in &mut systems {
        if in_pool {
            continue;
        }
        let speed = if state == SimulationState::Editing { preview.map_or(1.0, |p| p.speed.max(0.0)) } else { 1.0 };
        let st = &mut *st;
        st.planes.clear();
        if ps.collision.enabled && ps.collision.mode == CollisionMode::Planes {
            for e in st.plane_targets.iter().flatten() {
                if let Ok(g) = transforms.get(*e) {
                    st.planes.push(WorldPlane { point: g.translation(), normal: (g.rotation() * Vec3::Y).normalize_or(Vec3::Y), entity: *e });
                }
            }
        }
        let cx = StepContext { force_fields: &samples, ..StepContext::new(ps, gt.affine(), tf.scale, gravity, &st.planes) };
        st.sim.step(ps, &cx, dt * ps.main.simulation_speed.max(0.0) * speed);
    }
}

#[inline]
fn trigger_matches(trigger: SubEmitterTrigger, kind: ParticleEventKind) -> bool {
    // (Birth sub emitters follow the live particles instead: `finish_frame`.)
    matches!((trigger, kind), (SubEmitterTrigger::Collision, ParticleEventKind::Collision) | (SubEmitterTrigger::Death, ParticleEventKind::Death))
}

/// Deaths; then what the frame's events cause: collision messages, sub
/// emitters firing, stop actions; and Birth sub emitters emitting along
/// the live particles.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn finish_frame(
    mut commands: Commands,
    sim_state: Res<State<SimulationState>>,
    mut systems: Query<(Entity, &ParticleSystem, &GlobalTransform, &Transform, &mut ParticleSystemState)>,
    mut requests: Local<Vec<(Entity, SubEmit, f32)>>,
    mut births: Local<Vec<(Entity, SubEmit, f32, BirthSpan)>>,
    mut counter: Local<u32>,
    mut collisions: MessageWriter<ParticleCollision>,
    mut stopped: MessageWriter<ParticleSystemStopped>,
) {
    let playing = *sim_state.get() != SimulationState::Editing;
    requests.clear();
    births.clear();
    for (entity, ps, _, _, mut st) in &mut systems {
        let st = &mut *st;
        st.sim.finish(ps);
        let mut sent = 0;
        for ev in st.sim.events() {
            if ev.kind == ParticleEventKind::Collision
                && playing
                && ps.collision.send_collision_messages
                && sent < MAX_COLLISION_MESSAGES
                && let Some(other) = ev.other
            {
                collisions.write(ParticleCollision { system: entity, other, point: ev.position, normal: ev.normal, velocity: ev.velocity });
                sent += 1;
            }
            if !ps.sub_emitters.enabled {
                continue;
            }
            for (sub, target) in ps.sub_emitters.emitters.iter().zip(&st.sub_targets) {
                let Some(target) = *target else { continue };
                if target == entity || !trigger_matches(sub.trigger, ev.kind) {
                    continue;
                }
                if sub.probability < 1.0 {
                    *counter = counter.wrapping_add(1);
                    if sim::hash01(*counter, SUB_EMITTER_SALT) >= sub.probability {
                        continue;
                    }
                }
                let emit = SubEmit {
                    position: ev.position,
                    velocity: ev.velocity,
                    count: sub.emit_count,
                    color: sub.inherit_color.then_some(ev.color),
                    size: sub.inherit_size.then_some(ev.size),
                    rotation: sub.inherit_rotation.then_some(ev.rotation),
                    lifetime: sub.inherit_lifetime.then_some(ev.lifetime),
                };
                requests.push((target, emit, sub.inherit_velocity));
            }
        }
        if ps.sub_emitters.enabled {
            birth_requests(ps, &st.sim, &st.sub_targets, entity, &mut births);
        }
        if st.sim.take_stopped() && playing {
            stopped.write(ParticleSystemStopped { entity, action: ps.main.stop_action });
            match ps.main.stop_action {
                StopAction::Disable => {
                    commands.entity(entity).insert(Visibility::Hidden);
                }
                StopAction::Destroy => {
                    commands.entity(entity).try_despawn();
                }
                StopAction::None | StopAction::Callback => {}
            }
        }
    }
    for (target, emit, inherit) in requests.drain(..) {
        let Ok((_, ps, gt, tf, mut st)) = systems.get_mut(target) else { continue };
        let cx = StepContext::new(ps, gt.affine(), tf.scale, Vec3::ZERO, &[]);
        st.sim.emit_at(ps, &cx, &emit, inherit);
    }
    for (target, emit, inherit, span) in births.drain(..) {
        let Ok((_, ps, gt, tf, mut st)) = systems.get_mut(target) else { continue };
        let cx = StepContext::new(ps, gt.affine(), tf.scale, Vec3::ZERO, &[]);
        st.sim.emit_along(ps, &cx, &emit, &span, inherit);
    }
}

/// A system's Birth sub emitters: one request per live particle (that
/// passes Emit Probability, rolled once per particle) for this step.
fn birth_requests(ps: &ParticleSystem, sim: &ParticleSim, targets: &[Option<Entity>], me: Entity, out: &mut Vec<(Entity, SubEmit, f32, BirthSpan)>) {
    let dt = sim.last_dt();
    if dt <= 0.0 {
        // Paused, or nothing simulated this frame.
        return;
    }
    let s2w = sim.sim_to_world();
    for (k, (sub, target)) in ps.sub_emitters.emitters.iter().zip(targets).enumerate() {
        let Some(target) = *target else { continue };
        if sub.trigger != SubEmitterTrigger::Birth || target == me {
            continue;
        }
        let k = k as u32;
        for p in sim.particles() {
            if !p.alive() || (sub.probability < 1.0 && sim::hash01(p.seed, sim::SALT_BIRTH_ROLL + k) >= sub.probability) {
                continue;
            }
            let look = (sub.inherit_color || sub.inherit_size).then(|| sim::appearance(p, ps, sim.luts()));
            let position = s2w.transform_point3(p.position);
            let emit = SubEmit {
                position,
                velocity: s2w.transform_vector3(p.total_velocity),
                count: 0,
                color: look.filter(|_| sub.inherit_color).map(|(c, _)| c),
                size: look.filter(|_| sub.inherit_size).map(|(_, s)| s.x.max(s.y)),
                rotation: sub.inherit_rotation.then_some(p.rotation),
                lifetime: sub.inherit_lifetime.then_some(p.lifetime),
            };
            let span = BirthSpan {
                age0: (p.age - dt).max(0.0),
                age1: p.age,
                life: p.lifetime,
                inherit_duration: sub.inherit_duration,
                phase: sim::hash01(p.seed, sim::SALT_BIRTH_PHASE + k),
                moved: position.distance(s2w.transform_point3(p.previous)),
            };
            out.push((target, emit, sub.inherit_velocity, span));
        }
    }
}

/// The salt of sub emitters' probability rolls.
const SUB_EMITTER_SALT: u32 = 0x5ab;

#[allow(clippy::type_complexity)]
fn draw_particles(
    mut meshes: ResMut<Assets<Mesh>>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&Projection>), With<Camera3d>>,
    mut systems: Query<(&ParticleSystem, &InheritedVisibility, &mut ParticleSystemState, Has<InPool>)>,
    mut renders: Query<(&mut Visibility, &mut InheritedVisibility), (With<ParticleRenderMesh>, Without<ParticleSystem>)>,
) {
    // Quads face the camera that is drawing (the highest-order active 3D camera).
    let camera = cameras.iter().filter(|(c, _, _)| c.is_active).max_by_key(|(c, _, _)| c.order).map(|(_, at, projection)| ParticleCamera {
        position: at.translation(),
        rotation: at.rotation(),
        height_at_unit_distance: match projection {
            Some(Projection::Perspective(p)) => Some(2.0 * (p.fov * 0.5).tan()),
            _ => None,
        },
    });
    for (ps, inherited, mut st, in_pool) in &mut systems {
        let st = &mut *st;
        let visible = !in_pool && inherited.get();
        if let Ok((mut visibility, mut render_inherited)) = renders.get_mut(st.render) {
            let mut show = visible && !st.sim.particles().is_empty();
            st.vertices = 0;
            if show && let Some(camera) = &camera {
                match (&st.mesh_source, ps.renderer.render_mode) {
                    (Some(source), RenderMode::Mesh) => build_mesh_particles(&st.sim, ps, source, camera, &mut st.order, &mut st.buffers),
                    // (A model's mesh still loading shows billboards meanwhile.)
                    _ => build_particle_mesh(&st.sim, ps, camera, &mut st.order, &mut st.buffers),
                };
                st.vertices = st.buffers.positions.len();
                show = st.vertices > 0;
                if show && let Some(mut mesh) = meshes.get_mut(&st.mesh) {
                    write_ribbon_mesh(&mut mesh, &mut st.buffers);
                }
            }
            show_ribbon(&mut visibility, &mut render_inherited, show);
        }
        // Trails: their own mesh (they may outlive the particles).
        if let Some(trail) = st.trail.as_mut()
            && let Ok((mut visibility, mut render_inherited)) = renders.get_mut(trail.render)
        {
            trail.vertices = 0;
            if visible && ps.trails.enabled && let Some(camera) = &camera {
                let cx = TrailDrawContext {
                    ps,
                    luts: st.sim.luts(),
                    sim_to_world: st.sim.sim_to_world(),
                    clock: st.sim.clock(),
                    eye: camera.position,
                };
                trail.vertices = build_trail_mesh(&cx, st.sim.particles(), st.sim.trails(), &mut trail.scratch, &mut trail.buffers);
                if trail.vertices > 0
                    && let Some(mut mesh) = meshes.get_mut(&trail.mesh)
                {
                    write_ribbon_mesh(&mut mesh, &mut trail.buffers);
                }
            }
            show_ribbon(&mut visibility, &mut render_inherited, trail.vertices > 0);
        }
    }
}

/// The Lights module: the pooled point lights follow the particles chosen
/// this frame; the rest of the pool hides.
#[allow(clippy::type_complexity)]
fn update_particle_lights(
    mut commands: Commands,
    mut systems: Query<(Entity, &ParticleSystem, &InheritedVisibility, &mut ParticleSystemState, Has<InPool>)>,
    mut lights: Query<(&mut PointLight, &mut Transform, &mut GlobalTransform, &mut Visibility), With<ParticleLight>>,
    mut slots: Local<Vec<ParticleLightSlot>>,
) {
    for (entity, ps, inherited, mut st, in_pool) in &mut systems {
        let wanted = ps.lights.enabled && !in_pool && inherited.get();
        if !wanted && st.lights_active == 0 {
            continue;
        }
        let st = &mut *st;
        if wanted {
            particle_lights(&st.sim, ps, &mut slots);
        } else {
            slots.clear();
        }
        let shadows = ps.lights.light_shadows;
        for (k, slot) in slots.iter().enumerate() {
            match st.lights.get(k) {
                Some(&light) => {
                    if let Ok((mut l, mut tf, mut gt, mut vis)) = lights.get_mut(light) {
                        show_light(&mut l, &mut tf, &mut vis, slot, shadows);
                        // (Transforms were propagated this frame already: placed now, not a frame late.)
                        *gt = GlobalTransform::from_translation(slot.position);
                    }
                }
                None => {
                    let light = spawn_light(&mut commands, st.render, entity, slot, shadows);
                    st.lights.push(light);
                }
            }
        }
        for &light in st.lights.iter().take(st.lights_active).skip(slots.len()) {
            if let Ok((_, _, _, mut vis)) = lights.get_mut(light) {
                *vis = Visibility::Hidden;
            }
        }
        st.lights_active = slots.len();
    }
}

fn remove_state_with_component(ev: On<Remove, ParticleSystem>, mut commands: Commands) {
    if let Ok(mut ec) = commands.get_entity(ev.entity) {
        ec.try_remove::<ParticleSystemState>();
    }
}

fn despawn_particle_mesh(ev: On<Remove, ParticleSystemState>, q: Query<&ParticleSystemState>, mut commands: Commands) {
    if let Ok(state) = q.get(ev.entity) {
        // (The pooled lights are its children: they go with it.)
        commands.entity(state.render).try_despawn();
        if let Some(trail) = &state.trail {
            commands.entity(trail.render).try_despawn();
        }
    }
}

/// The editor stopped previewing it (the selection changed).
fn end_preview(ev: On<Remove, ParticlePreview>, sim_state: Option<Res<State<SimulationState>>>, mut commands: Commands) {
    if sim_state.is_some_and(|s| *s.get() == SimulationState::Editing)
        && let Ok(mut ec) = commands.get_entity(ev.entity)
    {
        ec.try_remove::<ParticleSystemState>();
    }
}

/// Taken from an object pool: it starts afresh (playing again if it plays on awake).
fn restart_taken_from_pool(ev: On<Remove, InPool>, mut q: Query<(&ParticleSystem, &mut ParticleSystemState)>) {
    if let Ok((ps, mut state)) = q.get_mut(ev.entity) {
        let action = if ps.main.play_on_awake { ParticleAction::Restart } else { ParticleAction::Clear };
        state.sim.apply(ps, action);
    }
}

fn reset_states(mut commands: Commands, q: Query<Entity, With<ParticleSystemState>>) {
    for e in &q {
        commands.entity(e).remove::<ParticleSystemState>();
    }
}

// ---- from game systems ---------------------------------------------------------------------------------

/// Particle systems for game systems (Unity's `ParticleSystem.Play()`…):
///
/// ```ignore
/// fn shoot(mut particles: Particles, flash: Single<Entity, With<MuzzleFlash>>) {
///     particles.restart(*flash);
/// }
/// ```
///
/// A system that runs is changed at once; one without its runtime state yet
/// (the first frame of Play) gets a [`ParticleControl`] message, applied in
/// this frame's [`ParticleSystems::Simulate`].
#[derive(SystemParam)]
pub struct Particles<'w, 's> {
    systems: Query<'w, 's, (&'static ParticleSystem, &'static mut ParticleSystemState)>,
    control: MessageWriter<'w, ParticleControl>,
}

impl Particles<'_, '_> {
    pub fn apply(&mut self, entity: Entity, action: ParticleAction) {
        match self.systems.get_mut(entity) {
            Ok((ps, mut state)) => state.sim.apply(ps, action),
            Err(_) => {
                self.control.write(ParticleControl { entity, action });
            }
        }
    }

    pub fn play(&mut self, entity: Entity) {
        self.apply(entity, ParticleAction::Play);
    }

    pub fn pause(&mut self, entity: Entity) {
        self.apply(entity, ParticleAction::Pause);
    }

    /// Stop emitting; `clear` also removes the live particles.
    pub fn stop(&mut self, entity: Entity, clear: bool) {
        self.apply(entity, ParticleAction::Stop { clear });
    }

    pub fn restart(&mut self, entity: Entity) {
        self.apply(entity, ParticleAction::Restart);
    }

    pub fn emit(&mut self, entity: Entity, count: u32) {
        self.apply(entity, ParticleAction::Emit(count));
    }

    pub fn clear(&mut self, entity: Entity) {
        self.apply(entity, ParticleAction::Clear);
    }

    /// Live particles (0 for a system that isn't running).
    pub fn alive(&self, entity: Entity) -> usize {
        self.systems.get(entity).map_or(0, |(_, s)| s.alive())
    }

    pub fn is_playing(&self, entity: Entity) -> bool {
        self.systems.get(entity).is_ok_and(|(_, s)| s.is_playing())
    }
}

// ---- with the whole world: scripts, the editor's API and buttons ------------------------------------

/// Make sure `entity`'s system has its runtime state now (while editing it
/// also gets a [`ParticlePreview`]). Errors when it has no ParticleSystem.
pub fn ensure_state(world: &mut World, entity: Entity) -> Result<(), String> {
    let Some(ps) = world.get::<ParticleSystem>(entity).cloned() else {
        return Err(format!("{entity} has no ParticleSystem (Add Component > Effects > ParticleSystem)"));
    };
    let editing = world.get_resource::<State<SimulationState>>().is_some_and(|s| *s.get() == SimulationState::Editing);
    if editing && world.get::<ParticlePreview>(entity).is_none() {
        world.entity_mut(entity).insert(ParticlePreview::default());
    }
    if world.get::<ParticleSystemState>(entity).is_some() {
        return Ok(());
    }
    let texture = world.get_resource::<ParticleTexture>().map(|t| t.0.clone()).ok_or("particles can't be drawn in this app (no renderer)")?;
    let material = particle_material(&ps.renderer, world.resource::<AssetServer>(), &texture);
    let mesh = world.resource_mut::<Assets<Mesh>>().add(empty_ribbon_mesh());
    let material = world.resource_mut::<Assets<StandardMaterial>>().add(material);
    let label = world.get::<Name>(entity).map(|n| n.as_str().to_string());
    let render = world.spawn(render_bundle(render_name(label.as_deref(), "particles"), entity, mesh.clone(), material.clone())).id();
    let seed = world.get_resource_or_init::<ParticleSeeds>().next(&ps, entity);
    world.entity_mut(entity).insert(ParticleSystemState::new(&ps, seed, render, mesh, material));
    Ok(())
}

/// Play, pause, stop, restart, emit or clear `entity`'s system now (its
/// runtime state is made if it has none: while editing, it is previewed).
pub fn control(world: &mut World, entity: Entity, action: ParticleAction) -> Result<(), String> {
    ensure_state(world, entity)?;
    let mut q = world.query::<(&ParticleSystem, &mut ParticleSystemState)>();
    let (ps, mut state) = q.get_mut(world, entity).map_err(|e| e.to_string())?;
    state.sim.apply(ps, action);
    Ok(())
}

/// `root` (when it has a ParticleSystem) and the particle systems below it:
/// an effect made of several systems (Unity plays a system's children with it).
pub fn system_tree(world: &World, root: Entity) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        if world.get::<ParticleSystem>(e).is_some() {
            out.push(e);
        }
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter().rev());
        }
    }
    out
}

/// The topmost particle system `e` belongs to: itself, or its highest
/// ancestor in an unbroken chain of particle systems.
pub fn system_root(world: &World, e: Entity) -> Option<Entity> {
    world.get::<ParticleSystem>(e)?;
    let mut root = e;
    while let Some(parent) = world.get::<ChildOf>(root).map(|c| c.parent()) {
        if world.get::<ParticleSystem>(parent).is_none() {
            break;
        }
        root = parent;
    }
    Some(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_tree_is_the_root_and_its_child_systems() {
        let mut world = World::new();
        let root = world.spawn(ParticleSystem::default()).id();
        let child = world.spawn((ParticleSystem::default(), ChildOf(root))).id();
        let plain = world.spawn(ChildOf(root)).id();
        let grandchild = world.spawn((ParticleSystem::default(), ChildOf(plain))).id();
        let tree = system_tree(&world, root);
        assert_eq!(tree.len(), 3);
        assert!(tree.contains(&child) && tree.contains(&grandchild));
        assert_eq!(system_root(&world, child), Some(root));
        assert_eq!(system_root(&world, grandchild), Some(grandchild), "a plain object breaks the chain");
        assert_eq!(system_root(&world, plain), None);
    }

    #[test]
    fn seeds_are_fixed_or_new_each_time() {
        let mut seeds = ParticleSeeds::default();
        let e = Entity::from_raw_u32(3).unwrap();
        let mut ps = ParticleSystem::default();
        assert_ne!(seeds.next(&ps, e), seeds.next(&ps, e));
        ps.main.random_seed = 9;
        assert_eq!(seeds.next(&ps, e), 9);
    }
}
