//! What a [`NavMeshSurface`] bakes: the world's render meshes or physics
//! colliders as world-space triangles, filtered like Unity's NavMeshSurface
//! (Collect Objects, Include Layers, NavMeshModifiers with their areas;
//! objects that move in Play and NavMeshObstacles are left out), and the
//! NavMeshModifierVolumes.

use bevy::math::Affine3A;
use bevy::mesh::skinning::SkinnedMesh;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;

use super::{
    AREA_WALKABLE, NavAreaVolume, NavCollectObjects, NavMeshAgent, NavMeshGeometry, NavMeshHooks, NavMeshInput, NavMeshModifier,
    NavMeshModifierVolume, NavMeshObstacle, NavMeshSurface, NavigationSettings,
};
use crate::EditorOnly;

/// A surface's geometry and what was left out.
#[derive(Clone, Debug, Default)]
pub struct Collected {
    pub input: NavMeshInput,
    /// Objects whose triangles were taken.
    pub objects: usize,
    /// Left out because they move in Play (non-Static bodies, characters, agents).
    pub moving: usize,
    /// Meshes not loaded yet (a model still loading): bake again when it shows.
    pub not_loaded: usize,
    /// Modifier volumes taken.
    pub volumes: usize,
    /// Area names modifiers or volumes give that the project doesn't have
    /// (Project Settings ▸ Navigation); those count as Walkable.
    pub unknown_areas: Vec<String>,
}

/// `e`, its parent, its parent's parent...
fn ancestors(world: &World, e: Entity) -> Vec<Entity> {
    let mut out = vec![e];
    let mut cur = e;
    while let Some(parent) = world.get::<ChildOf>(cur).map(|c| c.parent()) {
        if out.contains(&parent) {
            break;
        }
        out.push(parent);
        cur = parent;
    }
    out
}

/// The modifier that applies to an object: its own, else the nearest
/// ancestor's that applies to children.
fn modifier_of<'w>(world: &'w World, chain: &[Entity]) -> Option<&'w NavMeshModifier> {
    chain.iter().enumerate().find_map(|(i, e)| world.get::<NavMeshModifier>(*e).filter(|m| i == 0 || m.apply_to_children))
}

/// Append a mesh's triangles, moved by `transform` (triangle lists and strips).
/// False when the mesh has no usable data (another topology, data only on the GPU).
pub fn mesh_triangles(mesh: &Mesh, transform: &Affine3A, out: &mut Vec<[Vec3; 3]>) -> bool {
    // `try_*`: a mesh whose data only lives in the render world can't be read.
    let Ok(Some(VertexAttributeValues::Float32x3(positions))) = mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION) else {
        return false;
    };
    let pos: Vec<Vec3> = positions.iter().map(|p| transform.transform_point3(Vec3::from(*p))).collect();
    let idx: Vec<u32> = match mesh.try_indices_option() {
        Ok(Some(Indices::U16(i))) => i.iter().map(|v| *v as u32).collect(),
        Ok(Some(Indices::U32(i))) => i.clone(),
        Ok(None) => (0..pos.len() as u32).collect(),
        Err(_) => return false,
    };
    // A mirroring transform turns the winding around (and with it which side is up).
    let mirrored = transform.matrix3.determinant() < 0.0;
    let mut push = |a: u32, b: u32, c: u32| {
        let (Some(a), Some(b), Some(c)) = (pos.get(a as usize), pos.get(b as usize), pos.get(c as usize)) else { return };
        out.push(if mirrored { [*a, *c, *b] } else { [*a, *b, *c] });
    };
    match mesh.primitive_topology() {
        PrimitiveTopology::TriangleList => {
            for t in idx.chunks_exact(3) {
                push(t[0], t[1], t[2]);
            }
        }
        PrimitiveTopology::TriangleStrip => {
            for k in 0..idx.len().saturating_sub(2) {
                if k % 2 == 0 {
                    push(idx[k], idx[k + 1], idx[k + 2]);
                } else {
                    push(idx[k + 1], idx[k], idx[k + 2]);
                }
            }
        }
        _ => return false,
    }
    true
}

/// Generated parts that are editor-only (never saved) but are the scene's
/// geometry: a terrain's chunks, a ProBuilder mesh's material parts.
fn is_generated_surface(world: &World, e: Entity) -> bool {
    world.get::<crate::terrain::TerrainChunk>(e).is_some() || world.get::<crate::pro_mesh::ProMeshPart>(e).is_some()
}

/// Collect what `surface` bakes.
pub fn collect_geometry(world: &mut World, surface: Entity) -> Result<Collected, String> {
    let Some(settings) = world.get::<NavMeshSurface>(surface).cloned() else {
        return Err(format!("{surface} has no NavMeshSurface"));
    };
    let hooks = world.get_resource::<NavMeshHooks>().copied().unwrap_or_default();
    let candidates: Vec<Entity> = match settings.use_geometry {
        // Editor-only meshes are filtered below (a terrain's chunks and a
        // ProBuilder mesh's material parts are editor-only but real ground).
        NavMeshGeometry::RenderMeshes => world.query_filtered::<Entity, With<Mesh3d>>().iter(world).collect(),
        NavMeshGeometry::PhysicsColliders => {
            if hooks.physics.is_none() {
                return Err("Use Geometry is Physics Colliders, but the physics plugin isn't loaded".into());
            }
            world.query_filtered::<Entity, (With<GlobalTransform>, Without<EditorOnly>)>().iter(world).collect()
        }
    };
    let volume_candidates: Vec<Entity> = world.query_filtered::<Entity, With<NavMeshModifierVolume>>().iter(world).collect();
    let world: &World = world;
    let mut out = Collected::default();
    let nav: NavigationSettings = world.get_resource::<crate::project::GameSettings>().map(|s| s.navigation.clone()).unwrap_or_default();
    let area_of = |name: &str, out: &mut Collected| match nav.area_index(name) {
        Some(a) => a,
        None => {
            if !out.unknown_areas.iter().any(|u| u == name) {
                out.unknown_areas.push(name.to_string());
            }
            AREA_WALKABLE
        }
    };
    let meshes = world.get_resource::<Assets<Mesh>>();
    for e in candidates {
        let chain = ancestors(world, e);
        if settings.collect == NavCollectObjects::Children && !chain.contains(&surface) {
            continue;
        }
        if chain.iter().any(|a| world.get::<EditorOnly>(*a).is_some() && !is_generated_surface(world, *a)) {
            continue;
        }
        if world.get::<InheritedVisibility>(e).is_some_and(|v| !v.get()) || world.get::<SkinnedMesh>(e).is_some() {
            continue;
        }
        let modifier = modifier_of(world, &chain);
        if modifier.is_some_and(|m| m.ignore_from_build) {
            continue;
        }
        let moves = chain.iter().any(|a| {
            world.get::<NavMeshAgent>(*a).is_some()
                || world.get::<NavMeshObstacle>(*a).is_some()
                || hooks.physics.is_some_and(|h| (h.moves)(world, *a))
        });
        if moves {
            out.moving += 1;
            continue;
        }
        if !settings.include_layers.is_empty() {
            let layer = hooks
                .physics
                .and_then(|h| chain.iter().find_map(|a| (h.layer)(world, *a)))
                .unwrap_or_else(|| "Default".to_string());
            if !settings.include_layers.iter().any(|l| l.trim() == layer) {
                continue;
            }
        }
        let area = match modifier.filter(|m| m.override_area) {
            Some(m) => area_of(&m.area, &mut out),
            None => AREA_WALKABLE,
        };
        let mut tris: Vec<[Vec3; 3]> = Vec::new();
        match settings.use_geometry {
            NavMeshGeometry::RenderMeshes => {
                let (Some(mesh3d), Some(global)) = (world.get::<Mesh3d>(e), world.get::<GlobalTransform>(e)) else { continue };
                let Some(mesh) = meshes.and_then(|m| m.get(&mesh3d.0)) else {
                    out.not_loaded += 1;
                    continue;
                };
                if !mesh_triangles(mesh, &global.affine(), &mut tris) {
                    continue;
                }
            }
            NavMeshGeometry::PhysicsColliders => {
                let Some(found) = hooks.physics.and_then(|h| (h.collider_triangles)(world, e)) else { continue };
                tris = found;
            }
        }
        if tris.is_empty() {
            continue;
        }
        out.objects += 1;
        for t in tris {
            out.input.push_area(t, area);
        }
    }
    // Modifier volumes (Unity's NavMeshModifierVolume), in the same objects.
    for e in volume_candidates {
        let chain = ancestors(world, e);
        if settings.collect == NavCollectObjects::Children && !chain.contains(&surface) {
            continue;
        }
        if chain.iter().any(|a| world.get::<EditorOnly>(*a).is_some()) {
            continue;
        }
        let (Some(v), Some(global)) = (world.get::<NavMeshModifierVolume>(e), world.get::<GlobalTransform>(e)) else { continue };
        let area = area_of(&v.area, &mut out);
        let to_world = global.affine() * Affine3A::from_translation(v.center);
        out.input.volumes.push(NavAreaVolume { to_local: to_world.inverse(), half_size: v.size.abs() * 0.5, area });
        out.volumes += 1;
    }
    Ok(out)
}
