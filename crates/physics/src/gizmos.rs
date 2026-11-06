//! Edit-mode collider wireframes, drawn from the authoring data on the editor's
//! gizmo layer. (While playing, avian's `PhysicsDebugPlugin` draws the real colliders.)

use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use editor_runtime::{EditorOnly, GltfModel, MeshPrimitive, SimulationState};

use crate::shapes::{ShapeDesc, describe};
use crate::{BodyKind, Collider3d, EDITOR_GIZMO_LAYER, PhysicsDebugSettings, RigidBody3d};

pub const COLLIDER_COLOR: Color = Color::srgb(0.35, 0.95, 0.45);
const SENSOR_COLOR: Color = Color::srgb(0.95, 0.85, 0.3);
const CHARACTER_COLOR: Color = Color::srgb(0.3, 0.75, 1.0);
const MESH_COLOR: Color = Color::srgba(0.35, 0.95, 0.45, 0.6);

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct ColliderGizmos;

pub fn editor_camera_present(cameras: &Query<&RenderLayers, With<Camera>>) -> bool {
    let layer = RenderLayers::layer(EDITOR_GIZMO_LAYER);
    cameras.iter().any(|l| l.intersects(&layer))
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
    cameras: Query<&RenderLayers, With<Camera>>,
    q: Query<
        (Entity, &Collider3d, &GlobalTransform, Option<&MeshPrimitive>, Has<GltfModel>, Option<&RigidBody3d>, Option<&Aabb>),
        Without<EditorOnly>,
    >,
    children: Query<&Children>,
    aabbs: Query<(&GlobalTransform, &Aabb)>,
    characters: Query<(&crate::CharacterController3d, &GlobalTransform), Without<EditorOnly>>,
) {
    if !settings.show_colliders || *state.get() != SimulationState::Editing || !editor_camera_present(&cameras) {
        return;
    }
    for (e, col, gt, prim, is_model, rb, aabb) in &q {
        let dynamic = rb.is_some_and(|r| r.kind == BodyKind::Dynamic);
        let (desc, center) = describe(col, prim, is_model, dynamic);
        let color = if col.sensor { SENSOR_COLOR } else { COLLIDER_COLOR };
        let (scale, rotation, _) = gt.to_scale_rotation_translation();
        let world_center = gt.transform_point(center);
        let iso = Isometry3d::new(world_center, rotation);
        let radial = scale.x.abs().max(scale.z.abs());
        match desc {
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
    for (cc, gt) in &characters {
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

fn draw_aabb(gizmos: &mut Gizmos<ColliderGizmos>, gt: &GlobalTransform, aabb: &Aabb, color: Color) {
    let local = Transform::from_translation(Vec3::from(aabb.center))
        .with_scale((Vec3::from(aabb.half_extents) * 2.0).max(Vec3::splat(1e-3)));
    gizmos.cube(gt.mul_transform(local).compute_transform(), color);
}
