//! A model's sub-assets, as Unity's Project window lists them under a model
//! (materials, embedded textures, meshes, the skeleton root and the clips),
//! and making them editable or reusable the two ways Unity does:
//!
//! - **Duplicate a sub-asset** ([`duplicate`]): a clip becomes a standalone
//!   animation file next to the model (`models/idle.anim.glb`): a GLB with
//!   the model's node tree (names and rest transforms, no meshes) and just
//!   that clip, its keys copied exactly from the model's accessors. Being a
//!   GLB with a clip, everything that lists or plays clips takes it: the clip
//!   pickers, `"models/idle.anim.glb#idle"` references, retargeting by node
//!   names (the model's `<model>.rig.ron` and the clip's Loop Time go along).
//!   A material becomes a `.material.ron` (with its embedded base color
//!   texture written out), a texture a `.png` / `.jpg`. Meshes and the
//!   skeleton can't be extracted yet (an `Err` says so).
//! - **Extract Materials / Extract Textures** (the model Import Settings'
//!   Materials tab, [`extract_materials`], [`extract_textures`]): every
//!   material (or embedded texture) is written into a folder (by default
//!   `<model folder>/Materials`, `<model folder>/Textures`), and the
//!   model's material slots are remapped to the material files
//!   (`<model>.materials.ron`, see `editor_runtime::model_materials`), so
//!   every object showing the model, and the built game, use the editable
//!   files.
//!
//! The listing reads only the glTF JSON (a GLB's JSON chunk, a `.gltf`, an
//! FBX's generated GLB) and is cached per model like
//! `model_import::info`'s facts, dropped by the same events
//! ([`forget`] from `info::forget`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use editor_runtime::components::MaterialSpec;
use editor_runtime::material_asset::material_to_ron;
use editor_runtime::model_materials::{self, MaterialRemap};
use editor_runtime::retarget;
use serde_json::{Value, json};

use crate::model_import::{self, glb_writer, info};
use crate::state::set_status;

/// One sub-asset of a model file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SubAsset {
    /// The model, relative to assets/ as the user sees it, e.g. "models/creature_wolf.fbx".
    pub model: String,
    pub kind: SubAssetKind,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubAssetKind {
    Clip,
    Material,
    Mesh,
    Texture,
    Skeleton,
}

impl SubAssetKind {
    pub const ALL: [SubAssetKind; 5] =
        [SubAssetKind::Material, SubAssetKind::Texture, SubAssetKind::Mesh, SubAssetKind::Skeleton, SubAssetKind::Clip];

    pub fn label(self) -> &'static str {
        match self {
            SubAssetKind::Clip => "Clip",
            SubAssetKind::Material => "Material",
            SubAssetKind::Mesh => "Mesh",
            SubAssetKind::Texture => "Texture",
            SubAssetKind::Skeleton => "Skeleton",
        }
    }

    /// "clip", "Material", ... (any case).
    pub fn parse(text: &str) -> Option<SubAssetKind> {
        Self::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(text.trim()))
    }

    /// Where a kind sorts among sub-assets with the same name.
    fn rank(self) -> u8 {
        match self {
            SubAssetKind::Material => 0,
            SubAssetKind::Texture => 1,
            SubAssetKind::Mesh => 2,
            SubAssetKind::Skeleton => 3,
            SubAssetKind::Clip => 4,
        }
    }
}

impl SubAsset {
    /// The clip field text for a clip: `"<model>#<name>"`. None for other kinds.
    pub fn clip_ref(&self) -> Option<String> {
        (self.kind == SubAssetKind::Clip).then(|| retarget::clip_ref(&self.model, &self.name))
    }
}

// ---------------------------------------------------------------------------
// Reading the glTF JSON
// ---------------------------------------------------------------------------

fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn index(v: &Value, key: &str) -> Option<usize> {
    v.get(key).and_then(Value::as_u64).map(|i| i as usize)
}

/// A non-empty `name`.
fn name_of(v: &Value) -> Option<&str> {
    v.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty())
}

/// Material `i`'s slot name: its own, else "Material <i>" (what the remap and
/// `model_import::info` use).
pub fn material_name(doc: &Value, i: usize) -> String {
    array(doc, "materials").get(i).and_then(name_of).map_or_else(|| model_materials::unnamed_slot(i), str::to_string)
}

pub fn mesh_name(doc: &Value, i: usize) -> String {
    array(doc, "meshes").get(i).and_then(name_of).map_or_else(|| format!("Mesh {i}"), str::to_string)
}

/// Clip `i`'s name, as `model_import::info` lists it.
pub fn clip_name(doc: &Value, i: usize) -> String {
    array(doc, "animations").get(i).and_then(name_of).map_or_else(|| format!("Animation {i}"), str::to_string)
}

/// The image is inside the model (a buffer view or a data URI), not a file
/// next to it.
fn is_embedded(image: &Value) -> bool {
    image.get("bufferView").is_some() || image.get("uri").and_then(Value::as_str).is_some_and(|u| u.starts_with("data:"))
}

fn strip_image_extension(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for ext in [".png", ".jpg", ".jpeg", ".webp", ".ktx2", ".tga", ".bmp"] {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

/// The material texture slots, with the names Unity's Standard shader gives them.
const TEXTURE_SLOTS: [(&str, &str); 5] = [
    ("baseColorTexture", "BaseColor"),
    ("metallicRoughnessTexture", "MetallicRoughness"),
    ("normalTexture", "Normal"),
    ("occlusionTexture", "Occlusion"),
    ("emissiveTexture", "Emissive"),
];

/// The texture info objects of material `m`: (slot, texture index).
fn material_textures(m: &Value) -> Vec<(&'static str, usize)> {
    let pbr = m.get("pbrMetallicRoughness");
    TEXTURE_SLOTS
        .iter()
        .filter_map(|(key, label)| {
            let info = pbr.and_then(|p| p.get(*key)).or_else(|| m.get(*key))?;
            index(info, "index").map(|t| (*label, t))
        })
        .collect()
}

/// The embedded images with their names, unique within the model: the
/// image's own name, else the material that uses it and the slot
/// ("fox_material_BaseColor"), else "Texture <n>".
pub fn texture_names(doc: &Value) -> Vec<(usize, String)> {
    let textures = array(doc, "textures");
    let mut used_by: HashMap<usize, String> = HashMap::new();
    for (i, m) in array(doc, "materials").iter().enumerate() {
        for (slot, t) in material_textures(m) {
            if let Some(image) = textures.get(t).and_then(|t| index(t, "source")) {
                used_by.entry(image).or_insert_with(|| format!("{}_{slot}", material_name(doc, i)));
            }
        }
    }
    let mut taken: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (i, image) in array(doc, "images").iter().enumerate() {
        if !is_embedded(image) {
            continue;
        }
        let base = name_of(image)
            .map(|n| strip_image_extension(n).to_string())
            .or_else(|| used_by.get(&i).cloned())
            .unwrap_or_else(|| format!("Texture {i}"));
        let mut name = base.clone();
        let mut n = 1;
        while !taken.insert(name.clone()) {
            name = format!("{base} {n}");
            n += 1;
        }
        out.push((i, name));
    }
    out
}

/// Parents of the nodes (by index).
fn parents(doc: &Value) -> Vec<Option<usize>> {
    let nodes = array(doc, "nodes");
    let mut parent = vec![None; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        for c in array(n, "children").iter().filter_map(Value::as_u64) {
            if let Some(p) = parent.get_mut(c as usize) {
                *p = Some(i);
            }
        }
    }
    parent
}

/// The top nodes of the scene the model spawns (else every node without a parent).
fn scene_roots(doc: &Value) -> Vec<usize> {
    let scene = index(doc, "scene").unwrap_or(0);
    match array(doc, "scenes").get(scene) {
        Some(s) => array(s, "nodes").iter().filter_map(Value::as_u64).map(|i| i as usize).collect(),
        None => parents(doc).iter().enumerate().filter(|(_, p)| p.is_none()).map(|(i, _)| i).collect(),
    }
}

/// The skeleton root of each skin (each node once): the skin's own
/// `skeleton`, else its top joint, or the armature that joint hangs from (a
/// node without a mesh that is no joint, below the model's top node, like
/// Blender's armature in an FBX).
pub fn skeleton_roots(doc: &Value) -> Vec<usize> {
    let nodes = array(doc, "nodes");
    let parent = parents(doc);
    let tops = scene_roots(doc);
    let mut out: Vec<usize> = Vec::new();
    for skin in array(doc, "skins") {
        let joints: HashSet<usize> = array(skin, "joints").iter().filter_map(Value::as_u64).map(|j| j as usize).collect();
        let root = match index(skin, "skeleton") {
            Some(s) => Some(s),
            None => {
                let mut top: Vec<usize> =
                    joints.iter().copied().filter(|j| parent.get(*j).copied().flatten().is_none_or(|p| !joints.contains(&p))).collect();
                top.sort();
                top.first().map(|&j| match parent.get(j).copied().flatten() {
                    Some(p) if nodes.get(p).is_some_and(|n| n.get("mesh").is_none()) && !(tops.len() == 1 && tops[0] == p) => p,
                    _ => j,
                })
            }
        };
        if let Some(r) = root.filter(|r| *r < nodes.len() && !out.contains(r)) {
            out.push(r);
        }
    }
    out
}

/// A node's name as Bevy's glTF loader gives it.
fn node_name(doc: &Value, i: usize) -> String {
    array(doc, "nodes").get(i).and_then(name_of).map_or_else(|| format!("GltfNode{i}"), str::to_string)
}

/// The sub-assets of a model (`model`: its path as the user sees it) from
/// its glTF JSON, in Unity's order: by name, then materials, textures,
/// meshes, the skeleton root, clips. A name appears once per kind.
pub fn list_sub_assets(model: &str, doc: &Value) -> Vec<SubAsset> {
    let mut out: Vec<SubAsset> = Vec::new();
    let mut seen: HashSet<(SubAssetKind, String)> = HashSet::new();
    let mut add = |kind: SubAssetKind, name: String| {
        if seen.insert((kind, name.clone())) {
            out.push(SubAsset { model: model.to_string(), kind, name });
        }
    };
    for i in 0..array(doc, "materials").len() {
        add(SubAssetKind::Material, material_name(doc, i));
    }
    for (_, name) in texture_names(doc) {
        add(SubAssetKind::Texture, name);
    }
    for i in 0..array(doc, "meshes").len() {
        add(SubAssetKind::Mesh, mesh_name(doc, i));
    }
    for r in skeleton_roots(doc) {
        add(SubAssetKind::Skeleton, node_name(doc, r));
    }
    for i in 0..array(doc, "animations").len() {
        add(SubAssetKind::Clip, clip_name(doc, i));
    }
    out.sort_by(|a, b| {
        (a.name.to_lowercase(), a.kind.rank(), &a.name).cmp(&(b.name.to_lowercase(), b.kind.rank(), &b.name))
    });
    out
}

// ---------------------------------------------------------------------------
// Reading the binary data
// ---------------------------------------------------------------------------

/// A model's glTF document with its buffers loaded.
pub struct ModelData {
    pub doc: Value,
    pub buffers: Vec<Vec<u8>>,
}

fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return Err("broken base64 data".into()),
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// The bytes of a URI in a glTF: a `data:` URI, or a file next to the model.
fn uri_bytes(uri: &str, dir: &Path) -> Result<Vec<u8>, String> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest.split_once(";base64,").ok_or("a data URI that is not base64")?;
        return base64_decode(data);
    }
    let file = uri.replace("%20", " ");
    std::fs::read(dir.join(&file)).map_err(|e| format!("can't read {file}: {e}"))
}

/// Load a `.glb` or `.gltf` (its document and every buffer).
pub fn load_model_data(path: &Path) -> Result<ModelData, String> {
    let shown = path.display();
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {shown}: {e}"))?;
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    model_data_from_bytes(&bytes, &dir).map_err(|e| format!("{shown}: {e}"))
}

/// A `.glb` or `.gltf` file's bytes (`dir`: where its external buffers are).
pub fn model_data_from_bytes(bytes: &[u8], dir: &Path) -> Result<ModelData, String> {
    let (doc, bin): (Value, Option<Vec<u8>>) = if bytes.starts_with(b"glTF") {
        let u32_at = |at: usize| -> Result<usize, String> {
            bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or_else(|| "truncated GLB".to_string())
        };
        if u32_at(4)? != 2 || bytes.get(16..20) != Some(b"JSON") {
            return Err("not a GLB 2.0 file".into());
        }
        let json_len = u32_at(12)?;
        let doc = serde_json::from_slice(bytes.get(20..20 + json_len).ok_or("truncated GLB")?).map_err(|e| e.to_string())?;
        let at = 20 + json_len;
        let bin = if bytes.len() >= at + 8 && bytes.get(at + 4..at + 8) == Some(b"BIN\0") {
            let len = u32_at(at)?;
            Some(bytes.get(at + 8..at + 8 + len).ok_or("truncated GLB binary chunk")?.to_vec())
        } else {
            None
        };
        (doc, bin)
    } else {
        (serde_json::from_slice(bytes).map_err(|e| format!("not glTF JSON: {e}"))?, None)
    };
    let mut bin = bin;
    let mut buffers = Vec::new();
    for (i, b) in array(&doc, "buffers").iter().enumerate() {
        let data = match b.get("uri").and_then(Value::as_str) {
            Some(uri) => uri_bytes(uri, dir)?,
            None if i == 0 => bin.take().ok_or("the GLB has no binary chunk")?,
            None => return Err(format!("buffer {i} has no data")),
        };
        buffers.push(data);
    }
    Ok(ModelData { doc, buffers })
}

impl ModelData {
    /// A buffer view's bytes and stride.
    fn view(&self, view: usize) -> Result<(&[u8], Option<usize>), String> {
        let v = array(&self.doc, "bufferViews").get(view).ok_or_else(|| format!("missing buffer view {view}"))?;
        let buffer = self.buffers.get(index(v, "buffer").unwrap_or(0)).ok_or_else(|| format!("buffer view {view} names a missing buffer"))?;
        let start = index(v, "byteOffset").unwrap_or(0);
        let len = index(v, "byteLength").unwrap_or(0);
        let bytes = buffer.get(start..start + len).ok_or_else(|| format!("buffer view {view} is past its buffer"))?;
        Ok((bytes, index(v, "byteStride")))
    }

    /// An accessor's values as floats (normalized integers as glTF defines
    /// them), with the number of floats per element. Float data is copied
    /// bit for bit.
    pub fn accessor_floats(&self, accessor: usize) -> Result<(Vec<f32>, usize), String> {
        let a = array(&self.doc, "accessors").get(accessor).ok_or_else(|| format!("missing accessor {accessor}"))?;
        let count = index(a, "count").unwrap_or(0);
        let width = match a.get("type").and_then(Value::as_str).unwrap_or("") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" | "MAT2" => 4,
            "MAT3" => 9,
            "MAT4" => 16,
            other => return Err(format!("accessor {accessor} has an unknown type '{other}'")),
        };
        let component = index(a, "componentType").unwrap_or(0) as u32;
        let size = component_size(component).ok_or_else(|| format!("accessor {accessor} has an unknown component type {component}"))?;
        let normalized = a.get("normalized").and_then(Value::as_bool).unwrap_or(false);
        let mut out = vec![0.0f32; count * width];
        if let Some(view) = index(a, "bufferView") {
            let (bytes, stride) = self.view(view)?;
            let offset = index(a, "byteOffset").unwrap_or(0);
            let stride = stride.unwrap_or(size * width);
            for i in 0..count {
                for c in 0..width {
                    out[i * width + c] = read_component(bytes, offset + i * stride + c * size, component, normalized)?;
                }
            }
        }
        if let Some(sparse) = a.get("sparse") {
            let n = index(sparse, "count").unwrap_or(0);
            let (indices, values) = (&sparse["indices"], &sparse["values"]);
            let (ib, _) = self.view(index(indices, "bufferView").ok_or("sparse indices without a buffer view")?)?;
            let (vb, _) = self.view(index(values, "bufferView").ok_or("sparse values without a buffer view")?)?;
            let (ioff, voff) = (index(indices, "byteOffset").unwrap_or(0), index(values, "byteOffset").unwrap_or(0));
            let icomponent = index(indices, "componentType").unwrap_or(0) as u32;
            let index_size = component_size(icomponent).ok_or("sparse indices of an unknown type")?;
            for k in 0..n {
                let target = read_component(ib, ioff + k * index_size, icomponent, false)? as usize;
                if target >= count {
                    return Err(format!("accessor {accessor}: a sparse index past its count"));
                }
                for c in 0..width {
                    out[target * width + c] = read_component(vb, voff + (k * width + c) * size, component, normalized)?;
                }
            }
        }
        Ok((out, width))
    }

    /// The bytes and media type of image `i`.
    pub fn image_bytes(&self, i: usize) -> Result<(Vec<u8>, String), String> {
        let image = array(&self.doc, "images").get(i).ok_or_else(|| format!("missing image {i}"))?;
        let bytes = match (index(image, "bufferView"), image.get("uri").and_then(Value::as_str)) {
            (Some(view), _) => self.view(view)?.0.to_vec(),
            (None, Some(uri)) if uri.starts_with("data:") => uri_bytes(uri, Path::new("."))?,
            _ => return Err(format!("image {i} is a file, not embedded")),
        };
        let mime = image
            .get("mimeType")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| image.get("uri").and_then(Value::as_str).and_then(|u| u.strip_prefix("data:")).and_then(|r| r.split(';').next()).map(str::to_string))
            .unwrap_or_default();
        Ok((bytes, mime))
    }
}

fn component_size(component: u32) -> Option<usize> {
    match component {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5125 | 5126 => Some(4),
        _ => None,
    }
}

fn read_component(bytes: &[u8], at: usize, component: u32, normalized: bool) -> Result<f32, String> {
    let size = component_size(component).ok_or("unknown component type")?;
    let b = bytes.get(at..at + size).ok_or("an accessor reads past its buffer view")?;
    Ok(match component {
        5126 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        5125 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
        5120 if normalized => (b[0] as i8 as f32 / 127.0).max(-1.0),
        5120 => b[0] as i8 as f32,
        5121 if normalized => b[0] as f32 / 255.0,
        5121 => b[0] as f32,
        5122 if normalized => (i16::from_le_bytes([b[0], b[1]]) as f32 / 32767.0).max(-1.0),
        5122 => i16::from_le_bytes([b[0], b[1]]) as f32,
        5123 if normalized => u16::from_le_bytes([b[0], b[1]]) as f32 / 65535.0,
        _ => u16::from_le_bytes([b[0], b[1]]) as f32,
    })
}

// ---------------------------------------------------------------------------
// A clip as its own file
// ---------------------------------------------------------------------------

/// What copying a clip kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipCopy {
    pub channels: usize,
    /// Blend shape (morph weight) curves left out: the file has no meshes.
    pub dropped_blend_shapes: usize,
}

/// Float data for the new file's buffer.
#[derive(Default)]
struct Bin {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Bin {
    fn floats(&mut self, values: &[f32], width: usize, bounds: bool) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let start = self.bin.len();
        for v in values {
            self.bin.extend_from_slice(&v.to_le_bytes());
        }
        self.views.push(json!({ "buffer": 0, "byteOffset": start, "byteLength": values.len() * 4 }));
        let kind = match width {
            1 => "SCALAR",
            2 => "VEC2",
            3 => "VEC3",
            9 => "MAT3",
            16 => "MAT4",
            _ => "VEC4",
        };
        let count = values.len() / width.max(1);
        let mut accessor = json!({ "bufferView": self.views.len() - 1, "componentType": 5126, "count": count, "type": kind });
        if bounds && count > 0 {
            let (mut min, mut max) = (vec![f32::MAX; width], vec![f32::MIN; width]);
            for e in values.chunks_exact(width) {
                for c in 0..width {
                    min[c] = min[c].min(e[c]);
                    max[c] = max[c].max(e[c]);
                }
            }
            accessor["min"] = json!(min);
            accessor["max"] = json!(max);
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }
}

/// A GLB with the model's whole node tree (same order, names and rest
/// transforms; no meshes, skins or cameras) and clip `clip` named
/// `new_name`, its keys and interpolation copied as they are. Node indices
/// stay the same, so the clip animates the same name paths (Bevy's
/// animation targets) as in the model.
pub fn clip_glb(data: &ModelData, clip: usize, new_name: &str) -> Result<(Vec<u8>, ClipCopy), String> {
    let doc = &data.doc;
    let anim = array(doc, "animations").get(clip).ok_or_else(|| format!("the model has no clip {clip}"))?;
    let node_count = array(doc, "nodes").len();
    let nodes: Vec<Value> = array(doc, "nodes")
        .iter()
        .map(|n| {
            let mut out = serde_json::Map::new();
            for key in ["name", "children", "translation", "rotation", "scale", "matrix"] {
                if let Some(v) = n.get(key) {
                    out.insert(key.to_string(), v.clone());
                }
            }
            Value::Object(out)
        })
        .collect();
    let scenes: Vec<Value> = match array(doc, "scenes") {
        [] => vec![json!({ "nodes": scene_roots(doc) })],
        list => list
            .iter()
            .map(|s| {
                let mut out = json!({ "nodes": s.get("nodes").cloned().unwrap_or(json!([])) });
                if let Some(n) = s.get("name") {
                    out["name"] = n.clone();
                }
                out
            })
            .collect(),
    };

    let mut bin = Bin::default();
    let mut copied: HashMap<usize, usize> = HashMap::new();
    let mut copy = |bin: &mut Bin, accessor: usize, bounds: bool| -> Result<usize, String> {
        if let Some(&new) = copied.get(&accessor) {
            return Ok(new);
        }
        let (values, width) = data.accessor_floats(accessor)?;
        let new = bin.floats(&values, width, bounds);
        copied.insert(accessor, new);
        Ok(new)
    };
    let samplers_in = array(anim, "samplers");
    let mut sampler_map: HashMap<usize, usize> = HashMap::new();
    let (mut channels, mut samplers) = (Vec::new(), Vec::new());
    let mut report = ClipCopy::default();
    for ch in array(anim, "channels") {
        let target = ch.get("target").cloned().unwrap_or(Value::Null);
        let path = target.get("path").and_then(Value::as_str).unwrap_or("");
        let Some(node) = index(&target, "node").filter(|n| *n < node_count) else { continue };
        if path == "weights" {
            report.dropped_blend_shapes += 1;
            continue;
        }
        if !matches!(path, "translation" | "rotation" | "scale") {
            continue;
        }
        let Some(old) = index(ch, "sampler") else { continue };
        let new_sampler = match sampler_map.get(&old) {
            Some(&s) => s,
            None => {
                let s = samplers_in.get(old).ok_or_else(|| format!("clip '{new_name}' names a missing sampler {old}"))?;
                let input = copy(&mut bin, index(s, "input").ok_or("a sampler without input")?, true)?;
                let output = copy(&mut bin, index(s, "output").ok_or("a sampler without output")?, false)?;
                let interpolation = s.get("interpolation").and_then(Value::as_str).unwrap_or("LINEAR");
                samplers.push(json!({ "input": input, "output": output, "interpolation": interpolation }));
                sampler_map.insert(old, samplers.len() - 1);
                samplers.len() - 1
            }
        };
        channels.push(json!({ "sampler": new_sampler, "target": { "node": node, "path": path } }));
        report.channels += 1;
    }
    if channels.is_empty() {
        return Err(if report.dropped_blend_shapes > 0 {
            "the clip only animates blend shapes, which a skeleton-only clip file can't hold".to_string()
        } else {
            "the clip animates no nodes".to_string()
        });
    }
    let mut out = json!({
        "asset": { "version": "2.0", "generator": "BevyEngineEditor clip extract" },
        "scenes": scenes,
        "nodes": nodes,
        "bufferViews": bin.views,
        "accessors": bin.accessors,
        "animations": [{ "name": new_name, "channels": channels, "samplers": samplers }],
    });
    out["scene"] = json!(index(doc, "scene").unwrap_or(0));
    let glb = glb_writer::frame_glb(out, bin.bin)?;
    Ok((glb, report))
}

// ---------------------------------------------------------------------------
// Materials and textures as files
// ---------------------------------------------------------------------------

/// A file name for `name`: characters files can't have become `_`.
fn file_safe(name: &str, fallback: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() { fallback.to_string() } else { trimmed.to_string() }
}

/// `<stem><suffix>` in `dir`, or Unity's numbered name when taken
/// (`idle 1.anim.glb`). `reuse`: an existing file that may be used as it is.
fn free_file(dir: &Path, stem: &str, suffix: &str, reuse: impl Fn(&Path) -> bool) -> PathBuf {
    let mut candidate = dir.join(format!("{stem}{suffix}"));
    let mut n = 1;
    while candidate.exists() && !reuse(&candidate) {
        candidate = dir.join(format!("{stem} {n}{suffix}"));
        n += 1;
    }
    candidate
}

fn relative(assets: &Path, path: &Path) -> String {
    path.strip_prefix(assets).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// The folder a model is in (relative to assets/, "" for assets/ itself).
pub fn model_folder(model: &str) -> String {
    model.replace('\\', "/").rsplit_once('/').map_or(String::new(), |(dir, _)| dir.to_string())
}

/// Unity's default extract folders: `<model folder>/Materials`, `<model folder>/Textures`.
pub fn default_folder(model: &str, kind: SubAssetKind) -> String {
    let leaf = if kind == SubAssetKind::Texture { "Textures" } else { "Materials" };
    match model_folder(model).as_str() {
        "" => leaf.to_string(),
        dir => format!("{dir}/{leaf}"),
    }
}

/// A folder the user typed (relative to assets/), checked to stay inside.
fn clean_folder(folder: &str) -> Result<String, String> {
    let f = folder.trim().replace('\\', "/").trim_matches('/').to_string();
    if f.contains(':') || f.split('/').any(|p| p == "..") {
        return Err(format!("'{folder}' is not a folder inside assets/"));
    }
    Ok(f)
}

fn extension_for(mime: &str, bytes: &[u8]) -> Result<&'static str, String> {
    match mime {
        "image/png" => Ok("png"),
        "image/jpeg" | "image/jpg" => Ok("jpg"),
        "image/webp" => Ok("webp"),
        "image/ktx2" => Ok("ktx2"),
        _ if bytes.starts_with(&[0x89, b'P', b'N', b'G']) => Ok("png"),
        _ if bytes.starts_with(&[0xFF, 0xD8]) => Ok("jpg"),
        other => Err(format!("an embedded image of an unknown type '{other}'")),
    }
}

/// Write embedded images into `folder` (relative to assets/): each one, or
/// only `only`. A file with the same name and the same bytes is reused.
/// Returns (image index, texture name, file relative to assets/).
pub fn write_textures(assets: &Path, data: &ModelData, folder: &str, only: Option<usize>) -> Result<Vec<(usize, String, String)>, String> {
    let folder = clean_folder(folder)?;
    let dir = assets.join(&folder);
    let mut out = Vec::new();
    for (i, name) in texture_names(&data.doc) {
        if only.is_some_and(|o| o != i) {
            continue;
        }
        let (bytes, mime) = data.image_bytes(i)?;
        let ext = extension_for(&mime, &bytes)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        let path = free_file(&dir, &file_safe(&name, "Texture"), &format!(".{ext}"), |p| std::fs::read(p).is_ok_and(|b| b == bytes));
        if !path.exists() {
            std::fs::write(&path, &bytes).map_err(|e| format!("can't write {}: {e}", path.display()))?;
        }
        out.push((i, name, relative(assets, &path)));
    }
    Ok(out)
}

fn factor(v: Option<&Value>, i: usize, default: f32) -> f32 {
    v.and_then(|v| v.get(i)).and_then(Value::as_f64).map_or(default, |f| f as f32)
}

/// Material `i` as the project's material format. `texture_file` gives the
/// file (relative to assets/) of a texture index, if it has one. The format
/// has a base color texture only; an alpha mask becomes blending.
pub fn material_spec(doc: &Value, i: usize, texture_file: impl Fn(usize) -> Option<String>) -> MaterialSpec {
    let Some(m) = array(doc, "materials").get(i) else { return MaterialSpec::default() };
    let pbr = m.get("pbrMetallicRoughness");
    let color = pbr.and_then(|p| p.get("baseColorFactor"));
    let base = LinearRgba::new(factor(color, 0, 1.0), factor(color, 1, 1.0), factor(color, 2, 1.0), factor(color, 3, 1.0));
    let emissive = m.get("emissiveFactor");
    let emissive = LinearRgba::new(factor(emissive, 0, 0.0), factor(emissive, 1, 0.0), factor(emissive, 2, 0.0), 1.0);
    let extensions = m.get("extensions");
    let strength = extensions
        .and_then(|e| e.get("KHR_materials_emissive_strength"))
        .and_then(|e| e.get("emissiveStrength"))
        .and_then(Value::as_f64)
        .map_or(1.0, |s| s as f32);
    let scalar = |key: &str| pbr.and_then(|p| p.get(key)).and_then(Value::as_f64).map_or(1.0, |f| f as f32);
    let alpha = m.get("alphaMode").and_then(Value::as_str).unwrap_or("OPAQUE");
    MaterialSpec {
        base_color: Color::Srgba(base.into()),
        metallic: scalar("metallicFactor"),
        roughness: scalar("roughnessFactor"),
        emissive: if emissive == LinearRgba::new(0.0, 0.0, 0.0, 1.0) { Color::BLACK } else { Color::Srgba(emissive.into()) },
        emissive_strength: strength,
        texture: pbr.and_then(|p| p.get("baseColorTexture")).and_then(|t| index(t, "index")).and_then(texture_file).unwrap_or_default(),
        unlit: extensions.is_some_and(|e| e.get("KHR_materials_unlit").is_some()),
        double_sided: m.get("doubleSided").and_then(Value::as_bool).unwrap_or(false),
        transparent: alpha == "BLEND" || alpha == "MASK",
    }
}

/// `rel` with `.` and `..` resolved (None when it leaves its root).
fn resolve_relative(rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for p in rel.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

/// Write materials into `folder` as `.material.ron` files: each one, or only
/// material `only`. Their embedded base color textures go to
/// `textures_folder` (a file with the same bytes is reused); a texture that
/// is a file next to the model is named as it is. `keep`: a material whose
/// slot the remap already maps to an existing file keeps that file (Extract
/// run again). Returns (slot, file relative to assets/).
pub fn write_materials(
    assets: &Path,
    data: &ModelData,
    model: &str,
    folder: &str,
    textures_folder: &str,
    only: Option<usize>,
    keep: &MaterialRemap,
) -> Result<Vec<(String, String)>, String> {
    let folder = clean_folder(folder)?;
    let dir = assets.join(&folder);
    let doc = &data.doc;
    let model_dir = model_folder(model);
    let mut out = Vec::new();
    for i in 0..array(doc, "materials").len() {
        if only.is_some_and(|o| o != i) {
            continue;
        }
        let slot = material_name(doc, i);
        if let Some(file) = keep.file_for(&slot).filter(|f| assets.join(f).is_file()) {
            out.push((slot, file.to_string()));
            continue;
        }
        // The base color texture: written out when embedded.
        let mut texture_error: Option<String> = None;
        let mut texture_file = |t: usize| -> Option<String> {
            let image = array(doc, "textures").get(t).and_then(|t| index(t, "source"))?;
            let img = array(doc, "images").get(image)?;
            if is_embedded(img) {
                match write_textures(assets, data, textures_folder, Some(image)) {
                    Ok(written) => written.into_iter().next().map(|(_, _, f)| f),
                    Err(e) => {
                        texture_error = Some(e);
                        None
                    }
                }
            } else {
                let uri = img.get("uri").and_then(Value::as_str)?.replace("%20", " ");
                let joined = if model_dir.is_empty() { uri } else { format!("{model_dir}/{uri}") };
                resolve_relative(&joined)
            }
        };
        let base_texture = array(doc, "materials")[i]
            .get("pbrMetallicRoughness")
            .and_then(|p| p.get("baseColorTexture"))
            .and_then(|t| index(t, "index"))
            .and_then(&mut texture_file);
        if let Some(e) = texture_error {
            return Err(e);
        }
        let mut spec = material_spec(doc, i, |_| None);
        spec.texture = base_texture.unwrap_or_default();
        std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        let path = free_file(&dir, &file_safe(&slot, "Material"), ".material.ron", |_| false);
        std::fs::write(&path, material_to_ron(&spec)).map_err(|e| format!("can't write {}: {e}", path.display()))?;
        out.push((slot, relative(assets, &path)));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// The editor: listing (cached), duplicate, extract, remap
// ---------------------------------------------------------------------------

/// Sub-assets and remaps per model (as the user sees it), until a change drops them.
#[derive(Resource, Default)]
pub struct SubAssetCache {
    lists: HashMap<String, Vec<SubAsset>>,
    remaps: HashMap<String, MaterialRemap>,
}

/// Drop every cached listing and remap (`model_import::info::forget`: the
/// file watcher reported a model or sidecar, Apply, Reimport).
pub fn forget(world: &mut World) {
    if let Some(mut cache) = world.get_resource_mut::<SubAssetCache>() {
        cache.lists.clear();
        cache.remaps.clear();
    }
}

/// The model path as the user sees it (an FBX's generated GLB names its FBX).
fn source_model(world: &World, model: &str) -> String {
    crate::rig_ops::source_path(world, model)
}

/// The sub-assets of the model at `model_rel` (relative to assets/), in
/// Unity's order. Cheap: read once from the glTF JSON, then cached. Empty
/// when the model can't be read (or an FBX was never imported).
pub fn sub_assets(world: &mut World, model_rel: &str) -> Vec<SubAsset> {
    let model = source_model(world, model_rel);
    if let Some(list) = world.get_resource::<SubAssetCache>().and_then(|c| c.lists.get(&model)) {
        return list.clone();
    }
    let facts = info::facts(world, &model);
    let list = match (facts.loads, crate::project_ops::assets_dir(world)) {
        (Some(file), Ok(assets)) => info::read_model_json(&assets.join(file)).map(|doc| list_sub_assets(&model, &doc)).unwrap_or_default(),
        _ => Vec::new(),
    };
    world.get_resource_or_insert_with(SubAssetCache::default).lists.insert(model, list.clone());
    list
}

/// The material remap of a model (cached; empty when it has none).
pub fn remap(world: &mut World, model_rel: &str) -> MaterialRemap {
    let model = source_model(world, model_rel);
    if let Some(r) = world.get_resource::<SubAssetCache>().and_then(|c| c.remaps.get(&model)) {
        return r.clone();
    }
    let r = crate::project_ops::assets_dir(world).ok().and_then(|a| model_materials::read_remap(&a, &model).ok()).unwrap_or_default();
    world.get_resource_or_insert_with(SubAssetCache::default).remaps.insert(model, r.clone());
    r
}

/// The model's file with its buffers (an FBX's generated GLB).
fn load(world: &mut World, model: &str) -> Result<(PathBuf, ModelData), String> {
    let assets = crate::project_ops::assets_dir(world)?;
    let facts = info::facts(world, model);
    let file = facts.loads.ok_or_else(|| format!("{model} has not been imported yet (Reimport it)"))?;
    let data = load_model_data(&assets.join(&file))?;
    Ok((assets, data))
}

fn find(doc: &Value, kind: SubAssetKind, name: &str) -> Option<usize> {
    match kind {
        SubAssetKind::Clip => (0..array(doc, "animations").len()).find(|&i| clip_name(doc, i) == name),
        SubAssetKind::Material => (0..array(doc, "materials").len()).find(|&i| material_name(doc, i) == name),
        SubAssetKind::Mesh => (0..array(doc, "meshes").len()).find(|&i| mesh_name(doc, i) == name),
        SubAssetKind::Texture => texture_names(doc).into_iter().find(|(_, n)| n == name).map(|(i, _)| i),
        SubAssetKind::Skeleton => skeleton_roots(doc).into_iter().find(|&i| node_name(doc, i) == name),
    }
}

/// Unity's Duplicate of a sub-asset: a new standalone file made from it (a
/// clip `.anim.glb`, a `.material.ron`, an image) next to the model.
/// Returns the new file, relative to assets/.
pub fn duplicate(world: &mut World, sub: &SubAsset) -> Result<String, String> {
    let model = source_model(world, &sub.model);
    match sub.kind {
        SubAssetKind::Mesh => return Err("meshes can't be extracted yet: use the model itself".into()),
        SubAssetKind::Skeleton => return Err("the skeleton can't be extracted yet: it is part of the model".into()),
        _ => {}
    }
    let (assets, data) = load(world, &model)?;
    let index = find(&data.doc, sub.kind, &sub.name).ok_or_else(|| format!("{model} has no {} '{}'", sub.kind.label().to_lowercase(), sub.name))?;
    let folder = model_folder(&model);
    let dir = assets.join(&folder);
    let result = match sub.kind {
        SubAssetKind::Clip => {
            let short = sub.name.rsplit('|').next().unwrap_or(&sub.name);
            let path = free_file(&dir, &file_safe(short, "clip"), ".anim.glb", |_| false);
            let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let clip = file_name.strip_suffix(".anim.glb").unwrap_or(&file_name).to_string();
            let (glb, copy) = clip_glb(&data, index, &clip)?;
            std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
            std::fs::write(&path, glb).map_err(|e| format!("can't write {}: {e}", path.display()))?;
            let rel = relative(&assets, &path);
            // The model's rig settings and the clip's Loop Time go along.
            let rig = assets.join(retarget::rig_file_of(&model));
            if rig.is_file()
                && let Err(e) = std::fs::copy(&rig, assets.join(retarget::rig_file_of(&rel)))
            {
                warn!("{model}'s rig settings were not copied to {rel}: {e}");
            }
            if model_import::clip_loops(&assets, &model, &sub.name) == Some(true) {
                let mut settings = model_import::ImportSettings::defaults_for(&rel);
                settings.set_clip_loops(&clip, true);
                model_import::apply_settings(world, &rel, settings);
            }
            let dropped = if copy.dropped_blend_shapes > 0 {
                format!(" ({} blend shape curves left out: the file has no meshes)", copy.dropped_blend_shapes)
            } else {
                String::new()
            };
            set_status(world, format!("Duplicated {model}#{} as {rel}{dropped}", sub.name));
            rel
        }
        SubAssetKind::Material => {
            let written = write_materials(&assets, &data, &model, &folder, &default_folder(&model, SubAssetKind::Texture), Some(index), &MaterialRemap::default())?;
            let rel = written.into_iter().next().map(|(_, f)| f).ok_or("nothing was written")?;
            set_status(world, format!("Duplicated the material {} of {model} as {rel}", sub.name));
            rel
        }
        SubAssetKind::Texture => {
            let (bytes, mime) = data.image_bytes(index)?;
            let ext = extension_for(&mime, &bytes)?;
            let path = free_file(&dir, &file_safe(&sub.name, "Texture"), &format!(".{ext}"), |_| false);
            std::fs::write(&path, &bytes).map_err(|e| format!("can't write {}: {e}", path.display()))?;
            let rel = relative(&assets, &path);
            set_status(world, format!("Duplicated the texture {} of {model} as {rel}", sub.name));
            rel
        }
        SubAssetKind::Mesh | SubAssetKind::Skeleton => unreachable!("refused above"),
    };
    Ok(result)
}

/// Save a model's remap and make the spawned models use it.
fn save_remap(world: &mut World, model: &str, remap: &MaterialRemap) -> Result<(), String> {
    let assets = crate::project_ops::assets_dir(world)?;
    model_materials::write_remap(&assets, model, remap)?;
    if let Some(mut cache) = world.get_resource_mut::<SubAssetCache>() {
        cache.remaps.remove(model);
    }
    model_materials::remap_changed(world, model);
    Ok(())
}

/// Unity's Extract Materials...: every material of the model into `folder`
/// (default `<model folder>/Materials`), and the slots remapped to the
/// files. Returns (slot, file).
pub fn extract_materials(world: &mut World, model_rel: &str, folder: Option<&str>) -> Result<Vec<(String, String)>, String> {
    let model = source_model(world, model_rel);
    let folder = folder.map(str::to_string).filter(|f| !f.trim().is_empty()).unwrap_or_else(|| default_folder(&model, SubAssetKind::Material));
    let (assets, data) = load(world, &model)?;
    let mut remap = remap(world, &model);
    let written = write_materials(&assets, &data, &model, &folder, &default_folder(&model, SubAssetKind::Texture), None, &remap)?;
    if written.is_empty() {
        return Err(format!("{model} has no materials"));
    }
    for (slot, file) in &written {
        remap.materials.insert(slot.clone(), file.clone());
    }
    save_remap(world, &model, &remap)?;
    set_status(world, format!("Extracted {} material(s) of {model} into {folder}", written.len()));
    Ok(written)
}

/// Unity's Extract Textures...: every embedded texture of the model into
/// `folder` (default `<model folder>/Textures`). Returns (texture, file).
pub fn extract_textures(world: &mut World, model_rel: &str, folder: Option<&str>) -> Result<Vec<(String, String)>, String> {
    let model = source_model(world, model_rel);
    let folder = folder.map(str::to_string).filter(|f| !f.trim().is_empty()).unwrap_or_else(|| default_folder(&model, SubAssetKind::Texture));
    let (assets, data) = load(world, &model)?;
    let written = write_textures(&assets, &data, &folder, None)?;
    if written.is_empty() {
        return Err(format!("{model} has no embedded textures"));
    }
    set_status(world, format!("Extracted {} texture(s) of {model} into {folder}", written.len()));
    Ok(written.into_iter().map(|(_, name, file)| (name, file)).collect())
}

/// Remap one material slot to a material file (None: back to the model's
/// own material, Unity's "Remove remap").
pub fn set_remap(world: &mut World, model_rel: &str, slot: &str, file: Option<String>) -> Result<(), String> {
    let model = source_model(world, model_rel);
    let mut remap = remap(world, &model);
    match file.map(|f| f.trim().replace('\\', "/")).filter(|f| !f.is_empty()) {
        Some(f) => {
            if !editor_runtime::material_asset::is_material_file(&f) {
                return Err(format!("{f} is not a material file (.material.ron)"));
            }
            remap.materials.insert(slot.to_string(), f.clone());
            save_remap(world, &model, &remap)?;
            set_status(world, format!("{model}: {slot} uses {f}"));
        }
        None => {
            remap.materials.remove(slot);
            save_remap(world, &model, &remap)?;
            set_status(world, format!("{model}: {slot} uses the model's own material again"));
        }
    }
    Ok(())
}

/// The file watcher's report: a remap file changed outside the Materials
/// tab, so the spawned models apply it again.
pub fn files_changed(world: &mut World, changed: &[PathBuf]) {
    let Ok(assets) = crate::project_ops::assets_dir(world) else { return };
    for path in changed {
        let Ok(rel) = path.strip_prefix(&assets) else { continue };
        if let Some(model) = model_materials::model_of_remap_file(&rel.to_string_lossy()) {
            if let Some(mut cache) = world.get_resource_mut::<SubAssetCache>() {
                cache.remaps.remove(&model);
            }
            model_materials::remap_changed(world, &model);
        }
    }
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

fn param<'a>(params: &'a Option<Value>, key: &str) -> Result<&'a str, String> {
    params.as_ref().and_then(|p| p.get(key)).and_then(Value::as_str).ok_or_else(|| format!("missing '{key}'"))
}

fn optional<'a>(params: &'a Option<Value>, key: &str) -> Option<&'a str> {
    params.as_ref().and_then(|p| p.get(key)).and_then(Value::as_str)
}

/// `editor.model_sub_assets {path}`.
pub fn m_model_sub_assets(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let model = source_model(world, param(&params, "path")?);
    let facts = info::facts(world, &model);
    if let Err(e) = &facts.info {
        return Err(format!("{model}: {e}"));
    }
    let list: Vec<Value> = sub_assets(world, &model)
        .into_iter()
        .map(|s| json!({ "kind": s.kind.label(), "name": s.name, "clip_ref": s.clip_ref() }))
        .collect();
    let remap: BTreeMap<String, String> = remap(world, &model).materials;
    Ok(json!({
        "path": model,
        "sub_assets": list,
        "remap": remap,
        "remap_file": model_materials::remap_file_of(&model),
    }))
}

/// `editor.duplicate_sub_asset {model, kind, name}`.
pub fn m_duplicate_sub_asset(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let model = source_model(world, param(&params, "model")?);
    let kind_text = param(&params, "kind")?;
    let kind = SubAssetKind::parse(kind_text).ok_or_else(|| format!("unknown kind '{kind_text}' (Clip, Material, Texture, Mesh, Skeleton)"))?;
    let sub = SubAsset { model, kind, name: param(&params, "name")?.to_string() };
    let file = duplicate(world, &sub)?;
    // A duplicated clip is named after its file: "models/idle.anim.glb#idle".
    let clip = file.rsplit('/').next().unwrap_or(&file).trim_end_matches(".anim.glb").to_string();
    let clip_ref = (kind == SubAssetKind::Clip).then(|| retarget::clip_ref(&file, &clip));
    Ok(json!({ "file": file, "clip_ref": clip_ref }))
}

/// `editor.extract_materials {path, folder?}`.
pub fn m_extract_materials(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let model = source_model(world, param(&params, "path")?);
    let folder = optional(&params, "folder");
    let written = extract_materials(world, &model, folder)?;
    let folder = folder.map(str::to_string).unwrap_or_else(|| default_folder(&model, SubAssetKind::Material));
    let list: Vec<Value> = written.iter().map(|(slot, file)| json!({ "slot": slot, "file": file })).collect();
    Ok(json!({ "folder": folder, "materials": list, "remap_file": model_materials::remap_file_of(&model) }))
}

/// `editor.extract_textures {path, folder?}`.
pub fn m_extract_textures(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let model = source_model(world, param(&params, "path")?);
    let folder = optional(&params, "folder");
    let written = extract_textures(world, &model, folder)?;
    let folder = folder.map(str::to_string).unwrap_or_else(|| default_folder(&model, SubAssetKind::Texture));
    let list: Vec<Value> = written.iter().map(|(name, file)| json!({ "name": name, "file": file })).collect();
    Ok(json!({ "folder": folder, "textures": list }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fox_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sample_project/assets/models/Fox.glb")
    }

    fn fox() -> ModelData {
        load_model_data(&fox_path()).unwrap()
    }

    /// A fresh assets folder under the system temp folder (removed by the test).
    struct TempAssets(PathBuf);

    impl TempAssets {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let dir = std::env::temp_dir().join(format!("bevy_editor_extract_{tag}_{}_{nanos}", std::process::id()));
            std::fs::create_dir_all(dir.join("models")).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempAssets {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sub_assets_of_a_glb_in_unitys_order() {
        let doc = info::read_model_json(&fox_path()).unwrap();
        let list = list_sub_assets("models/Fox.glb", &doc);
        let shown: Vec<(SubAssetKind, &str)> = list.iter().map(|s| (s.kind, s.name.as_str())).collect();
        assert_eq!(
            shown,
            vec![
                (SubAssetKind::Skeleton, "_rootJoint"),
                (SubAssetKind::Mesh, "fox1"),
                (SubAssetKind::Material, "fox_material"),
                (SubAssetKind::Texture, "fox_material_BaseColor"),
                (SubAssetKind::Clip, "Run"),
                (SubAssetKind::Clip, "Survey"),
                (SubAssetKind::Clip, "Walk"),
            ]
        );
        assert!(list.iter().all(|s| s.model == "models/Fox.glb"));
        let run = list.iter().find(|s| s.name == "Run").unwrap();
        assert_eq!(run.clip_ref().as_deref(), Some("models/Fox.glb#Run"));
        assert_eq!(list[0].clip_ref(), None);
    }

    #[test]
    fn skeleton_root_is_the_armature_of_an_fbx_import() {
        // generated root > Armature > Hips > Spine, a skin of Hips and Spine without `skeleton`.
        let doc = json!({
            "scenes": [{ "nodes": [0] }],
            "nodes": [
                { "name": "creature_wolf", "children": [1, 4] },
                { "name": "Wolf_Rig", "children": [2] },
                { "name": "Hips", "children": [3] },
                { "name": "Spine" },
                { "name": "Wolf_Body", "mesh": 0, "skin": 0 }
            ],
            "meshes": [{ "name": "Wolf_Body", "primitives": [] }],
            "skins": [{ "joints": [3, 2] }]
        });
        assert_eq!(skeleton_roots(&doc), vec![1]);
        // A skin naming its skeleton keeps it.
        let mut named = doc.clone();
        named["skins"][0]["skeleton"] = json!(2);
        assert_eq!(skeleton_roots(&named), vec![2]);
        // Bones right under the model's single top node: the top bone.
        let flat = json!({
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "name": "Armature", "children": [1, 2] }, { "name": "Root" }, { "name": "Body", "mesh": 0, "skin": 0 }],
            "skins": [{ "joints": [1] }]
        });
        assert_eq!(skeleton_roots(&flat), vec![1]);
    }

    #[test]
    fn a_duplicated_clip_keeps_its_keys_and_node_names() {
        let data = fox();
        let doc = &data.doc;
        let walk = (0..array(doc, "animations").len()).find(|&i| clip_name(doc, i) == "Walk").unwrap();
        let (glb, copy) = clip_glb(&data, walk, "Walk").unwrap();
        let back = model_data_from_bytes(&glb, Path::new(".")).unwrap();
        glb_writer::read_glb_json(&glb).unwrap();

        // The same nodes, names, rest transforms and tree; no meshes or skins.
        let names = |d: &Value| (0..array(d, "nodes").len()).map(|i| node_name(d, i)).collect::<Vec<_>>();
        assert_eq!(names(&back.doc), names(doc));
        for (a, b) in array(&back.doc, "nodes").iter().zip(array(doc, "nodes")) {
            for key in ["children", "translation", "rotation", "scale", "matrix"] {
                assert_eq!(a.get(key), b.get(key), "{key}");
            }
            assert!(a.get("mesh").is_none() && a.get("skin").is_none());
        }
        assert!(back.doc.get("meshes").is_none() && back.doc.get("skins").is_none() && back.doc.get("images").is_none());
        assert_eq!(back.doc["scenes"], doc["scenes"]);
        assert_eq!(list_sub_assets("models/Walk.anim.glb", &back.doc).iter().filter(|s| s.kind == SubAssetKind::Clip).count(), 1);

        // Every channel with the same keys, bit for bit.
        let original = &array(doc, "animations")[walk];
        let copied = &array(&back.doc, "animations")[0];
        assert_eq!(copied["name"], json!("Walk"));
        assert_eq!(copy.channels, array(original, "channels").len());
        assert_eq!(array(copied, "channels").len(), copy.channels);
        let keys = |d: &ModelData, anim: &Value, ch: &Value| {
            let s = &array(anim, "samplers")[index(ch, "sampler").unwrap()];
            let input = d.accessor_floats(index(s, "input").unwrap()).unwrap();
            let output = d.accessor_floats(index(s, "output").unwrap()).unwrap();
            let interpolation = s.get("interpolation").and_then(Value::as_str).unwrap_or("LINEAR").to_string();
            (input, output, interpolation)
        };
        for (a, b) in array(copied, "channels").iter().zip(array(original, "channels")) {
            assert_eq!(a["target"], b["target"]);
            let (ka, kb) = (keys(&back, copied, a), keys(&data, original, b));
            assert_eq!(ka.0 .0.iter().map(|f| f.to_bits()).collect::<Vec<_>>(), kb.0 .0.iter().map(|f| f.to_bits()).collect::<Vec<_>>());
            assert_eq!(ka.1 .0.iter().map(|f| f.to_bits()).collect::<Vec<_>>(), kb.1 .0.iter().map(|f| f.to_bits()).collect::<Vec<_>>());
            assert_eq!((ka.0 .1, ka.1 .1, &ka.2), (kb.0 .1, kb.1 .1, &kb.2));
        }
        // Key times carry their bounds (glTF requires them on inputs).
        let s0 = &array(copied, "samplers")[0];
        assert!(back.doc["accessors"][index(s0, "input").unwrap()].get("max").is_some());
    }

    #[test]
    fn normalized_and_sparse_accessors_read_as_floats() {
        // u8 normalized [0, 255], i16 normalized [-32767], a sparse override.
        let bin: Vec<u8> = vec![0, 255, 0, 0, 0x01, 0x80, 0, 0, 1, 0, 0, 0, 0, 0, 0x40, 0x40];
        let data = ModelData {
            doc: json!({
                "buffers": [{ "byteLength": 16 }],
                "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 16 }],
                "accessors": [
                    { "bufferView": 0, "componentType": 5121, "normalized": true, "count": 2, "type": "SCALAR" },
                    { "bufferView": 0, "byteOffset": 4, "componentType": 5122, "normalized": true, "count": 1, "type": "SCALAR" },
                    { "componentType": 5126, "count": 3, "type": "SCALAR",
                      "sparse": { "count": 1, "indices": { "bufferView": 0, "byteOffset": 8, "componentType": 5125 },
                                  "values": { "bufferView": 0, "byteOffset": 12 } } }
                ]
            }),
            buffers: vec![bin],
        };
        assert_eq!(data.accessor_floats(0).unwrap(), (vec![0.0, 1.0], 1));
        assert_eq!(data.accessor_floats(1).unwrap(), (vec![-1.0], 1));
        assert_eq!(data.accessor_floats(2).unwrap(), (vec![0.0, 3.0, 0.0], 1));
        assert!(data.accessor_floats(3).is_err());
    }

    #[test]
    fn base64_data_uris_decode() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("AAEC").unwrap(), vec![0, 1, 2]);
        assert!(base64_decode("a*b").is_err());
    }

    #[test]
    fn material_files_round_trip_with_their_textures() {
        let data = fox();
        let spec = material_spec(&data.doc, 0, |_| Some("models/Textures/fox.png".into()));
        assert_eq!((spec.metallic, spec.roughness), (0.0, 0.58));
        assert_eq!(spec.base_color, Color::Srgba(LinearRgba::WHITE.into()));
        assert_eq!(spec.texture, "models/Textures/fox.png");
        assert!(!spec.transparent && !spec.unlit && !spec.double_sided);
        let back = editor_runtime::material_asset::material_from_ron(&material_to_ron(&spec)).unwrap();
        assert_eq!(back, spec);

        // Written as files: the material and its embedded texture.
        let assets = TempAssets::new("materials");
        let written =
            write_materials(&assets.0, &data, "models/Fox.glb", "models/Materials", "models/Textures", None, &MaterialRemap::default()).unwrap();
        assert_eq!(written, vec![("fox_material".to_string(), "models/Materials/fox_material.material.ron".to_string())]);
        let text = std::fs::read_to_string(assets.0.join("models/Materials/fox_material.material.ron")).unwrap();
        let file_spec = editor_runtime::material_asset::material_from_ron(&text).unwrap();
        assert_eq!(file_spec.texture, "models/Textures/fox_material_BaseColor.png");
        let png = std::fs::read(assets.0.join(&file_spec.texture)).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        assert_eq!(png, data.image_bytes(0).unwrap().0);

        // Again: the same texture bytes are reused, a new material file is numbered...
        let again =
            write_materials(&assets.0, &data, "models/Fox.glb", "models/Materials", "models/Textures", None, &MaterialRemap::default()).unwrap();
        assert_eq!(again[0].1, "models/Materials/fox_material 1.material.ron");
        assert!(!assets.0.join("models/Textures/fox_material_BaseColor 1.png").exists());
        // ...unless the remap already maps the slot to a file (Extract run again).
        let mut remap = MaterialRemap::default();
        remap.materials.insert("fox_material".into(), written[0].1.clone());
        let kept = write_materials(&assets.0, &data, "models/Fox.glb", "models/Materials", "models/Textures", None, &remap).unwrap();
        assert_eq!(kept, written);

        // Extract Textures.
        let textures = write_textures(&assets.0, &data, "models/Textures", None).unwrap();
        assert_eq!(textures, vec![(0, "fox_material_BaseColor".to_string(), "models/Textures/fox_material_BaseColor.png".to_string())]);
        assert!(write_textures(&assets.0, &data, "../outside", None).is_err());
    }

    #[test]
    fn folders_and_names() {
        assert_eq!(default_folder("models/creature_wolf.fbx", SubAssetKind::Material), "models/Materials");
        assert_eq!(default_folder("Fox.glb", SubAssetKind::Texture), "Textures");
        assert_eq!(file_safe("WolfCorrupted_Rig|idle", "clip"), "WolfCorrupted_Rig_idle");
        assert_eq!(file_safe(" .. ", "clip"), "clip");
        assert_eq!(resolve_relative("models/../textures/a.png").as_deref(), Some("textures/a.png"));
        assert_eq!(resolve_relative("../a.png"), None);
        assert_eq!(SubAssetKind::parse("clip"), Some(SubAssetKind::Clip));
        assert_eq!(SubAssetKind::parse("Bone"), None);
    }
}
