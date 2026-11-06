//! Building avian colliders from the authoring [`Collider3d`].

use avian3d::prelude::*;
use bevy::math::Affine3A;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use editor_runtime::MeshPrimitive;

use crate::{Collider3d, ColliderShape};

/// Thickness of the box used for `MeshPrimitive::Plane` (its top face stays at the plane).
pub const PLANE_THICKNESS: f32 = 0.1;

/// What a [`Collider3d`] resolves to (also used to draw edit-mode gizmos).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeDesc {
    Box(Vec3),
    Sphere(f32),
    /// radius, length of the middle part
    Capsule(f32, f32),
    /// radius, height
    Cylinder(f32, f32),
    /// radius, height
    Cone(f32, f32),
    /// Built from mesh data.
    Mesh { convex: bool },
}

/// Resolve the shape. Returns the shape and its center (local units, including `offset`).
pub fn describe(col: &Collider3d, prim: Option<&MeshPrimitive>, is_model: bool, dynamic: bool) -> (ShapeDesc, Vec3) {
    let mut center = col.offset;
    let desc = match &col.shape {
        ColliderShape::Box { size } => ShapeDesc::Box(size.abs()),
        ColliderShape::Sphere { radius } => ShapeDesc::Sphere(radius.abs()),
        ColliderShape::Capsule { radius, length } => ShapeDesc::Capsule(radius.abs(), length.abs()),
        ColliderShape::Cylinder { radius, height } => ShapeDesc::Cylinder(radius.abs(), height.abs()),
        ColliderShape::ConvexFromMesh => ShapeDesc::Mesh { convex: true },
        ColliderShape::TrimeshFromMesh => ShapeDesc::Mesh { convex: false },
        ColliderShape::Auto => match prim {
            Some(MeshPrimitive::Cube { size }) => ShapeDesc::Box(size.abs()),
            Some(MeshPrimitive::Sphere { radius }) => ShapeDesc::Sphere(radius.abs()),
            Some(MeshPrimitive::Plane { size }) => {
                center.y -= PLANE_THICKNESS * 0.5;
                ShapeDesc::Box(Vec3::new(size.x.abs(), PLANE_THICKNESS, size.y.abs()))
            }
            Some(MeshPrimitive::Cylinder { radius, height }) => ShapeDesc::Cylinder(radius.abs(), height.abs()),
            Some(MeshPrimitive::Capsule { radius, length }) => ShapeDesc::Capsule(radius.abs(), length.abs()),
            Some(MeshPrimitive::Cone { radius, height }) => ShapeDesc::Cone(radius.abs(), height.abs()),
            Some(MeshPrimitive::Torus { .. }) => ShapeDesc::Mesh { convex: dynamic },
            None if is_model => ShapeDesc::Mesh { convex: dynamic },
            None => ShapeDesc::Box(Vec3::ONE),
        },
    };
    (desc, center)
}

pub enum Built {
    Ready(Collider),
    /// Waiting for a glTF model to spawn / its meshes to load.
    Pending,
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
pub fn build_collider(
    entity: Entity,
    col: &Collider3d,
    prim: Option<&MeshPrimitive>,
    is_model: bool,
    dynamic: bool,
    meshes: &Assets<Mesh>,
    children: &Query<&Children>,
    parts: &Query<(&Transform, Option<&Mesh3d>, Option<&ChildOf>)>,
) -> Built {
    let (desc, center) = describe(col, prim, is_model, dynamic);
    let eps = 1e-4;
    let simple = match desc {
        ShapeDesc::Box(s) => Collider::cuboid(s.x.max(eps), s.y.max(eps), s.z.max(eps)),
        ShapeDesc::Sphere(r) => Collider::sphere(r.max(eps)),
        ShapeDesc::Capsule(r, l) => Collider::capsule(r.max(eps), l),
        ShapeDesc::Cylinder(r, h) => Collider::cylinder(r.max(eps), h.max(eps)),
        ShapeDesc::Cone(r, h) => Collider::cone(r.max(eps), h.max(eps)),
        ShapeDesc::Mesh { convex } => {
            let mut data = MeshData::default();
            if let Some(p) = prim {
                data.append(&p.to_mesh(), &Affine3A::from_translation(center));
            } else if is_model {
                // All meshes below the model root, in the root's local space.
                let mut found = 0;
                for d in children.iter_descendants(entity) {
                    let Ok((_, Some(mesh3d), _)) = parts.get(d) else { continue };
                    let Some(mesh) = meshes.get(&mesh3d.0) else { return Built::Pending };
                    let mut rel = Affine3A::IDENTITY;
                    let mut cur = d;
                    while cur != entity {
                        let Ok((t, _, parent)) = parts.get(cur) else { break };
                        rel = t.compute_affine() * rel;
                        let Some(p) = parent else { break };
                        cur = p.parent();
                    }
                    data.append(mesh, &(Affine3A::from_translation(center) * rel));
                    found += 1;
                }
                if found == 0 {
                    return Built::Pending;
                }
            } else {
                return Built::Failed("mesh shapes need a MeshPrimitive or a GltfModel".into());
            }
            if data.vertices.len() < 4 {
                return Built::Failed("mesh has too few vertices".into());
            }
            return if convex {
                match Collider::convex_hull(data.vertices) {
                    Some(c) => Built::Ready(c),
                    None => Built::Failed("could not build a convex hull".into()),
                }
            } else if data.indices.is_empty() {
                Built::Failed("mesh has no triangles".into())
            } else {
                Built::Ready(Collider::trimesh(data.vertices, data.indices))
            };
        }
    };
    if center.length_squared() > 1e-10 {
        Built::Ready(Collider::compound(vec![(center, Quat::IDENTITY, simple)]))
    } else {
        Built::Ready(simple)
    }
}

#[derive(Default)]
struct MeshData {
    vertices: Vec<Vec3>,
    indices: Vec<[u32; 3]>,
}

impl MeshData {
    fn append(&mut self, mesh: &Mesh, transform: &Affine3A) {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return;
        }
        // `try_*`: meshes whose data only lives in the render world can't be used.
        let Ok(Some(VertexAttributeValues::Float32x3(positions))) = mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION)
        else {
            return;
        };
        let idx: Vec<u32> = match mesh.try_indices_option() {
            Ok(Some(Indices::U16(i))) => i.iter().map(|v| *v as u32).collect(),
            Ok(Some(Indices::U32(i))) => i.clone(),
            Ok(None) => (0..positions.len() as u32).collect(),
            Err(_) => return,
        };
        let base = self.vertices.len() as u32;
        self.vertices.extend(positions.iter().map(|p| transform.transform_point3(Vec3::from(*p))));
        self.indices.extend(idx.chunks_exact(3).map(|t| [base + t[0], base + t[1], base + t[2]]));
    }
}
