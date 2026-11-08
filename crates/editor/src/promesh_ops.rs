//! ProBuilder in the editor (Unity's ProBuilder): new shape objects,
//! ProBuilderize, mesh operations applied to an object (one undo step each),
//! Export to GLB, and the `editor.promesh_*` / `editor.probuilderize` API.
//! The geometry itself is `editor_runtime::pro_mesh` (pure functions); the
//! Scene-view element tool is `ui::scene_tools::mesh_edit`.

use std::path::Path;

use bevy::prelude::*;
use editor_runtime::pro_mesh::{ProFace, ProMesh, ProShape, ops as mesh_ops};
use editor_runtime::{EditorOnly, GltfModel, MaterialSpec, MeshAsset, MeshPrimitive, SharedMaterial};
use serde_json::{Value, json};

use crate::model_import::glb_writer;
use crate::remote::{entity_param, entity_ref_json, json_vec3, p, p_bool, p_f32, p_str, resolve_entity, vec3_json};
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

/// A mesh operation (the element tool's buttons and keys, `editor.promesh_edit`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeshOp {
    /// Faces (or, given only edges, open edges) out by this distance.
    Extrude(f32),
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
}

impl MeshOp {
    /// The undo step's name.
    pub fn label(&self) -> &'static str {
        match self {
            MeshOp::Extrude(_) => "Extrude",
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
        }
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
        MeshOp::Extrude(d) if faces.is_empty() && !sel.edges.is_empty() => {
            out.selected.edges = mesh_ops::extrude_edges(&mut pm, &sel.edges, d);
            if out.selected.edges.is_empty() {
                return Err("Extrude Edges works on open edges (edges with a face on one side only)".into());
            }
        }
        MeshOp::Extrude(d) => {
            need_faces()?;
            out.selected.faces = mesh_ops::extrude_faces(&mut pm, &faces, d);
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
        let m = pm.build_mesh(&faces, &normals);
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
    let shape = ProShape::from_name(name)
        .ok_or_else(|| format!("unknown shape '{name}' (shapes: {})", ProShape::NAMES.join(", ")))?;
    let Some(given) = params else { return Ok(shape) };
    let given = given.as_object().ok_or("'params' must be an object, e.g. {\"size\": [2, 1, 1]}")?;
    let mut v = serde_json::to_value(&shape).map_err(|e| e.to_string())?;
    let inner = v.as_object_mut().and_then(|o| o.values_mut().next()).and_then(|i| i.as_object_mut()).ok_or("shape has no parameters")?;
    for (k, value) in given {
        let Some(slot) = inner.get_mut(k) else {
            let known: Vec<&String> = inner.keys().collect();
            return Err(format!("unknown parameter '{k}' for {name} (its parameters: {known:?})"));
        };
        // One number for a vector parameter means all its components.
        *slot = match (slot.as_array().map(Vec::len), value.as_f64()) {
            (Some(n), Some(x)) => Value::Array(vec![json!(x); n]),
            _ => value.clone(),
        };
    }
    serde_json::from_value(v).map_err(|e| format!("bad parameters for {name}: {e}"))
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

/// The op name and its numbers from the params.
fn op_param(params: &Option<Value>) -> Result<MeshOp, String> {
    let op = p_str(params, "op").ok_or("missing 'op'")?.to_ascii_lowercase().replace([' ', '-'], "_");
    let amount = p_f32(params, "amount");
    let uint = |key: &str| p(params, key).and_then(Value::as_u64).map(|v| v as u32);
    Ok(match op.as_str() {
        "extrude" => MeshOp::Extrude(amount.unwrap_or(0.5)),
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
                "unknown op '{other}' (extrude, inset, delete, flip, subdivide, detach, set_material, set_smoothing, connect, collapse, weld, move)"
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
        assert_eq!(op_param(&Some(json!({ "op": "extrude", "amount": 2 }))).unwrap(), MeshOp::Extrude(2.0));
        assert_eq!(op_param(&Some(json!({ "op": "hard edges" }))).unwrap(), MeshOp::SetSmoothing(0));
        assert!(op_param(&Some(json!({ "op": "set_material" }))).is_err());
        let sel = elements_param(&Some(json!({ "faces": [0, 2], "edges": [[3, 1]], "vertices": [5] }))).unwrap();
        assert_eq!(sel.edges, vec![[1, 3]]);
        let mut world = World::new();
        let e = world.spawn(ProShape::Cube { size: Vec3::ONE }.to_pro_mesh()).id();
        let all = Elements { faces: (0..6).collect(), ..default() };
        assert!(apply_op(&mut world, e, MeshOp::Detach, &all).is_err());
        let r = apply_op(&mut world, e, MeshOp::Extrude(1.0), &Elements { faces: vec![0], ..default() }).unwrap();
        assert_eq!(r.selected.faces, vec![0]);
        assert_eq!(world.get::<ProMesh>(e).unwrap().faces.len(), 10);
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
