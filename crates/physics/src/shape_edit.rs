//! The Scene view's Edit Collider handles for [`Collider3d`] (see
//! `editor_runtime::shape_edit`): the shape as the Scene view draws it, and
//! back. An `Auto` shape becomes the explicit one it resolved to on the first
//! drag (Unity's colliders also fit the mesh once, when added).

use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use editor_runtime::shape_edit::{EditShape, ShapeEditor};
use editor_runtime::{GltfModel, MeshPrimitive, SpriteRenderer};

use crate::shapes::{ShapeDesc, describe};
use crate::{BodyKind, Collider3d, ColliderShape, RigidBody3d};

pub(crate) const EDITOR: ShapeEditor = ShapeEditor { label: "Edit Collider", read, write };

fn read(world: &World, e: Entity) -> Option<EditShape> {
    let entity = world.get_entity(e).ok()?;
    let col = entity.get::<Collider3d>()?;
    let dynamic = entity.get::<RigidBody3d>().is_some_and(|r| r.kind == BodyKind::Dynamic);
    let sprite = entity
        .get::<Aabb>()
        .filter(|_| entity.contains::<SpriteRenderer>())
        .map(|a| (a.center.truncate(), a.half_extents.truncate() * 2.0));
    // A terrain's Auto collider is its heightfield, a model's and a ProBuilder
    // mesh's come from their meshes: no dots.
    let mesh_like = entity.contains::<GltfModel>()
        || entity.contains::<editor_runtime::terrain::Terrain>()
        || entity.contains::<editor_runtime::pro_mesh::ProMesh>();
    let (desc, center) = describe(col, entity.get::<MeshPrimitive>(), sprite, mesh_like, dynamic);
    match desc {
        ShapeDesc::Box(size) => Some(EditShape::Box { center, size }),
        ShapeDesc::Sphere(radius) => Some(EditShape::Sphere { center, radius }),
        ShapeDesc::Capsule(radius, length) => Some(EditShape::Capsule { center, radius, length }),
        ShapeDesc::Cylinder(radius, height) => Some(EditShape::Cylinder { center, radius, height }),
        ShapeDesc::Cone(..) | ShapeDesc::Mesh { .. } => None,
    }
}

fn write(world: &mut World, e: Entity, shape: EditShape) {
    let Some(mut col) = world.get_mut::<Collider3d>(e) else { return };
    col.offset = shape.center();
    col.shape = match shape {
        EditShape::Box { size, .. } => ColliderShape::Box { size },
        EditShape::Sphere { radius, .. } => ColliderShape::Sphere { radius },
        EditShape::Capsule { radius, length, .. } => ColliderShape::Capsule { radius, length },
        EditShape::Cylinder { radius, height, .. } => ColliderShape::Cylinder { radius, height },
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_auto_cube_collider_reads_as_its_box_and_writes_back_explicit() {
        let mut world = World::new();
        let e = world.spawn((Collider3d::default(), MeshPrimitive::Cube { size: Vec3::splat(2.0) })).id();
        let shape = read(&world, e).expect("a cube has a box");
        assert_eq!(shape, EditShape::Box { center: Vec3::ZERO, size: Vec3::splat(2.0) });
        write(&mut world, e, EditShape::Box { center: Vec3::new(0.0, 0.5, 0.0), size: Vec3::new(2.0, 3.0, 2.0) });
        let col = world.get::<Collider3d>(e).unwrap();
        assert_eq!(col.shape, ColliderShape::Box { size: Vec3::new(2.0, 3.0, 2.0) });
        assert_eq!(col.offset, Vec3::new(0.0, 0.5, 0.0));
    }

    #[test]
    fn a_mesh_collider_has_no_handles() {
        let mut world = World::new();
        let e = world.spawn(Collider3d { shape: ColliderShape::TrimeshFromMesh, ..default() }).id();
        assert_eq!(read(&world, e), None);
    }
}
