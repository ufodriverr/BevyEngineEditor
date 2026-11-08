//! A glTF 2.0 binary (GLB) writer for a whole model: a node tree, meshes
//! with one primitive per material, materials with embedded PNG/JPEG
//! images, skins, morph targets and animations.
//!
//! [`ModelDoc`] is the owned document an importer fills in (FBX: `fbx.rs`);
//! [`write_glb`] checks it ([`validate`]) and frames it like
//! `import/glb.rs` does for one mesh: 4-byte aligned buffer views, one
//! buffer, the JSON chunk padded with spaces.

use serde_json::{Map, Value, json};

const FLOAT: u32 = 5126;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;
const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;

/// A model as glTF sees it. `nodes[root]` is the one scene node: every
/// other node hangs under it, so one AnimationPlayer drives the whole model
/// (Bevy puts the player on the scene's root nodes).
#[derive(Clone, Debug, Default)]
pub struct ModelDoc {
    pub root: usize,
    pub nodes: Vec<DocNode>,
    pub meshes: Vec<DocMesh>,
    pub materials: Vec<DocMaterial>,
    pub images: Vec<DocImage>,
    pub skins: Vec<DocSkin>,
    pub animations: Vec<DocAnimation>,
}

#[derive(Clone, Debug)]
pub struct DocNode {
    /// Unique among its siblings (Bevy's animation targets are name paths).
    pub name: String,
    pub translation: [f32; 3],
    /// x, y, z, w.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub children: Vec<usize>,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
}

impl DocNode {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            children: Vec::new(),
            mesh: None,
            skin: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DocMesh {
    pub name: String,
    pub primitives: Vec<DocPrimitive>,
    /// One name and rest weight per morph target (every primitive has them all).
    pub target_names: Vec<String>,
    pub target_weights: Vec<f32>,
}

/// Triangles with one material. Every attribute has one entry per vertex.
#[derive(Clone, Debug, Default)]
pub struct DocPrimitive {
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub uvs: Option<Vec<[f32; 2]>>,
    pub joints: Option<Vec<[u16; 4]>>,
    pub weights: Option<Vec<[f32; 4]>>,
    /// Morph targets: position offsets, one list per target.
    pub targets: Vec<Vec<[f32; 3]>>,
    pub indices: Vec<u32>,
    pub material: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaMode {
    Opaque,
    /// Cut out below 0.5 alpha.
    Mask,
    Blend,
}

#[derive(Clone, Debug)]
pub struct DocMaterial {
    pub name: String,
    /// Linear RGBA.
    pub base_color: [f32; 4],
    pub base_color_texture: Option<usize>,
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub alpha_mode: AlphaMode,
    pub double_sided: bool,
}

#[derive(Clone, Debug)]
pub struct DocImage {
    pub name: String,
    /// "image/png" or "image/jpeg" (what glTF allows without extensions).
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct DocSkin {
    pub name: String,
    /// Node indices; JOINTS_0 values index this list.
    pub joints: Vec<usize>,
    /// One column-major 4×4 matrix per joint.
    pub inverse_bind_matrices: Vec<[f32; 16]>,
}

#[derive(Clone, Debug, Default)]
pub struct DocAnimation {
    pub name: String,
    pub channels: Vec<DocChannel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelPath {
    Translation,
    Rotation,
    Scale,
    /// Morph target weights of the node's mesh.
    Weights,
}

impl ChannelPath {
    fn name(self) -> &'static str {
        match self {
            ChannelPath::Translation => "translation",
            ChannelPath::Rotation => "rotation",
            ChannelPath::Scale => "scale",
            ChannelPath::Weights => "weights",
        }
    }
}

/// Linear keys for one property of one node.
#[derive(Clone, Debug)]
pub struct DocChannel {
    pub node: usize,
    pub path: ChannelPath,
    /// Seconds from the clip's start, strictly increasing.
    pub times: Vec<f32>,
    /// `times.len()` values of 3 (translation, scale), 4 (rotation) or
    /// the mesh's target count (weights) floats each.
    pub values: Vec<f32>,
}

impl DocChannel {
    /// Floats per key for this channel's path in `doc`.
    fn width(&self, doc: &ModelDoc) -> usize {
        match self.path {
            ChannelPath::Translation | ChannelPath::Scale => 3,
            ChannelPath::Rotation => 4,
            ChannelPath::Weights => {
                doc.nodes.get(self.node).and_then(|n| n.mesh).and_then(|m| doc.meshes.get(m)).map_or(0, |m| m.target_names.len())
            }
        }
    }
}

/// The document's indices and counts agree (what glTF and Bevy's loader need).
pub fn validate(doc: &ModelDoc) -> Result<(), String> {
    let nodes = doc.nodes.len();
    if doc.root >= nodes {
        return Err("the model has no root node".into());
    }
    let mut parent_count = vec![0usize; nodes];
    for (i, n) in doc.nodes.iter().enumerate() {
        if n.name.is_empty() {
            return Err(format!("node {i} has no name"));
        }
        for &c in &n.children {
            if c >= nodes || c == doc.root {
                return Err(format!("node '{}' has a bad child {c}", n.name));
            }
            parent_count[c] += 1;
        }
        if n.mesh.is_some_and(|m| m >= doc.meshes.len()) || n.skin.is_some_and(|s| s >= doc.skins.len()) {
            return Err(format!("node '{}' names a missing mesh or skin", n.name));
        }
        if n.skin.is_some() && n.mesh.is_none() {
            return Err(format!("node '{}' has a skin but no mesh", n.name));
        }
        let finite = n.translation.iter().chain(&n.rotation).chain(&n.scale).all(|v| v.is_finite());
        if !finite {
            return Err(format!("node '{}' has a non-finite transform", n.name));
        }
    }
    if let Some(i) = (0..nodes).find(|&i| i != doc.root && parent_count[i] != 1) {
        return Err(format!("node '{}' is not in the tree exactly once", doc.nodes[i].name));
    }
    for m in &doc.meshes {
        if m.primitives.is_empty() {
            return Err(format!("mesh '{}' has no primitives", m.name));
        }
        if m.target_weights.len() != m.target_names.len() {
            return Err(format!("mesh '{}': morph target names and weights differ in count", m.name));
        }
        for p in &m.primitives {
            let count = p.positions.len();
            if count == 0 || p.indices.is_empty() || p.indices.len() % 3 != 0 {
                return Err(format!("mesh '{}' has an empty or broken triangle list", m.name));
            }
            if p.indices.iter().any(|&i| i as usize >= count) {
                return Err(format!("mesh '{}' has an index past its vertices", m.name));
            }
            let lens = [
                p.normals.as_ref().map(Vec::len),
                p.uvs.as_ref().map(Vec::len),
                p.joints.as_ref().map(Vec::len),
                p.weights.as_ref().map(Vec::len),
            ];
            if lens.iter().flatten().any(|&l| l != count) || p.targets.iter().any(|t| t.len() != count) {
                return Err(format!("mesh '{}': attribute counts differ", m.name));
            }
            if p.joints.is_some() != p.weights.is_some() {
                return Err(format!("mesh '{}': joints without weights (or the other way)", m.name));
            }
            if p.targets.len() != m.target_names.len() {
                return Err(format!("mesh '{}': a primitive lacks morph targets", m.name));
            }
            if p.positions.iter().flatten().any(|v| !v.is_finite()) {
                return Err(format!("mesh '{}' has a non-finite position", m.name));
            }
            if p.material.is_some_and(|i| i >= doc.materials.len()) {
                return Err(format!("mesh '{}' names a missing material", m.name));
            }
        }
    }
    for (i, n) in doc.nodes.iter().enumerate() {
        let (Some(s), Some(m)) = (n.skin, n.mesh) else { continue };
        let joints = doc.skins[s].joints.len();
        let bad = doc.meshes[m].primitives.iter().any(|p| match &p.joints {
            Some(j) => j.iter().flatten().any(|&x| x as usize >= joints),
            None => true,
        });
        if bad {
            return Err(format!("node {i}: skinned mesh without joints or with a joint past its skin"));
        }
    }
    for s in &doc.skins {
        if s.joints.is_empty() || s.joints.len() != s.inverse_bind_matrices.len() || s.joints.iter().any(|&j| j >= nodes) {
            return Err(format!("skin '{}' is broken", s.name));
        }
    }
    for m in &doc.materials {
        if m.base_color_texture.is_some_and(|t| t >= doc.images.len()) {
            return Err(format!("material '{}' names a missing image", m.name));
        }
    }
    for a in &doc.animations {
        if a.channels.is_empty() {
            return Err(format!("clip '{}' has no channels", a.name));
        }
        for c in &a.channels {
            if c.node >= nodes {
                return Err(format!("clip '{}' animates a missing node", a.name));
            }
            let width = c.width(doc);
            if width == 0 || c.times.is_empty() || c.values.len() != c.times.len() * width {
                return Err(format!("clip '{}': key count and values differ ({})", a.name, c.path.name()));
            }
            if c.times.windows(2).any(|w| w[1] <= w[0]) || c.times.iter().chain(&c.values).any(|v| !v.is_finite()) {
                return Err(format!("clip '{}': key times must be finite and increasing", a.name));
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Builder {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Builder {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let mut view = json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len() });
        if let Some(t) = target {
            view["target"] = json!(t);
        }
        self.bin.extend_from_slice(bytes);
        self.views.push(view);
        self.views.len() - 1
    }

    fn accessor(&mut self, view: usize, component: u32, count: usize, kind: &str) -> usize {
        self.accessors.push(json!({ "bufferView": view, "componentType": component, "count": count, "type": kind }));
        self.accessors.len() - 1
    }

    /// `N`-float vectors (`kind` SCALAR / VEC2 / VEC3 / VEC4 / MAT4), with
    /// min/max when `bounds` (positions, morph positions, key times).
    fn floats<const N: usize>(&mut self, data: &[[f32; N]], kind: &str, bounds: bool, target: Option<u32>) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.iter().flat_map(|f| f.to_le_bytes())).collect();
        let view = self.view(&bytes, target);
        let index = self.accessor(view, FLOAT, data.len(), kind);
        if bounds && !data.is_empty() {
            let (mut min, mut max) = ([f32::MAX; N], [f32::MIN; N]);
            for v in data {
                for i in 0..N {
                    min[i] = min[i].min(v[i]);
                    max[i] = max[i].max(v[i]);
                }
            }
            self.accessors[index]["min"] = json!(min.to_vec());
            self.accessors[index]["max"] = json!(max.to_vec());
        }
        index
    }

    /// Plain floats as SCALAR (weights outputs), no bounds.
    fn scalars(&mut self, data: &[f32]) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, None);
        self.accessor(view, FLOAT, data.len(), "SCALAR")
    }

    fn joints(&mut self, data: &[[u16; 4]]) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.iter().flat_map(|j| j.to_le_bytes())).collect();
        let view = self.view(&bytes, Some(ARRAY_BUFFER));
        self.accessor(view, UNSIGNED_SHORT, data.len(), "VEC4")
    }

    /// 16-bit indices when every vertex fits, else 32-bit.
    fn indices(&mut self, indices: &[u32]) -> usize {
        let small = indices.iter().all(|&i| i < u16::MAX as u32);
        let (bytes, kind): (Vec<u8>, u32) = if small {
            (indices.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect(), UNSIGNED_SHORT)
        } else {
            (indices.iter().flat_map(|i| i.to_le_bytes()).collect(), UNSIGNED_INT)
        };
        let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
        self.accessor(view, kind, indices.len(), "SCALAR")
    }
}

fn node_json(n: &DocNode) -> Value {
    let mut v = json!({ "name": n.name, "translation": n.translation, "rotation": n.rotation, "scale": n.scale });
    if !n.children.is_empty() {
        v["children"] = json!(n.children);
    }
    if let Some(m) = n.mesh {
        v["mesh"] = json!(m);
    }
    if let Some(s) = n.skin {
        v["skin"] = json!(s);
    }
    v
}

fn material_json(m: &DocMaterial) -> Value {
    let mut pbr = json!({ "baseColorFactor": m.base_color, "metallicFactor": m.metallic, "roughnessFactor": m.roughness });
    if let Some(t) = m.base_color_texture {
        // One texture per image, so the texture index is the image index.
        pbr["baseColorTexture"] = json!({ "index": t });
    }
    let mut v = json!({ "name": m.name, "pbrMetallicRoughness": pbr, "emissiveFactor": m.emissive, "doubleSided": m.double_sided });
    match m.alpha_mode {
        AlphaMode::Opaque => v["alphaMode"] = json!("OPAQUE"),
        AlphaMode::Mask => {
            v["alphaMode"] = json!("MASK");
            v["alphaCutoff"] = json!(0.5);
        }
        AlphaMode::Blend => v["alphaMode"] = json!("BLEND"),
    }
    v
}

/// The model as GLB bytes (after [`validate`]).
pub fn write_glb(doc: &ModelDoc, generator: &str) -> Result<Vec<u8>, String> {
    validate(doc)?;
    let mut b = Builder::default();

    let mut meshes = Vec::new();
    for m in &doc.meshes {
        let mut primitives = Vec::new();
        for p in &m.primitives {
            let mut attributes = Map::new();
            attributes.insert("POSITION".into(), json!(b.floats(&p.positions, "VEC3", true, Some(ARRAY_BUFFER))));
            if let Some(n) = &p.normals {
                attributes.insert("NORMAL".into(), json!(b.floats(n, "VEC3", false, Some(ARRAY_BUFFER))));
            }
            if let Some(uv) = &p.uvs {
                attributes.insert("TEXCOORD_0".into(), json!(b.floats(uv, "VEC2", false, Some(ARRAY_BUFFER))));
            }
            if let (Some(j), Some(w)) = (&p.joints, &p.weights) {
                attributes.insert("JOINTS_0".into(), json!(b.joints(j)));
                attributes.insert("WEIGHTS_0".into(), json!(b.floats(w, "VEC4", false, Some(ARRAY_BUFFER))));
            }
            let mut prim = json!({ "attributes": attributes, "indices": b.indices(&p.indices), "mode": 4 });
            if let Some(mat) = p.material {
                prim["material"] = json!(mat);
            }
            if !p.targets.is_empty() {
                let targets: Vec<Value> = p
                    .targets
                    .iter()
                    .map(|t| json!({ "POSITION": b.floats(t, "VEC3", true, Some(ARRAY_BUFFER)) }))
                    .collect();
                prim["targets"] = json!(targets);
            }
            primitives.push(prim);
        }
        let mut mesh = json!({ "name": m.name, "primitives": primitives });
        if !m.target_names.is_empty() {
            mesh["weights"] = json!(m.target_weights);
            mesh["extras"] = json!({ "targetNames": m.target_names });
        }
        meshes.push(mesh);
    }

    let mut images = Vec::new();
    for img in &doc.images {
        let view = b.view(&img.bytes, None);
        images.push(json!({ "name": img.name, "bufferView": view, "mimeType": img.mime }));
    }
    let textures: Vec<Value> = (0..doc.images.len()).map(|i| json!({ "sampler": 0, "source": i })).collect();

    let mut skins = Vec::new();
    for s in &doc.skins {
        let ibm = b.floats(&s.inverse_bind_matrices, "MAT4", false, None);
        skins.push(json!({ "name": s.name, "joints": s.joints, "inverseBindMatrices": ibm }));
    }

    let mut animations = Vec::new();
    for a in &doc.animations {
        let (mut channels, mut samplers) = (Vec::new(), Vec::new());
        for c in &a.channels {
            let times: Vec<[f32; 1]> = c.times.iter().map(|t| [*t]).collect();
            let input = b.floats(&times, "SCALAR", true, None);
            let output = match c.path {
                ChannelPath::Translation | ChannelPath::Scale => {
                    let v: Vec<[f32; 3]> = c.values.chunks_exact(3).map(|x| [x[0], x[1], x[2]]).collect();
                    b.floats(&v, "VEC3", false, None)
                }
                ChannelPath::Rotation => {
                    let v: Vec<[f32; 4]> = c.values.chunks_exact(4).map(|x| [x[0], x[1], x[2], x[3]]).collect();
                    b.floats(&v, "VEC4", false, None)
                }
                ChannelPath::Weights => b.scalars(&c.values),
            };
            channels.push(json!({ "sampler": samplers.len(), "target": { "node": c.node, "path": c.path.name() } }));
            samplers.push(json!({ "input": input, "output": output, "interpolation": "LINEAR" }));
        }
        animations.push(json!({ "name": a.name, "channels": channels, "samplers": samplers }));
    }

    let nodes: Vec<Value> = doc.nodes.iter().map(node_json).collect();
    let mut doc_json = json!({
        "asset": { "version": "2.0", "generator": generator },
        "scene": 0,
        "scenes": [{ "nodes": [doc.root] }],
        "nodes": nodes,
        "bufferViews": b.views,
        "accessors": b.accessors,
    });
    let mut put = |key: &str, list: Vec<Value>| {
        if !list.is_empty() {
            doc_json[key] = json!(list);
        }
    };
    put("meshes", meshes);
    put("materials", doc.materials.iter().map(material_json).collect());
    put("images", images);
    put("textures", textures.clone());
    put("skins", skins);
    put("animations", animations);
    if !textures.is_empty() {
        // Linear filtering with mipmaps, repeat (Unity's texture defaults).
        doc_json["samplers"] = json!([{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }]);
    }

    frame_glb(doc_json, b.bin)
}

/// A glTF document and its one binary buffer as a GLB: `buffers` is set to
/// that buffer, the buffer padded with zeros and the JSON with spaces to 4
/// bytes. (Also for documents built elsewhere, e.g. a clip copied out of a
/// model by `model_extract`.)
pub fn frame_glb(mut doc_json: Value, mut bin: Vec<u8>) -> Result<Vec<u8>, String> {
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    doc_json["buffers"] = json!([{ "byteLength": bin.len() }]);
    let mut json_bytes = serde_json::to_vec(&doc_json).map_err(|e| e.to_string())?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    if total > u32::MAX as usize {
        return Err(format!("the model is too big for a GLB file ({} MB)", total / 1_000_000));
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    Ok(out)
}

/// The JSON chunk of a GLB and the length of its binary chunk (tests, checks).
pub fn read_glb_json(glb: &[u8]) -> Result<(Value, usize), String> {
    let u32_at = |at: usize| -> Result<usize, String> {
        glb.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or_else(|| "truncated GLB".to_string())
    };
    if glb.get(0..4) != Some(b"glTF") || u32_at(4)? != 2 || u32_at(8)? != glb.len() {
        return Err("not a GLB 2.0 file".into());
    }
    let json_len = u32_at(12)?;
    if glb.get(16..20) != Some(b"JSON") {
        return Err("GLB without a JSON chunk".into());
    }
    let doc: Value = serde_json::from_slice(glb.get(20..20 + json_len).ok_or("truncated GLB")?).map_err(|e| e.to_string())?;
    let bin_len = u32_at(20 + json_len)?;
    if glb.get(24 + json_len..28 + json_len) != Some(b"BIN\0") || 28 + json_len + bin_len != glb.len() {
        return Err("GLB with a broken binary chunk".into());
    }
    Ok((doc, bin_len))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Root ▸ Bone ▸ (a skinned, morphing triangle on Root), a red material,
    /// one clip moving the bone and the morph weight.
    fn small_doc() -> ModelDoc {
        let mut root = DocNode::new("Model");
        root.children = vec![1, 2];
        let bone = DocNode::new("Bone");
        let mut skinned = DocNode::new("Skinned");
        skinned.mesh = Some(0);
        skinned.skin = Some(0);
        let prim = DocPrimitive {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: Some(vec![[0.0, 0.0, 1.0]; 3]),
            uvs: Some(vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]]),
            joints: Some(vec![[0, 0, 0, 0]; 3]),
            weights: Some(vec![[1.0, 0.0, 0.0, 0.0]; 3]),
            targets: vec![vec![[0.0, 0.0, 0.5]; 3]],
            indices: vec![0, 1, 2],
            material: Some(0),
        };
        let mut identity = [0.0f32; 16];
        for i in 0..4 {
            identity[i * 5] = 1.0;
        }
        ModelDoc {
            root: 0,
            nodes: vec![root, bone, skinned],
            meshes: vec![DocMesh { name: "Tri".into(), primitives: vec![prim], target_names: vec!["Up".into()], target_weights: vec![0.0] }],
            materials: vec![DocMaterial {
                name: "Red".into(),
                base_color: [1.0, 0.0, 0.0, 1.0],
                base_color_texture: Some(0),
                metallic: 0.0,
                roughness: 0.5,
                emissive: [0.0; 3],
                alpha_mode: AlphaMode::Opaque,
                double_sided: false,
            }],
            images: vec![DocImage { name: "Dot".into(), mime: "image/png", bytes: vec![0x89, b'P', b'N', b'G', 1] }],
            skins: vec![DocSkin { name: "Skin".into(), joints: vec![1], inverse_bind_matrices: vec![identity] }],
            animations: vec![DocAnimation {
                name: "Run".into(),
                channels: vec![
                    DocChannel { node: 1, path: ChannelPath::Translation, times: vec![0.0, 1.0], values: vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0] },
                    DocChannel { node: 2, path: ChannelPath::Weights, times: vec![0.0, 0.5], values: vec![0.0, 1.0] },
                ],
            }],
        }
    }

    #[test]
    fn a_model_becomes_a_valid_glb() {
        let glb = write_glb(&small_doc(), "test").unwrap();
        let (doc, bin_len) = read_glb_json(&glb).unwrap();
        assert_eq!(doc["scenes"][0]["nodes"], json!([0]));
        assert_eq!(doc["nodes"][0]["children"], json!([1, 2]));
        assert_eq!(doc["nodes"][2]["skin"], json!(0));
        assert_eq!(doc["skins"][0]["joints"], json!([1]));
        assert_eq!(doc["animations"][0]["name"], json!("Run"));
        assert_eq!(doc["animations"][0]["channels"][1]["target"]["path"], json!("weights"));
        assert_eq!(doc["meshes"][0]["extras"]["targetNames"], json!(["Up"]));
        assert_eq!(doc["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], json!(0));
        assert_eq!(doc["images"][0]["mimeType"], json!("image/png"));
        let prim = &doc["meshes"][0]["primitives"][0];
        let pos = &doc["accessors"][prim["attributes"]["POSITION"].as_u64().unwrap() as usize];
        assert_eq!(pos["min"], json!([0.0, 0.0, 0.0]));
        assert_eq!(pos["max"], json!([1.0, 1.0, 0.0]));
        let joints = &doc["accessors"][prim["attributes"]["JOINTS_0"].as_u64().unwrap() as usize];
        assert_eq!(joints["componentType"], json!(UNSIGNED_SHORT));
        // Key times carry their bounds (glTF requires them).
        let input = doc["animations"][0]["samplers"][0]["input"].as_u64().unwrap() as usize;
        assert_eq!(doc["accessors"][input]["max"], json!([1.0]));
        for v in doc["bufferViews"].as_array().unwrap() {
            let (o, l) = (v["byteOffset"].as_u64().unwrap() as usize, v["byteLength"].as_u64().unwrap() as usize);
            assert!(o % 4 == 0 && o + l <= bin_len);
        }
    }

    #[test]
    fn broken_documents_are_refused() {
        let mut doc = small_doc();
        doc.meshes[0].primitives[0].indices.push(7);
        assert!(write_glb(&doc, "test").is_err(), "index past the vertices");

        let mut doc = small_doc();
        doc.animations[0].channels[0].times = vec![1.0, 1.0];
        assert!(validate(&doc).is_err(), "times must increase");

        let mut doc = small_doc();
        doc.nodes[0].children = vec![1];
        assert!(validate(&doc).is_err(), "a node outside the tree");

        let mut doc = small_doc();
        doc.meshes[0].primitives[0].joints = Some(vec![[3, 0, 0, 0]; 3]);
        assert!(validate(&doc).is_err(), "a joint past the skin");
    }
}
