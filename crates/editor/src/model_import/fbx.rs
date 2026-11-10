//! FBX → [`ModelDoc`] with ufbx (design: `FBX_Import_Details/CONVERSION.md`,
//! a folder removed when the importer worked; `git show c0bdc67` has it).
//!
//! ufbx reads the file into right-handed, Y-up metres (Unity's and Bevy's
//! axes) by adjusting the top nodes' transforms (`AdjustTransforms`), and
//! turns FBX geometry transforms and odd scale inheritance into helper
//! nodes, so every node is a plain translation / rotation / scale like
//! glTF's. What comes out:
//! - one root node (named after the file) holding the FBX hierarchy, names
//!   made unique among siblings (Bevy's animation targets are name paths);
//! - per mesh node one mesh, one primitive per material slot, vertices
//!   split where normals or UVs differ (seams, hard edges);
//! - linear skinning: joints from the skin clusters, at most 4 weights;
//! - blend shapes as morph targets (the full-weight shape of each channel);
//! - each take (FBX animation stack) baked by ufbx into one clip with the
//!   take's name, starting at 0 s.
//!
//! Pure: bytes in, document and report out. External textures come through
//! [`ConvertOptions::external_texture`], so the caller decides what may be read.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::glb_writer::*;

/// Bump when the same FBX would convert differently, so every model reimports.
pub const CONVERTER_VERSION: u32 = 1;

/// Bevy's glTF loader refuses skins with more joints.
const MAX_JOINTS: usize = 256;

/// What a conversion needs besides the file.
pub struct ConvertOptions<'a> {
    /// Name of the model's root node (the source file's name, like Unity's model root).
    pub root_name: &'a str,
    pub import_animation: bool,
    pub import_blend_shapes: bool,
    /// Unity's Scale Factor: the whole model scaled by this (the root node's
    /// scale, so meshes, skeletons and clips scale together).
    pub scale_factor: f32,
    /// The bytes of a texture the FBX does not embed (`None`: not found or not allowed).
    pub external_texture: &'a dyn Fn(&TextureFileRef<'_>) -> Option<Vec<u8>>,
}

/// Where the FBX says a texture file is.
pub struct TextureFileRef<'a> {
    /// Relative to the FBX file, as the exporter stored it (may be empty).
    pub relative: &'a str,
    /// The path on the exporting machine (useful for its file name only).
    pub absolute: &'a str,
}

/// What an import found, for the Inspector and the log (kept in the cache).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ImportReport {
    /// FBX version, units and frame rate of the source.
    pub source: String,
    pub warnings: Vec<String>,
    pub nodes: usize,
    pub meshes: usize,
    pub triangles: usize,
    pub materials: usize,
    pub textures: usize,
    pub joints: usize,
    pub morph_targets: usize,
    /// Clip name and length in seconds, in file order.
    pub clips: Vec<(String, f32)>,
    /// The file's frame rate (None in reports cached before it was kept).
    #[serde(default)]
    pub fps: Option<f64>,
}

/// Parse an FBX file into Y-up metres.
pub fn load(bytes: &[u8]) -> Result<ufbx::SceneRoot, String> {
    let options = ufbx::LoadOpts {
        target_axes: ufbx::axes_right_handed_y_up(),
        target_unit_meters: 1.0,
        space_conversion: ufbx::SpaceConversion::AdjustTransforms,
        geometry_transform_handling: ufbx::GeometryTransformHandling::HelperNodes,
        inherit_mode_handling: ufbx::InheritModeHandling::HelperNodes,
        // Textures and other files go through the caller's resolver.
        load_external_files: false,
        generate_missing_normals: true,
        clean_skin_weights: true,
        ..Default::default()
    };
    ufbx::load_memory(bytes, options).map_err(|e| format!("can't read the FBX: {e:?}"))
}

/// The scene as a glTF document.
pub fn convert(scene: &ufbx::Scene, options: &ConvertOptions<'_>) -> Result<(ModelDoc, ImportReport), String> {
    let mut c = Converter {
        scene,
        options,
        doc: ModelDoc { root: 0, nodes: vec![DocNode::new(non_empty(options.root_name, "Model"))], ..Default::default() },
        report: ImportReport::default(),
        node_map: vec![None; scene.nodes.len()],
        sibling_names: vec![HashSet::new()],
        materials: HashMap::new(),
        images: HashMap::new(),
        morph_users: HashMap::new(),
    };
    let s = &scene.settings;
    c.report.source = format!(
        "FBX {} {}, {} m per unit, {} fps",
        scene.metadata.version,
        if scene.metadata.ascii { "ASCII" } else { "binary" },
        s.original_unit_meters,
        s.frames_per_second
    );
    c.report.fps = (s.frames_per_second.is_finite() && s.frames_per_second > 0.0).then_some(s.frames_per_second);
    for w in scene.metadata.warnings.iter() {
        c.report.warnings.push(format!("ufbx: {} (×{})", w.description, w.count));
    }
    c.add_nodes();
    let scale = options.scale_factor;
    if scale.is_finite() && scale > 0.0 {
        let root = c.doc.root;
        c.doc.nodes[root].scale = [scale; 3];
    } else {
        c.report.warnings.push(format!("Scale Factor {scale} is not a positive number; the model keeps its size"));
    }
    c.add_meshes()?;
    if options.import_animation {
        c.add_animations();
    }
    c.report.nodes = c.doc.nodes.len();
    c.report.meshes = c.doc.meshes.len();
    c.report.materials = c.doc.materials.len();
    c.report.textures = c.doc.images.len();
    if c.doc.meshes.is_empty() {
        c.report.warnings.push("the file has no meshes".into());
    }
    Ok((c.doc, c.report))
}

/// FBX bytes to GLB bytes.
pub fn fbx_to_glb(bytes: &[u8], options: &ConvertOptions<'_>) -> Result<(Vec<u8>, ImportReport), String> {
    let scene = load(bytes)?;
    let (doc, report) = convert(&scene, options)?;
    let glb = write_glb(&doc, &format!("BevyEngineEditor FBX import v{CONVERTER_VERSION}"))?;
    Ok((glb, report))
}

fn non_empty(name: &str, fallback: &str) -> String {
    if name.trim().is_empty() { fallback.to_string() } else { name.to_string() }
}

/// `base`, or "base (1)", "base (2)"… when a sibling has it already.
fn unique_name(taken: &mut HashSet<String>, base: &str) -> String {
    let mut name = base.to_string();
    let mut i = 1;
    while !taken.insert(name.clone()) {
        name = format!("{base} ({i})");
        i += 1;
    }
    name
}

/// A ufbx matrix (3×4, columns) as glTF's column-major 4×4.
fn gltf_matrix(m: &ufbx::Matrix) -> [f32; 16] {
    [m.m00, m.m10, m.m20, 0.0, m.m01, m.m11, m.m21, 0.0, m.m02, m.m12, m.m22, 0.0, m.m03, m.m13, m.m23, 1.0].map(|v| v as f32)
}

fn v3(v: ufbx::Vec3) -> [f32; 3] {
    [v.x as f32, v.y as f32, v.z as f32]
}

fn normalized(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-12 { [v[0] / len, v[1] / len, v[2] / len] } else { [0.0, 1.0, 0.0] }
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// A mesh's skin: which skin it uses and each control point's 4 influences.
struct SkinBinding {
    skin: usize,
    influences: Vec<([u16; 4], [f32; 4])>,
}

/// A mesh's morph targets: names, rest weights, offsets per control point.
#[derive(Default)]
struct Morphs {
    names: Vec<String>,
    weights: Vec<f32>,
    deltas: Vec<Vec<[f32; 3]>>,
}

struct Converter<'a> {
    scene: &'a ufbx::Scene,
    options: &'a ConvertOptions<'a>,
    doc: ModelDoc,
    report: ImportReport,
    /// ufbx node (by `typed_id`, its index in `scene.nodes`) → document node.
    node_map: Vec<Option<usize>>,
    /// Child names taken, per document node.
    sibling_names: Vec<HashSet<String>>,
    /// ufbx material / texture `typed_id` → document material / image.
    materials: HashMap<u32, usize>,
    images: HashMap<u32, Option<usize>>,
    /// Blend channel `element_id` → (document node, morph target) using it.
    morph_users: HashMap<u32, Vec<(usize, usize)>>,
}

impl Converter<'_> {
    /// The FBX hierarchy under the root, in file order.
    fn add_nodes(&mut self) {
        let scene = self.scene;
        let root = self.doc.root;
        let mut stack: Vec<(&ufbx::Node, usize)> = scene.root_node.children.iter().rev().map(|c| (&**c, root)).collect();
        while let Some((node, parent)) = stack.pop() {
            let index = self.push_node(node, parent);
            stack.extend(node.children.iter().rev().map(|c| (&**c, index)));
        }
    }

    fn push_node(&mut self, node: &ufbx::Node, parent: usize) -> usize {
        let base = if node.element.name.is_empty() { format!("Node{}", node.element.typed_id) } else { node.element.name.to_string() };
        let mut doc_node = DocNode::new(unique_name(&mut self.sibling_names[parent], &base));
        let t = &node.local_transform;
        let q = t.rotation;
        let len = (q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w).sqrt();
        let (translation, rotation, scale) =
            (v3(t.translation), [q.x / len, q.y / len, q.z / len, q.w / len].map(|v| v as f32), v3(t.scale));
        if translation.iter().chain(&rotation).chain(&scale).all(|v| v.is_finite()) {
            (doc_node.translation, doc_node.rotation, doc_node.scale) = (translation, rotation, scale);
        } else {
            self.report.warnings.push(format!("node '{}' has a broken transform; it is left at the origin", doc_node.name));
        }
        let index = self.doc.nodes.len();
        self.doc.nodes.push(doc_node);
        self.sibling_names.push(HashSet::new());
        self.doc.nodes[parent].children.push(index);
        if let Some(slot) = self.node_map.get_mut(node.element.typed_id as usize) {
            *slot = Some(index);
        }
        index
    }

    fn add_meshes(&mut self) -> Result<(), String> {
        let scene = self.scene;
        for node in &scene.nodes {
            let Some(mesh) = &node.mesh else { continue };
            let Some(doc_node) = self.node_map.get(node.element.typed_id as usize).copied().flatten() else { continue };
            self.add_mesh(node, mesh, doc_node)?;
        }
        Ok(())
    }

    /// The mesh on `node`, vertices in the node's space (its geometry
    /// transform applied), one primitive per material slot.
    fn add_mesh(&mut self, node: &ufbx::Node, mesh: &ufbx::Mesh, doc_node: usize) -> Result<(), String> {
        let name = if mesh.element.name.is_empty() { self.doc.nodes[doc_node].name.clone() } else { mesh.element.name.to_string() };
        let g2n = node.geometry_to_node;
        let normal_matrix = ufbx::matrix_for_normals(&g2n);
        // A mirroring geometry transform baked into the vertices turns the triangles inside out.
        let mirrored = ufbx::matrix_determinant(&g2n) < 0.0;
        let skin = self.skin_for(mesh, doc_node, &g2n, &name);
        let morphs = self.morphs_for(mesh, doc_node, &g2n, &name);
        let (has_normals, has_uvs) = (mesh.vertex_normal.exists, mesh.vertex_uv.exists);

        // Faces per material slot (a mesh without slots is one slot).
        let parts: Vec<(Option<usize>, Vec<u32>)> = if mesh.material_parts.is_empty() {
            vec![(None, (0..mesh.num_faces as u32).collect())]
        } else {
            mesh.material_parts.iter().map(|p| (Some(p.index as usize), p.face_indices.to_vec())).collect()
        };
        let mut tri = vec![0u32; mesh.max_face_triangles * 3];
        let (mut primitives, mut skipped_faces) = (Vec::new(), 0usize);
        for (slot, faces) in parts {
            let source_material = slot.and_then(|i| node.materials.get(i).or_else(|| mesh.materials.get(i)));
            let material = source_material.map(|m| self.material(m));
            let mut prim = DocPrimitive {
                normals: has_normals.then(Vec::new),
                uvs: has_uvs.then(Vec::new),
                joints: skin.as_ref().map(|_| Vec::new()),
                weights: skin.as_ref().map(|_| Vec::new()),
                targets: vec![Vec::new(); morphs.names.len()],
                material,
                ..Default::default()
            };
            // (control point, normal bits, uv bits) → output vertex.
            let mut seen: HashMap<(u32, [u32; 3], [u32; 2]), u32> = HashMap::new();
            for face_index in faces {
                let Some(face) = mesh.faces.get(face_index as usize).copied() else { continue };
                if face.num_indices < 3 {
                    skipped_faces += 1;
                    continue;
                }
                let count = ufbx::triangulate_face(&mut tri, mesh, face) as usize;
                for t in 0..count {
                    let mut corners = [tri[t * 3], tri[t * 3 + 1], tri[t * 3 + 2]];
                    if mirrored {
                        corners.swap(1, 2);
                    }
                    for corner in corners {
                        let corner = corner as usize;
                        let cp = mesh.vertex_indices[corner];
                        let position = v3(ufbx::transform_position(&g2n, mesh.vertex_position[corner]));
                        if position.iter().any(|v| !v.is_finite()) {
                            return Err(format!("mesh '{name}' has a broken vertex position (polygon {face_index})"));
                        }
                        let normal = has_normals.then(|| normalized(v3(ufbx::transform_direction(&normal_matrix, mesh.vertex_normal[corner]))));
                        let uv = has_uvs.then(|| {
                            // FBX UVs start at the bottom left, glTF's at the top left.
                            let uv = mesh.vertex_uv[corner];
                            [uv.x as f32, 1.0 - uv.y as f32]
                        });
                        let key = (cp, normal.unwrap_or_default().map(f32::to_bits), uv.unwrap_or_default().map(f32::to_bits));
                        let index = match seen.get(&key) {
                            Some(&i) => i,
                            None => {
                                let i = prim.positions.len() as u32;
                                prim.positions.push(position);
                                if let (Some(list), Some(n)) = (prim.normals.as_mut(), normal) {
                                    list.push(n);
                                }
                                if let (Some(list), Some(uv)) = (prim.uvs.as_mut(), uv) {
                                    list.push(uv);
                                }
                                if let (Some(skin), Some(joints), Some(weights)) = (&skin, prim.joints.as_mut(), prim.weights.as_mut()) {
                                    let (j, w) = skin.influences.get(cp as usize).copied().unwrap_or(([0; 4], [1.0, 0.0, 0.0, 0.0]));
                                    joints.push(j);
                                    weights.push(w);
                                }
                                for (target, deltas) in prim.targets.iter_mut().zip(&morphs.deltas) {
                                    target.push(deltas.get(cp as usize).copied().unwrap_or_default());
                                }
                                seen.insert(key, i);
                                i
                            }
                        };
                        prim.indices.push(index);
                    }
                }
            }
            if !prim.indices.is_empty() {
                self.report.triangles += prim.indices.len() / 3;
                primitives.push(prim);
            }
        }
        if skipped_faces > 0 {
            self.report.warnings.push(format!("mesh '{name}': {skipped_faces} point or line faces skipped"));
        }
        if primitives.is_empty() {
            self.report.warnings.push(format!("mesh '{name}' has no triangles; skipped"));
            return Ok(());
        }
        self.report.morph_targets += morphs.names.len();
        self.doc.meshes.push(DocMesh { name, primitives, target_names: morphs.names, target_weights: morphs.weights });
        let node = &mut self.doc.nodes[doc_node];
        node.mesh = Some(self.doc.meshes.len() - 1);
        node.skin = skin.map(|s| s.skin);
        Ok(())
    }

    /// The mesh's first skin as a glTF skin. Inverse binds take the baked
    /// geometry transform out again: `geometry_to_bone × inverse(geometry_to_node)`.
    fn skin_for(&mut self, mesh: &ufbx::Mesh, doc_node: usize, g2n: &ufbx::Matrix, name: &str) -> Option<SkinBinding> {
        let deformer = mesh.skin_deformers.first()?;
        if mesh.skin_deformers.len() > 1 {
            self.report.warnings.push(format!("mesh '{name}' has {} skins; only the first is used", mesh.skin_deformers.len()));
        }
        if deformer.skinning_method != ufbx::SkinningMethod::Linear {
            self.report.warnings.push(format!("mesh '{name}': {:?} skinning is played as linear", deformer.skinning_method));
        }
        let inverse_g2n = ufbx::matrix_invert(g2n);
        let (mut joints, mut ibms): (Vec<usize>, Vec<[f32; 16]>) = (Vec::new(), Vec::new());
        // Cluster index → joint (clusters on the same bone share it).
        let mut cluster_joint: Vec<Option<u16>> = Vec::with_capacity(deformer.clusters.len());
        for cluster in &deformer.clusters {
            let bone = cluster.bone_node.as_ref().and_then(|b| self.node_map.get(b.element.typed_id as usize).copied().flatten());
            let joint = bone.map(|j| match joints.iter().position(|&x| x == j) {
                Some(i) => i as u16,
                None => {
                    joints.push(j);
                    ibms.push(gltf_matrix(&ufbx::matrix_mul(&cluster.geometry_to_bone, &inverse_g2n)));
                    (joints.len() - 1) as u16
                }
            });
            cluster_joint.push(joint);
        }
        let mut fallback: Option<u16> = None;
        let (mut pruned, mut unweighted) = (0usize, 0usize);
        let mut influences = Vec::with_capacity(mesh.num_vertices);
        for cp in 0..mesh.num_vertices {
            let mut list: Vec<(u16, f32)> = Vec::new();
            if let Some(v) = deformer.vertices.get(cp) {
                let begin = v.weight_begin as usize;
                for w in deformer.weights.get(begin..begin + v.num_weights as usize).unwrap_or(&[]) {
                    let Some(Some(joint)) = cluster_joint.get(w.cluster_index as usize).copied() else { continue };
                    let weight = w.weight as f32;
                    if !(weight.is_finite() && weight > 0.0) {
                        continue;
                    }
                    match list.iter_mut().find(|(j, _)| *j == joint) {
                        Some(entry) => entry.1 += weight,
                        None => list.push((joint, weight)),
                    }
                }
            }
            // The 4 strongest, ties by joint, normalized.
            list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            if list.len() > 4 {
                pruned += 1;
                list.truncate(4);
            }
            let total: f32 = list.iter().map(|x| x.1).sum();
            if list.is_empty() || total <= 0.0 {
                // Unweighted: follows the mesh's own node, rigidly.
                unweighted += 1;
                let joint = *fallback.get_or_insert_with(|| {
                    joints.push(doc_node);
                    ibms.push(gltf_matrix(&ufbx::Matrix { m00: 1.0, m11: 1.0, m22: 1.0, ..Default::default() }));
                    (joints.len() - 1) as u16
                });
                influences.push(([joint, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]));
                continue;
            }
            let (mut j, mut w) = ([0u16; 4], [0f32; 4]);
            for (i, (joint, weight)) in list.iter().enumerate() {
                j[i] = *joint;
                w[i] = weight / total;
            }
            influences.push((j, w));
        }
        if joints.is_empty() {
            self.report.warnings.push(format!("mesh '{name}': its skin has no bones in the file; left unskinned"));
            return None;
        }
        if pruned > 0 {
            self.report.warnings.push(format!("mesh '{name}': {pruned} vertices had more than 4 bone weights (the 4 strongest kept)"));
        }
        if unweighted > 0 {
            self.report.warnings.push(format!("mesh '{name}': {unweighted} vertices have no bone weights (they follow the mesh)"));
        }
        if joints.len() > MAX_JOINTS {
            self.report.warnings.push(format!("mesh '{name}' has {} bones; Bevy draws at most {MAX_JOINTS}", joints.len()));
        }
        self.report.joints += joints.len();
        self.doc.skins.push(DocSkin { name: format!("{name} Skin"), joints, inverse_bind_matrices: ibms });
        Some(SkinBinding { skin: self.doc.skins.len() - 1, influences })
    }

    /// Blend shape channels as morph targets (position offsets).
    fn morphs_for(&mut self, mesh: &ufbx::Mesh, doc_node: usize, g2n: &ufbx::Matrix, name: &str) -> Morphs {
        let mut morphs = Morphs::default();
        if !self.options.import_blend_shapes {
            return morphs;
        }
        for deformer in &mesh.blend_deformers {
            for channel in &deformer.channels {
                let Some(shape) = &channel.target_shape else { continue };
                if channel.keyframes.len() > 1 {
                    self.report.warnings.push(format!(
                        "mesh '{name}', blend shape '{}': in-between shapes are not imported (only the full shape)",
                        channel.element.name
                    ));
                }
                let mut deltas = vec![[0.0f32; 3]; mesh.num_vertices];
                for (i, &cp) in shape.offset_vertices.iter().enumerate() {
                    let (Some(offset), Some(slot)) = (shape.position_offsets.get(i), deltas.get_mut(cp as usize)) else { continue };
                    *slot = v3(ufbx::transform_direction(g2n, *offset));
                }
                let target = morphs.names.len();
                morphs.names.push(non_empty(&channel.element.name, &format!("Shape{target}")));
                morphs.weights.push(channel.weight as f32);
                morphs.deltas.push(deltas);
                self.morph_users.entry(channel.element.element_id).or_default().push((doc_node, target));
            }
        }
        morphs
    }

    /// The glTF material for an FBX one (once per material).
    fn material(&mut self, mat: &ufbx::Material) -> usize {
        if let Some(&i) = self.materials.get(&mat.element.typed_id) {
            return i;
        }
        let pbr = &mat.pbr;
        let value = |map: &ufbx::MaterialMap, default: f64| if map.has_value { map.value_vec4.x } else { default };
        let base = &pbr.base_color;
        let mut color = if base.has_value { [base.value_vec4.x, base.value_vec4.y, base.value_vec4.z] } else { [1.0; 3] };
        let factor = value(&pbr.base_factor, 1.0);
        let texture = pbr.base_color.texture.as_ref().and_then(|t| self.image(t));
        if texture.is_some() {
            // Like Unity's and Godot's importers: the texture is the colour
            // (exporters often leave a grey diffuse beside it).
            color = [1.0; 3];
        }
        let opacity = value(&pbr.opacity, 1.0);
        let mut roughness = value(&pbr.roughness, 0.5);
        if mat.features.roughness_as_glossiness.enabled {
            roughness = 1.0 - roughness;
        }
        let emission = value(&pbr.emission_factor, 1.0);
        let e = &pbr.emission_color;
        let emissive = if e.has_value { [e.value_vec4.x * emission, e.value_vec4.y * emission, e.value_vec4.z * emission] } else { [0.0; 3] };
        let alpha_mode = if opacity < 0.999 {
            AlphaMode::Blend
        } else if pbr.opacity.texture.is_some() {
            AlphaMode::Mask
        } else {
            AlphaMode::Opaque
        };
        let base_factor = if texture.is_some() { 1.0 } else { factor };
        let material = DocMaterial {
            name: non_empty(&mat.element.name, "Material"),
            base_color: [color[0] * base_factor, color[1] * base_factor, color[2] * base_factor, opacity].map(|v| (v as f32).clamp(0.0, 1.0)),
            base_color_texture: texture,
            metallic: (value(&pbr.metalness, 0.0) as f32).clamp(0.0, 1.0),
            roughness: (roughness as f32).clamp(0.0, 1.0),
            emissive: emissive.map(|v| (v as f32).max(0.0)),
            alpha_mode,
            double_sided: mat.features.double_sided.enabled,
        };
        self.doc.materials.push(material);
        let index = self.doc.materials.len() - 1;
        self.materials.insert(mat.element.typed_id, index);
        index
    }

    /// A texture's image: embedded in the FBX, else the caller's file. PNG
    /// and JPEG only (what a GLB can hold without extensions).
    fn image(&mut self, texture: &ufbx::Texture) -> Option<usize> {
        // A layered texture: its first file.
        let texture: &ufbx::Texture =
            if texture.type_ == ufbx::TextureType::File { texture } else { texture.file_textures.first().map(|t| &**t)? };
        if let Some(&known) = self.images.get(&texture.element.typed_id) {
            return known;
        }
        let label = if texture.filename.is_empty() { texture.element.name.to_string() } else { texture.filename.to_string() };
        let bytes = if !texture.content.is_empty() {
            Some(texture.content.to_vec())
        } else if let Some(video) = texture.video.as_ref().filter(|v| !v.content.is_empty()) {
            Some(video.content.to_vec())
        } else {
            (self.options.external_texture)(&TextureFileRef { relative: &*texture.relative_filename, absolute: &*texture.absolute_filename })
        };
        let image = match bytes {
            None => {
                self.report.warnings.push(format!("texture '{label}' was not found next to the FBX"));
                None
            }
            Some(bytes) => match image_mime(&bytes) {
                Some(mime) => {
                    let name = std::path::Path::new(&label).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    self.doc.images.push(DocImage { name: non_empty(&name, "Texture"), mime, bytes });
                    Some(self.doc.images.len() - 1)
                }
                None => {
                    self.report.warnings.push(format!("texture '{label}' is not PNG or JPEG; skipped"));
                    None
                }
            },
        };
        self.images.insert(texture.element.typed_id, image);
        image
    }

    /// Each take as one clip, baked by ufbx (layers, pivots and Euler
    /// rotations resolved) and shifted to start at 0 s.
    fn add_animations(&mut self) {
        let scene = self.scene;
        let mut taken = HashSet::new();
        for (i, stack) in scene.anim_stacks.iter().enumerate() {
            let name = unique_name(&mut taken, &non_empty(&stack.element.name, &format!("Take {i}")));
            let options = ufbx::BakeOpts { trim_start_time: true, key_reduction_enabled: true, ..Default::default() };
            let baked = match ufbx::bake_anim(scene, &stack.anim, options) {
                Ok(b) => b,
                Err(e) => {
                    self.report.warnings.push(format!("take '{name}' could not be baked: {e:?}"));
                    continue;
                }
            };
            let mut channels = Vec::new();
            for bn in baked.nodes.iter() {
                let Some(node) = self.node_map.get(bn.typed_id as usize).copied().flatten() else { continue };
                channels.extend(vec3_channel(node, ChannelPath::Translation, &bn.translation_keys));
                channels.extend(rotation_channel(node, &bn.rotation_keys));
                channels.extend(vec3_channel(node, ChannelPath::Scale, &bn.scale_keys));
            }
            // Blend shape weights, per mesh node: all its targets at every key time.
            let mut tracks: BTreeMap<usize, Vec<(usize, &[ufbx::BakedVec3])>> = BTreeMap::new();
            for element in baked.elements.iter() {
                let Some(users) = self.morph_users.get(&element.element_id) else { continue };
                let Some(prop) = element.props.iter().find(|p| p.name == "DeformPercent") else { continue };
                for &(node, target) in users {
                    tracks.entry(node).or_default().push((target, &*prop.keys));
                }
            }
            for (node, list) in tracks {
                let Some(mesh) = self.doc.nodes[node].mesh.map(|m| &self.doc.meshes[m]) else { continue };
                let rest = &mesh.target_weights;
                let mut times: Vec<f32> =
                    list.iter().flat_map(|(_, keys)| keys.iter().map(|k| k.time as f32)).filter(|t| t.is_finite()).collect();
                times.sort_by(f32::total_cmp);
                times.dedup();
                let mut values = Vec::with_capacity(times.len() * rest.len());
                for &t in &times {
                    let mut weights = rest.clone();
                    for &(target, keys) in &list {
                        // DeformPercent is 0–100; glTF weights are 0–1.
                        weights[target] = (ufbx::evaluate_baked_vec3(keys, t as f64).x / 100.0) as f32;
                    }
                    values.extend(weights);
                }
                if !times.is_empty() {
                    channels.push(DocChannel { node, path: ChannelPath::Weights, times, values });
                }
            }
            if channels.is_empty() {
                self.report.warnings.push(format!("take '{name}' animates nothing in the model; skipped"));
                continue;
            }
            let length = channels.iter().filter_map(|c| c.times.last()).fold(0.0f32, |a, &b| a.max(b));
            self.report.clips.push((name.clone(), length));
            self.doc.animations.push(DocAnimation { name, channels });
        }
    }
}

/// Translation or scale keys; drops keys that would not move time forward.
fn vec3_channel(node: usize, path: ChannelPath, keys: &[ufbx::BakedVec3]) -> Option<DocChannel> {
    let (mut times, mut values) = (Vec::new(), Vec::new());
    for k in keys {
        let (t, v) = (k.time as f32, v3(k.value));
        if !t.is_finite() || v.iter().any(|x| !x.is_finite()) || times.last().is_some_and(|&last| t <= last) {
            continue;
        }
        times.push(t);
        values.extend(v);
    }
    (!times.is_empty()).then_some(DocChannel { node, path, times, values })
}

/// Rotation keys, normalized, each on the same side as the one before (so
/// interpolation takes the short way).
fn rotation_channel(node: usize, keys: &[ufbx::BakedQuat]) -> Option<DocChannel> {
    let (mut times, mut values) = (Vec::new(), Vec::new());
    let mut previous: Option<[f32; 4]> = None;
    for k in keys {
        let t = k.time as f32;
        let q = [k.value.x, k.value.y, k.value.z, k.value.w].map(|v| v as f32);
        let len = q.iter().map(|v| v * v).sum::<f32>().sqrt();
        if !t.is_finite() || !len.is_finite() || len < 1e-6 || times.last().is_some_and(|&last| t <= last) {
            continue;
        }
        let mut q = q.map(|v| v / len);
        if let Some(p) = previous
            && p.iter().zip(&q).map(|(a, b)| a * b).sum::<f32>() < 0.0
        {
            q = q.map(|v| -v);
        }
        previous = Some(q);
        times.push(t);
        values.extend(q);
    }
    (!times.is_empty()).then_some(DocChannel { node, path: ChannelPath::Rotation, times, values })
}

#[cfg(test)]
mod tests {
    //! Fixtures in `crates/editor/tests/fixtures/fbx/`: StaticWedge.fbx and
    //! Hinge.fbx from the design's `make_fixtures.py` (Blender 5.2), and
    //! TexturedQuad.fbx / TwoTakes.fbx from `make_more_fixtures.py` there.
    use super::*;
    use bevy::math::{Mat4, Quat, Vec3};

    fn no_textures(_: &TextureFileRef<'_>) -> Option<Vec<u8>> {
        None
    }

    fn fixture(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fbx").join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn convert_fixture(name: &str) -> (ModelDoc, ImportReport) {
        let bytes = fixture(name);
        let scene = load(&bytes).unwrap();
        let options = ConvertOptions { root_name: "Fixture", import_animation: true, import_blend_shapes: true, scale_factor: 1.0, external_texture: &no_textures };
        let (doc, report) = convert(&scene, &options).unwrap();
        validate(&doc).unwrap();
        (doc, report)
    }

    fn node(doc: &ModelDoc, name: &str) -> usize {
        doc.nodes.iter().position(|n| n.name == name).unwrap_or_else(|| panic!("no node '{name}'"))
    }

    /// Every node's world matrix at the rest pose.
    fn world(doc: &ModelDoc) -> Vec<Mat4> {
        let mut out = vec![Mat4::IDENTITY; doc.nodes.len()];
        let mut stack = vec![(doc.root, Mat4::IDENTITY)];
        while let Some((i, parent)) = stack.pop() {
            let n = &doc.nodes[i];
            out[i] = parent
                * Mat4::from_scale_rotation_translation(Vec3::from_array(n.scale), Quat::from_array(n.rotation), Vec3::from_array(n.translation));
            stack.extend(n.children.iter().map(|&c| (c, out[i])));
        }
        out
    }

    fn size(points: impl Iterator<Item = Vec3>) -> Vec3 {
        let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for p in points {
            min = min.min(p);
            max = max.max(p);
        }
        max - min
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).abs().max_element() < 1e-3
    }

    #[test]
    fn static_wedge_keeps_hierarchy_slots_and_y_up_metres() {
        let (doc, report) = convert_fixture("StaticWedge.fbx");
        let wedge = node(&doc, "Wedge");
        let root = node(&doc, "FixtureRoot");
        assert!(doc.nodes[doc.root].children.contains(&root));
        // Wedge sits under FixtureRoot (maybe through a helper node).
        let mut parent_of = vec![None; doc.nodes.len()];
        for (i, n) in doc.nodes.iter().enumerate() {
            for &c in &n.children {
                parent_of[c] = Some(i);
            }
        }
        let mut up = parent_of[wedge];
        while let Some(p) = up.filter(|&p| p != root) {
            up = parent_of[p];
        }
        assert_eq!(up, Some(root));
        let mesh = &doc.meshes[doc.nodes[wedge].mesh.unwrap()];
        assert_eq!(mesh.primitives.len(), 2, "Red and Blue slots");
        assert_eq!(report.triangles, 4);
        assert_eq!(doc.materials.len(), 2);
        // Flat faces: every triangle has its own 3 vertices (Unity: 12).
        assert_eq!(mesh.primitives.iter().map(|p| p.positions.len()).sum::<usize>(), 12);
        let w = world(&doc)[wedge];
        let points = mesh.primitives.iter().flat_map(|p| p.positions.iter().map(move |&v| w.transform_point3(Vec3::from_array(v))));
        // Blender's 2 × 1 × 3 (Z up) is 2 × 3 × 1 with Y up.
        assert!(close(size(points), Vec3::new(2.0, 3.0, 1.0)), "{:?}", size(mesh.primitives[0].positions.iter().map(|&v| Vec3::from_array(v))));
        // Blender's location (1, 2, 3) is (1, 3, -2) in Y-up, -Z forward.
        assert!(close(w.transform_point3(Vec3::ZERO), Vec3::new(1.0, 3.0, -2.0)), "{:?}", w.transform_point3(Vec3::ZERO));
        assert!(doc.animations.is_empty());
    }

    /// Skinned position of every vertex at the rest pose.
    fn skinned_points(doc: &ModelDoc, mesh_node: usize) -> Vec<Vec3> {
        let w = world(doc);
        let skin = &doc.skins[doc.nodes[mesh_node].skin.unwrap()];
        let mesh = &doc.meshes[doc.nodes[mesh_node].mesh.unwrap()];
        let mut out = Vec::new();
        for p in &mesh.primitives {
            let (joints, weights) = (p.joints.as_ref().unwrap(), p.weights.as_ref().unwrap());
            for (i, &v) in p.positions.iter().enumerate() {
                let mut sum = Vec3::ZERO;
                for k in 0..4 {
                    let j = joints[i][k] as usize;
                    let m = w[skin.joints[j]] * Mat4::from_cols_array(&skin.inverse_bind_matrices[j]);
                    sum += weights[i][k] * m.transform_point3(Vec3::from_array(v));
                }
                out.push(sum);
            }
        }
        out
    }

    #[test]
    fn hinge_has_a_skin_a_morph_and_a_one_second_take() {
        let (doc, report) = convert_fixture("Hinge.fbx");
        let strip = node(&doc, "HingeStrip");
        let skin = &doc.skins[doc.nodes[strip].skin.expect("HingeStrip is skinned")];
        let joint_names: Vec<&str> = skin.joints.iter().map(|&j| doc.nodes[j].name.as_str()).collect();
        assert!(joint_names.contains(&"Lower") && joint_names.contains(&"Upper"), "{joint_names:?}");
        // At rest the skin puts the strip where it is: 0.5 wide, 2 tall, flat (Y up).
        let rest = size(skinned_points(&doc, strip).into_iter());
        assert!(close(rest, Vec3::new(0.5, 2.0, 0.0)), "{rest:?}");
        let mesh = &doc.meshes[doc.nodes[strip].mesh.unwrap()];
        assert!(mesh.target_names.iter().any(|n| n.ends_with("Flare")), "{:?}", mesh.target_names);
        assert_eq!(doc.animations.len(), 1, "{:?}", report.clips);
        let (_, length) = &report.clips[0];
        assert!((length - 1.0).abs() < 0.01, "the take lasts {length} s");
        let clip = &doc.animations[0];
        assert!(clip.channels.iter().any(|c| c.path == ChannelPath::Weights && c.node == strip));
        // Halfway the upper bone has turned 60° and Flare is at full weight.
        let upper = node(&doc, "Upper");
        let rot = clip.channels.iter().find(|c| c.node == upper && c.path == ChannelPath::Rotation).expect("Upper rotates");
        let key = |c: &DocChannel, t: f32| {
            let i = c.times.iter().enumerate().min_by(|a, b| (a.1 - t).abs().total_cmp(&(b.1 - t).abs())).unwrap().0;
            let w = c.values.len() / c.times.len();
            c.values[i * w..(i + 1) * w].to_vec()
        };
        let (q0, q1) = (Quat::from_slice(&key(rot, 0.0)), Quat::from_slice(&key(rot, 0.5)));
        let angle = q0.angle_between(q1).to_degrees();
        assert!((angle - 60.0).abs() < 2.0, "Upper turned {angle}°");
        let weights = clip.channels.iter().find(|c| c.path == ChannelPath::Weights).unwrap();
        let flare = key(weights, 0.5)[0];
        assert!((flare - 1.0).abs() < 0.05, "Flare at {flare}");
    }

    #[test]
    fn textured_quad_embeds_its_png() {
        let (doc, _) = convert_fixture("TexturedQuad.fbx");
        assert_eq!(doc.images.len(), 1);
        assert_eq!(doc.images[0].mime, "image/png");
        let material = &doc.materials[0];
        assert_eq!(material.base_color_texture, Some(0));
        assert_eq!(&material.base_color[..3], &[1.0, 1.0, 1.0]);
        let uvs = doc.meshes[0].primitives[0].uvs.as_ref().unwrap();
        // Blender's bottom-left (0, 0) is glTF's (0, 1).
        assert!(uvs.iter().any(|uv| (uv[0] - 0.0).abs() < 1e-5 && (uv[1] - 1.0).abs() < 1e-5), "{uvs:?}");
    }

    #[test]
    fn every_take_becomes_a_named_clip() {
        let (doc, report) = convert_fixture("TwoTakes.fbx");
        let names: Vec<&str> = doc.animations.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.iter().any(|n| n.ends_with("Run")) && names.iter().any(|n| n.ends_with("Idle")), "{names:?}");
        let run = report.clips.iter().find(|(n, _)| n.ends_with("Run")).unwrap();
        assert!((run.1 - 1.0).abs() < 0.01, "Run lasts {} s", run.1);
    }

    #[test]
    fn fixtures_write_loadable_glbs() {
        for name in ["StaticWedge.fbx", "Hinge.fbx", "TexturedQuad.fbx", "TwoTakes.fbx"] {
            let options = ConvertOptions { root_name: name, import_animation: true, import_blend_shapes: true, scale_factor: 1.0, external_texture: &no_textures };
            let (glb, report) = fbx_to_glb(&fixture(name), &options).unwrap();
            let (json, _) = read_glb_json(&glb).unwrap();
            assert_eq!(json["nodes"][0]["name"], serde_json::json!(name));
            assert_eq!(json["animations"].as_array().map_or(0, |a| a.len()), report.clips.len(), "{name}");
        }
    }

    #[test]
    fn scale_factor_scales_the_whole_model_and_the_frame_rate_is_kept() {
        let scene = load(&fixture("Hinge.fbx")).unwrap();
        let mut options = ConvertOptions { root_name: "Hinge", import_animation: true, import_blend_shapes: true, scale_factor: 1.0, external_texture: &no_textures };
        let (plain, report) = convert(&scene, &options).unwrap();
        assert!(report.fps.is_some_and(|f| f > 0.0), "{:?}", report.fps);
        options.scale_factor = 0.5;
        let (half, _) = convert(&scene, &options).unwrap();
        assert_eq!(half.nodes[half.root].scale, [0.5; 3]);
        // Every node's world position halves (meshes, joints and their clips go with the root).
        let (a, b) = (world(&plain), world(&half));
        for (pa, pb) in a.iter().zip(&b) {
            let (pa, pb) = (pa.w_axis.truncate(), pb.w_axis.truncate());
            assert!((pa * 0.5 - pb).length() < 1e-4, "{pa} vs {pb}");
        }
        options.scale_factor = 0.0;
        let (kept, report) = convert(&scene, &options).unwrap();
        assert_eq!(kept.nodes[kept.root].scale, [1.0; 3]);
        assert!(report.warnings.iter().any(|w| w.contains("Scale Factor")));
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let options = ConvertOptions { root_name: "x", import_animation: true, import_blend_shapes: true, scale_factor: 1.0, external_texture: &no_textures };
        assert!(fbx_to_glb(b"not an fbx file at all", &options).is_err());
    }
}
