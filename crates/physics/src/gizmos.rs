//! Collider wireframes on the editor's gizmo layer: in edit mode from the
//! authoring data ([`draw_authoring_colliders`]), while playing the real avian
//! colliders near the Scene camera ([`draw_play_colliders`]).

use avian3d::parry::shape::{SharedShape, Triangle, TypedShape};
use avian3d::prelude::{Collider, ColliderAabb, ColliderOf, RigidBody, Sensor, Sleeping};
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use editor_runtime::physics_debug::DebugBodyKind;
use editor_runtime::{EditorOnly, GltfModel, MeshPrimitive, SimulationState};

use crate::shapes::{ShapeDesc, describe};
use crate::{BodyKind, Collider3d, EDITOR_GIZMO_LAYER, PhysicsDebugSettings, RigidBody3d};

pub const COLLIDER_COLOR: Color = Color::srgb(0.35, 0.95, 0.45);
const SENSOR_COLOR: Color = Color::srgb(0.95, 0.85, 0.3);
const CHARACTER_COLOR: Color = Color::srgb(0.3, 0.75, 1.0);
const MESH_COLOR: Color = Color::srgba(0.35, 0.95, 0.45, 0.6);
const SLEEPING_COLOR: Color = Color::srgb(0.22, 0.6, 0.3);
const KINEMATIC_COLOR: Color = Color::srgb(0.5, 0.62, 1.0);
/// Hitboxes (colliders on bones, `editor_runtime::hitbox`).
const HITBOX_COLOR: Color = Color::srgb(1.0, 0.45, 0.35);

/// While playing, colliders farther than this from the Scene camera are not drawn.
const DRAW_DISTANCE: f32 = 150.0;
/// Heightfields and big triangle meshes draw only their cells this close to the camera.
const DETAIL_DISTANCE: f32 = 40.0;
/// Triangle meshes and heightfields up to this many triangles are drawn whole.
const SMALL_MESH_TRIANGLES: usize = 2_000;
/// At most this many lines of play-mode colliders a frame (a primitive counts 24).
const LINE_BUDGET: usize = 60_000;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct ColliderGizmos;

/// An active camera shows the editor's gizmo layer (the Scene view is on
/// screen). In the Game view nobody sees collider lines, so none are built:
/// avian's debug renderer costs tens of ms a frame on a big world.
pub fn editor_camera_present(cameras: &Query<(&Camera, &RenderLayers)>) -> bool {
    let layer = RenderLayers::layer(EDITOR_GIZMO_LAYER);
    cameras.iter().any(|(c, l)| c.is_active && l.intersects(&layer))
}

pub fn configure(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<ColliderGizmos>();
    config.render_layers = RenderLayers::layer(EDITOR_GIZMO_LAYER);
    config.line.width = 1.5;
}

#[allow(clippy::type_complexity)]
pub fn draw_authoring_colliders(
    mut gizmos: Gizmos<ColliderGizmos>,
    settings: Res<PhysicsDebugSettings>,
    state: Res<State<SimulationState>>,
    cameras: Query<(&Camera, &RenderLayers)>,
    q: Query<
        (
            Entity,
            &Collider3d,
            &GlobalTransform,
            Option<&MeshPrimitive>,
            Has<GltfModel>,
            Option<&RigidBody3d>,
            Option<&Aabb>,
            Has<editor_runtime::SpriteRenderer>,
            Has<editor_runtime::terrain::Terrain>,
            Has<editor_runtime::pro_mesh::ProMesh>,
            Has<editor_runtime::hitbox::Hitbox>,
        ),
        Without<EditorOnly>,
    >,
    children: Query<&Children>,
    aabbs: Query<(&GlobalTransform, &Aabb)>,
    characters: Query<(&crate::CharacterController3d, &GlobalTransform), Without<EditorOnly>>,
) {
    if !settings.show_colliders || *state.get() != SimulationState::Editing || !editor_camera_present(&cameras) {
        return;
    }
    for (e, col, gt, prim, is_model, rb, aabb, is_sprite, is_terrain, pro, is_hitbox) in &q {
        // A terrain's Auto collider is its heightfield: the terrain itself shows it.
        if is_terrain && col.shape == crate::ColliderShape::Auto {
            continue;
        }
        let is_model = is_model || pro;
        let dynamic = rb.is_some_and(|r| r.kind == BodyKind::Dynamic);
        let kind = match rb.map(|r| r.kind) {
            Some(BodyKind::Dynamic) => DebugBodyKind::Dynamic,
            Some(BodyKind::Kinematic) => DebugBodyKind::Kinematic,
            // A hitbox is its own kinematic body in Play.
            _ if is_hitbox => DebugBodyKind::Kinematic,
            _ => DebugBodyKind::Static,
        };
        if !settings.shows(kind, col.sensor, false) {
            continue;
        }
        let sprite = aabb.filter(|_| is_sprite).map(|a| (a.center.truncate(), a.half_extents.truncate() * 2.0));
        let (desc, center) = describe(col, prim, sprite, is_model, dynamic);
        let color = if col.sensor {
            SENSOR_COLOR
        } else if is_hitbox {
            HITBOX_COLOR
        } else if kind == DebugBodyKind::Kinematic {
            KINEMATIC_COLOR
        } else {
            COLLIDER_COLOR
        };
        let (scale, rotation, _) = gt.to_scale_rotation_translation();
        let world_center = gt.transform_point(center);
        let iso = Isometry3d::new(world_center, rotation);
        let radial = scale.x.abs().max(scale.z.abs());
        // A sprite's deep 2D box: just its rectangle.
        let sprite_box = sprite.is_some() && prim.is_none() && col.shape == crate::ColliderShape::Auto;
        match desc {
            ShapeDesc::Box(size) if sprite_box => {
                gizmos.rect(iso, size.truncate() * scale.truncate().abs(), color);
            }
            ShapeDesc::Box(size) => {
                let t = gt.mul_transform(Transform::from_translation(center).with_scale(size.max(Vec3::splat(1e-3))));
                gizmos.cube(t.compute_transform(), color);
            }
            ShapeDesc::Sphere(r) => {
                gizmos.sphere(iso, r * scale.abs().max_element(), color);
            }
            ShapeDesc::Capsule(r, l) => {
                gizmos.primitive_3d(&Capsule3d::new(r * radial, l * scale.y.abs()), iso, color);
            }
            ShapeDesc::Cylinder(r, h) => {
                gizmos.primitive_3d(&Cylinder::new(r * radial, h * scale.y.abs()), iso, color);
            }
            ShapeDesc::Cone(r, h) => {
                gizmos.primitive_3d(&Cone { radius: r * radial, height: h * scale.y.abs() }, iso, color);
            }
            ShapeDesc::Mesh { .. } => {
                // Approximate with the bounds of the mesh (or of the model's meshes).
                if let Some(aabb) = aabb {
                    draw_aabb(&mut gizmos, gt, aabb, MESH_COLOR);
                } else if is_model {
                    for d in children.iter_descendants(e).take(256) {
                        if let Ok((dgt, daabb)) = aabbs.get(d) {
                            draw_aabb(&mut gizmos, dgt, daabb, MESH_COLOR);
                        }
                    }
                }
            }
        }
    }
    for (cc, gt) in characters.iter().filter(|_| settings.show_kinematic) {
        let radius = cc.radius.max(0.01);
        let length = (cc.height - 2.0 * radius).max(0.0);
        let (scale, rotation, _) = gt.to_scale_rotation_translation();
        let center = gt.transform_point(Vec3::Y * (length * 0.5 + radius));
        let radial = scale.x.abs().max(scale.z.abs());
        gizmos.primitive_3d(
            &Capsule3d::new(radius * radial, length * scale.y.abs()),
            Isometry3d::new(center, rotation),
            CHARACTER_COLOR,
        );
    }
}

/// Play mode: the real (avian) colliders, drawn by the editor instead of
/// avian's `PhysicsDebugPlugin`. That one builds a temporary collider for every
/// triangle of a triangle mesh or heightfield each frame (36 ms for Capture
/// Kit's terrain) and resets the `Visibility` of rigid-body meshes whenever a
/// gizmo setting changes. Here: only colliders near the Scene camera, only the
/// nearby cells of big meshes and heightfields, and a line budget.
#[allow(clippy::type_complexity)]
pub fn draw_play_colliders(
    settings: Res<PhysicsDebugSettings>,
    state: Res<State<SimulationState>>,
    cameras: Query<(&Camera, &RenderLayers, &GlobalTransform)>,
    colliders: Query<(Entity, &Collider, &GlobalTransform, Option<&ColliderAabb>, Option<&ColliderOf>, Has<Sensor>)>,
    bodies: Query<(&RigidBody, Has<Sleeping>)>,
    mut gizmos: Gizmos<ColliderGizmos>,
) {
    if !settings.show_colliders || *state.get() == SimulationState::Editing {
        return;
    }
    let layer = RenderLayers::layer(EDITOR_GIZMO_LAYER);
    let Some(eye) = cameras.iter().find(|(c, l, _)| c.is_active && l.intersects(&layer)).map(|(_, _, t)| t.translation())
    else {
        return;
    };
    let mut d = Drawer { gizmos: &mut gizmos, eye, color: COLLIDER_COLOR, left: LINE_BUDGET };
    for (e, collider, gt, aabb, of, sensor) in &colliders {
        if aabb.is_some_and(|a| eye.distance(eye.clamp(a.min, a.max)) > DRAW_DISTANCE) {
            continue;
        }
        // A collider without a body is static (Unity's rule, applied at Play).
        let (kind, asleep) =
            bodies.get(of.map_or(e, |o| o.body)).map_or((DebugBodyKind::Static, false), |(rb, s)| (crate::debug::kind_of(rb), s));
        if !settings.shows(kind, sensor, asleep) {
            continue;
        }
        d.color = if sensor {
            SENSOR_COLOR
        } else if asleep {
            SLEEPING_COLOR
        } else if kind == DebugBodyKind::Kinematic {
            KINEMATIC_COLOR
        } else {
            COLLIDER_COLOR
        };
        let (_, rotation, translation) = gt.to_scale_rotation_translation();
        d.shape(collider.shape_scaled(), translation, rotation);
        if d.left == 0 {
            break;
        }
    }
}

/// The Scene view's Ctrl+click: the nearest collider (trigger or solid) the
/// ray hits, tested against the shape the Scene view draws for it.
#[allow(clippy::type_complexity)]
pub(crate) fn pick_colliders(world: &mut World, ray: Ray3d) -> Option<(Entity, f32)> {
    let mut q = world.query_filtered::<(
        Entity,
        &Collider3d,
        &GlobalTransform,
        Option<&MeshPrimitive>,
        Has<GltfModel>,
        Option<&RigidBody3d>,
        Option<&Aabb>,
        Has<editor_runtime::SpriteRenderer>,
        Has<editor_runtime::terrain::Terrain>,
        Has<editor_runtime::pro_mesh::ProMesh>,
    ), Without<EditorOnly>>();
    let mut best: Option<(Entity, f32)> = None;
    for (e, col, gt, prim, is_model, rb, aabb, is_sprite, is_terrain, pro) in q.iter(world) {
        // A terrain is clicked on its own mesh.
        if is_terrain && col.shape == crate::ColliderShape::Auto {
            continue;
        }
        let is_model = is_model || pro;
        let dynamic = rb.is_some_and(|r| r.kind == BodyKind::Dynamic);
        let sprite = aabb.filter(|_| is_sprite).map(|a| (a.center.truncate(), a.half_extents.truncate() * 2.0));
        let (desc, center) = describe(col, prim, sprite, is_model, dynamic);
        if let Some(t) = cast_drawn_shape(ray, desc, center, gt, aabb)
            && best.is_none_or(|(_, b)| t < b)
        {
            best = Some((e, t));
        }
    }
    best
}

/// A ray against a collider as `draw_edit_colliders` draws it (round shapes
/// take the largest scale; mesh shapes their bounds).
fn cast_drawn_shape(ray: Ray3d, desc: ShapeDesc, center: Vec3, gt: &GlobalTransform, aabb: Option<&Aabb>) -> Option<f32> {
    let (scale, rotation, _) = gt.to_scale_rotation_translation();
    let radial = scale.x.abs().max(scale.z.abs());
    let tiny = Vec3::splat(1e-3);
    let (shape, local_center) = match desc {
        ShapeDesc::Box(size) => {
            let s = (size * scale.abs()).max(tiny);
            (Collider::cuboid(s.x, s.y, s.z), center)
        }
        ShapeDesc::Sphere(r) => (Collider::sphere(r * scale.abs().max_element()), center),
        ShapeDesc::Capsule(r, l) => (Collider::capsule(r * radial, l * scale.y.abs()), center),
        ShapeDesc::Cylinder(r, h) => (Collider::cylinder(r * radial, h * scale.y.abs()), center),
        ShapeDesc::Cone(r, h) => (Collider::cone(r * radial, h * scale.y.abs()), center),
        ShapeDesc::Mesh { .. } => {
            let a = aabb?;
            let s = (Vec3::from(a.half_extents) * 2.0 * scale.abs()).max(tiny);
            (Collider::cuboid(s.x, s.y, s.z), Vec3::from(a.center))
        }
    };
    // Not solid: from inside a trigger, the hit is where the ray leaves it,
    // so what is in front of the camera still wins.
    shape.cast_ray(gt.transform_point(local_center), rotation, ray.origin, *ray.direction, f32::MAX, false).map(|(t, _)| t)
}

struct Drawer<'a, 'w, 's> {
    gizmos: &'a mut Gizmos<'w, 's, ColliderGizmos>,
    eye: Vec3,
    color: Color,
    /// Lines left in this frame's budget.
    left: usize,
}

impl Drawer<'_, '_, '_> {
    fn line(&mut self, a: Vec3, b: Vec3) {
        if self.left > 0 {
            self.left -= 1;
            self.gizmos.line(a, b, self.color);
        }
    }

    fn triangle(&mut self, pos: Vec3, rot: Quat, t: &Triangle) {
        let (a, b, c) = (pos + rot * t.a, pos + rot * t.b, pos + rot * t.c);
        self.line(a, b);
        self.line(b, c);
        self.line(c, a);
    }

    /// Spend the cost of a primitive; false when the budget is used up.
    fn primitive(&mut self) -> bool {
        self.left = self.left.saturating_sub(24);
        self.left > 0
    }

    /// The camera in the shape's own space.
    fn local_eye(&self, pos: Vec3, rot: Quat) -> Vec3 {
        rot.inverse() * (self.eye - pos)
    }

    fn shape(&mut self, shape: &SharedShape, pos: Vec3, rot: Quat) {
        let color = self.color;
        let iso = |center: Vec3, r: Quat| Isometry3d::new(pos + rot * center, rot * r);
        match shape.as_typed_shape() {
            TypedShape::Ball(b) => {
                if self.primitive() {
                    self.gizmos.sphere(iso(Vec3::ZERO, Quat::IDENTITY), b.radius, color);
                }
            }
            TypedShape::Cuboid(c) => {
                if self.primitive() {
                    let t = Transform { translation: pos, rotation: rot, scale: (c.half_extents * 2.0).max(Vec3::splat(1e-3)) };
                    self.gizmos.cube(t, color);
                }
            }
            TypedShape::Capsule(c) => {
                if self.primitive() {
                    let (a, b) = (c.segment.a, c.segment.b);
                    let len = a.distance(b);
                    let align = if len > 1e-6 { Quat::from_rotation_arc(Vec3::Y, (b - a) / len) } else { Quat::IDENTITY };
                    self.gizmos.primitive_3d(&Capsule3d::new(c.radius, len), iso((a + b) * 0.5, align), color);
                }
            }
            TypedShape::Cylinder(c) => {
                if self.primitive() {
                    self.gizmos.primitive_3d(&Cylinder::new(c.radius, c.half_height * 2.0), iso(Vec3::ZERO, Quat::IDENTITY), color);
                }
            }
            TypedShape::Cone(c) => {
                if self.primitive() {
                    let cone = Cone { radius: c.radius, height: c.half_height * 2.0 };
                    self.gizmos.primitive_3d(&cone, iso(Vec3::ZERO, Quat::IDENTITY), color);
                }
            }
            TypedShape::Segment(s) => self.line(pos + rot * s.a, pos + rot * s.b),
            TypedShape::Triangle(t) => self.triangle(pos, rot, t),
            TypedShape::ConvexPolyhedron(p) => {
                let points = p.points();
                for e in p.edges() {
                    let [i, j] = e.vertices;
                    self.line(pos + rot * points[i as usize], pos + rot * points[j as usize]);
                }
            }
            TypedShape::TriMesh(m) => {
                let eye = self.local_eye(pos, rot);
                let whole = m.num_triangles() <= SMALL_MESH_TRIANGLES;
                for t in m.triangles() {
                    if self.left == 0 {
                        break;
                    }
                    if whole || near(&t, eye) {
                        self.triangle(pos, rot, &t);
                    }
                }
            }
            TypedShape::HeightField(h) => {
                let (rows, cols) = h.num_cells_ij();
                let (ci, cj, r) = if rows * cols * 2 <= SMALL_MESH_TRIANGLES {
                    (0, 0, rows.max(cols))
                } else {
                    let (ci, cj) = h.closest_cell_at_point(self.local_eye(pos, rot));
                    let cell = h.cell_width().abs().min(h.cell_height().abs()).max(1e-3);
                    (ci, cj, ((DETAIL_DISTANCE / cell).ceil() as usize).min(256))
                };
                for i in ci.saturating_sub(r)..(ci + r + 1).min(rows) {
                    for j in cj.saturating_sub(r)..(cj + r + 1).min(cols) {
                        let (a, b) = h.triangles_at(i, j);
                        for t in [a, b].into_iter().flatten() {
                            self.triangle(pos, rot, &t);
                        }
                    }
                }
            }
            TypedShape::Polyline(p) => {
                let eye = self.local_eye(pos, rot);
                for s in p.segments() {
                    if s.a.distance(eye).min(s.b.distance(eye)) < DETAIL_DISTANCE || p.num_segments() <= SMALL_MESH_TRIANGLES {
                        self.line(pos + rot * s.a, pos + rot * s.b);
                    }
                }
            }
            TypedShape::Compound(c) => {
                for (sub, s) in c.shapes() {
                    self.shape(s, pos + rot * sub.translation, (rot * sub.rotation).normalize());
                }
            }
            // Infinite.
            TypedShape::HalfSpace(_) => {}
            // Rounded shapes, voxels, custom shapes: their bounds.
            _ => {
                if self.primitive() {
                    let b = shape.compute_local_aabb();
                    let t = Transform {
                        translation: pos + rot * ((b.mins + b.maxs) * 0.5),
                        rotation: rot,
                        scale: (b.maxs - b.mins).max(Vec3::splat(1e-3)),
                    };
                    self.gizmos.cube(t, color);
                }
            }
        }
    }
}

/// A triangle (in its mesh's space) is within the detail distance of `eye`.
fn near(t: &Triangle, eye: Vec3) -> bool {
    let center = (t.a + t.b + t.c) / 3.0;
    let radius = center.distance(t.a).max(center.distance(t.b)).max(center.distance(t.c));
    center.distance(eye) - radius < DETAIL_DISTANCE
}

fn draw_aabb(gizmos: &mut Gizmos<ColliderGizmos>, gt: &GlobalTransform, aabb: &Aabb, color: Color) {
    let local = Transform::from_translation(Vec3::from(aabb.center))
        .with_scale((Vec3::from(aabb.half_extents) * 2.0).max(Vec3::splat(1e-3)));
    gizmos.cube(gt.mul_transform(local).compute_transform(), color);
}
