//! Building avian colliders from the authoring [`Collider3d`].

use avian3d::prelude::*;
use bevy::math::Affine3A;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use editor_runtime::MeshPrimitive;
use editor_runtime::pro_mesh::ProMesh;

use crate::{Collider3d, ColliderShape};

/// Thickness of the box used for `MeshPrimitive::Plane` (its top face stays at the plane).
pub const PLANE_THICKNESS: f32 = 0.1;

/// Depth of a sprite's `Auto` box. 2D runs on the 3D engine: sprites drawn
/// at different z (layers) must still touch, so their boxes are this deep
/// (layers within ±half of it collide), with density 1 / depth so a
/// sprite's mass is its area, as in a 2D engine.
pub const SPRITE_DEPTH: f32 = 1000.0;

/// A sprite's drawn rectangle in local units: (center, size).
pub type SpriteRect = (Vec2, Vec2);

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
/// `is_model`: the entity's mesh comes from a glTF model or a [`ProMesh`]
/// (an `Auto` collider is then a mesh: exact for static, convex for dynamic bodies).
pub fn describe(
    col: &Collider3d,
    prim: Option<&MeshPrimitive>,
    sprite: Option<SpriteRect>,
    is_model: bool,
    dynamic: bool,
) -> (ShapeDesc, Vec3) {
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
            None if let Some((rect_center, size)) = sprite => {
                center += rect_center.extend(0.0);
                ShapeDesc::Box(size.abs().extend(SPRITE_DEPTH))
            }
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
    pro: Option<&ProMesh>,
    sprite: Option<SpriteRect>,
    is_model: bool,
    dynamic: bool,
    meshes: &Assets<Mesh>,
    children: &Query<&Children>,
    parts: &Query<(&Transform, Option<&Mesh3d>, Option<&ChildOf>)>,
) -> Built {
    let (desc, center) = describe(col, prim, sprite, is_model || pro.is_some(), dynamic);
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
            } else if let Some(pm) = pro {
                // A ProBuilder mesh: its polygons, triangulated (shared corners stay shared).
                data.vertices.extend(pm.positions.iter().map(|p| *p + center));
                data.indices.extend(pm.triangle_indices());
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
                return Built::Failed("mesh shapes need a MeshPrimitive, a ProMesh or a GltfModel".into());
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

/// A terrain's collider (Unity's TerrainCollider): the triangles of the
/// terrain's own mesh, one point per grid point of its data, spanning the
/// terrain from its origin along +X and +Z, with the same diagonal in every
/// cell as the drawn mesh (`editor_runtime::terrain::mesh::chunk_mesh`).
///
/// A triangle mesh, not parry's heightfield shape: that one is centred on
/// its origin, so it had to sit inside a compound to be shifted by half the
/// terrain, and parry gives a compound's parts contacts as convex shapes
/// only. A box or a capsule got none from the heightfield inside (dynamic
/// bodies fell through the terrain; only balls collided, through a point
/// projection over every cell, which also made a sensor ball near a terrain
/// cost milliseconds per step). Ray and shape casts worked, which hid it.
pub fn terrain_collider(t: &editor_runtime::terrain::Terrain, data: &editor_runtime::terrain::TerrainData, offset: Vec3) -> Collider {
    let res = data.resolution();
    let size = t.size.max(Vec2::splat(1e-3));
    let cell = size / (res.max(2) - 1) as f32;
    let mut vertices = Vec::with_capacity((res * res) as usize);
    for z in 0..res {
        for x in 0..res {
            vertices.push(offset + Vec3::new(x as f32 * cell.x, data.height(x, z) * t.max_height, z as f32 * cell.y));
        }
    }
    let cells = res.saturating_sub(1);
    let mut indices = Vec::with_capacity((cells * cells * 2) as usize);
    for z in 0..cells {
        for x in 0..cells {
            let a = z * res + x;
            let (b, c, d) = (a + 1, a + res, a + res + 1);
            // Counter-clockwise seen from above, as the drawn mesh.
            indices.push([a, c, b]);
            indices.push([b, c, d]);
        }
    }
    // The edges between a terrain's triangles are not corners: without this
    // flag a body sliding over them is bumped by each one.
    Collider::trimesh_with_config(vertices, indices, TrimeshFlags::FIX_INTERNAL_EDGES)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kind of shape gets contacts from a terrain it rests on (a box
    /// and a capsule got none while the terrain was a heightfield inside a
    /// compound, and fell through).
    #[test]
    fn shapes_resting_on_a_terrain_touch_it() {
        use avian3d::collision::collider::contact_query::contact_manifolds;
        use editor_runtime::terrain::{Terrain, TerrainData};
        // Flat ground 4 m up, 64 x 64 m from the terrain's origin.
        let d = TerrainData::flat(65, 0.25);
        let t = Terrain { size: Vec2::splat(64.0), max_height: 16.0, ..default() };
        let ground = terrain_collider(&t, &d, Vec3::ZERO);
        for (name, shape, half_height) in [
            ("box", Collider::cuboid(1.0, 1.0, 1.0), 0.5),
            ("capsule", Collider::capsule(0.4, 1.0), 0.9),
            ("ball", Collider::sphere(0.5), 0.5),
            ("cylinder", Collider::cylinder(0.5, 1.0), 0.5),
        ] {
            let mut manifolds = Vec::new();
            // Sunk 2 cm into the ground, in the middle of the terrain.
            let at = Vec3::new(20.3, 4.0 + half_height - 0.02, 31.7);
            contact_manifolds(&ground, Vec3::ZERO, Quat::IDENTITY, &shape, at, Quat::IDENTITY, 0.05, &mut manifolds);
            let points: usize = manifolds.iter().map(|m| m.points.len()).sum();
            assert!(points > 0, "a {name} on the terrain has no contact with it");
            // And none when it is well above the ground.
            contact_manifolds(&ground, Vec3::ZERO, Quat::IDENTITY, &shape, at + Vec3::Y * 3.0, Quat::IDENTITY, 0.05, &mut manifolds);
            assert_eq!(manifolds.iter().map(|m| m.points.len()).sum::<usize>(), 0, "a {name} 3 m above the terrain");
        }
    }

    #[test]
    fn a_terrain_heightfield_matches_the_terrain() {
        use editor_runtime::terrain::{Terrain, TerrainData};
        // 33 points over 64 x 32 m; the ground rises along +X only (0..16 m).
        let mut d = TerrainData::flat(33, 0.0);
        for z in 0..33 {
            for x in 0..33 {
                d.set_height(x, z, x as f32 / 32.0);
            }
        }
        let t = Terrain { size: Vec2::new(64.0, 32.0), max_height: 16.0, ..default() };
        let c = terrain_collider(&t, &d, Vec3::ZERO);
        let down = |x: f32, z: f32| c.cast_ray(Vec3::ZERO, Quat::IDENTITY, Vec3::new(x, 50.0, z), Vec3::NEG_Y, 100.0, false).map(|(d, _)| 50.0 - d);
        // Heights follow X, not Z (the grid is not transposed).
        assert!((down(48.0, 10.0).unwrap() - 12.0).abs() < 1e-3, "{:?}", down(48.0, 10.0));
        assert!((down(16.0, 24.0).unwrap() - 4.0).abs() < 1e-3, "{:?}", down(16.0, 24.0));
        // It spans the terrain from its origin, not around it.
        assert_eq!(down(-5.0, 10.0), None);
        assert!(down(63.0, 31.0).is_some());
    }

    #[test]
    fn a_sprite_auto_collider_is_its_deep_rectangle() {
        let auto = Collider3d::default();
        assert_eq!(auto.shape, ColliderShape::Auto);
        // A 2 x 1 sprite whose rectangle is shifted right (its anchor).
        let (desc, center) = describe(&auto, None, Some((Vec2::new(0.5, 0.0), Vec2::new(2.0, 1.0))), false, true);
        assert_eq!(desc, ShapeDesc::Box(Vec3::new(2.0, 1.0, SPRITE_DEPTH)));
        assert_eq!(center, Vec3::new(0.5, 0.0, 0.0));
        // A mesh primitive wins over the sprite; an explicit shape too.
        let cube = MeshPrimitive::Cube { size: Vec3::splat(3.0) };
        assert_eq!(describe(&auto, Some(&cube), Some((Vec2::ZERO, Vec2::ONE)), false, true).0, ShapeDesc::Box(Vec3::splat(3.0)));
        let ball = Collider3d { shape: ColliderShape::Sphere { radius: 0.5 }, ..default() };
        assert_eq!(describe(&ball, None, Some((Vec2::ZERO, Vec2::ONE)), false, true).0, ShapeDesc::Sphere(0.5));
    }
}
