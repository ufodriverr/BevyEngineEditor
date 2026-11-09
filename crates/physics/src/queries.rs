//! Physics queries (Unity's `Physics.Raycast`, `RaycastAll`, `SphereCast`,
//! `CapsuleCast`, `BoxCast`, `OverlapSphere`, `OverlapBox`, `OverlapCapsule`,
//! `CheckSphere` / `CheckBox` / `CheckCapsule`) that respect the project's
//! layers (Project Settings > Physics: Ignore Raycast is skipped unless asked
//! for), can pass through triggers, and can pass through yourself or a whole
//! hierarchy. The rules are `editor_runtime::physics_query::QueryFilter`'s.
//!
//! - [`PhysicsQueries`]: a system parameter for Rust games, over avian's
//!   `SpatialQuery` (its bounding volume tree: fast with many colliders).
//! - [`ColliderSet`]: the same queries over a snapshot of colliders. Scripts
//!   use it (they run on a copy of the world), and so does the editor through
//!   `PhysicsQueryHooks`, where in Edit mode the colliders are built from
//!   their `Collider3d` components on the fly (avian's only exist in Play).

use avian3d::collision::collider::contact_query;
use avian3d::prelude::*;
use bevy::ecs::system::{SystemParam, SystemState};
use bevy::prelude::*;
use editor_runtime::physics_debug::{PhysicsQueryLog, QueryRecord, QuerySource};
use editor_runtime::physics_query::{PhysicsQueryFns, PhysicsQueryHooks};
use editor_runtime::project::{GameSettings, PhysicsSettings};
use editor_runtime::{EditorOnly, GltfModel, MeshPrimitive};

pub use editor_runtime::physics_query::{QueryFilter, QueryHit, QueryLayers, QueryProject, QueryShape, QueryTriggers};
use editor_runtime::hitbox::HitboxHit;

use crate::shapes::{self, Built};
use crate::{BodyKind, CharacterController3d, Collider3d, PhysicsColliderApplied, RigidBody3d};

pub(crate) fn build(app: &mut App) {
    app.world_mut().get_resource_or_init::<PhysicsQueryHooks>().physics = Some(PhysicsQueryFns {
        raycast: hook_raycast,
        raycast_all: hook_raycast_all,
        shape_cast: hook_shape_cast,
        shape_cast_all: hook_shape_cast_all,
        overlap: hook_overlap,
        bounds: hook_bounds,
        has_collider,
        layer: collider_layer,
    });
}

/// The avian collider of a query shape, with its center and rotation.
pub fn shape_collider(shape: &QueryShape) -> (Collider, Vec3, Quat) {
    let (center, rotation) = shape.pose();
    let collider = match *shape {
        QueryShape::Sphere { radius, .. } => Collider::sphere(radius.abs().max(1e-4)),
        QueryShape::Box { half_extents, .. } => {
            let s = (half_extents.abs() * 2.0).max(Vec3::splat(1e-4));
            Collider::cuboid(s.x, s.y, s.z)
        }
        QueryShape::Capsule { a, b, radius } => Collider::capsule(radius.abs().max(1e-4), a.distance(b)),
    };
    (collider, center, rotation)
}

/// What [`QueryLayers::Default`] means in a project: every layer but Ignore Raycast.
pub fn default_mask(settings: Option<&PhysicsSettings>) -> u32 {
    match settings {
        Some(s) => s.raycast_mask(),
        None => PhysicsSettings::default().raycast_mask(),
    }
}

// ---------------------------------------------------------------------------
// PhysicsQueries: for Rust games (Play mode, avian's live colliders)
// ---------------------------------------------------------------------------

/// Physics queries for game systems:
///
/// ```ignore
/// fn shoot(q: PhysicsQueries, me: Query<(Entity, &GlobalTransform), With<Player>>) {
///     let (e, at) = me.single().unwrap();
///     let filter = QueryFilter::new().excluding(q.hierarchy(e)).ignore_triggers();
///     if let Some(hit) = q.raycast(at.translation(), at.forward().into(), 100.0, &filter) {
///         info!("hit {} at {} (normal {})", hit.entity, hit.point, hit.normal);
///     }
/// }
/// ```
///
/// Directions need not be unit length; a zero direction hits nothing.
/// Distances are along the unit direction. A ray that starts inside a
/// collider hits it at distance 0.
#[derive(SystemParam)]
pub struct PhysicsQueries<'w, 's> {
    spatial: SpatialQuery<'w, 's>,
    settings: Option<Res<'w, GameSettings>>,
    sensors: Query<'w, 's, (), With<Sensor>>,
    collider_of: Query<'w, 's, &'static ColliderOf>,
    applied: Query<'w, 's, &'static PhysicsColliderApplied>,
    children: Query<'w, 's, &'static Children>,
    hitboxes: crate::hitbox::HitboxLookup<'w, 's>,
    /// The Physics Debugger's "Show script queries": each query records
    /// itself here while it is on.
    log: Option<Res<'w, PhysicsQueryLog>>,
}

impl PhysicsQueries<'_, '_> {
    /// The project's physics settings (layers), when the app has them.
    pub fn settings(&self) -> Option<&PhysicsSettings> {
        self.settings.as_deref().map(|s| &s.physics)
    }

    /// What the project's settings mean for queries (Default layers, Queries Hit Triggers).
    pub fn project(&self) -> QueryProject {
        self.settings().map(QueryProject::of).unwrap_or_default()
    }

    /// Hand the query to the Physics Debugger while it records them.
    fn note(&self, make: impl FnOnce() -> QueryRecord) {
        if let Some(log) = self.log.as_deref() {
            log.record(make);
        }
    }

    /// Layers by name (Project Settings > Physics > Layers); an unknown name
    /// is an error listing the project's layers.
    pub fn layers<S: AsRef<str>>(&self, names: &[S]) -> Result<QueryLayers, String> {
        let defaults = PhysicsSettings::default();
        QueryLayers::named(self.settings().unwrap_or(&defaults), names)
    }

    /// `root` and every entity below it: pass it to [`QueryFilter::excluding`]
    /// so a query ignores a whole object (a character and its weapon models).
    pub fn hierarchy(&self, root: Entity) -> Vec<Entity> {
        std::iter::once(root).chain(self.children.iter_descendants(root)).collect()
    }

    /// The rigid body a collider belongs to (None for a static collider
    /// without a `RigidBody3d`). A hitbox's is its character (the object with
    /// the character controller or rigid body above it, else its model), so
    /// excluding a character passes through its hitboxes too.
    pub fn body_of(&self, collider: Entity) -> Option<Entity> {
        if let Some(character) = self.hitboxes.character(collider) {
            return Some(character);
        }
        let body = self.collider_of.get(collider).ok()?.body;
        let implicit_static = self.applied.get(body).is_ok_and(|a| a.implicit_static);
        (!implicit_static).then_some(body)
    }

    /// The hitbox a hit collider is: its name, damage multiplier, bone and
    /// character (None: not a hitbox).
    pub fn hitbox(&self, collider: Entity) -> Option<HitboxHit> {
        self.hitboxes.hit(collider)
    }

    fn spatial_filter(&self, filter: &QueryFilter) -> SpatialQueryFilter {
        SpatialQueryFilter::from_mask(LayerMask(filter.layers.bits(default_mask(self.settings()))))
    }

    fn seen(&self, filter: &QueryFilter, e: Entity) -> bool {
        filter.passes(e, self.body_of(e), self.sensors.contains(e), self.project().queries_hit_triggers)
    }

    /// The nearest collider along a ray (Unity's `Physics.Raycast`).
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
        self.raycast_where(origin, dir, max_distance, filter, &|_| true)
    }

    /// [`raycast`](Self::raycast) that also passes through colliders for which
    /// `keep` says false (e.g. dead characters).
    pub fn raycast_where(&self, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter, keep: &dyn Fn(Entity) -> bool) -> Option<QueryHit> {
        let dir = Dir3::new(dir).ok()?;
        let hit_triggers = self.project().queries_hit_triggers;
        let pred = |e: Entity| filter.passes(e, self.body_of(e), self.sensors.contains(e), hit_triggers) && keep(e);
        let hit = self
            .spatial
            .cast_ray_predicate(origin, dir, max_distance.max(0.0), true, &self.spatial_filter(filter), &pred)
            .map(|h| QueryHit { entity: h.entity, body: self.body_of(h.entity), point: origin + *dir * h.distance, normal: h.normal, distance: h.distance });
        self.note(|| QueryRecord::ray(origin, *dir, max_distance, hit.as_slice(), QuerySource::Game));
        hit
    }

    /// Every collider along a ray, nearest first (Unity's `Physics.RaycastAll`).
    pub fn raycast_all(&self, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
        let Ok(dir) = Dir3::new(dir) else { return Vec::new() };
        let mut out = Vec::new();
        self.spatial.ray_hits_callback(origin, dir, max_distance.max(0.0), true, &self.spatial_filter(filter), |h| {
            if self.seen(filter, h.entity) {
                out.push(QueryHit { entity: h.entity, body: self.body_of(h.entity), point: origin + *dir * h.distance, normal: h.normal, distance: h.distance });
            }
            true
        });
        out.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        self.note(|| QueryRecord::ray(origin, *dir, max_distance, &out, QuerySource::Game));
        out
    }

    /// The nearest collider a shape meets moving along `dir` (Unity's
    /// `SphereCast` / `CapsuleCast` / `BoxCast`). A collider the shape
    /// already overlaps at the start is hit at distance 0.
    pub fn shape_cast(&self, shape: &QueryShape, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
        self.shape_cast_where(shape, dir, max_distance, filter, &|_| true)
    }

    /// [`shape_cast`](Self::shape_cast) with an extra pass-through test.
    pub fn shape_cast_where(&self, shape: &QueryShape, dir: Vec3, max_distance: f32, filter: &QueryFilter, keep: &dyn Fn(Entity) -> bool) -> Option<QueryHit> {
        let dir = Dir3::new(dir).ok()?;
        let (collider, center, rotation) = shape_collider(shape);
        let hit_triggers = self.project().queries_hit_triggers;
        let pred = |e: Entity| filter.passes(e, self.body_of(e), self.sensors.contains(e), hit_triggers) && keep(e);
        let config = ShapeCastConfig::from_max_distance(max_distance.max(0.0));
        let hit = self
            .spatial
            .cast_shape_predicate(&collider, center, rotation, dir, &config, &self.spatial_filter(filter), &pred)
            .map(|h| QueryHit { entity: h.entity, body: self.body_of(h.entity), point: h.point1, normal: h.normal1, distance: h.distance });
        self.note(|| QueryRecord::cast(shape, *dir, max_distance, hit.as_slice(), QuerySource::Game));
        hit
    }

    /// Every collider a shape meets moving along `dir`, nearest first
    /// (Unity's `SphereCastAll` / `CapsuleCastAll` / `BoxCastAll`).
    pub fn shape_cast_all(&self, shape: &QueryShape, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
        let Ok(dir) = Dir3::new(dir) else { return Vec::new() };
        let (collider, center, rotation) = shape_collider(shape);
        let config = ShapeCastConfig::from_max_distance(max_distance.max(0.0));
        let mut out = Vec::new();
        self.spatial.shape_hits_callback(&collider, center, rotation, dir, &config, &self.spatial_filter(filter), |h| {
            if self.seen(filter, h.entity) {
                out.push(QueryHit { entity: h.entity, body: self.body_of(h.entity), point: h.point1, normal: h.normal1, distance: h.distance });
            }
            true
        });
        out.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        self.note(|| QueryRecord::cast(shape, *dir, max_distance, &out, QuerySource::Game));
        out
    }

    /// Unity's `Physics.SphereCastAll`.
    pub fn sphere_cast_all(&self, origin: Vec3, radius: f32, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
        self.shape_cast_all(&QueryShape::Sphere { center: origin, radius }, dir, max_distance, filter)
    }

    /// Unity's `Physics.CapsuleCastAll`.
    pub fn capsule_cast_all(&self, a: Vec3, b: Vec3, radius: f32, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
        self.shape_cast_all(&QueryShape::Capsule { a, b, radius }, dir, max_distance, filter)
    }

    /// Unity's `Physics.BoxCastAll`.
    pub fn box_cast_all(&self, center: Vec3, half_extents: Vec3, rotation: Quat, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
        self.shape_cast_all(&QueryShape::Box { center, half_extents, rotation }, dir, max_distance, filter)
    }

    /// Unity's `Physics.SphereCast`.
    pub fn sphere_cast(&self, origin: Vec3, radius: f32, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
        self.shape_cast(&QueryShape::Sphere { center: origin, radius }, dir, max_distance, filter)
    }

    /// Unity's `Physics.CapsuleCast` (the centers of the end spheres, and the radius).
    pub fn capsule_cast(&self, a: Vec3, b: Vec3, radius: f32, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
        self.shape_cast(&QueryShape::Capsule { a, b, radius }, dir, max_distance, filter)
    }

    /// Unity's `Physics.BoxCast`.
    pub fn box_cast(&self, center: Vec3, half_extents: Vec3, rotation: Quat, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
        self.shape_cast(&QueryShape::Box { center, half_extents, rotation }, dir, max_distance, filter)
    }

    /// The colliders a shape overlaps (Unity's `OverlapSphere` / `OverlapBox` / `OverlapCapsule`).
    pub fn overlap(&self, shape: &QueryShape, filter: &QueryFilter) -> Vec<Entity> {
        self.overlap_up_to(shape, filter, usize::MAX)
    }

    fn overlap_up_to(&self, shape: &QueryShape, filter: &QueryFilter, limit: usize) -> Vec<Entity> {
        let (collider, center, rotation) = shape_collider(shape);
        let mut out = Vec::new();
        self.spatial.shape_intersections_callback(&collider, center, rotation, &self.spatial_filter(filter), |e| {
            if self.seen(filter, e) {
                out.push(e);
            }
            out.len() < limit
        });
        self.note(|| QueryRecord::overlap(shape, &out, QuerySource::Game));
        out
    }

    pub fn overlap_sphere(&self, center: Vec3, radius: f32, filter: &QueryFilter) -> Vec<Entity> {
        self.overlap(&QueryShape::Sphere { center, radius }, filter)
    }

    pub fn overlap_box(&self, center: Vec3, half_extents: Vec3, rotation: Quat, filter: &QueryFilter) -> Vec<Entity> {
        self.overlap(&QueryShape::Box { center, half_extents, rotation }, filter)
    }

    pub fn overlap_capsule(&self, a: Vec3, b: Vec3, radius: f32, filter: &QueryFilter) -> Vec<Entity> {
        self.overlap(&QueryShape::Capsule { a, b, radius }, filter)
    }

    /// Whether anything overlaps the shape (Unity's `CheckSphere` / `CheckBox` / `CheckCapsule`).
    pub fn check(&self, shape: &QueryShape, filter: &QueryFilter) -> bool {
        !self.overlap_up_to(shape, filter, 1).is_empty()
    }

    pub fn check_sphere(&self, center: Vec3, radius: f32, filter: &QueryFilter) -> bool {
        self.check(&QueryShape::Sphere { center, radius }, filter)
    }

    pub fn check_box(&self, center: Vec3, half_extents: Vec3, rotation: Quat, filter: &QueryFilter) -> bool {
        self.check(&QueryShape::Box { center, half_extents, rotation }, filter)
    }

    pub fn check_capsule(&self, a: Vec3, b: Vec3, radius: f32, filter: &QueryFilter) -> bool {
        self.check(&QueryShape::Capsule { a, b, radius }, filter)
    }
}

// ---------------------------------------------------------------------------
// ColliderSet: the same queries over a snapshot (scripts, the editor)
// ---------------------------------------------------------------------------

/// One collider of a [`ColliderSet`], placed in the world.
#[derive(Clone, Debug)]
pub struct SnapshotCollider {
    pub entity: Entity,
    /// Its rigid body (`RigidBody3d` or a character controller), None when static.
    pub body: Option<Entity>,
    pub collider: Collider,
    pub position: Vec3,
    pub rotation: Quat,
    /// Its layer's bit.
    pub layer_bits: u32,
    pub sensor: bool,
    pub aabb: ColliderAabb,
}

/// A snapshot of colliders and the queries over it (brute force with a
/// bounds test first: fine for the editor's calls and a script's frame).
#[derive(Clone, Debug, Default)]
pub struct ColliderSet {
    pub colliders: Vec<SnapshotCollider>,
    /// What [`QueryLayers::Default`] and [`QueryTriggers::UseGlobal`] mean in this project.
    pub project: QueryProject,
    /// The colliders that are hitboxes, and what they are.
    pub hitboxes: std::collections::HashMap<Entity, HitboxHit>,
}

/// An object's world transform from the `Transform`s up its hierarchy (right
/// after an edit, before Bevy propagates `GlobalTransform`).
pub fn world_pose(world: &World, e: Entity) -> GlobalTransform {
    let local = |x: Entity| -> GlobalTransform {
        match world.get::<Transform>(x) {
            Some(t) => GlobalTransform::from(*t),
            None => world.get::<GlobalTransform>(x).copied().unwrap_or_default(),
        }
    };
    let mut global = local(e);
    let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
    let mut guard = 0;
    while let Some(p) = cur {
        guard += 1;
        if guard > 1024 {
            break;
        }
        global = local(p) * global;
        cur = world.get::<ChildOf>(p).map(|c| c.parent());
    }
    global
}

/// The nearest `RigidBody3d` on `e` or above it.
fn authored_body(world: &World, e: Entity) -> Option<Entity> {
    let mut cur = Some(e);
    let mut guard = 0;
    while let Some(c) = cur {
        if world.get::<RigidBody3d>(c).is_some() {
            return Some(c);
        }
        guard += 1;
        if guard > 1024 {
            return None;
        }
        cur = world.get::<ChildOf>(c).map(|p| p.parent());
    }
    None
}

/// A character controller's collider: a capsule whose bottom is at its origin
/// (as `character.rs` builds it in Play).
fn controller_collider(cc: &CharacterController3d) -> Collider {
    let radius = cc.radius.max(0.01);
    let length = (cc.height - 2.0 * radius).max(0.0);
    Collider::compound(vec![(Vec3::Y * (length * 0.5 + radius), Quat::IDENTITY, Collider::capsule(radius, length))])
}

fn union(a: ColliderAabb, b: ColliderAabb) -> ColliderAabb {
    ColliderAabb { min: a.min.min(b.min), max: a.max.max(b.max) }
}

impl ColliderSet {
    fn project_settings(world: &World) -> (QueryProject, PhysicsSettings) {
        let settings = world.get_resource::<GameSettings>().map(|s| s.physics.clone()).unwrap_or_default();
        (QueryProject::of(&settings), settings)
    }

    /// avian's live colliders (Play mode).
    pub fn from_physics(world: &mut World) -> Self {
        let mut set = Self { project: Self::project_settings(world).0, ..default() };
        set.add_live(world, None);
        set
    }

    /// The scene's colliders as they are now: avian's live ones where Play
    /// built them, the others built from their `Collider3d` /
    /// `CharacterController3d` (Edit mode). With `only`, just those entities'.
    pub fn from_scene(world: &mut World, only: Option<&[Entity]>) -> Self {
        let (project, settings) = Self::project_settings(world);
        let mut set = Self { project, ..default() };
        set.add_live(world, only);
        let mut parts: SystemState<(Query<&Children>, Query<(&Transform, Option<&Mesh3d>, Option<&ChildOf>)>)> = SystemState::new(world);
        let authored: Vec<Entity> = world
            .query_filtered::<Entity, (With<Collider3d>, Without<Collider>, Without<EditorOnly>)>()
            .iter(world)
            .filter(|e| only.is_none_or(|o| o.contains(e)))
            .collect();
        let controllers: Vec<Entity> = world
            .query_filtered::<Entity, (With<CharacterController3d>, Without<Collider>, Without<Collider3d>, Without<EditorOnly>)>()
            .iter(world)
            .filter(|e| only.is_none_or(|o| o.contains(e)))
            .collect();
        let world: &World = world;
        let Ok((children, parts)) = parts.get(world) else { return set };
        let Some(meshes) = world.get_resource::<Assets<Mesh>>() else { return set };
        let terrains = world.get_resource::<editor_runtime::terrain::TerrainStore>();
        let layer_bits = |name: &str| settings.layer_masks(name).0;
        for e in authored {
            let Some(col) = world.get::<Collider3d>(e) else { continue };
            let prim = world.get::<MeshPrimitive>(e);
            let pro = world.get::<editor_runtime::pro_mesh::ProMesh>(e);
            let is_model = world.get::<GltfModel>(e).is_some();
            let rb = world.get::<RigidBody3d>(e);
            let dynamic = rb.is_some_and(|r| r.kind == BodyKind::Dynamic);
            let terrain = world.get::<editor_runtime::terrain::Terrain>(e).filter(|_| col.shape == crate::ColliderShape::Auto);
            let built = match terrain {
                Some(t) => match terrains.and_then(|s| s.get(&t.data)) {
                    Some(data) => Built::Ready(shapes::terrain_collider(t, data, col.offset)),
                    None => Built::Pending,
                },
                None => {
                    let sprite = world
                        .get::<bevy::camera::primitives::Aabb>(e)
                        .filter(|_| world.get::<editor_runtime::SpriteRenderer>(e).is_some())
                        .map(|a| (a.center.truncate(), a.half_extents.truncate() * 2.0));
                    shapes::build_collider(e, col, prim, pro, sprite, is_model, dynamic, meshes, &children, &parts)
                }
            };
            let Built::Ready(collider) = built else { continue };
            // A hitbox's body is its character.
            let hitbox = crate::hitbox::hitbox_hit(world, e);
            let body = hitbox.as_ref().map(|h| h.character).or_else(|| authored_body(world, e));
            set.push(world, e, collider, body, layer_bits(&col.layer), col.sensor);
            if let Some(h) = hitbox {
                set.hitboxes.insert(e, h);
            }
        }
        for e in controllers {
            let Some(cc) = world.get::<CharacterController3d>(e) else { continue };
            set.push(world, e, controller_collider(cc), Some(e), layer_bits(&cc.layer), false);
        }
        set
    }

    fn push(&mut self, world: &World, entity: Entity, mut collider: Collider, body: Option<Entity>, layer_bits: u32, sensor: bool) {
        let (scale, rotation, position) = world_pose(world, entity).to_scale_rotation_translation();
        collider.set_scale(scale, 10);
        let aabb = collider.aabb(position, rotation);
        self.colliders.push(SnapshotCollider { entity, body, collider, position, rotation, layer_bits, sensor, aabb });
    }

    fn add_live(&mut self, world: &mut World, only: Option<&[Entity]>) {
        let mut q = world.query::<(Entity, &Collider, &Position, &Rotation, Option<&CollisionLayers>, &ColliderAabb, Has<Sensor>, Option<&ColliderOf>)>();
        let mut found: Vec<(SnapshotCollider, Option<Entity>)> = Vec::new();
        for (e, c, p, r, layers, aabb, sensor, of) in q.iter(world) {
            if only.is_some_and(|o| !o.contains(&e)) {
                continue;
            }
            // A collider without CollisionLayers is on the first layer (avian's default too).
            let layer_bits = layers.map_or(1, |l| l.memberships.0);
            let collider = SnapshotCollider { entity: e, body: None, collider: c.clone(), position: p.0, rotation: r.0, layer_bits, sensor, aabb: *aabb };
            found.push((collider, of.map(|o| o.body)));
        }
        for (mut c, body) in found {
            // A collider Play made static (no RigidBody3d) has no body, as in Edit mode.
            c.body = body.filter(|b| world.get::<PhysicsColliderApplied>(*b).is_none_or(|a| !a.implicit_static));
            // A hitbox's body is its character.
            if let Some(h) = crate::hitbox::hitbox_hit(world, c.entity) {
                c.body = Some(h.character);
                self.hitboxes.insert(c.entity, h);
            }
            self.colliders.push(c);
        }
    }

    /// The hitbox a collider of the set is (its name, damage multiplier, bone
    /// and character), None when it is not one.
    pub fn hitbox(&self, collider: Entity) -> Option<&HitboxHit> {
        self.hitboxes.get(&collider)
    }

    fn seen<'a>(&'a self, filter: &'a QueryFilter) -> impl Iterator<Item = &'a SnapshotCollider> + 'a {
        self.colliders.iter().filter(move |c| filter.accepts(c.entity, c.body, c.sensor, c.layer_bits, &self.project))
    }

    /// The nearest collider along a ray.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
        self.raycast_all(origin, dir, max_distance, filter).into_iter().next()
    }

    /// Every collider along a ray, nearest first (one hit per collider).
    pub fn raycast_all(&self, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
        let Some(dir) = dir.try_normalize() else { return Vec::new() };
        let max = max_distance.max(0.0);
        let mut out: Vec<QueryHit> = self
            .seen(filter)
            .filter_map(|c| {
                let (distance, normal) = c.collider.cast_ray(c.position, c.rotation, origin, dir, max, true)?;
                Some(QueryHit { entity: c.entity, body: c.body, point: origin + dir * distance, normal, distance })
            })
            .collect();
        out.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        out
    }

    /// The nearest collider a shape meets moving along `dir` (a collider it
    /// already overlaps is hit at distance 0).
    pub fn shape_cast(&self, shape: &QueryShape, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
        self.shape_cast_all(shape, dir, max_distance, filter).into_iter().next()
    }

    /// Every collider a shape meets moving along `dir`, nearest first (one
    /// hit per collider; Unity's `SphereCastAll` / `CapsuleCastAll` / `BoxCastAll`).
    pub fn shape_cast_all(&self, shape: &QueryShape, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
        let Some(dir) = dir.try_normalize() else { return Vec::new() };
        let max = max_distance.max(0.0);
        let (collider, center, rotation) = shape_collider(shape);
        let start = collider.aabb(center, rotation);
        let reach = if max.is_finite() { max } else { 1.0e6 };
        let swept = union(start, collider.aabb(center + dir * reach, rotation));
        let mut out: Vec<QueryHit> = Vec::new();
        for c in self.seen(filter) {
            if !c.aabb.intersects(&swept) {
                continue;
            }
            let Ok(Some(toi)) = contact_query::time_of_impact(
                &c.collider,
                Position(c.position),
                Rotation(c.rotation),
                LinearVelocity(Vec3::ZERO),
                &collider,
                Position(center),
                Rotation(rotation),
                LinearVelocity(dir),
                max,
            ) else {
                continue;
            };
            out.push(QueryHit {
                entity: c.entity,
                body: c.body,
                point: c.position + c.rotation * toi.point1,
                normal: (c.rotation * toi.normal1).normalize_or_zero(),
                distance: toi.time_of_impact,
            });
        }
        out.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        out
    }

    /// The point on the colliders of `owner` (a collider, or a body with its
    /// child colliders) nearest to `point`; `point` itself when it is inside
    /// one (Unity's `Collider.ClosestPoint`). None when it has no collider in
    /// the set.
    pub fn closest_point(&self, owner: Entity, point: Vec3) -> Option<Vec3> {
        self.colliders
            .iter()
            .filter(|c| c.entity == owner || c.body == Some(owner))
            .map(|c| c.collider.project_point(c.position, c.rotation, point, true).0)
            .min_by(|a, b| a.distance_squared(point).total_cmp(&b.distance_squared(point)))
    }

    /// The colliders a shape overlaps, at most `limit` of them.
    pub fn overlap(&self, shape: &QueryShape, filter: &QueryFilter, limit: usize) -> Vec<Entity> {
        let (collider, center, rotation) = shape_collider(shape);
        let area = collider.aabb(center, rotation);
        let mut out = Vec::new();
        for c in self.seen(filter) {
            if out.len() >= limit {
                break;
            }
            if !c.aabb.intersects(&area) {
                continue;
            }
            if contact_query::intersection_test(&collider, Position(center), Rotation(rotation), &c.collider, Position(c.position), Rotation(c.rotation))
                .unwrap_or(false)
            {
                out.push(c.entity);
            }
        }
        out
    }

    /// The world box (min, max) around all colliders, and how many there are.
    pub fn bounds(&self) -> Option<(Vec3, Vec3, usize)> {
        let first = self.colliders.first()?;
        let all = self.colliders.iter().fold(first.aabb, |acc, c| union(acc, c.aabb));
        Some((all.min, all.max, self.colliders.len()))
    }
}

// ---------------------------------------------------------------------------
// The editor's hooks
// ---------------------------------------------------------------------------

fn hook_raycast(world: &mut World, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
    ColliderSet::from_scene(world, None).raycast(origin, dir, max_distance, filter)
}

fn hook_raycast_all(world: &mut World, origin: Vec3, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
    ColliderSet::from_scene(world, None).raycast_all(origin, dir, max_distance, filter)
}

fn hook_shape_cast(world: &mut World, shape: &QueryShape, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Option<QueryHit> {
    ColliderSet::from_scene(world, None).shape_cast(shape, dir, max_distance, filter)
}

fn hook_shape_cast_all(world: &mut World, shape: &QueryShape, dir: Vec3, max_distance: f32, filter: &QueryFilter) -> Vec<QueryHit> {
    ColliderSet::from_scene(world, None).shape_cast_all(shape, dir, max_distance, filter)
}

fn hook_overlap(world: &mut World, shape: &QueryShape, filter: &QueryFilter) -> Vec<Entity> {
    ColliderSet::from_scene(world, None).overlap(shape, filter, usize::MAX)
}

fn hook_bounds(world: &mut World, entities: &[Entity]) -> Option<(Vec3, Vec3, usize)> {
    ColliderSet::from_scene(world, Some(entities)).bounds()
}

fn has_collider(world: &World, e: Entity) -> bool {
    world.get::<Collider3d>(e).is_some() || world.get::<CharacterController3d>(e).is_some()
}

fn collider_layer(world: &World, e: Entity) -> Option<String> {
    world
        .get::<Collider3d>(e)
        .map(|c| c.layer.clone())
        .or_else(|| world.get::<CharacterController3d>(e).map(|c| c.layer.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A floor (1 thick, top at y = 0), a wall on Ignore Raycast, a trigger
    /// and a child collider of a body, built from authoring components.
    fn scene() -> (World, Entity, Entity, Entity, Entity) {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.insert_resource(GameSettings::default());
        let floor = world
            .spawn((Transform::from_xyz(0.0, -0.5, 0.0), Collider3d { shape: crate::ColliderShape::Box { size: Vec3::new(20.0, 1.0, 20.0) }, ..default() }))
            .id();
        let wall = world
            .spawn((
                Transform::from_xyz(5.0, 1.0, 0.0),
                Collider3d { shape: crate::ColliderShape::Box { size: Vec3::new(1.0, 2.0, 4.0) }, layer: "Ignore Raycast".into(), ..default() },
            ))
            .id();
        let trigger = world
            .spawn((Transform::from_xyz(-5.0, 1.0, 0.0), Collider3d { shape: crate::ColliderShape::Sphere { radius: 1.0 }, sensor: true, ..default() }))
            .id();
        let body = world.spawn((Transform::from_xyz(0.0, 3.0, 0.0), RigidBody3d::default())).id();
        world.spawn((Transform::from_xyz(0.0, 0.0, 0.0), Collider3d { shape: crate::ColliderShape::Sphere { radius: 0.5 }, ..default() }, ChildOf(body)));
        (world, floor, wall, trigger, body)
    }

    #[test]
    fn edit_mode_colliders_answer_rays() {
        let (mut world, floor, wall, trigger, body) = scene();
        let set = ColliderSet::from_scene(&mut world, None);
        assert_eq!(set.colliders.len(), 4);
        let hit = set.raycast(Vec3::new(0.0, 10.0, 2.0), Vec3::NEG_Y, 100.0, &QueryFilter::new()).unwrap();
        assert_eq!(hit.entity, floor);
        assert!((hit.point.y).abs() < 1e-4 && hit.normal.distance(Vec3::Y) < 1e-4 && (hit.distance - 10.0).abs() < 1e-4);
        // The wall is on Ignore Raycast: skipped by default, hit with All layers.
        let side = |f: &QueryFilter| set.raycast(Vec3::new(0.0, 1.0, 0.0), Vec3::X, 100.0, f).map(|h| h.entity);
        assert_eq!(side(&QueryFilter::new()), None);
        assert_eq!(side(&QueryFilter::new().with_layers(QueryLayers::All)), Some(wall));
        // Triggers count unless ignored.
        let left = |f: &QueryFilter| set.raycast(Vec3::new(0.0, 1.0, 0.0), Vec3::NEG_X, 100.0, f).map(|h| h.entity);
        assert_eq!(left(&QueryFilter::new()), Some(trigger));
        assert_eq!(left(&QueryFilter::new().ignore_triggers()), None);
        // Excluding a body passes through its child colliders.
        let down = |f: &QueryFilter| set.raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::NEG_Y, 100.0, f).map(|h| (h.entity, h.body));
        assert_eq!(down(&QueryFilter::new()).unwrap().1, Some(body));
        assert_eq!(down(&QueryFilter::new().excluding([body])).unwrap().0, floor);
    }

    #[test]
    fn shapes_cast_and_overlap() {
        let (mut world, floor, _wall, trigger, _body) = scene();
        let set = ColliderSet::from_scene(&mut world, None);
        let f = QueryFilter::new().ignore_triggers();
        // A ball of radius 0.5 dropped from y = 10 at x = 3 lands touching the floor.
        let hit = set.shape_cast(&QueryShape::Sphere { center: Vec3::new(3.0, 10.0, 3.0), radius: 0.5 }, Vec3::NEG_Y, 100.0, &f).unwrap();
        assert_eq!(hit.entity, floor);
        assert!((hit.distance - 9.5).abs() < 1e-3, "{hit:?}");
        assert!(hit.normal.distance(Vec3::Y) < 1e-3 && hit.point.y.abs() < 1e-3, "{hit:?}");
        // A capsule lying along X, cast down: same floor.
        let cap = QueryShape::Capsule { a: Vec3::new(-1.0, 5.0, 3.0), b: Vec3::new(1.0, 5.0, 3.0), radius: 0.25 };
        assert!((set.shape_cast(&cap, Vec3::NEG_Y, 100.0, &f).unwrap().distance - 4.75).abs() < 1e-3);
        // Overlaps: the trigger ball, and the floor under a box resting in it.
        let at_trigger = QueryShape::Sphere { center: Vec3::new(-5.0, 1.5, 0.0), radius: 0.2 };
        assert_eq!(set.overlap(&at_trigger, &QueryFilter::new(), usize::MAX), vec![trigger]);
        assert!(set.overlap(&at_trigger, &f, usize::MAX).is_empty());
        let sunk = QueryShape::Box { center: Vec3::new(8.0, 0.0, 8.0), half_extents: Vec3::splat(0.5), rotation: Quat::IDENTITY };
        assert_eq!(set.overlap(&sunk, &f, usize::MAX), vec![floor]);
        let above = sunk.moved(Vec3::Y * 2.0);
        assert!(set.overlap(&above, &f, usize::MAX).is_empty());
    }

    #[test]
    fn casts_all_hit_in_order_through_layers_and_trigger_rules() {
        let (mut world, floor, wall, trigger, body) = scene();
        let mut set = ColliderSet::from_scene(&mut world, None);
        let child = set.colliders.iter().find(|c| c.body == Some(body)).unwrap().entity;
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;

        // A thin ball dropped from y = 10: the body's ball (top at 3.5), then the floor.
        let ball = QueryShape::Sphere { center: Vec3::new(0.0, 10.0, 0.0), radius: 0.25 };
        let hits = set.shape_cast_all(&ball, Vec3::NEG_Y, 100.0, &QueryFilter::new());
        let order: Vec<Entity> = hits.iter().map(|h| h.entity).collect();
        assert_eq!(order, vec![child, floor], "{hits:?}");
        assert!(close(hits[0].distance, 6.25) && close(hits[1].distance, 9.75), "{hits:?}");
        assert_eq!(hits[0].body, Some(body));
        assert!(hits[1].normal.distance(Vec3::Y) < 1e-3);
        // The nearest one alone, and a short cast that stops before the floor.
        assert_eq!(set.shape_cast(&ball, Vec3::NEG_Y, 100.0, &QueryFilter::new()).map(|h| h.entity), Some(child));
        assert_eq!(set.shape_cast_all(&ball, Vec3::NEG_Y, 7.0, &QueryFilter::new()).len(), 1);
        // Rays too.
        let ray = set.raycast_all(Vec3::new(0.0, 10.0, 0.0), Vec3::NEG_Y, 100.0, &QueryFilter::new());
        assert_eq!(ray.iter().map(|h| h.entity).collect::<Vec<_>>(), vec![child, floor]);
        assert!(close(ray[0].distance, 6.5) && close(ray[1].distance, 10.0));

        // Layers: the wall is on Ignore Raycast. A box cast toward it along +X.
        let cube = QueryShape::Box { center: Vec3::new(0.0, 1.0, 0.0), half_extents: Vec3::splat(0.25), rotation: Quat::IDENTITY };
        assert!(set.shape_cast(&cube, Vec3::X, 100.0, &QueryFilter::new()).is_none(), "skipped by default");
        let all = set.shape_cast(&cube, Vec3::X, 100.0, &QueryFilter::new().with_layers(QueryLayers::All)).unwrap();
        assert_eq!(all.entity, wall);
        assert!(close(all.distance, 4.25) && all.normal.distance(Vec3::NEG_X) < 1e-3, "{all:?}");
        let ignore_raycast = QueryLayers::named(&PhysicsSettings::default(), &["Ignore Raycast"]).unwrap();
        assert_eq!(set.shape_cast(&cube, Vec3::X, 100.0, &QueryFilter::new().with_layers(ignore_raycast)).map(|h| h.entity), Some(wall));
        let default_only = QueryLayers::named(&PhysicsSettings::default(), &["Default"]).unwrap();
        assert!(set.shape_cast(&cube, Vec3::X, 100.0, &QueryFilter::new().with_layers(default_only)).is_none());

        // Triggers (a ball cast toward the trigger along -X): UseGlobal follows
        // the project's Queries Hit Triggers; Collide and Ignore override it.
        let probe = QueryShape::Sphere { center: Vec3::new(0.0, 1.0, 0.0), radius: 0.25 };
        let toward = |set: &ColliderSet, f: QueryFilter| set.shape_cast(&probe, Vec3::NEG_X, 100.0, &f).map(|h| (h.entity, h.distance));
        let (e, d) = toward(&set, QueryFilter::new()).unwrap();
        assert!(e == trigger && close(d, 3.75), "{d}");
        assert_eq!(toward(&set, QueryFilter::new().ignore_triggers()), None);
        set.project.queries_hit_triggers = false;
        assert_eq!(toward(&set, QueryFilter::new()), None, "the project says no");
        assert_eq!(toward(&set, QueryFilter::new().hit_triggers()).map(|h| h.0), Some(trigger), "Collide hits anyway");
    }

    #[test]
    fn a_rotated_box_overlaps_what_it_turns_into() {
        let (mut world, _floor, wall, _trigger, body) = scene();
        let set = ColliderSet::from_scene(&mut world, None);
        let f = QueryFilter::new().with_layers(QueryLayers::All);
        // A long thin box beside the wall (x 2..8 at z = 3): the wall spans z -2..2.
        let beside = QueryShape::Box { center: Vec3::new(5.0, 1.0, 3.0), half_extents: Vec3::new(3.0, 0.1, 0.1), rotation: Quat::IDENTITY };
        assert!(set.overlap(&beside, &f, usize::MAX).is_empty());
        // Turned 90 degrees about Y it runs along Z (z 0..6) through the wall.
        let turned = QueryShape::Box {
            center: Vec3::new(5.0, 1.0, 3.0),
            half_extents: Vec3::new(3.0, 0.1, 0.1),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        };
        assert_eq!(set.overlap(&turned, &f, usize::MAX), vec![wall]);
        // Closest point on a body's colliders (its child ball, radius 0.5 at y = 3).
        let p = set.closest_point(body, Vec3::new(0.0, 3.0, 5.0)).unwrap();
        assert!(p.distance(Vec3::new(0.0, 3.0, 0.5)) < 1e-3, "{p}");
        let inside = set.closest_point(body, Vec3::new(0.0, 3.1, 0.0)).unwrap();
        assert!(inside.distance(Vec3::new(0.0, 3.1, 0.0)) < 1e-4, "inside: the point itself, not {inside}");
        assert_eq!(set.closest_point(Entity::from_raw_u32(77_777).unwrap(), Vec3::ZERO), None);
    }

    #[test]
    fn a_scaled_child_collider_sits_where_its_hierarchy_puts_it() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        let parent = world.spawn(Transform::from_xyz(10.0, 0.0, 0.0).with_scale(Vec3::splat(2.0))).id();
        let child = world.spawn((Transform::from_xyz(1.0, 0.0, 0.0), Collider3d { shape: crate::ColliderShape::Box { size: Vec3::ONE }, ..default() }, ChildOf(parent))).id();
        let set = ColliderSet::from_scene(&mut world, Some(&[child]));
        let (min, max, n) = set.bounds().unwrap();
        assert_eq!(n, 1);
        assert!(min.distance(Vec3::new(11.0, -1.0, -1.0)) < 1e-3 && max.distance(Vec3::new(13.0, 1.0, 1.0)) < 1e-3, "{min} {max}");
        // A controller without a Collider3d is its capsule, bottom at its origin.
        let cc = world.spawn((Transform::from_xyz(0.0, 0.0, 5.0), CharacterController3d::default())).id();
        let set = ColliderSet::from_scene(&mut world, Some(&[cc]));
        let (min, _, _) = set.bounds().unwrap();
        assert!(min.y.abs() < 1e-3, "{min}");
        assert_eq!(set.colliders[0].body, Some(cc));
    }
}
