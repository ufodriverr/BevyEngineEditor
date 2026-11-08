//! Mesh Boolean, like ProBuilder's Boolean tool: Union / Subtract /
//! Intersect two objects' meshes into a new object with an editable mesh
//! ([`ProMesh`]). The geometry is `editor_runtime::csg`; this file takes the
//! inputs from the scene and puts the result in it. Used by the Mesh Boolean
//! window and the GameObject > ProBuilder > Boolean menu
//! (`ui::mesh_boolean`), and by `editor.mesh_boolean`.
//!
//! Inputs: an object with a `ProMesh`, a primitive (`MeshPrimitive`) or any
//! `Mesh3d` (a model's part), converted with `ProMesh::from_mesh`; an object
//! without a mesh of its own (a model's root, a group) brings its children's
//! meshes, as one mesh in its space. The result goes at A's place in the
//! world (a top-level object), with A's material as its default material;
//! B's faces keep B's material file when B has one.

use bevy::math::Affine3A;
use bevy::prelude::*;
use editor_runtime::csg::{self, CsgOp};
use editor_runtime::pro_mesh::ProMesh;
use editor_runtime::{EditorOnly, MaterialSpec, MeshPrimitive, SharedMaterial};
use serde_json::{Value, json};

use crate::ops;
use crate::remote::{entity_ref_json, p, p_bool, p_str, resolve_entity};
use crate::state::Selection;

/// What happens to the two objects a Boolean used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Originals {
    /// Kept, hidden (Visibility::Hidden), so they can be used again.
    Hide,
    Delete,
}

/// What a Boolean made.
#[derive(Clone, Debug)]
pub struct BooleanResult {
    pub entity: Entity,
    pub faces: usize,
    pub vertices: usize,
    pub materials: Vec<String>,
    pub a_faces: usize,
    pub b_faces: usize,
}

/// `a` `op` `b` into a new selected object named "Boolean (Union)" etc. (or
/// `name`). The caller records the undo step.
pub fn apply(
    world: &mut World,
    a: Entity,
    b: Entity,
    op: CsgOp,
    originals: Originals,
    name: Option<String>,
) -> Result<BooleanResult, String> {
    for e in [a, b] {
        if world.get_entity(e).is_err() {
            return Err(format!("object {e} does not exist"));
        }
    }
    if a == b {
        return Err("A and B are the same object: pick two different objects".into());
    }
    let (mesh_a, a_to_world) = object_mesh(world, a)?;
    let (mut mesh_b, b_to_world) = object_mesh(world, b)?;
    // B's default material (slot 0, "") would become the result's (A's):
    // name B's material file there instead, when it uses one.
    let file_a = material_file(world, a);
    if let Some(file_b) = material_file(world, b)
        && file_a.as_deref() != Some(file_b.as_str())
    {
        name_default_slot(&mut mesh_b, &file_b);
    }
    let (a_faces, b_faces) = (mesh_a.faces.len(), mesh_b.faces.len());
    let result = csg::boolean(&mesh_a, a_to_world, &mesh_b, b_to_world, op).map_err(|e| {
        let (la, lb) = (ops::entity_label(world, a), ops::entity_label(world, b));
        e.to_string().replace("the first mesh (A)", &format!("A ('{la}')")).replace("the second mesh (B)", &format!("B ('{lb}')"))
    })?;

    let transform = ops::compute_global_transform(world, a).compute_transform();
    let (spec, shared) = default_material(world, a);
    let name = ops::unique_name(world, &name.unwrap_or_else(|| format!("Boolean ({})", op.label())));
    let summary = (result.faces.len(), result.positions.len(), result.materials.clone());
    let mut ec = world.spawn((Name::new(name), transform, Visibility::default(), result, spec));
    if let Some(shared) = shared {
        ec.insert(shared);
    }
    let entity = ec.id();
    match originals {
        Originals::Hide => {
            for e in [a, b] {
                world.entity_mut(e).insert(Visibility::Hidden);
            }
        }
        Originals::Delete => {
            ops::delete_entities(world, &[a, b]);
        }
    }
    world.resource_mut::<Selection>().set(entity);
    Ok(BooleanResult { entity, faces: summary.0, vertices: summary.1, materials: summary.2, a_faces, b_faces })
}

/// An object's mesh in its own space, and its local-to-world transform.
pub fn object_mesh(world: &World, e: Entity) -> Result<(ProMesh, Affine3A), String> {
    let to_world = ops::compute_global_transform(world, e).affine();
    if let Some(mesh) = own_mesh(world, e)? {
        return Ok((mesh, to_world));
    }
    // No mesh of its own: its children's, in its space.
    let from_world = to_world.inverse();
    let mut combined: Option<ProMesh> = None;
    let mut stack = children(world, e);
    while let Some(c) = stack.pop() {
        if world.get::<EditorOnly>(c).is_some() {
            continue;
        }
        if let Some(mesh) = own_mesh(world, c)? {
            let to_e = from_world * ops::compute_global_transform(world, c).affine();
            append(combined.get_or_insert_with(ProMesh::default), &mesh, to_e);
        }
        stack.extend(children(world, c));
    }
    combined.filter(|m| !m.faces.is_empty()).map(|m| (m, to_world)).ok_or_else(|| {
        format!(
            "'{}' has no mesh: use an object with a mesh (a primitive, a ProBuilder mesh, a model)",
            ops::entity_label(world, e)
        )
    })
}

fn children(world: &World, e: Entity) -> Vec<Entity> {
    world.get::<Children>(e).map(|c| c.iter().collect()).unwrap_or_default()
}

/// The object's own mesh (not its children's), if it has one.
fn own_mesh(world: &World, e: Entity) -> Result<Option<ProMesh>, String> {
    if let Some(mesh) = world.get::<ProMesh>(e) {
        return Ok(Some(mesh.clone()));
    }
    let unusable = || format!("'{}': its mesh can't be used (it needs triangles with positions)", ops::entity_label(world, e));
    // A primitive's own shape (its Mesh3d may not be made yet on the frame it was created).
    if let Some(primitive) = world.get::<MeshPrimitive>(e) {
        return ProMesh::from_mesh(&primitive.to_mesh()).map(Some).ok_or_else(unusable);
    }
    let Some(handle) = world.get::<Mesh3d>(e) else { return Ok(None) };
    let Some(mesh) = world.get_resource::<Assets<Mesh>>().and_then(|meshes| meshes.get(handle.0.id())) else {
        return Err(format!("'{}': its mesh is not loaded (yet)", ops::entity_label(world, e)));
    };
    ProMesh::from_mesh(mesh).map(Some).ok_or_else(unusable)
}

/// Add `src` (moved by `to_dst`) to `dst`, its material slots by file.
fn append(dst: &mut ProMesh, src: &ProMesh, to_dst: Affine3A) {
    if dst.materials.is_empty() {
        dst.materials.push(String::new());
    }
    let base = dst.positions.len() as u32;
    dst.positions.extend(src.positions.iter().map(|p| to_dst.transform_point3(*p)));
    let mirrored = to_dst.matrix3.determinant() < 0.0;
    for face in &src.faces {
        let file = src.materials.get(face.material as usize).cloned().unwrap_or_default();
        let slot = match dst.materials.iter().position(|m| *m == file) {
            Some(i) => i,
            None => {
                dst.materials.push(file);
                dst.materials.len() - 1
            }
        };
        let mut face = face.clone();
        face.indices.iter_mut().for_each(|i| *i += base);
        face.material = slot as u32;
        if mirrored {
            face.indices.reverse();
            face.uvs.reverse();
        }
        dst.faces.push(face);
    }
}

/// The material file an object uses (SharedMaterial), if any.
fn material_file(world: &World, e: Entity) -> Option<String> {
    world.get::<SharedMaterial>(e).map(|m| m.path.clone()).filter(|p| !p.is_empty())
}

/// Slot 0 / unnamed slots of `mesh` mean `file`.
fn name_default_slot(mesh: &mut ProMesh, file: &str) {
    if mesh.materials.is_empty() {
        mesh.materials.push(String::new());
    }
    for slot in &mut mesh.materials {
        if slot.is_empty() {
            *slot = file.to_string();
        }
    }
}

/// The result's own material: A's (its MaterialSpec and material file, or
/// the colours of a model part's StandardMaterial).
fn default_material(world: &World, a: Entity) -> (MaterialSpec, Option<SharedMaterial>) {
    let spec = world.get::<MaterialSpec>(a).cloned().or_else(|| {
        let handle = world.get::<MeshMaterial3d<StandardMaterial>>(a)?;
        let m = world.get_resource::<Assets<StandardMaterial>>()?.get(handle.0.id())?;
        Some(MaterialSpec {
            base_color: m.base_color,
            metallic: m.metallic,
            roughness: m.perceptual_roughness,
            ..default()
        })
    });
    (spec.unwrap_or_default(), world.get::<SharedMaterial>(a).cloned())
}

/// `editor.mesh_boolean {a, b, op, keep_originals?, name?}`.
pub fn m_mesh_boolean(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let a = resolve_entity(world, p(&params, "a").ok_or("missing 'a' (the first object)")?)?;
    let b = resolve_entity(world, p(&params, "b").ok_or("missing 'b' (the second object)")?)?;
    let op_name = p_str(&params, "op").ok_or("missing 'op' (union, subtract or intersect)")?;
    let op = CsgOp::parse(&op_name).ok_or_else(|| format!("unknown op '{op_name}' (union, subtract or intersect)"))?;
    let originals = if p_bool(&params, "keep_originals").unwrap_or(true) { Originals::Hide } else { Originals::Delete };
    let r = apply(world, a, b, op, originals, p_str(&params, "name"))?;
    Ok(json!({
        "entity": entity_ref_json(world, r.entity),
        "op": op.label(),
        "faces": r.faces,
        "vertices": r.vertices,
        "materials": r.materials,
        "a_faces": r.a_faces,
        "b_faces": r.b_faces,
        "originals": match originals {
            Originals::Hide => "hidden",
            Originals::Delete => "deleted",
        },
    }))
}
