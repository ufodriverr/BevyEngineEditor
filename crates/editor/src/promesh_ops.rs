//! ProBuilder in the editor (Unity's ProBuilder): new shape objects,
//! ProBuilderize, mesh operations applied to an object (one undo step each),
//! Export to GLB, and the `editor.promesh_*` / `editor.probuilderize` API.
//! The geometry itself is `editor_runtime::pro_mesh` (pure functions); the
//! Scene-view element tool is `ui::scene_tools::mesh_edit`.

use std::path::Path;

use bevy::prelude::*;
use editor_runtime::pro_mesh::{AutoUv, ProFace, ProMesh, ProShape, UvFill, ops as mesh_ops, uv};
use editor_runtime::{EditorOnly, GltfModel, MaterialSpec, MeshAsset, MeshPrimitive, SharedMaterial};
use serde_json::{Value, json};

use crate::model_import::glb_writer;
use crate::remote::{entity_param, entity_ref_json, json_vec2, json_vec3, p, p_bool, p_f32, p_str, resolve_entity, vec3_json};
use crate::state::Selection;

fn euler_to_quat(deg: Vec3) -> Quat {
    Quat::from_euler(EulerRot::YXZ, deg.y.to_radians(), deg.x.to_radians(), deg.z.to_radians())
}

/// Make a ProBuilder shape object (GameObject > ProBuilder > New Shape):
/// the shape with its parameters (editable in the Inspector until the mesh
/// is edited), its mesh, and a default material. Without a transform it
/// sits on the ground in front of the Scene camera.
pub fn create_shape(world: &mut World, shape: ProShape, name: Option<String>, transform: Option<Transform>, parent: Option<Entity>) -> Entity {
    let pm = shape.to_pro_mesh();
    let name = crate::ops::unique_name(world, &name.unwrap_or_else(|| shape.kind_name().to_string()));
    let transform = transform.unwrap_or_else(|| {
        let at = if parent.is_some() { Vec3::ZERO } else { crate::ops::default_spawn_position(world) };
        let lift = pm.bounds().map_or(0.0, |(lo, _)| -lo.y);
        Transform::from_translation(at + Vec3::Y * lift)
    });
    let e = world.spawn((Name::new(name), transform, Visibility::default(), shape, pm, MaterialSpec::default())).id();
    if let Some(p) = parent
        && world.get_entity(p).is_ok()
    {
        world.entity_mut(e).insert(ChildOf(p));
    }
    e
}

/// The mesh is about to be edited: the shape it came from no longer
/// describes it (ProBuilder bakes the shape on the first edit).
pub fn bake_shape(world: &mut World, e: Entity) {
    if world.get::<ProShape>(e).is_some() {
        world.entity_mut(e).remove::<ProShape>();
    }
}

/// Write a new mesh to the object (baking its shape first).
pub fn write_mesh(world: &mut World, e: Entity, pm: ProMesh) {
    bake_shape(world, e);
    match world.get_mut::<ProMesh>(e) {
        Some(mut old) => {
            if *old != pm {
                *old = pm;
            }
        }
        None => {
            world.entity_mut(e).insert(pm);
        }
    }
}

/// Can the object become a ProBuilder mesh (a primitive, a mesh file, a model)?
pub fn can_probuilderize(world: &World, e: Entity) -> bool {
    let Ok(er) = world.get_entity(e) else { return false };
    !er.contains::<ProMesh>()
        && !er.contains::<EditorOnly>()
        && (er.contains::<MeshPrimitive>() || er.contains::<MeshAsset>() || er.contains::<GltfModel>() || er.contains::<Mesh3d>())
}

/// Add `src` (in its own space) to `dst` through `to_dst`.
fn append(dst: &mut ProMesh, src: &ProMesh, to_dst: Mat4) {
    let base = dst.positions.len() as u32;
    let mirrored = to_dst.determinant() < 0.0;
    dst.positions.extend(src.positions.iter().map(|p| to_dst.transform_point3(*p)));
    for f in &src.faces {
        let mut f = f.clone();
        for i in &mut f.indices {
            *i += base;
        }
        if mirrored {
            f.indices.reverse();
            f.uvs.reverse();
            f.colors.reverse();
        }
        dst.faces.push(f);
    }
}

/// Unity's ProBuilderize: the object's mesh (its primitive, mesh file or
/// all meshes of its model) becomes an editable ProMesh. Its material stays.
pub fn probuilderize(world: &mut World, e: Entity) -> Result<ProMesh, String> {
    if world.get_entity(e).is_err() {
        return Err("no such object".into());
    }
    if world.get::<ProMesh>(e).is_some() {
        return Err("the object is already a ProBuilder mesh".into());
    }
    let pm = if let Some(prim) = world.get::<MeshPrimitive>(e) {
        ProMesh::from_mesh(&prim.to_mesh()).ok_or("the primitive has no triangles")?
    } else if world.get::<GltfModel>(e).is_some() {
        // Every mesh of the model, in the model object's space.
        let root = world.get::<GlobalTransform>(e).copied().unwrap_or_default().to_matrix().inverse();
        let mut stack: Vec<Entity> = world.get::<Children>(e).map(|c| c.iter().collect()).unwrap_or_default();
        let mut out = ProMesh::default();
        let mut found = 0;
        while let Some(d) = stack.pop() {
            if let Some(c) = world.get::<Children>(d) {
                stack.extend(c.iter());
            }
            let Some(h) = world.get::<Mesh3d>(d).map(|m| m.0.clone()) else { continue };
            let Some(mesh) = world.resource::<Assets<Mesh>>().get(&h) else { return Err("the model is still loading".into()) };
            let Some(part) = ProMesh::from_mesh(mesh) else { continue };
            let gt = world.get::<GlobalTransform>(d).copied().unwrap_or_default().to_matrix();
            append(&mut out, &part, root * gt);
            found += 1;
        }
        if found == 0 {
            return Err("the model has no meshes (or has not spawned yet)".into());
        }
        out
    } else if let Some(h) = world.get::<Mesh3d>(e).map(|m| m.0.clone()) {
        let mesh = world.resource::<Assets<Mesh>>().get(&h).ok_or("the mesh is still loading")?;
        ProMesh::from_mesh(mesh).ok_or("the mesh has no triangles")?
    } else {
        return Err("the object has no mesh (a primitive, a mesh file or a model)".into());
    };
    if world.get::<GltfModel>(e).is_some() {
        // The model's spawned parts are not scene data; they go with it.
        let parts: Vec<Entity> = world.get::<Children>(e).map(|c| c.iter().collect()).unwrap_or_default();
        for c in parts {
            if world.get::<editor_runtime::prefab_overrides::PrefabAttach>(c).is_none()
                && let Ok(ec) = world.get_entity_mut(c)
            {
                ec.despawn();
            }
        }
    }
    let mut ec = world.entity_mut(e);
    ec.remove::<(MeshPrimitive, MeshAsset, GltfModel)>();
    ec.insert(pm.clone());
    if !ec.contains::<MaterialSpec>() && !ec.contains::<SharedMaterial>() {
        ec.insert(MaterialSpec::default());
    }
    Ok(pm)
}

/// A selection command of the element tool (it changes what is selected,
/// not the mesh: no undo step).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectOp {
    /// Edges: the loop they continue in. Faces: the strip through them.
    Loop,
    /// Edges: the parallel edges across the quads. Faces: the strip across them.
    Ring,
    Grow,
    Shrink,
    /// The open borders (holes) the selection touches; all of them when nothing is selected.
    Hole,
    /// Faces with the same material slot as a selected face.
    SameMaterial,
    /// Faces with the same smoothing group as a selected face.
    SameSmoothing,
}

impl SelectOp {
    pub fn label(self) -> &'static str {
        match self {
            SelectOp::Loop => "Select Loop",
            SelectOp::Ring => "Select Ring",
            SelectOp::Grow => "Grow Selection",
            SelectOp::Shrink => "Shrink Selection",
            SelectOp::Hole => "Select Hole",
            SelectOp::SameMaterial => "Select by Material",
            SelectOp::SameSmoothing => "Select by Smoothing Group",
        }
    }
}

/// Where Set Pivot puts the object's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PivotTo {
    /// The center of the mesh's bounds (ProBuilder's Center Pivot).
    Center,
    /// The center of the selected elements.
    Selection,
}

/// A mesh operation (the element tool's buttons and keys, `editor.promesh_edit`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeshOp {
    /// Faces (or, given only edges, open edges) out by this distance.
    Extrude(f32, mesh_ops::ExtrudeMethod),
    Inset(f32),
    Delete,
    Flip,
    Subdivide,
    /// Faces to a new object.
    Detach,
    SetMaterial(u32),
    /// 0 = flat (hard edges).
    SetSmoothing(u32),
    Connect,
    Collapse,
    /// Vertices closer than this become one (no vertices given = all).
    Weld(f32),
    /// Move the elements by this local offset.
    Move(Vec3),
    /// Chamfer the edges (in face mode: the edges around the faces) this wide.
    Bevel(f32),
    /// Faces between two open edges or edge loops.
    Bridge,
    /// A loop cut across the ring of quads through each edge, this far along (0..1).
    InsertEdgeLoop(f32),
    /// Close the holes the selection touches (all holes when nothing is selected).
    FillHole,
    /// Neighbouring faces become one polygon.
    MergeFaces,
    Triangulate,
    /// Mirror the faces (all when none are selected) across the object's
    /// plane normal to this axis (0 = X, 1 = Y, 2 = Z); weld the seam.
    Mirror { axis: u8, weld: bool },
    /// Move the object's origin (the mesh stays where it is in the world).
    SetPivot(PivotTo),
    /// Vertex colour on the faces (or on the selected vertices / edges' vertices).
    SetColor(LinearRgba),
    /// No vertex colours on the faces (or on the faces the vertices touch).
    ClearColor,
    /// Change the selection only.
    Select(SelectOp),
}

impl MeshOp {
    /// The undo step's name.
    pub fn label(&self) -> &'static str {
        match self {
            MeshOp::Extrude(..) => "Extrude",
            MeshOp::Inset(_) => "Inset Faces",
            MeshOp::Delete => "Delete Faces",
            MeshOp::Flip => "Flip Normals",
            MeshOp::Subdivide => "Subdivide Faces",
            MeshOp::Detach => "Detach Faces",
            MeshOp::SetMaterial(_) => "Set Material Slot",
            MeshOp::SetSmoothing(_) => "Set Smoothing Group",
            MeshOp::Connect => "Connect Edges",
            MeshOp::Collapse => "Collapse Vertices",
            MeshOp::Weld(_) => "Weld Vertices",
            MeshOp::Move(_) => "Move Elements",
            MeshOp::Bevel(_) => "Bevel",
            MeshOp::Bridge => "Bridge Edges",
            MeshOp::InsertEdgeLoop(_) => "Insert Edge Loop",
            MeshOp::FillHole => "Fill Hole",
            MeshOp::MergeFaces => "Merge Faces",
            MeshOp::Triangulate => "Triangulate Faces",
            MeshOp::Mirror { .. } => "Mirror",
            MeshOp::SetPivot(PivotTo::Center) => "Center Pivot",
            MeshOp::SetPivot(PivotTo::Selection) => "Set Pivot to Selection",
            MeshOp::SetColor(_) => "Vertex Color",
            MeshOp::ClearColor => "Clear Vertex Colors",
            MeshOp::Select(s) => s.label(),
        }
    }

    /// It changes only the selection (no undo step, the mesh stays).
    pub fn is_selection(&self) -> bool {
        matches!(self, MeshOp::Select(_))
    }
}

/// Mesh elements: faces by index, edges as position pairs, vertices by position.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Elements {
    pub faces: Vec<usize>,
    pub edges: Vec<[u32; 2]>,
    pub vertices: Vec<u32>,
}

impl Elements {
    /// The positions the elements use (all three kinds together).
    pub fn all_vertices(&self, pm: &ProMesh) -> Vec<u32> {
        let mut v = mesh_ops::vertices_of_faces(pm, &self.faces);
        v.extend(mesh_ops::vertices_of_edges(&self.edges));
        v.extend(self.vertices.iter().copied());
        v.sort_unstable();
        v.dedup();
        v.retain(|&i| (i as usize) < pm.positions.len());
        v
    }

    pub fn is_empty(&self) -> bool {
        self.faces.is_empty() && self.edges.is_empty() && self.vertices.is_empty()
    }
}

/// What an operation left selected, and the object Detach made.
#[derive(Clone, Debug, Default)]
pub struct OpResult {
    pub selected: Elements,
    pub new_object: Option<Entity>,
}

/// Run `op` on the object's mesh (baking its shape). The caller records the undo step.
pub fn apply_op(world: &mut World, e: Entity, op: MeshOp, sel: &Elements) -> Result<OpResult, String> {
    let mut pm = world.get::<ProMesh>(e).cloned().ok_or("the object is not a ProBuilder mesh (ProBuilderize it first)")?;
    let faces = mesh_ops::valid_faces(&pm, &sel.faces);
    let need_faces = || if faces.is_empty() { Err(format!("{}: select faces first", op.label())) } else { Ok(()) };
    let mut out = OpResult::default();
    match op {
        MeshOp::Select(s) => {
            out.selected = select(&pm, s, sel)?;
            // Only the selection changes: the mesh (and its shape) stay.
            return Ok(out);
        }
        MeshOp::Extrude(d, _) if faces.is_empty() && !sel.edges.is_empty() => {
            out.selected.edges = mesh_ops::extrude_edges(&mut pm, &sel.edges, d);
            if out.selected.edges.is_empty() {
                return Err("Extrude Edges works on open edges (edges with a face on one side only)".into());
            }
        }
        MeshOp::Extrude(d, method) => {
            need_faces()?;
            out.selected.faces = mesh_ops::extrude_faces_by(&mut pm, &faces, d, method);
        }
        MeshOp::Bevel(d) => {
            let made = if !faces.is_empty() {
                mesh_ops::bevel_faces(&mut pm, &faces, d.abs())
            } else if !sel.edges.is_empty() {
                mesh_ops::bevel_edges(&mut pm, &sel.edges, d.abs())
            } else {
                return Err("Bevel: select edges (or faces: their outline is bevelled) first".into());
            };
            if made.is_empty() {
                return Err("Bevel works on edges with a face on both sides (and a distance above 0)".into());
            }
            out.selected.faces = made;
        }
        MeshOp::Bridge => {
            out.selected.faces = mesh_ops::bridge_edges(&mut pm, &sel.edges)?;
        }
        MeshOp::InsertEdgeLoop(t) => {
            if sel.edges.is_empty() {
                return Err("Insert Edge Loop: select an edge the loop should cross".into());
            }
            out.selected.edges = mesh_ops::insert_edge_loop(&mut pm, &sel.edges, t);
            if out.selected.edges.is_empty() {
                return Err("Insert Edge Loop needs an edge between quads (four-sided faces)".into());
            }
        }
        MeshOp::FillHole => {
            let touch = sel.all_vertices(&pm);
            out.selected.faces = mesh_ops::fill_holes(&mut pm, &touch);
            if out.selected.faces.is_empty() {
                return Err("Fill Hole: no open border (hole) here".into());
            }
        }
        MeshOp::MergeFaces => {
            if faces.len() < 2 {
                return Err("Merge Faces: select two or more neighbouring faces".into());
            }
            out.selected.faces = mesh_ops::merge_faces(&mut pm, &faces);
            if out.selected.faces.is_empty() {
                return Err("Merge Faces: the faces must share edges, and their outline must be one loop (no hole)".into());
            }
        }
        MeshOp::Triangulate => {
            need_faces()?;
            out.selected.faces = mesh_ops::triangulate_faces(&mut pm, &faces);
        }
        MeshOp::Mirror { axis, weld } => {
            out.selected.faces = mesh_ops::mirror_faces(&mut pm, &faces, axis as usize, weld);
        }
        MeshOp::SetPivot(to) => {
            let origin = match to {
                PivotTo::Center => mesh_ops::bounds_center(&pm),
                PivotTo::Selection => {
                    let verts = sel.all_vertices(&pm);
                    if verts.is_empty() {
                        return Err("Set Pivot to Selection: select faces, edges or vertices first".into());
                    }
                    verts.iter().map(|&v| pm.positions[v as usize]).sum::<Vec3>() / verts.len() as f32
                }
            };
            move_origin(world, e, &mut pm, origin);
            out.selected = sel.clone();
        }
        MeshOp::SetColor(color) => {
            if !faces.is_empty() {
                mesh_ops::set_face_colors(&mut pm, &faces, color);
            } else {
                let verts = sel.all_vertices(&pm);
                if verts.is_empty() {
                    return Err("Vertex Color: select faces, edges or vertices first".into());
                }
                mesh_ops::set_vertex_colors(&mut pm, &verts, color);
            }
            out.selected = sel.clone();
        }
        MeshOp::ClearColor => {
            let target = if faces.is_empty() {
                let verts: std::collections::HashSet<u32> = sel.all_vertices(&pm).into_iter().collect();
                (0..pm.faces.len()).filter(|&f| pm.faces[f].indices.iter().any(|v| verts.contains(v))).collect()
            } else {
                faces.clone()
            };
            if target.is_empty() {
                return Err("Clear Vertex Colors: select faces, edges or vertices first".into());
            }
            mesh_ops::clear_colors(&mut pm, &target);
            out.selected = sel.clone();
        }
        MeshOp::Inset(a) => {
            need_faces()?;
            out.selected.faces = mesh_ops::inset_faces(&mut pm, &faces, a);
        }
        MeshOp::Delete => {
            need_faces()?;
            mesh_ops::delete_faces(&mut pm, &faces);
        }
        MeshOp::Flip => {
            need_faces()?;
            mesh_ops::flip_faces(&mut pm, &faces);
            out.selected.faces = faces;
        }
        MeshOp::Subdivide => {
            need_faces()?;
            out.selected.faces = mesh_ops::subdivide_faces(&mut pm, &faces);
        }
        MeshOp::Detach => {
            need_faces()?;
            if faces.len() == pm.faces.len() {
                return Err("Detach Faces needs some faces to stay (this would take them all)".into());
            }
            let part = mesh_ops::detach_faces(&mut pm, &faces);
            out.new_object = Some(spawn_detached(world, e, part));
        }
        MeshOp::SetMaterial(slot) => {
            need_faces()?;
            mesh_ops::set_material(&mut pm, &faces, slot);
            out.selected.faces = faces;
        }
        MeshOp::SetSmoothing(group) => {
            need_faces()?;
            mesh_ops::set_smoothing_group(&mut pm, &faces, group);
            out.selected.faces = faces;
        }
        MeshOp::Connect => {
            out.selected.edges = mesh_ops::connect_edges(&mut pm, &sel.edges);
            if out.selected.edges.is_empty() {
                return Err("Connect Edges needs two or more selected edges on one face".into());
            }
        }
        MeshOp::Collapse => {
            let verts = sel.all_vertices(&pm);
            if verts.len() < 2 {
                return Err("Collapse Vertices needs two or more vertices".into());
            }
            out.selected.vertices = mesh_ops::collapse_vertices(&mut pm, &verts).into_iter().collect();
        }
        MeshOp::Weld(d) => {
            let verts = sel.all_vertices(&pm);
            let gone = mesh_ops::weld_vertices(&mut pm, &verts, d.abs());
            if gone == 0 {
                return Err(format!("Weld Vertices: no vertices are within {} of each other", d.abs()));
            }
        }
        MeshOp::Move(delta) => {
            let verts = sel.all_vertices(&pm);
            if verts.is_empty() {
                return Err("Move: select faces, edges or vertices first".into());
            }
            mesh_ops::transform_vertices(&mut pm, &verts, |p| p + delta);
            out.selected = sel.clone();
        }
    }
    write_mesh(world, e, pm);
    Ok(out)
}

/// The selection after a selection command (faces first, then edges, then
/// vertices: the element tool selects one kind at a time).
fn select(pm: &ProMesh, op: SelectOp, sel: &Elements) -> Result<Elements, String> {
    let faces = mesh_ops::valid_faces(pm, &sel.faces);
    let mut out = Elements::default();
    let need = || Err(format!("{}: select something first", op.label()));
    match op {
        SelectOp::Loop | SelectOp::Ring => {
            let ring = op == SelectOp::Ring;
            if !faces.is_empty() {
                out.faces = mesh_ops::face_loop(pm, &faces, ring);
            } else if !sel.edges.is_empty() {
                out.edges = if ring { mesh_ops::edge_ring(pm, &sel.edges) } else { mesh_ops::edge_loop(pm, &sel.edges) };
            } else {
                return Err(format!("{}: select edges (or faces) first", op.label()));
            }
        }
        SelectOp::Grow | SelectOp::Shrink => {
            let grow = op == SelectOp::Grow;
            if !faces.is_empty() {
                out.faces = if grow { mesh_ops::grow_faces(pm, &faces) } else { mesh_ops::shrink_faces(pm, &faces) };
            } else if !sel.edges.is_empty() {
                out.edges = if grow { mesh_ops::grow_edges(pm, &sel.edges) } else { mesh_ops::shrink_edges(pm, &sel.edges) };
            } else if !sel.vertices.is_empty() {
                out.vertices = if grow { mesh_ops::grow_vertices(pm, &sel.vertices) } else { mesh_ops::shrink_vertices(pm, &sel.vertices) };
            } else {
                return need();
            }
        }
        SelectOp::Hole => {
            out.edges = mesh_ops::hole_edges(pm, &sel.all_vertices(pm));
            if out.edges.is_empty() {
                return Err("Select Hole: the mesh has no open border (hole) there".into());
            }
        }
        SelectOp::SameMaterial | SelectOp::SameSmoothing => {
            if faces.is_empty() {
                return Err(format!("{}: select a face first", op.label()));
            }
            let by = if op == SelectOp::SameMaterial { mesh_ops::SimilarBy::Material } else { mesh_ops::SimilarBy::SmoothingGroup };
            out.faces = mesh_ops::similar_faces(pm, &faces, by);
        }
    }
    Ok(out)
}

/// Center Pivot / Set Pivot: `origin` (mesh space) becomes the object's
/// origin; the transform moves the other way so the mesh stays where it is
/// in the world, and so do the object's children.
fn move_origin(world: &mut World, e: Entity, pm: &mut ProMesh, origin: Vec3) {
    mesh_ops::shift_origin(pm, origin);
    if let Some(mut t) = world.get_mut::<Transform>(e) {
        let shift = t.rotation * (t.scale * origin);
        t.translation += shift;
    }
    let children: Vec<Entity> = world.get::<Children>(e).map(|c| c.iter().collect()).unwrap_or_default();
    for c in children {
        // (The render parts draw the mesh in the object's space: they follow it.)
        if world.get::<editor_runtime::pro_mesh::ProMeshPart>(c).is_some() || world.get::<EditorOnly>(c).is_some() {
            continue;
        }
        if let Some(mut t) = world.get_mut::<Transform>(c) {
            t.translation -= origin;
        }
    }
}

/// A new object with `pm`, placed and drawn like `src` (Detach Faces).
fn spawn_detached(world: &mut World, src: Entity, pm: ProMesh) -> Entity {
    let base = format!("{} (detached)", crate::ops::entity_label(world, src));
    let name = crate::ops::unique_name(world, &base);
    let t = world.get::<Transform>(src).copied().unwrap_or_default();
    let parent = world.get::<ChildOf>(src).map(|c| c.parent());
    let spec = world.get::<MaterialSpec>(src).cloned();
    let shared = world.get::<SharedMaterial>(src).cloned();
    let mut ec = world.spawn((Name::new(name), t, Visibility::default(), pm));
    match (shared, spec) {
        (Some(s), _) => ec.insert(s),
        (None, Some(spec)) => ec.insert(spec),
        (None, None) => ec.insert(MaterialSpec::default()),
    };
    if let Some(p) = parent {
        ec.insert(ChildOf(p));
    }
    ec.id()
}

// ---------------------------------------------------------------------------
// Export to GLB
// ---------------------------------------------------------------------------

fn doc_material(name: &str, spec: &MaterialSpec) -> glb_writer::DocMaterial {
    let e = spec.emissive.to_linear() * spec.emissive_strength;
    glb_writer::DocMaterial {
        name: name.to_string(),
        base_color: spec.base_color.to_linear().to_f32_array(),
        base_color_texture: None,
        metallic: spec.metallic.clamp(0.0, 1.0),
        roughness: spec.roughness.clamp(0.0, 1.0),
        emissive: [e.red, e.green, e.blue],
        alpha_mode: if spec.transparent { glb_writer::AlphaMode::Blend } else { glb_writer::AlphaMode::Opaque },
        double_sided: spec.double_sided,
    }
}

/// A material file's fields (defaults when it can't be read).
fn material_file_spec(assets: &Path, rel: &str) -> MaterialSpec {
    std::fs::read_to_string(assets.join(rel))
        .ok()
        .and_then(|t| editor_runtime::material_asset::material_from_ron(&t).ok())
        .unwrap_or_default()
}

/// The object's mesh as GLB bytes: one primitive per material (the object's
/// own material and each material slot file; textures are not embedded).
pub fn mesh_glb(world: &World, e: Entity, assets: &Path) -> Result<Vec<u8>, String> {
    let pm = world.get::<ProMesh>(e).ok_or("the object is not a ProBuilder mesh")?;
    pm.validate()?;
    let name = crate::ops::entity_label(world, e);
    let own = match world.get::<SharedMaterial>(e).filter(|s| !s.path.trim().is_empty()) {
        Some(s) => material_file_spec(assets, s.path.trim()),
        None => world.get::<MaterialSpec>(e).cloned().unwrap_or_default(),
    };
    let normals = pm.corner_normals();
    let mut doc = glb_writer::ModelDoc::default();
    let mut mesh = glb_writer::DocMesh { name: name.clone(), ..default() };
    for (key, faces) in pm.render_groups() {
        // (World-space UVs as the object stands now.)
        let m = pm.build_mesh_at(&faces, &normals, &object_matrix(world, e));
        let (Some(bevy::mesh::VertexAttributeValues::Float32x3(pos)), Some(bevy::mesh::VertexAttributeValues::Float32x3(nor)), Some(bevy::mesh::VertexAttributeValues::Float32x2(uv)), Some(bevy::mesh::Indices::U32(ind))) = (
            m.attribute(Mesh::ATTRIBUTE_POSITION),
            m.attribute(Mesh::ATTRIBUTE_NORMAL),
            m.attribute(Mesh::ATTRIBUTE_UV_0),
            m.indices(),
        ) else {
            continue;
        };
        if ind.is_empty() {
            continue;
        }
        let material = match &key {
            None => doc_material(&format!("{name} material"), &own),
            Some(path) => {
                let stem = Path::new(path).file_name().map(|s| s.to_string_lossy().trim_end_matches(".material.ron").to_string());
                doc_material(&stem.unwrap_or_else(|| path.clone()), &material_file_spec(assets, path))
            }
        };
        doc.materials.push(material);
        mesh.primitives.push(glb_writer::DocPrimitive {
            positions: pos.clone(),
            normals: Some(nor.clone()),
            uvs: Some(uv.clone()),
            indices: ind.clone(),
            material: Some(doc.materials.len() - 1),
            ..default()
        });
    }
    if mesh.primitives.is_empty() {
        return Err("the mesh has no faces to export".into());
    }
    doc.meshes.push(mesh);
    let mut node = glb_writer::DocNode::new(name);
    node.mesh = Some(0);
    doc.nodes.push(node);
    doc.root = 0;
    glb_writer::write_glb(&doc, "Bevy Engine Editor (ProBuilder export)")
}

/// "models/Name.glb", numbered when taken.
fn free_model_path(assets: &Path, stem: &str) -> String {
    let stem: String = stem.chars().map(|c| if c.is_alphanumeric() || " -_()".contains(c) { c } else { '_' }).collect();
    let stem = if stem.trim().is_empty() { "Mesh".to_string() } else { stem.trim().to_string() };
    let mut rel = format!("models/{stem}.glb");
    let mut n = 1;
    while assets.join(&rel).exists() {
        rel = format!("models/{stem} {n}.glb");
        n += 1;
    }
    rel
}

/// Export to GLB: write the object's mesh to `rel` (relative to assets/;
/// default `models/<name>.glb`, numbered when taken). Returns the path.
pub fn export_glb(world: &mut World, e: Entity, rel: Option<&str>) -> Result<String, String> {
    let assets = crate::project_ops::assets_dir(world)?;
    let rel = match rel.map(|r| r.trim().replace('\\', "/")).filter(|r| !r.is_empty()) {
        Some(r) if r.to_ascii_lowercase().ends_with(".glb") => r,
        Some(r) => format!("{r}.glb"),
        None => free_model_path(&assets, &crate::ops::entity_label(world, e)),
    };
    if Path::new(&rel).is_absolute() || rel.split('/').any(|p| p == "..") {
        return Err(format!("'{rel}' must be a path inside the assets folder"));
    }
    let bytes = mesh_glb(world, e, &assets)?;
    let path = assets.join(&rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    }
    std::fs::write(&path, bytes).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(rel)
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

fn uint_list(v: Option<&Value>, what: &str) -> Result<Vec<u64>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    let a = v.as_array().ok_or_else(|| format!("'{what}' must be an array"))?;
    a.iter().map(|x| x.as_u64().ok_or_else(|| format!("'{what}' must hold non-negative integers, got {x}"))).collect()
}

/// faces / edges / vertices from the params.
pub fn elements_param(params: &Option<Value>) -> Result<Elements, String> {
    let faces = uint_list(p(params, "faces"), "faces")?.into_iter().map(|f| f as usize).collect();
    let vertices = uint_list(p(params, "vertices"), "vertices")?.into_iter().map(|v| v as u32).collect();
    let mut edges = Vec::new();
    if let Some(list) = p(params, "edges") {
        for e in list.as_array().ok_or("'edges' must be an array of [a, b] pairs")? {
            let pair = uint_list(Some(e), "edges")?;
            if pair.len() != 2 {
                return Err(format!("an edge is two vertex indices [a, b], got {e}"));
            }
            edges.push(mesh_ops::edge_key(pair[0] as u32, pair[1] as u32));
        }
    }
    Ok(Elements { faces, edges, vertices })
}

pub fn elements_json(sel: &Elements) -> Value {
    json!({ "faces": sel.faces, "edges": sel.edges, "vertices": sel.vertices })
}

fn shape_json(shape: &ProShape) -> Value {
    let v = serde_json::to_value(shape).unwrap_or(Value::Null);
    let params = v.as_object().and_then(|o| o.values().next().cloned()).unwrap_or(Value::Null);
    json!({ "shape": shape.api_name(), "params": params })
}

/// `name` with `params` laid over its default parameters.
fn shape_from_params(name: &str, params: Option<&Value>) -> Result<ProShape, String> {
    ProShape::from_name_and_params(name, params)
}

fn mesh_summary(world: &World, e: Entity) -> Value {
    let mut out = entity_ref_json(world, e);
    if let Some(pm) = world.get::<ProMesh>(e) {
        out["vertices"] = json!(pm.positions.len());
        out["faces"] = json!(pm.faces.len());
        out["closed"] = json!(pm.is_closed());
    }
    out
}

pub fn m_promesh_create(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let name = p_str(&params, "shape").ok_or_else(|| format!("missing 'shape' ({})", ProShape::NAMES.join(", ")))?;
    let shape = shape_from_params(&name, p(&params, "params"))?;
    let parent = match p(&params, "parent") {
        Some(v) => Some(resolve_entity(world, &v.clone())?),
        None => None,
    };
    let transform = match (p(&params, "position"), p(&params, "rotation")) {
        (None, None) => None,
        (pos, rot) => {
            let mut t = Transform::default();
            if let Some(v) = pos {
                t.translation = json_vec3(v)?;
            }
            if let Some(v) = rot {
                t.rotation = euler_to_quat(json_vec3(v)?);
            }
            Some(t)
        }
    };
    let e = create_shape(world, shape.clone(), p_str(&params, "name"), transform, parent);
    if p_bool(&params, "select").unwrap_or(true) {
        world.resource_mut::<Selection>().set(e);
    }
    let mut out = mesh_summary(world, e);
    let s = shape_json(&shape);
    out["shape"] = s["shape"].clone();
    out["params"] = s["params"].clone();
    out["position"] = vec3_json(world.get::<Transform>(e).map_or(Vec3::ZERO, |t| t.translation));
    Ok(out)
}

pub fn m_promesh_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let pm = world.get::<ProMesh>(e).cloned().ok_or("the object is not a ProBuilder mesh")?;
    let limit = p(&params, "limit").and_then(Value::as_u64).unwrap_or(500) as usize;
    let mut out = entity_ref_json(world, e);
    out["vertices"] = json!(pm.positions.len());
    out["faces"] = json!(pm.faces.len());
    out["edges"] = json!(pm.edges().len());
    out["triangles"] = json!(pm.triangle_indices().len());
    let closed = pm.is_closed();
    out["closed"] = json!(closed);
    out["volume"] = if closed { json!((pm.signed_volume() * 10000.0).round() / 10000.0) } else { Value::Null };
    out["bounds"] = pm.bounds().map_or(Value::Null, |(lo, hi)| json!({ "min": vec3_json(lo), "max": vec3_json(hi) }));
    out["materials"] = json!(pm.materials);
    out["vertex_colors"] = json!(pm.has_colors());
    out["world_space_uvs"] = json!(pm.has_world_space_uvs());
    out["shape"] = world.get::<ProShape>(e).map_or(Value::Null, shape_json);
    out["editing"] = json!(
        world.get_resource::<crate::ui::EditorUiState>().is_some_and(|s| s.scene_tool == crate::ui::scene_tools::SceneTool::MeshEdit(e))
    );
    if p_bool(&params, "face_list").unwrap_or(true) {
        let list: Vec<Value> = (0..pm.faces.len().min(limit))
            .map(|f| {
                let face = &pm.faces[f];
                json!({
                    "index": f,
                    "vertices": face.indices,
                    "center": vec3_json(pm.face_center(f)),
                    "normal": vec3_json(pm.face_normal(f)),
                    "material": face.material,
                    "smoothing_group": face.smoothing_group,
                    "uv": if face.has_uvs() { "manual" } else { "auto" },
                    "colors": face.has_colors(),
                })
            })
            .collect();
        out["face_list"] = json!(list);
        out["face_list_truncated"] = json!(pm.faces.len() > limit);
    }
    if p_bool(&params, "positions").unwrap_or(false) {
        out["positions"] = Value::Array(pm.positions.iter().map(|v| vec3_json(*v)).collect());
    }
    Ok(out)
}

/// A colour from the API: [r, g, b] or [r, g, b, a] (sRGB, 0..1) or "#rrggbb".
pub fn color_param(v: &Value) -> Result<LinearRgba, String> {
    if let Some(s) = v.as_str() {
        return Srgba::hex(s.trim()).map(LinearRgba::from).map_err(|e| format!("'{s}' is not a colour: {e:?} (use \"#ff8800\" or [1, 0.5, 0])"));
    }
    let a = v.as_array().ok_or("a colour is [r, g, b], [r, g, b, a] (0..1, sRGB) or \"#rrggbb\"")?;
    let c: Vec<f32> = a.iter().map(|x| x.as_f64().map(|f| f as f32).ok_or("colour components are numbers 0..1")).collect::<Result<_, _>>()?;
    match c.as_slice() {
        [r, g, b] => Ok(Srgba::new(*r, *g, *b, 1.0).into()),
        [r, g, b, alpha] => Ok(Srgba::new(*r, *g, *b, *alpha).into()),
        _ => Err("a colour is [r, g, b] or [r, g, b, a]".into()),
    }
}

/// The mirror axis from the API: "x" / "y" / "z" or 0 / 1 / 2.
fn axis_param(v: Option<&Value>) -> Result<u8, String> {
    let Some(v) = v else { return Ok(0) };
    if let Some(n) = v.as_u64().filter(|n| *n < 3) {
        return Ok(n as u8);
    }
    match v.as_str().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("x") => Ok(0),
        Some("y") => Ok(1),
        Some("z") => Ok(2),
        _ => Err(format!("'axis' is x, y or z (got {v})")),
    }
}

/// The op name and its numbers from the params.
fn op_param(params: &Option<Value>) -> Result<MeshOp, String> {
    let op = p_str(params, "op").ok_or("missing 'op'")?.to_ascii_lowercase().replace([' ', '-'], "_");
    let amount = p_f32(params, "amount");
    let uint = |key: &str| p(params, key).and_then(Value::as_u64).map(|v| v as u32);
    Ok(match op.as_str() {
        "extrude" => {
            let method = match p_str(params, "method") {
                Some(m) => mesh_ops::ExtrudeMethod::from_name(&m)
                    .ok_or_else(|| format!("unknown extrude method '{m}' (vertex_normal, face_normal, individual)"))?,
                None => mesh_ops::ExtrudeMethod::VertexNormal,
            };
            MeshOp::Extrude(amount.unwrap_or(0.5), method)
        }
        "extrude_individual" => MeshOp::Extrude(amount.unwrap_or(0.5), mesh_ops::ExtrudeMethod::Individual),
        "bevel" | "chamfer" => MeshOp::Bevel(amount.unwrap_or(0.1)),
        "bridge" | "bridge_edges" => MeshOp::Bridge,
        "insert_edge_loop" | "loop_cut" | "edge_loop" => MeshOp::InsertEdgeLoop(amount.unwrap_or(0.5)),
        "fill_hole" | "fill" => MeshOp::FillHole,
        "merge_faces" => MeshOp::MergeFaces,
        "triangulate" => MeshOp::Triangulate,
        "mirror" => MeshOp::Mirror { axis: axis_param(p(params, "axis"))?, weld: p_bool(params, "weld").unwrap_or(true) },
        "center_pivot" => MeshOp::SetPivot(PivotTo::Center),
        "set_pivot" | "pivot_to_selection" => MeshOp::SetPivot(PivotTo::Selection),
        "set_color" | "color" | "vertex_color" => {
            MeshOp::SetColor(color_param(p(params, "color").ok_or("set_color needs 'color' ([r, g, b] 0..1 or \"#rrggbb\")")?)?)
        }
        "clear_color" | "clear_colors" => MeshOp::ClearColor,
        "select_loop" => MeshOp::Select(SelectOp::Loop),
        "select_ring" => MeshOp::Select(SelectOp::Ring),
        "grow" | "grow_selection" => MeshOp::Select(SelectOp::Grow),
        "shrink" | "shrink_selection" => MeshOp::Select(SelectOp::Shrink),
        "select_hole" => MeshOp::Select(SelectOp::Hole),
        "select_material" | "select_by_material" => MeshOp::Select(SelectOp::SameMaterial),
        "select_smoothing" | "select_by_smoothing" => MeshOp::Select(SelectOp::SameSmoothing),
        "inset" => MeshOp::Inset(amount.unwrap_or(0.1)),
        "delete" => MeshOp::Delete,
        "flip" | "flip_normals" => MeshOp::Flip,
        "subdivide" => MeshOp::Subdivide,
        "detach" => MeshOp::Detach,
        "set_material" | "material" => MeshOp::SetMaterial(uint("slot").ok_or("set_material needs 'slot'")?),
        "set_smoothing" | "smoothing" | "smooth" => MeshOp::SetSmoothing(uint("group").ok_or("set_smoothing needs 'group' (0 = hard edges)")?),
        "hard_edges" | "flat" => MeshOp::SetSmoothing(0),
        "connect" | "connect_edges" => MeshOp::Connect,
        "collapse" | "merge" => MeshOp::Collapse,
        "weld" => MeshOp::Weld(amount.unwrap_or(0.01)),
        "move" | "translate" => MeshOp::Move(json_vec3(p(params, "offset").ok_or("move needs 'offset' [x, y, z]")?)?),
        other => {
            return Err(format!(
                "unknown op '{other}' (extrude, inset, delete, flip, subdivide, detach, set_material, set_smoothing, connect, collapse, \
                 weld, move, bevel, bridge, insert_edge_loop, fill_hole, merge_faces, triangulate, mirror, center_pivot, set_pivot, \
                 set_color, clear_color, select_loop, select_ring, grow, shrink, select_hole, select_material, select_smoothing)"
            ));
        }
    })
}

pub fn m_promesh_edit(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let op = op_param(&params)?;
    let sel = elements_param(&params)?;
    let result = apply_op(world, e, op, &sel)?;
    // The Scene view's element selection follows (if the tool edits this object).
    crate::ui::scene_tools::mesh_edit::selection_changed(world, e, &result.selected);
    let mut out = mesh_summary(world, e);
    out["op"] = json!(op.label());
    out["selected"] = elements_json(&result.selected);
    out["new_object"] = result.new_object.map_or(Value::Null, |n| mesh_summary(world, n));
    Ok(out)
}

/// One face from the API: `[i, j, k, ...]` or `{indices, material, smoothing_group, uvs}`.
fn face_param(v: &Value, i: usize) -> Result<ProFace, String> {
    if v.is_array() {
        let indices = uint_list(Some(v), "faces")?.into_iter().map(|x| x as u32).collect();
        return Ok(ProFace::new(indices));
    }
    serde_json::from_value::<ProFace>(v.clone()).map_err(|e| format!("face {i}: {e} (a face is [i, j, k, ...] or {{\"indices\": [...], \"material\": 0, \"smoothing_group\": 0}})"))
}

pub fn m_promesh_set(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let positions: Vec<Vec3> = p(&params, "positions")
        .and_then(Value::as_array)
        .ok_or("missing 'positions' ([[x, y, z], ...])")?
        .iter()
        .map(json_vec3)
        .collect::<Result<_, _>>()?;
    let faces: Vec<ProFace> = p(&params, "faces")
        .and_then(Value::as_array)
        .ok_or("missing 'faces' ([[0, 1, 2, 3], ...], counter-clockwise seen from outside)")?
        .iter()
        .enumerate()
        .map(|(i, v)| face_param(v, i))
        .collect::<Result<_, _>>()?;
    let e = match p(&params, "entity") {
        Some(v) => resolve_entity(world, &v.clone())?,
        None => {
            let name = crate::ops::unique_name(world, &p_str(&params, "name").unwrap_or_else(|| "ProBuilder Mesh".into()));
            let at = match p(&params, "position") {
                Some(v) => json_vec3(v)?,
                None => crate::ops::default_spawn_position(world),
            };
            let e = world.spawn((Name::new(name), Transform::from_translation(at), Visibility::default(), MaterialSpec::default())).id();
            world.resource_mut::<Selection>().set(e);
            e
        }
    };
    let materials = match p(&params, "materials") {
        Some(v) => serde_json::from_value::<Vec<String>>(v.clone()).map_err(|err| format!("'materials' must be a list of material files: {err}"))?,
        None => world.get::<ProMesh>(e).map(|m| m.materials.clone()).unwrap_or_default(),
    };
    let pm = ProMesh { positions, faces, materials };
    pm.validate()?;
    {
        let mut ec = world.entity_mut(e);
        ec.remove::<(MeshPrimitive, MeshAsset)>();
        if !ec.contains::<MaterialSpec>() && !ec.contains::<SharedMaterial>() {
            ec.insert(MaterialSpec::default());
        }
    }
    write_mesh(world, e, pm);
    crate::ui::scene_tools::mesh_edit::selection_changed(world, e, &Elements::default());
    Ok(mesh_summary(world, e))
}

pub fn m_probuilderize(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    probuilderize(world, e)?;
    Ok(mesh_summary(world, e))
}

pub fn m_promesh_export(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let rel = export_glb(world, e, p_str(&params, "path").as_deref())?;
    let bytes = crate::project_ops::assets_dir(world).ok().and_then(|a| std::fs::metadata(a.join(&rel)).ok()).map_or(0, |m| m.len());
    Ok(json!({ "path": rel, "bytes": bytes }))
}

// ---------------------------------------------------------------------------
// Poly Shape
// ---------------------------------------------------------------------------

/// The frame of a Poly Shape drawn through world `points`: at their center,
/// its Y along their plane's normal (the side `up` is on; level outlines
/// are exactly level), and the points in its X / Z plane. None for fewer
/// than three points.
pub fn poly_frame(points: &[Vec3], up: Vec3) -> Option<(Transform, Vec<Vec2>)> {
    if points.len() < 3 {
        return None;
    }
    let mut n = editor_runtime::pro_mesh::polygon_normal(points).normalize_or(Vec3::Y);
    if n.dot(up) < 0.0 {
        n = -n;
    }
    if n.dot(Vec3::Y) > 0.999 {
        n = Vec3::Y;
    }
    let center = points.iter().sum::<Vec3>() / points.len() as f32;
    let rotation = Quat::from_rotation_arc(Vec3::Y, n);
    let inv = rotation.inverse();
    let local = points
        .iter()
        .map(|p| {
            let l = inv * (*p - center);
            Vec2::new(l.x, l.z)
        })
        .collect();
    Some((Transform::from_translation(center).with_rotation(rotation), local))
}

/// Make a Poly Shape object (ProBuilder's Poly Shape tool): the outline
/// `points` (the object's X / Z plane) pulled `height` along its Y, placed
/// by `transform`, with a default material. The caller records the undo step.
pub fn create_poly_shape(world: &mut World, points: Vec<Vec2>, height: f32, transform: Transform, name: Option<String>) -> Result<Entity, String> {
    let outline = editor_runtime::pro_mesh::shapes::poly_outline(&points);
    if outline.len() < 3 {
        return Err("a Poly Shape needs at least three different points".into());
    }
    let shape = ProShape::PolyShape { points: outline, height };
    let pm = shape.to_pro_mesh();
    let name = crate::ops::unique_name(world, &name.unwrap_or_else(|| "Poly Shape".into()));
    Ok(world.spawn((Name::new(name), transform, Visibility::default(), shape, pm, MaterialSpec::default())).id())
}

fn points_param(v: &Value) -> Result<Vec<Value>, String> {
    v.as_array().cloned().ok_or_else(|| "'points' must be an array of [x, y, z] (world) or [x, z] (local) points".to_string())
}

/// `editor.promesh_polyshape`: a new Poly Shape from world points (or local
/// [x, z] points at `position`), or new points / height for an existing one.
pub fn m_promesh_polyshape(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    use crate::ui::scene_tools::{SceneTool, poly_shape};
    // The Scene view's tool: draw=true starts it (clicks then add points), draw=false ends it.
    match p_bool(&params, "draw") {
        Some(true) => world.resource_scope::<crate::ui::EditorUiState, _>(|w, mut s| poly_shape::start(w, &mut s)),
        Some(false) => {
            let mut s = world.resource_mut::<crate::ui::EditorUiState>();
            if s.scene_tool == SceneTool::PolyShape {
                s.scene_tool = SceneTool::None;
            }
        }
        None => {}
    }
    if p(&params, "points").is_none() && p(&params, "entity").is_none() {
        let on = world.resource::<crate::ui::EditorUiState>().scene_tool == SceneTool::PolyShape;
        let state = match poly_shape::phase(world) {
            _ if !on => json!({ "tool": "off" }),
            poly_shape::PolyPhase::Idle => json!({ "tool": "off" }),
            poly_shape::PolyPhase::Drawing { points, .. } => json!({ "tool": "drawing", "points": points.iter().map(|p| vec3_json(*p)).collect::<Vec<_>>() }),
            poly_shape::PolyPhase::Height { points, height, .. } => json!({ "tool": "height", "points": points.len(), "height": height }),
            poly_shape::PolyPhase::Editing { entity, .. } => json!({ "tool": "editing", "entity": entity_ref_json(world, entity) }),
        };
        return Ok(state);
    }
    let height = p_f32(&params, "height");
    let points = match p(&params, "points") {
        Some(v) => Some(points_param(v)?),
        None => None,
    };
    let three_d = points.as_ref().is_some_and(|l| l.first().and_then(Value::as_array).is_some_and(|a| a.len() == 3));
    let e = if let Some(v) = p(&params, "entity").cloned() {
        // Edit an existing Poly Shape (its transform stays).
        let e = resolve_entity(world, &v)?;
        let Some(ProShape::PolyShape { points: old_points, height: old_height }) = world.get::<ProShape>(e).cloned() else {
            return Err("the object is not a Poly Shape (or its mesh was edited, which bakes the shape)".into());
        };
        let new_points = match &points {
            None => old_points,
            Some(list) if three_d => {
                let inv = crate::ops::compute_global_transform(world, e).affine().inverse();
                list.iter()
                    .map(|p| json_vec3(p).map(|w| inv.transform_point3(w)).map(|l| Vec2::new(l.x, l.z)))
                    .collect::<Result<Vec<_>, _>>()?
            }
            Some(list) => list.iter().map(json_vec2).collect::<Result<Vec<_>, _>>()?,
        };
        if editor_runtime::pro_mesh::shapes::poly_outline(&new_points).len() < 3 {
            return Err("a Poly Shape needs at least three different points".into());
        }
        world.entity_mut(e).insert(ProShape::PolyShape { points: new_points, height: height.unwrap_or(old_height) });
        e
    } else {
        let list = points.ok_or("missing 'points': [[x, y, z], ...] in the world (or [[x, z], ...] with 'position')")?;
        let (transform, local) = if three_d {
            let world_points: Vec<Vec3> = list.iter().map(json_vec3).collect::<Result<_, _>>()?;
            poly_frame(&world_points, Vec3::Y).ok_or("a Poly Shape needs at least three points")?
        } else {
            let local: Vec<Vec2> = list.iter().map(json_vec2).collect::<Result<_, _>>()?;
            let mut t = Transform::default();
            if let Some(v) = p(&params, "position") {
                t.translation = json_vec3(v)?;
            }
            if let Some(v) = p(&params, "rotation") {
                t.rotation = euler_to_quat(json_vec3(v)?);
            }
            (t, local)
        };
        let e = create_poly_shape(world, local, height.unwrap_or(1.0), transform, p_str(&params, "name"))?;
        if p_bool(&params, "select").unwrap_or(true) {
            world.resource_mut::<Selection>().set(e);
        }
        e
    };
    // The mesh follows the shape now (the sync system would do it next frame).
    if let Some(shape) = world.get::<ProShape>(e).cloned() {
        let mut pm = shape.to_pro_mesh();
        if let Some(old) = world.get::<ProMesh>(e) {
            pm.materials = old.materials.clone();
        }
        world.entity_mut(e).insert(pm);
    }
    let mut out = mesh_summary(world, e);
    if let Some(ProShape::PolyShape { points, height }) = world.get::<ProShape>(e) {
        out["points"] = json!(points.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>());
        out["height"] = json!(height);
    }
    out["position"] = vec3_json(world.get::<Transform>(e).map_or(Vec3::ZERO, |t| t.translation));
    Ok(out)
}

// ---------------------------------------------------------------------------
// UVs
// ---------------------------------------------------------------------------

/// A UV change on faces (the Inspector's Auto UV fields, the UV window,
/// `editor.promesh_uv`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UvOp {
    /// Automatic UVs with these settings (manual UVs are dropped).
    Auto(AutoUv),
    /// Automatic, default settings.
    Reset,
    /// Bake the automatic UVs into manual ones.
    Manual,
    /// Manual UVs moved by this (UV units).
    Move(Vec2),
    /// Manual UVs scaled around their center.
    Scale(Vec2),
    /// Manual UVs turned counter-clockwise around their center (degrees).
    Rotate(f32),
}

impl UvOp {
    pub fn label(&self) -> &'static str {
        match self {
            UvOp::Auto(_) => "Auto UVs",
            UvOp::Reset => "Reset UVs",
            UvOp::Manual => "Manual UVs",
            UvOp::Move(_) => "Move UVs",
            UvOp::Scale(_) => "Scale UVs",
            UvOp::Rotate(_) => "Rotate UVs",
        }
    }
}

/// The object's local-to-world matrix as of now (world-space UVs).
pub fn object_matrix(world: &World, e: Entity) -> Mat4 {
    crate::ops::compute_global_transform(world, e).to_matrix()
}

/// Apply `op` to the faces' UVs (baking the shape). The caller records the
/// undo step. Returns the faces changed.
pub fn apply_uv(world: &mut World, e: Entity, op: UvOp, faces: &[usize]) -> Result<Vec<usize>, String> {
    let mut pm = world.get::<ProMesh>(e).cloned().ok_or("the object is not a ProBuilder mesh")?;
    let faces = mesh_ops::valid_faces(&pm, faces);
    if faces.is_empty() {
        return Err(format!("{}: select faces first", op.label()));
    }
    let to_world = object_matrix(world, e);
    match op {
        UvOp::Auto(s) => uv::set_auto(&mut pm, &faces, s),
        UvOp::Reset => uv::reset(&mut pm, &faces),
        UvOp::Manual => uv::make_manual(&mut pm, &faces, &to_world),
        UvOp::Move(d) => {
            uv::translate(&mut pm, &faces, &to_world, d);
        }
        UvOp::Scale(s) => {
            uv::scale(&mut pm, &faces, &to_world, s, None);
        }
        UvOp::Rotate(deg) => {
            uv::rotate(&mut pm, &faces, &to_world, deg, None);
        }
    }
    write_mesh(world, e, pm);
    Ok(faces)
}

fn auto_uv_json(s: &AutoUv) -> Value {
    json!({
        "world_space": s.world_space,
        "fill": s.fill.name(),
        "scale": [s.scale.x, s.scale.y],
        "offset": [s.offset.x, s.offset.y],
        "rotation": s.rotation,
        "flip_u": s.flip_u,
        "flip_v": s.flip_v,
    })
}

/// `base` with the settings the params give.
fn auto_uv_param(params: &Option<Value>, base: AutoUv) -> Result<AutoUv, String> {
    let mut s = base;
    if let Some(b) = p_bool(params, "world_space") {
        s.world_space = b;
    }
    if let Some(f) = p_str(params, "fill") {
        s.fill = UvFill::from_name(&f).ok_or_else(|| format!("unknown fill '{f}' (tile, fit, stretch)"))?;
    }
    if let Some(v) = p(params, "scale") {
        s.scale = match v.as_f64() {
            Some(x) => Vec2::splat(x as f32),
            None => json_vec2(v)?,
        };
    }
    if let Some(v) = p(params, "offset") {
        s.offset = json_vec2(v)?;
    }
    if let Some(r) = p_f32(params, "rotation") {
        s.rotation = r;
    }
    if let Some(b) = p_bool(params, "flip_u") {
        s.flip_u = b;
    }
    if let Some(b) = p_bool(params, "flip_v") {
        s.flip_v = b;
    }
    Ok(s)
}

/// The faces' UV state: mode, automatic settings, the UV rectangle they cover.
pub fn uv_json(pm: &ProMesh, faces: &[usize], to_world: &Mat4) -> Value {
    let list: Vec<Value> = mesh_ops::valid_faces(pm, faces)
        .into_iter()
        .map(|f| {
            let uvs = uv::face_uvs(pm, f, to_world);
            json!({
                "index": f,
                "mode": if uv::is_manual(pm, f) { "manual" } else { "auto" },
                "auto": auto_uv_json(&pm.faces[f].uv),
                "uvs": uvs.iter().map(|u| [u.x, u.y]).collect::<Vec<_>>(),
            })
        })
        .collect();
    let bounds = uv::uv_bounds(pm, faces, to_world).map_or(Value::Null, |(lo, hi)| json!({ "min": [lo.x, lo.y], "max": [hi.x, hi.y] }));
    json!({ "faces": list, "bounds": bounds })
}

/// `editor.promesh_uv`: read or change faces' UVs.
pub fn m_promesh_uv(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let pm = world.get::<ProMesh>(e).cloned().ok_or("the object is not a ProBuilder mesh")?;
    let faces: Vec<usize> = match p(&params, "faces") {
        Some(_) => elements_param(&params)?.faces,
        None => (0..pm.faces.len()).collect(),
    };
    let op = p_str(&params, "op").unwrap_or_else(|| "info".into()).to_ascii_lowercase();
    let change = match op.as_str() {
        "info" | "get" => None,
        "auto" => {
            let base = faces.first().and_then(|&f| pm.faces.get(f)).map_or(AutoUv::default(), |f| f.uv);
            Some(UvOp::Auto(auto_uv_param(&params, base)?))
        }
        "reset" => Some(UvOp::Reset),
        "manual" => Some(UvOp::Manual),
        "move" | "translate" => Some(UvOp::Move(json_vec2(p(&params, "offset").ok_or("move needs 'offset' [u, v]")?)?)),
        "scale" => {
            let v = p(&params, "scale").ok_or("scale needs 'scale' (a number or [u, v])")?;
            Some(UvOp::Scale(match v.as_f64() {
                Some(x) => Vec2::splat(x as f32),
                None => json_vec2(v)?,
            }))
        }
        "rotate" => Some(UvOp::Rotate(p_f32(&params, "degrees").ok_or("rotate needs 'degrees'")?)),
        other => return Err(format!("unknown op '{other}' (info, auto, reset, manual, move, scale, rotate)")),
    };
    if let Some(op) = change {
        apply_uv(world, e, op, &faces)?;
    }
    let pm = world.get::<ProMesh>(e).cloned().ok_or("the object is not a ProBuilder mesh")?;
    let mut out = entity_ref_json(world, e);
    out["op"] = json!(op);
    let detail = uv_json(&pm, &faces, &object_matrix(world, e));
    out["faces"] = detail["faces"].clone();
    out["bounds"] = detail["bounds"].clone();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_params_lay_over_the_defaults() {
        let s = shape_from_params("cube", Some(&json!({ "size": [2, 1, 3] }))).unwrap();
        assert_eq!(s, ProShape::Cube { size: Vec3::new(2.0, 1.0, 3.0) });
        let s = shape_from_params("cube", Some(&json!({ "size": 2 }))).unwrap();
        assert_eq!(s, ProShape::Cube { size: Vec3::splat(2.0) }, "one number = all components");
        let s = shape_from_params("cylinder", Some(&json!({ "sides": 6 }))).unwrap();
        assert!(matches!(s, ProShape::Cylinder { sides: 6, radius, .. } if radius == 0.5));
        assert!(shape_from_params("cube", Some(&json!({ "radius": 1 }))).unwrap_err().contains("size"));
        assert!(shape_from_params("teapot", None).unwrap_err().contains("curved_stairs"));
    }

    #[test]
    fn ops_parse_and_detach_needs_survivors() {
        assert_eq!(
            op_param(&Some(json!({ "op": "extrude", "amount": 2 }))).unwrap(),
            MeshOp::Extrude(2.0, mesh_ops::ExtrudeMethod::VertexNormal)
        );
        assert_eq!(
            op_param(&Some(json!({ "op": "extrude", "method": "individual" }))).unwrap(),
            MeshOp::Extrude(0.5, mesh_ops::ExtrudeMethod::Individual)
        );
        assert_eq!(op_param(&Some(json!({ "op": "hard edges" }))).unwrap(), MeshOp::SetSmoothing(0));
        assert!(op_param(&Some(json!({ "op": "set_material" }))).is_err());
        assert_eq!(op_param(&Some(json!({ "op": "mirror", "axis": "z", "weld": false }))).unwrap(), MeshOp::Mirror { axis: 2, weld: false });
        assert_eq!(op_param(&Some(json!({ "op": "loop cut" }))).unwrap(), MeshOp::InsertEdgeLoop(0.5));
        assert_eq!(op_param(&Some(json!({ "op": "set_color", "color": [1, 0, 0] }))).unwrap(), MeshOp::SetColor(LinearRgba::RED));
        assert_eq!(op_param(&Some(json!({ "op": "set_color", "color": "#ffffff" }))).unwrap(), MeshOp::SetColor(LinearRgba::WHITE));
        assert!(op_param(&Some(json!({ "op": "mirror", "axis": "w" }))).is_err());
        assert!(MeshOp::Select(SelectOp::Grow).is_selection() && !MeshOp::Bridge.is_selection());
        let sel = elements_param(&Some(json!({ "faces": [0, 2], "edges": [[3, 1]], "vertices": [5] }))).unwrap();
        assert_eq!(sel.edges, vec![[1, 3]]);
        let mut world = World::new();
        let e = world.spawn(ProShape::Cube { size: Vec3::ONE }.to_pro_mesh()).id();
        let all = Elements { faces: (0..6).collect(), ..default() };
        assert!(apply_op(&mut world, e, MeshOp::Detach, &all).is_err());
        let r = apply_op(&mut world, e, MeshOp::Extrude(1.0, mesh_ops::ExtrudeMethod::VertexNormal), &Elements { faces: vec![0], ..default() })
            .unwrap();
        assert_eq!(r.selected.faces, vec![0]);
        assert_eq!(world.get::<ProMesh>(e).unwrap().faces.len(), 10);
        // A selection command changes the selection, not the mesh.
        let r = apply_op(&mut world, e, MeshOp::Select(SelectOp::Grow), &Elements { faces: vec![0], ..default() }).unwrap();
        assert_eq!(r.selected.faces.len(), 5);
        assert_eq!(world.get::<ProMesh>(e).unwrap().faces.len(), 10);
    }

    #[test]
    fn pivots_keep_the_mesh_in_place() {
        let mut world = World::new();
        let e = world.spawn((ProShape::Cube { size: Vec3::ONE }.to_pro_mesh(), Transform::from_xyz(5.0, 0.0, 0.0).with_scale(Vec3::splat(2.0)))).id();
        let child = world.spawn((Transform::from_xyz(1.0, 0.0, 0.0), ChildOf(e))).id();
        let top: Vec<usize> = {
            let pm = world.get::<ProMesh>(e).unwrap();
            (0..pm.faces.len()).filter(|&f| pm.face_normal(f).y > 0.99).collect()
        };
        let world_before = |w: &World, v: usize| {
            let t = w.get::<Transform>(e).unwrap();
            t.transform_point(w.get::<ProMesh>(e).unwrap().positions[v])
        };
        let before = world_before(&world, 0);
        apply_op(&mut world, e, MeshOp::SetPivot(PivotTo::Selection), &Elements { faces: top, ..default() }).unwrap();
        assert!((world_before(&world, 0) - before).length() < 1e-4, "the mesh stays in the world");
        assert!((world.get::<Transform>(e).unwrap().translation - Vec3::new(5.0, 1.0, 0.0)).length() < 1e-4, "the origin is at the top");
        assert!((world.get::<Transform>(child).unwrap().translation - Vec3::new(1.0, -0.5, 0.0)).length() < 1e-4, "the child stays put");
        apply_op(&mut world, e, MeshOp::SetPivot(PivotTo::Center), &Elements::default()).unwrap();
        assert!((world.get::<Transform>(e).unwrap().translation - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn poly_frames_lie_on_the_outline() {
        let pts = [Vec3::new(0.0, 2.0, 0.0), Vec3::new(4.0, 2.0, 0.0), Vec3::new(4.0, 2.0, 2.0), Vec3::new(0.0, 2.0, 2.0)];
        let (t, local) = poly_frame(&pts, Vec3::Y).unwrap();
        assert!((t.translation - Vec3::new(2.0, 2.0, 1.0)).length() < 1e-5);
        assert!(t.rotation.angle_between(Quat::IDENTITY) < 1e-4, "a level outline stays level");
        for (p, l) in pts.iter().zip(&local) {
            assert!((t.transform_point(Vec3::new(l.x, 0.0, l.y)) - *p).length() < 1e-4);
        }
        // A wall outline (vertical): the shape's Y points out of the wall.
        let wall = [Vec3::ZERO, Vec3::new(2.0, 0.0, 0.0), Vec3::new(2.0, 2.0, 0.0), Vec3::new(0.0, 2.0, 0.0)];
        let (t, _) = poly_frame(&wall, Vec3::Z).unwrap();
        assert!((t.rotation * Vec3::Y - Vec3::Z).length() < 1e-4);
        let mut world = World::new();
        let e = create_poly_shape(&mut world, local, 3.0, Transform::default(), None).unwrap();
        assert!(world.get::<ProMesh>(e).unwrap().is_closed());
        assert!(create_poly_shape(&mut world, vec![Vec2::ZERO, Vec2::X], 1.0, Transform::default(), None).is_err());
    }

    #[test]
    fn a_cube_exports_as_a_glb() {
        let mut world = World::new();
        let e = world.spawn((Name::new("Box"), ProShape::Cube { size: Vec3::ONE }.to_pro_mesh(), MaterialSpec::default())).id();
        let glb = mesh_glb(&world, e, Path::new("does-not-exist")).unwrap();
        let (doc, bin) = glb_writer::read_glb_json(&glb).unwrap();
        assert_eq!(doc["meshes"][0]["primitives"].as_array().unwrap().len(), 1);
        assert_eq!(doc["nodes"][0]["name"], "Box");
        assert!(bin > 24 * 12);
    }
}
