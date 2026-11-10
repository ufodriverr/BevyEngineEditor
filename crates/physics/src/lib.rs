//! Unity-style rigid-body physics for editor scenes, powered by [avian3d].
//!
//! Scenes only store the plain authoring components [`RigidBody3d`],
//! [`Collider3d`] and [`CharacterController3d`]. While the game is playing
//! (`SimulationState::Playing`), they are turned into avian components
//! (`RigidBody`, `Collider`, `Friction`, …) and avian simulates them. While
//! editing or paused, avian's clock is paused, so nothing moves. The editor's
//! Stop restores the pre-play snapshot and removes every component added during
//! play, so the avian components never leak into edit mode or scene files.
//!
//! Unity semantics:
//! - A [`Collider3d`] without a [`RigidBody3d`] is a static collider (or part of
//!   the nearest ancestor body, like Unity's compound colliders).
//! - A [`RigidBody3d`] needs a collider (on itself or on children) to collide.
//! - Transform scale scales the collider.
//!
//! Collider wireframes are drawn in the editor's Scene view (render layer 31),
//! toggled with [`PhysicsDebugSettings::show_colliders`]. See `docs/PHYSICS.md`.

pub mod body;
mod character;
mod contacts;
mod debug;
mod gizmos;
pub mod hitbox;
mod ik_ground;
mod joints;
mod navigation;
pub mod particle_collision;
pub mod queries;
mod root_motion;
mod shape_edit;
mod shapes;
mod spline_collider;
pub mod third_person;

use avian3d::prelude::*;

/// Project Settings ▸ Physics ▸ Gravity (`project.ron`), whenever it changes.
fn apply_gravity(settings: Option<Res<editor_runtime::project::GameSettings>>, mut gravity: ResMut<Gravity>) {
    if let Some(s) = settings
        && s.is_changed()
    {
        let [x, y, z] = s.physics.gravity;
        gravity.0 = Vec3::new(x as f32, y as f32, z as f32);
    }
}
use bevy::prelude::*;
use editor_runtime::scene::SceneAppExt;
use editor_runtime::{EditorOnly, GltfModel, MeshPrimitive, SimulationState};

pub use avian3d;
pub use character::{
    CharacterController3d, CharacterLanded, CharacterLeftGround, CharacterState, CollisionFlags, ControllerColliderHit, ControllerHit,
    Turning,
};
pub use third_person::{ThirdPersonCamera, ThirdPersonCameraState};
pub use joints::{Joint3d, JointApplied, JointBroke, JointKind};
pub use queries::{ColliderSet, PhysicsQueries, QueryFilter, QueryHit, QueryLayers, QueryProject, QueryShape, QueryTriggers};
pub use body::{BodyCommandsExt, KinematicMove, push_body, set_sleeping};
pub use contacts::{
    CollisionEnter, CollisionExit, Contact, ContactKind, PhysicsReady, PhysicsWarmup, TriggerEnter, TriggerExit, physics_ready,
};
pub use editor_runtime::physics_debug::{BodyPush, ForceMode};
pub use editor_runtime::hitbox::{Hitbox, HitboxHit, Ragdoll, RagdollCommand, RagdollRequest, RagdollState};

/// Render layer of the editor's own helpers (`editor::helpers::EDITOR_LAYER`):
/// only the editor camera renders it, so collider wireframes never show up in a game.
pub const EDITOR_GIZMO_LAYER: usize = 31;

// ---------------------------------------------------------------------------
// Authoring components (saved in scenes)
// ---------------------------------------------------------------------------

/// How a [`RigidBody3d`] moves.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum BodyKind {
    /// Moved by gravity, forces and collisions.
    #[default]
    Dynamic,
    /// Never moves (walls, ground). Cheaper than a dynamic body.
    Static,
    /// Moved only by its velocity or by setting its transform (moving platforms);
    /// pushes dynamic bodies but is not pushed back.
    Kinematic,
}

/// Makes the entity a physics body (Unity's `Rigidbody`).
///
/// Add a [`Collider3d`] (on the same entity or on children) so it can collide.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct RigidBody3d {
    pub kind: BodyKind,
    /// Mass in kg. 0 = computed from the colliders' volume (density 1).
    pub mass: f32,
    /// Velocity at the start of play (world space, units/second).
    pub initial_velocity: Vec3,
    /// Slows down linear motion (0 = none, like Unity's `drag`).
    pub linear_damping: f32,
    /// Slows down rotation (Unity's `angularDrag`).
    pub angular_damping: f32,
    /// Multiplier for gravity (0 = floats, 1 = normal).
    pub gravity_scale: f32,
    /// Freeze movement along world axes.
    pub lock_position: BVec3,
    /// Freeze rotation around axes (e.g. `y: false, x/z: true` keeps a character upright).
    pub lock_rotation: BVec3,
    /// Continuous collision detection (swept CCD) for fast, small objects.
    pub ccd: bool,
    /// Let the body sleep when it comes to rest (saves CPU).
    pub can_sleep: bool,
    /// Smooth its drawn motion between physics steps (Unity's Rigidbody
    /// Interpolate). Physics steps at a fixed rate (64 a second by default),
    /// so without it a body seen at another frame rate moves in small jerks.
    pub interpolation: BodyInterpolation,
}

/// How a [`RigidBody3d`]'s Transform follows the physics steps between them
/// (Unity's `RigidbodyInterpolation`).
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum BodyInterpolation {
    /// The Transform jumps to each step's result.
    #[default]
    None,
    /// Eased between the last two steps (smooth, one step behind).
    Interpolate,
    /// Predicted from the velocity (no lag, can overshoot on hits).
    Extrapolate,
}

impl Default for RigidBody3d {
    fn default() -> Self {
        Self {
            kind: BodyKind::Dynamic,
            mass: 1.0,
            initial_velocity: Vec3::ZERO,
            linear_damping: 0.0,
            angular_damping: 0.05,
            gravity_scale: 1.0,
            lock_position: BVec3::FALSE,
            lock_rotation: BVec3::FALSE,
            ccd: false,
            can_sleep: true,
            interpolation: BodyInterpolation::None,
        }
    }
}

/// Collider shape of a [`Collider3d`]. Sizes are in local units (before the
/// entity's Transform scale, which is applied on top).
#[derive(Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum ColliderShape {
    /// Derived from the entity: its `MeshPrimitive` (cube → box, sphere → sphere,
    /// plane → thin box, cylinder, capsule, cone; torus → mesh), its glTF
    /// model or its ProBuilder mesh (`ProMesh`: triangle mesh for static,
    /// convex hull for dynamic bodies).
    #[default]
    Auto,
    Box {
        size: Vec3,
    },
    Sphere {
        radius: f32,
    },
    /// `length` is the length of the straight middle part (like Bevy's `Capsule3d`).
    Capsule {
        radius: f32,
        length: f32,
    },
    Cylinder {
        radius: f32,
        height: f32,
    },
    /// Convex hull of the entity's mesh (its `MeshPrimitive`, its `ProMesh`, or all meshes of its glTF model).
    ConvexFromMesh,
    /// Exact triangle mesh (best for static level geometry; poor for dynamic bodies).
    TrimeshFromMesh,
}

/// A collision shape (Unity's `Collider`). Without a [`RigidBody3d`] on the
/// entity or an ancestor, it is a static collider.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct Collider3d {
    pub shape: ColliderShape,
    /// Shape center relative to the entity (local units).
    pub offset: Vec3,
    /// Trigger: detects overlaps (`TriggerEnter` in Rust, `on_trigger` in
    /// scripts) but doesn't collide.
    pub sensor: bool,
    /// 0 = ice, ~0.5 = default, 1+ = rubber.
    pub friction: f32,
    /// Bounciness: 0 = no bounce, 1 = perfectly elastic.
    pub restitution: f32,
    /// Its collision layer (Project Settings ▸ Physics ▸ Layers; Unity's
    /// GameObject layer): the Layer Collision Matrix decides what it hits.
    #[reflect(@editor_runtime::AssetField::Layer)]
    pub layer: String,
    /// A physics material file (`*.physics.ron`: friction, bounciness and
    /// how they combine, shared like Unity's Physic Material). When set it
    /// replaces `friction` and `restitution`.
    #[reflect(@editor_runtime::AssetField::PhysicsMaterial)]
    pub material: String,
}

impl Default for Collider3d {
    fn default() -> Self {
        Self {
            shape: ColliderShape::Auto,
            offset: Vec3::ZERO,
            sensor: false,
            friction: 0.5,
            restitution: 0.0,
            layer: "Default".into(),
            material: String::new(),
        }
    }
}

/// What the Scene view draws (the Physics Debugger's settings; defined in
/// the runtime crate so the editor can use them without this crate).
pub use editor_runtime::physics_debug::PhysicsDebugSettings;

/// Runtime marker: avian body components were inserted from [`RigidBody3d`].
#[derive(Component, Clone, Copy, Debug)]
pub struct PhysicsBodyApplied;

/// Runtime marker: an avian `Collider` was built from [`Collider3d`] (or is pending
/// until a glTF model's meshes are loaded).
#[derive(Component, Clone, Copy, Debug)]
pub struct PhysicsColliderApplied {
    pub pending_mesh: bool,
    /// No `RigidBody3d` on the entity or its ancestors: a `RigidBody::Static` was added.
    pub implicit_static: bool,
}

/// System sets for ordering game code relative to physics setup.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum PhysicsSetupSystems {
    /// avian's collision starts and ends since the last frame become
    /// `CollisionEnter` / `CollisionExit` / `TriggerEnter` / `TriggerExit`
    /// (events and messages) and [`Contact`] messages (Play mode only,
    /// `Update`, first). See `contacts.rs`.
    Contacts,
    /// Authoring components → avian components (Play mode only, `Update`).
    Apply,
    /// Character controllers move (after `Apply`, Play mode only, `Update`).
    Characters,
}

pub struct PhysicsPlugin;

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        // No PhysicsDebugPlugin: the editor draws colliders itself (gizmos.rs).
        // The collision hooks keep hitboxes off character controllers (hitbox.rs).
        app.add_plugins(PhysicsPlugins::default().with_collision_hooks::<hitbox::HitboxPairs>());
        app.add_systems(PreUpdate, apply_gravity);
        editor_runtime::play::StopCleanup::add(app, remove_play_colliders);
        editor_runtime::play::StopCleanup::add(app, joints::remove_play_joints);
        editor_runtime::play::StopCleanup::add(app, spline_collider::remove_spline_colliders);

        app.register_scene_component::<RigidBody3d>("Physics")
            .register_scene_component::<Collider3d>("Physics")
            .register_scene_component::<CharacterController3d>("Physics")
            .register_scene_component::<ThirdPersonCamera>("Behaviour")
            .register_scene_component::<Joint3d>("Physics")
            .add_message::<JointBroke>()
            // What character controllers' moves did (landed, left the ground, hit something).
            .add_message::<CharacterLanded>()
            .add_message::<CharacterLeftGround>()
            .add_message::<ControllerColliderHit>()
            // Terrain edits rebuild heightfields (the runtime registers it; an app without it still runs).
            .add_message::<editor_runtime::terrain::TerrainEdited>()
            .register_type::<PhysicsDebugSettings>()
            .init_resource::<PhysicsDebugSettings>()
            .init_gizmo_group::<gizmos::ColliderGizmos>()
            .init_gizmo_group::<joints::JointGizmos>();
        debug::build(app);
        // Kinematic MovePosition / MoveRotation around the physics step.
        body::build(app);
        third_person::build(app);
        // NavMesh bake hooks (colliders, moving bodies) and the NavMeshAgent system.
        navigation::build(app);
        // Raycasts, shape casts and overlaps (games, scripts, the editor's queries).
        queries::build(app);
        // Particle systems' Collision ▸ World (ray casts against the colliders).
        particle_collision::build(app);
        // Foot placement's ground rays (Animation Rigging).
        ik_ground::build(app);
        // Hitboxes on bones and ragdolls.
        hitbox::build(app);
        // Root motion of Animators on characters and bodies.
        root_motion::build(app);
        // CollisionEnter / TriggerEnter… for game code and scripts, and PhysicsReady.
        contacts::build(app);
        editor_runtime::scene_pick::VolumePickerAppExt::add_volume_picker(app, "colliders", gizmos::pick_colliders);
        editor_runtime::shape_edit::ShapeEditorAppExt::add_shape_editor::<Collider3d>(app, shape_edit::EDITOR);

        app.configure_sets(
            Update,
            (PhysicsSetupSystems::Contacts, PhysicsSetupSystems::Apply, PhysicsSetupSystems::Characters)
                .chain()
                .run_if(in_state(SimulationState::Playing)),
        );
        app.add_systems(Startup, (gizmos::configure, joints::configure_gizmos, sync_physics_clock))
            .add_systems(OnEnter(SimulationState::Playing), sync_physics_clock)
            .add_systems(OnEnter(SimulationState::Paused), sync_physics_clock)
            .add_systems(OnEnter(SimulationState::Editing), sync_physics_clock)
            .add_systems(
                Update,
                (
                    apply_bodies,
                    apply_colliders,
                    remove_unauthored,
                    sync_collision_layers,
                    apply_physics_materials,
                    spline_collider::apply_spline_colliders,
                    joints::apply_joints,
                    joints::remove_unauthored_joints,
                    joints::break_joints,
                )
                    .chain()
                    .in_set(PhysicsSetupSystems::Apply),
            )
            .add_systems(
                Update,
                // The camera follows where the characters went this frame.
                (character::run_character_controllers, third_person::run_third_person_cameras)
                    .chain()
                    .in_set(PhysicsSetupSystems::Characters),
            )
            .add_systems(
                PostUpdate,
                (gizmos::draw_authoring_colliders, gizmos::draw_play_colliders, joints::draw_joints, debug::draw_contacts, debug::draw_queries),
            );
    }
}

/// Stop: take off the colliders Play built from [`Collider3d`] before the
/// editor strips the rest of what Play added. Stripped one component at a
/// time, `ColliderOf` could go before `Collider`: avian then moves the
/// collider to its standalone tree under a key the entity doesn't get, and
/// removing `Collider` afterwards leaves that proxy behind. The next Play
/// adds a second one, and the collider "touches itself" (a sensor reports
/// itself, CCD asserts). Colliders a game made before Play stay.
fn remove_play_colliders(world: &mut World) {
    let built: Vec<Entity> = world.query_filtered::<Entity, (With<Collider>, With<PhysicsColliderApplied>)>().iter(world).collect();
    for e in built {
        world.entity_mut(e).remove::<Collider>();
    }
}

/// Physics only advances while playing.
fn sync_physics_clock(state: Option<Res<State<SimulationState>>>, mut time: ResMut<Time<Physics>>) {
    let playing = state.is_some_and(|s| *s.get() == SimulationState::Playing);
    if playing {
        time.unpause();
    } else {
        time.pause();
    }
}

fn locked_axes(rb: &RigidBody3d) -> LockedAxes {
    let mut l = LockedAxes::new();
    if rb.lock_position.x {
        l = l.lock_translation_x();
    }
    if rb.lock_position.y {
        l = l.lock_translation_y();
    }
    if rb.lock_position.z {
        l = l.lock_translation_z();
    }
    if rb.lock_rotation.x {
        l = l.lock_rotation_x();
    }
    if rb.lock_rotation.y {
        l = l.lock_rotation_y();
    }
    if rb.lock_rotation.z {
        l = l.lock_rotation_z();
    }
    l
}

/// [`RigidBody3d`] → avian body components (on play start and whenever it changes).
#[allow(clippy::type_complexity)]
fn apply_bodies(
    mut commands: Commands,
    q: Query<
        (Entity, &RigidBody3d, Option<&RigidBody>, Has<PhysicsBodyApplied>, Has<editor_runtime::SpriteRenderer>),
        (Without<EditorOnly>, Or<(Changed<RigidBody3d>, Without<PhysicsBodyApplied>)>),
    >,
) {
    for (e, rb, current, applied, sprite) in &q {
        let kind = match rb.kind {
            BodyKind::Dynamic => RigidBody::Dynamic,
            BodyKind::Static => RigidBody::Static,
            BodyKind::Kinematic => RigidBody::Kinematic,
        };
        let mut ec = commands.entity(e);
        if current != Some(&kind) {
            ec.insert(kind);
        }
        ec.insert((
            LinearDamping(rb.linear_damping.max(0.0)),
            AngularDamping(rb.angular_damping.max(0.0)),
            GravityScale(rb.gravity_scale),
            // A sprite moves in its plane and turns only about z (2D).
            if sprite { locked_axes(rb).lock_translation_z().lock_rotation_x().lock_rotation_y() } else { locked_axes(rb) },
            PhysicsBodyApplied,
        ));
        if rb.mass > 0.0 {
            ec.insert((Mass(rb.mass), NoAutoMass));
        } else {
            ec.remove::<(Mass, NoAutoMass)>();
        }
        if rb.ccd {
            ec.insert(SweptCcd::default());
        } else {
            ec.remove::<SweptCcd>();
        }
        if rb.can_sleep {
            ec.remove::<SleepingDisabled>();
        } else {
            ec.insert(SleepingDisabled);
        }
        match rb.interpolation {
            BodyInterpolation::None => {
                ec.remove::<(TransformInterpolation, TransformExtrapolation)>();
            }
            BodyInterpolation::Interpolate => {
                ec.remove::<TransformExtrapolation>().insert(TransformInterpolation);
            }
            BodyInterpolation::Extrapolate => {
                ec.remove::<TransformInterpolation>().insert(TransformExtrapolation);
            }
        }
        if !applied {
            ec.insert(LinearVelocity(rb.initial_velocity));
        }
    }
}

/// [`Collider3d`] → avian `Collider` (+ material, sensor, collision events).
#[allow(clippy::type_complexity)]
fn apply_colliders(
    mut commands: Commands,
    q: Query<
        (
            Entity,
            Ref<Collider3d>,
            Option<Ref<MeshPrimitive>>,
            Option<Ref<editor_runtime::pro_mesh::ProMesh>>,
            Has<GltfModel>,
            Option<&RigidBody3d>,
            Option<&PhysicsColliderApplied>,
            Has<editor_runtime::SpriteRenderer>,
            Option<Ref<bevy::camera::primitives::Aabb>>,
            Option<Ref<editor_runtime::terrain::Terrain>>,
            Has<Hitbox>,
        ),
        Without<EditorOnly>,
    >,
    terrains: Option<Res<editor_runtime::terrain::TerrainStore>>,
    mut terrain_edits: MessageReader<editor_runtime::terrain::TerrainEdited>,
    meshes: Res<Assets<Mesh>>,
    children: Query<&Children>,
    parts: Query<(&Transform, Option<&Mesh3d>, Option<&ChildOf>)>,
    authored_bodies: Query<(), With<RigidBody3d>>,
    mut warmup: ResMut<PhysicsWarmup>,
) {
    // Colliders built in this pass wait for a physics step to be in the query tree.
    let mut built_any = false;
    // Terrain data files whose heights changed: their heightfields are rebuilt.
    let edited_terrains: std::collections::HashSet<String> = terrain_edits
        .read()
        .filter(|m| match m.change {
            editor_runtime::terrain::TerrainChange::Region { channels, .. } => channels.heights(),
            editor_runtime::terrain::TerrainChange::All => true,
        })
        .map(|m| editor_runtime::terrain::data_key(&m.data))
        .collect();
    for (e, col, prim, pro, is_model, rb, applied, is_sprite, aabb, terrain, is_hitbox) in &q {
        // A terrain's Auto collider is its heightfield.
        let terrain = terrain.filter(|_| col.shape == ColliderShape::Auto);
        // A sprite's Auto box follows its drawn rectangle (Bevy's Aabb: size,
        // sheet frame, anchor), which exists once its image has loaded.
        let sprite_box = is_sprite && prim.is_none() && col.shape == ColliderShape::Auto;
        let sprite = if is_sprite { aabb.as_ref().map(|a| (a.center.truncate(), a.half_extents.truncate() * 2.0)) } else { None };
        let changed = col.is_changed()
            || prim.as_ref().is_some_and(|p| p.is_changed())
            || pro.as_ref().is_some_and(|p| p.is_changed())
            || (sprite_box && aabb.as_ref().is_some_and(|a| a.is_changed()))
            || terrain.as_ref().is_some_and(|t| t.is_changed() || edited_terrains.contains(&editor_runtime::terrain::data_key(&t.data)));
        let needs = match applied {
            None => true,
            Some(a) => a.pending_mesh || changed,
        };
        if !needs {
            continue;
        }
        let dynamic = rb.is_some_and(|rb| rb.kind == BodyKind::Dynamic);
        // Unity semantics: a collider without a body (here or on an ancestor) is static.
        // A hitbox is its own kinematic body instead (hitbox.rs), never part of one above it.
        let implicit_static = rb.is_none() && !is_hitbox && !children_of_body(e, &parts, &authored_bodies);
        let built = if let Some(t) = terrain.as_deref() {
            let store = terrains.as_deref();
            match (store.and_then(|s| s.get(&t.data)), store.and_then(|s| s.error(&t.data))) {
                (Some(data), _) => shapes::Built::Ready(shapes::terrain_collider(t, data, col.offset)),
                (None, Some(err)) => shapes::Built::Failed(format!("terrain data: {err}")),
                (None, None) if t.data.trim().is_empty() => shapes::Built::Failed("the Terrain has no data file".into()),
                (None, None) => shapes::Built::Pending,
            }
        } else if sprite_box && sprite.is_none() {
            shapes::Built::Pending
        } else {
            shapes::build_collider(e, &col, prim.as_deref(), pro.as_deref(), sprite, is_model, dynamic, &meshes, &children, &parts)
        };
        let mut ec = commands.entity(e);
        match built {
            shapes::Built::Ready(collider) => {
                built_any = true;
                if sprite_box {
                    ec.insert(ColliderDensity(1.0 / shapes::SPRITE_DEPTH));
                } else {
                    ec.remove::<ColliderDensity>();
                }
                ec.insert((
                    collider,
                    Friction::new(col.friction.max(0.0)),
                    Restitution::new(col.restitution.clamp(0.0, 1.0)),
                    CollisionEventsEnabled,
                    PhysicsColliderApplied { pending_mesh: false, implicit_static },
                ));
                if implicit_static {
                    ec.insert(RigidBody::Static);
                }
                if col.sensor {
                    ec.insert(Sensor);
                } else {
                    ec.remove::<Sensor>();
                }
            }
            shapes::Built::Pending => {
                ec.insert(PhysicsColliderApplied { pending_mesh: true, implicit_static });
            }
            shapes::Built::Failed(msg) => {
                warn!("Collider3d on {e}: {msg}");
                ec.insert(PhysicsColliderApplied { pending_mesh: false, implicit_static });
            }
        }
    }
    if let Some(next) = warmup.after_setup(built_any) {
        *warmup = next;
    }
}

/// The physics material file a collider uses, loaded (runtime only).
#[derive(Component, Clone, Debug)]
pub struct PhysicsMaterialHandle(pub Handle<editor_runtime::physics_material::PhysicsMaterialAsset>);

fn combine_rule(c: editor_runtime::physics_material::Combine) -> CoefficientCombine {
    use editor_runtime::physics_material::Combine;
    match c {
        Combine::Average => CoefficientCombine::Average,
        Combine::Minimum => CoefficientCombine::Min,
        Combine::Multiply => CoefficientCombine::Multiply,
        Combine::Maximum => CoefficientCombine::Max,
    }
}

/// avian's friction and restitution for a physics material.
pub fn material_parts(m: &editor_runtime::physics_material::PhysicsMaterial) -> (Friction, Restitution) {
    (
        Friction {
            dynamic_coefficient: m.dynamic_friction.max(0.0),
            static_coefficient: m.static_friction.max(0.0),
            combine_rule: combine_rule(m.friction_combine),
        },
        Restitution { coefficient: m.bounciness.clamp(0.0, 1.0), combine_rule: combine_rule(m.bounce_combine) },
    )
}

/// A collider naming a physics material file takes its friction and bounce
/// (over its own fields): when it is built or changes, and for every user
/// when the file loads or changes (Bevy's asset events, hot reload too).
#[allow(clippy::type_complexity)]
fn apply_physics_materials(
    mut commands: Commands,
    server: Res<AssetServer>,
    assets: Res<Assets<editor_runtime::physics_material::PhysicsMaterialAsset>>,
    mut events: MessageReader<AssetEvent<editor_runtime::physics_material::PhysicsMaterialAsset>>,
    rebuilt: Query<(Entity, &Collider3d, Has<PhysicsMaterialHandle>), Or<(Changed<Collider3d>, Changed<PhysicsColliderApplied>)>>,
    users: Query<(Entity, &PhysicsMaterialHandle)>,
) {
    for (e, col, had) in &rebuilt {
        let path = col.material.trim();
        if path.is_empty() {
            if had {
                commands.entity(e).remove::<PhysicsMaterialHandle>();
            }
            continue;
        }
        let handle: Handle<editor_runtime::physics_material::PhysicsMaterialAsset> = server.load(path.to_string());
        if let Some(m) = assets.get(&handle) {
            commands.entity(e).insert(material_parts(&m.0));
        }
        commands.entity(e).insert(PhysicsMaterialHandle(handle));
    }
    let loaded: Vec<_> = events
        .read()
        .filter_map(|ev| match ev {
            AssetEvent::Added { id } | AssetEvent::LoadedWithDependencies { id } | AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    if loaded.is_empty() {
        return;
    }
    for (e, h) in &users {
        if loaded.contains(&h.0.id())
            && let Some(m) = assets.get(&h.0)
        {
            commands.entity(e).insert(material_parts(&m.0));
        }
    }
}

/// Each collider's avian `CollisionLayers` from its layer and the project's
/// Layer Collision Matrix: when the collider is built or its component
/// changes, and for all of them when the project's settings change.
#[allow(clippy::type_complexity)]
fn sync_collision_layers(
    mut commands: Commands,
    settings: Option<Res<editor_runtime::project::GameSettings>>,
    colliders: Query<(Entity, Ref<Collider3d>, Ref<PhysicsColliderApplied>)>,
    characters: Query<(Entity, Ref<CharacterController3d>, Ref<CharacterState>)>,
) {
    let Some(settings) = settings else { return };
    let all = settings.is_changed();
    let layers = |name: &str| {
        let (own, filters) = settings.physics.layer_masks(name);
        CollisionLayers::new(LayerMask(own), LayerMask(filters))
    };
    for (e, col, applied) in &colliders {
        if all || col.is_changed() || applied.is_added() {
            commands.entity(e).insert(layers(&col.layer));
        }
    }
    for (e, cc, state) in &characters {
        if all || cc.is_changed() || state.is_added() {
            commands.entity(e).insert(layers(&cc.layer));
        }
    }
}

/// Is there a [`RigidBody3d`] on an ancestor of `e`?
fn children_of_body(
    e: Entity,
    parts: &Query<(&Transform, Option<&Mesh3d>, Option<&ChildOf>)>,
    bodies: &Query<(), With<RigidBody3d>>,
) -> bool {
    let mut cur = e;
    for _ in 0..256 {
        let Ok((_, _, Some(parent))) = parts.get(cur) else { return false };
        cur = parent.parent();
        if bodies.contains(cur) {
            return true;
        }
    }
    false
}

/// Authoring component removed during play (e.g. from the inspector) → remove the avian side.
fn remove_unauthored(
    mut commands: Commands,
    bodies: Query<Entity, (With<PhysicsBodyApplied>, Without<RigidBody3d>)>,
    colliders: Query<(Entity, &PhysicsColliderApplied), Without<Collider3d>>,
) {
    for e in &bodies {
        commands.entity(e).remove::<(
            RigidBody,
            LinearDamping,
            AngularDamping,
            GravityScale,
            LockedAxes,
            Mass,
            NoAutoMass,
            SweptCcd,
            SleepingDisabled,
            TransformInterpolation,
            TransformExtrapolation,
            PhysicsBodyApplied,
        )>();
    }
    for (e, applied) in &colliders {
        let mut ec = commands.entity(e);
        ec.remove::<(
            Collider,
            ColliderDensity,
            Friction,
            Restitution,
            Sensor,
            CollisionEventsEnabled,
            PhysicsColliderApplied,
            PhysicsMaterialHandle,
        )>();
        if applied.implicit_static {
            ec.remove::<RigidBody>();
        }
    }
}
