//! A [`SplineExtrude`] with `collider` on: a static triangle-mesh collider
//! from its mesh while playing (Unity's Mesh Collider on a Spline Extrude).
//! Built when Play starts and again when the mesh is rebuilt (a script edits
//! the spline); taken off on Stop. A [`Collider3d`] on the object wins (it
//! is the user's own collider).

use avian3d::prelude::*;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use editor_runtime::EditorOnly;
use editor_runtime::spline::SplineExtrude;

use crate::{Collider3d, RigidBody3d};

/// Runtime: a collider was built from the extruded mesh.
#[derive(Component, Clone, Copy, Debug)]
pub struct SplineColliderApplied {
    /// No `RigidBody3d` on the object: a `RigidBody::Static` was added.
    implicit_static: bool,
}

/// The mesh's triangles (positions and index triples).
fn triangles(mesh: &Mesh) -> Option<(Vec<Vec3>, Vec<[u32; 3]>)> {
    let Ok(Some(VertexAttributeValues::Float32x3(positions))) = mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION) else {
        return None;
    };
    let indices: Vec<u32> = match mesh.try_indices_option() {
        Ok(Some(Indices::U32(i))) => i.clone(),
        Ok(Some(Indices::U16(i))) => i.iter().map(|v| *v as u32).collect(),
        _ => return None,
    };
    let verts: Vec<Vec3> = positions.iter().map(|p| Vec3::from(*p)).collect();
    let tris: Vec<[u32; 3]> = indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    (verts.len() >= 3 && !tris.is_empty()).then_some((verts, tris))
}

/// SplineExtrude → avian collider (Play mode, with the other colliders).
#[allow(clippy::type_complexity)]
pub(crate) fn apply_spline_colliders(
    mut commands: Commands,
    q: Query<
        (Entity, &SplineExtrude, Option<Ref<Mesh3d>>, Option<&SplineColliderApplied>, Has<RigidBody3d>),
        (Without<EditorOnly>, Without<Collider3d>),
    >,
    meshes: Res<Assets<Mesh>>,
) {
    for (e, extrude, mesh, applied, body) in &q {
        let wanted = extrude.collider && mesh.is_some();
        if !wanted {
            if let Some(a) = applied {
                take_off(&mut commands, e, *a);
            }
            continue;
        }
        let Some(mesh) = mesh else { continue };
        if applied.is_some() && !mesh.is_changed() {
            continue;
        }
        let Some((verts, tris)) = meshes.get(&mesh.0).and_then(triangles) else { continue };
        let mut ec = commands.entity(e);
        ec.insert((Collider::trimesh(verts, tris), CollisionEventsEnabled, SplineColliderApplied { implicit_static: !body }));
        if !body {
            ec.insert(RigidBody::Static);
        }
    }
}

fn take_off(commands: &mut Commands, e: Entity, applied: SplineColliderApplied) {
    let mut ec = commands.entity(e);
    ec.remove::<(Collider, CollisionEventsEnabled, SplineColliderApplied)>();
    if applied.implicit_static {
        ec.remove::<RigidBody>();
    }
}

/// Stop: the collider goes before the editor strips what Play added (see
/// `remove_play_colliders` for why the order matters).
pub(crate) fn remove_spline_colliders(world: &mut World) {
    let built: Vec<Entity> = world.query_filtered::<Entity, (With<Collider>, With<SplineColliderApplied>)>().iter(world).collect();
    for e in built {
        world.entity_mut(e).remove::<Collider>();
    }
}
