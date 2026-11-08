//! What the Inspector shows about a model file without placing it: mesh
//! statistics, material slots and animation clips, read from the glTF JSON
//! (a GLB's JSON chunk, a `.gltf` file, or an FBX's generated GLB), plus the
//! model's saved import settings.
//!
//! Kept per file in [`ModelFactsCache`] and dropped when something says the
//! files changed: the file watcher reports a model, a sidecar or a generated
//! model ([`files_changed`]), or the Inspector applies settings or
//! reimports ([`forget`]).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use serde_json::Value;

use super::{FbxImports, ImportSettings, ImportStatus, is_fbx, is_model_file, is_sidecar};
use crate::state::EditorState;

/// The frame rate frames are counted at when the file does not say (glTF
/// stores seconds only, and a clip with a single key has no spacing to
/// measure). Unity counts glTF clips at 30 fps too.
pub const ASSUMED_FPS: f32 = 30.0;

/// A model's contents, as Unity's model importer lists them.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ModelInfo {
    pub meshes: usize,
    pub vertices: usize,
    pub triangles: usize,
    /// Joints of all skins (each bone once).
    pub bones: usize,
    /// Morph targets, counted per mesh.
    pub blend_shapes: usize,
    pub materials: Vec<MaterialSlot>,
    pub clips: Vec<ClipInfo>,
}

/// One material of the model.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialSlot {
    pub name: String,
    /// Linear RGBA (glTF's baseColorFactor).
    pub base_color: [f32; 4],
    /// The base color texture's image name or file name.
    pub texture: Option<String>,
}

/// One animation clip of the model.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipInfo {
    /// The clip's full name (a Blender take: "Armature|Run").
    pub name: String,
    pub seconds: f32,
    /// The file's frame rate: the FBX's own, or for a glTF the spacing of
    /// its keys (baked clips have one key per frame). None: unknown.
    pub fps: Option<f32>,
}

impl ClipInfo {
    /// The frame rate frames are counted at.
    pub fn frame_rate(&self) -> f32 {
        self.fps.unwrap_or(ASSUMED_FPS)
    }

    /// The clip's last frame (Unity's End): its length in frames.
    pub fn frames(&self) -> u32 {
        (self.seconds * self.frame_rate()).round().max(0.0) as u32
    }
}

fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn index(v: &Value, key: &str) -> Option<usize> {
    v.get(key).and_then(Value::as_u64).map(|i| i as usize)
}

/// Summarize a glTF document (its JSON).
pub fn from_gltf_json(doc: &Value) -> ModelInfo {
    let accessors = array(doc, "accessors");
    let count = |i: Option<usize>| i.and_then(|i| accessors.get(i)).and_then(|a| index(a, "count")).unwrap_or(0);
    let mut info = ModelInfo::default();
    for mesh in array(doc, "meshes") {
        info.meshes += 1;
        let mut targets = 0;
        for prim in array(mesh, "primitives") {
            let vertices = count(prim.get("attributes").and_then(|a| index(a, "POSITION")));
            info.vertices += vertices;
            let corners = match index(prim, "indices") {
                Some(_) => count(index(prim, "indices")),
                None => vertices,
            };
            info.triangles += match index(prim, "mode").unwrap_or(4) {
                4 => corners / 3,
                // Strips and fans.
                5 | 6 => corners.saturating_sub(2),
                _ => 0,
            };
            targets = targets.max(array(prim, "targets").len());
        }
        info.blend_shapes += targets;
    }
    let joints: HashSet<u64> = array(doc, "skins").iter().flat_map(|s| array(s, "joints")).filter_map(Value::as_u64).collect();
    info.bones = joints.len();

    let textures = array(doc, "textures");
    let images = array(doc, "images");
    let image_name = |tex: usize| -> Option<String> {
        let source = textures.get(tex).and_then(|t| index(t, "source"))?;
        let image = images.get(source)?;
        let named = image.get("name").and_then(Value::as_str).filter(|n| !n.is_empty());
        let file = image
            .get("uri")
            .and_then(Value::as_str)
            .filter(|u| !u.starts_with("data:"))
            .map(|u| u.rsplit(['/', '\\']).next().unwrap_or(u).to_string());
        Some(named.map(str::to_string).or(file).unwrap_or_else(|| format!("embedded image {source}")))
    };
    for (i, m) in array(doc, "materials").iter().enumerate() {
        let pbr = m.get("pbrMetallicRoughness");
        let mut base_color = [1.0f32; 4];
        if let Some(c) = pbr.and_then(|p| p.get("baseColorFactor")).and_then(Value::as_array) {
            for (slot, v) in base_color.iter_mut().zip(c) {
                *slot = v.as_f64().unwrap_or(1.0) as f32;
            }
        }
        let texture = pbr.and_then(|p| p.get("baseColorTexture")).and_then(|t| index(t, "index")).and_then(|t| image_name(t));
        let name = m.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map_or_else(|| format!("Material {i}"), str::to_string);
        info.materials.push(MaterialSlot { name, base_color, texture });
    }

    for (i, anim) in array(doc, "animations").iter().enumerate() {
        let mut seconds = 0.0f32;
        let mut rate: Option<f32> = None;
        for sampler in array(anim, "samplers") {
            let Some(input) = index(sampler, "input").and_then(|i| accessors.get(i)) else { continue };
            let bound = |key: &str| input.get(key).and_then(|v| v.get(0)).and_then(Value::as_f64).map(|v| v as f32);
            let (Some(min), Some(max)) = (bound("min"), bound("max")) else { continue };
            seconds = seconds.max(max);
            let keys = index(input, "count").unwrap_or(0);
            if keys >= 2 && max > min {
                let r = (keys - 1) as f32 / (max - min);
                rate = Some(rate.map_or(r, |old: f32| old.max(r)));
            }
        }
        let name = anim.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map_or_else(|| format!("Animation {i}"), str::to_string);
        info.clips.push(ClipInfo { name, seconds, fps: rate.and_then(round_fps) });
    }
    info
}

/// A measured key rate as a frame rate: whole numbers stay whole (29.9997 →
/// 30); out of any sensible range is unknown.
fn round_fps(rate: f32) -> Option<f32> {
    if !rate.is_finite() || !(1.0..=240.0).contains(&rate) {
        return None;
    }
    let whole = rate.round();
    Some(if (rate - whole).abs() < 0.02 { whole } else { (rate * 100.0).round() / 100.0 })
}

/// The JSON of a `.glb` (only its header and JSON chunk are read) or `.gltf` file.
pub fn read_model_json(path: &Path) -> Result<Value, String> {
    let shown = path.display();
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gltf")) {
        let text = std::fs::read_to_string(path).map_err(|e| format!("can't read {shown}: {e}"))?;
        return serde_json::from_str(&text).map_err(|e| format!("{shown} is not valid glTF JSON: {e}"));
    }
    let mut file = std::fs::File::open(path).map_err(|e| format!("can't read {shown}: {e}"))?;
    let mut header = [0u8; 20];
    file.read_exact(&mut header).map_err(|_| format!("{shown} is not a GLB file (too short)"))?;
    let u32_at = |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]) as usize;
    if &header[0..4] != b"glTF" || u32_at(4) != 2 || &header[16..20] != b"JSON" {
        return Err(format!("{shown} is not a GLB 2.0 file"));
    }
    let json_len = u32_at(12);
    if json_len > u32_at(8) {
        return Err(format!("{shown} is a broken GLB file"));
    }
    let mut json = vec![0u8; json_len];
    file.read_exact(&mut json).map_err(|_| format!("{shown} is a truncated GLB file"))?;
    serde_json::from_slice(&json).map_err(|e| format!("{shown} has broken glTF JSON: {e}"))
}

/// What the Inspector knows about one model file.
#[derive(Clone, Debug)]
pub struct ModelFacts {
    /// Its contents (Err: not imported yet, or the file can't be read).
    pub info: Result<ModelInfo, String>,
    /// The saved settings: the sidecar's, or the defaults when there is none.
    pub saved: ImportSettings,
    /// The model has a sidecar (a GLB / glTF gets one on its first Apply).
    pub has_sidecar: bool,
    /// The sidecar could not be read (Apply would replace it).
    pub settings_error: Option<String>,
    /// The file the preview loads: the model itself, or an FBX's generated
    /// GLB (None: the FBX was never imported).
    pub loads: Option<String>,
}

/// Facts per model file (relative to assets/), until a change drops them.
#[derive(Resource, Default)]
pub struct ModelFactsCache(HashMap<String, ModelFacts>);

/// The facts of the model at `rel`, read once and then kept.
pub fn facts(world: &mut World, rel: &str) -> ModelFacts {
    if let Some(f) = world.get_resource::<ModelFactsCache>().and_then(|c| c.0.get(rel)) {
        return f.clone();
    }
    let f = compute(world, rel);
    world.get_resource_or_insert_with(ModelFactsCache::default).0.insert(rel.to_string(), f.clone());
    f
}

fn compute(world: &World, rel: &str) -> ModelFacts {
    let Some(assets) = world.resource::<EditorState>().mode.assets_dir() else {
        let error = "model import settings need a project (bevy-editor --project)".to_string();
        return ModelFacts { info: Err(error), saved: ImportSettings::defaults_for(rel), has_sidecar: false, settings_error: None, loads: None };
    };
    let (saved, has_sidecar, settings_error) = match super::saved_settings(&assets, rel) {
        Ok(Some(s)) => (s, true, None),
        Ok(None) => (ImportSettings::defaults_for(rel), false, None),
        Err(e) => (ImportSettings::defaults_for(rel), true, Some(e)),
    };
    let loads = if is_fbx(rel) {
        super::generated_for(&assets, rel).filter(|g| assets.join(g).is_file())
    } else {
        Some(rel.to_string())
    };
    let info = match &loads {
        None => Err("Not imported yet: press Reimport (or add it to the scene).".to_string()),
        Some(file) => read_model_json(&assets.join(file)).map(|doc| {
            let mut info = from_gltf_json(&doc);
            // An FBX knows its frame rate; the keys of its baked clips may be thinned out.
            let fbx_fps = match world.get_resource::<FbxImports>().and_then(|i| i.status.get(rel)) {
                Some(ImportStatus::Ready { report, .. }) => report.fps.map(|f| f as f32),
                _ => None,
            };
            if let Some(fps) = fbx_fps {
                for clip in &mut info.clips {
                    clip.fps = Some(fps);
                }
            }
            info
        }),
    };
    ModelFacts { info, saved, has_sidecar, settings_error, loads }
}

/// Drop every model's facts (Apply, Reimport).
pub fn forget(world: &mut World) {
    if let Some(mut cache) = world.get_resource_mut::<ModelFactsCache>() {
        cache.0.clear();
    }
    // The sub-asset listings (and material remaps) read the same files.
    crate::model_extract::forget(world);
}

/// The file watcher's report: a changed model file, sidecar or generated
/// model drops the cached facts.
pub fn files_changed(world: &mut World, changed: &[PathBuf]) {
    let touches_models = changed.iter().any(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        is_model_file(&name) || is_sidecar(&name) || editor_runtime::model_materials::is_remap_file(&name)
    });
    if touches_models {
        forget(world);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Two meshes (one indexed, one not, one with 2 morph targets), a skin of
    /// 3 joints (one listed twice across skins), a textured and a plain
    /// material, and two clips: one baked at 30 fps, one with a single key.
    fn doc() -> Value {
        json!({
            "accessors": [
                { "count": 4 },                                   // 0 positions
                { "count": 6 },                                   // 1 indices
                { "count": 9 },                                   // 2 positions
                { "count": 46, "min": [0.0], "max": [1.5] },      // 3 bite: 45 frames at 30 fps
                { "count": 1, "min": [0.0], "max": [0.0] },       // 4 a pose
                { "count": 25, "min": [0.0], "max": [1.0] }       // 5 a thinned curve
            ],
            "meshes": [
                { "primitives": [{ "attributes": { "POSITION": 0 }, "indices": 1 }] },
                { "primitives": [{ "attributes": { "POSITION": 2 }, "targets": [{}, {}] }] }
            ],
            "skins": [{ "joints": [1, 2, 3] }, { "joints": [3] }],
            "textures": [{ "source": 0 }, { "source": 1 }],
            "images": [{ "uri": "textures/wolf_albedo.png" }, { "bufferView": 0, "mimeType": "image/png" }],
            "materials": [
                { "name": "Fur", "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.25, 1.0, 1.0], "baseColorTexture": { "index": 0 } } },
                { "pbrMetallicRoughness": { "baseColorTexture": { "index": 1 } } },
                {}
            ],
            "animations": [
                { "name": "WolfCorrupted_Rig|bite", "samplers": [{ "input": 3 }, { "input": 5 }] },
                { "samplers": [{ "input": 4 }] }
            ]
        })
    }

    #[test]
    fn stats_materials_and_clips_from_gltf_json() {
        let info = from_gltf_json(&doc());
        assert_eq!((info.meshes, info.vertices, info.triangles), (2, 13, 2 + 3));
        assert_eq!(info.bones, 3);
        assert_eq!(info.blend_shapes, 2);
        assert_eq!(info.materials.len(), 3);
        assert_eq!(info.materials[0].name, "Fur");
        assert_eq!(info.materials[0].base_color, [0.5, 0.25, 1.0, 1.0]);
        assert_eq!(info.materials[0].texture.as_deref(), Some("wolf_albedo.png"));
        assert_eq!(info.materials[1].texture.as_deref(), Some("embedded image 1"));
        assert_eq!((info.materials[2].name.as_str(), info.materials[2].texture.as_ref()), ("Material 2", None));
        let bite = &info.clips[0];
        assert_eq!(bite.name, "WolfCorrupted_Rig|bite", "take names stay whole");
        assert_eq!((bite.seconds, bite.fps), (1.5, Some(30.0)), "the densest curve gives the frame rate");
        assert_eq!(bite.frames(), 45);
        let pose = &info.clips[1];
        assert_eq!((pose.name.as_str(), pose.fps, pose.frame_rate()), ("Animation 1", None, ASSUMED_FPS));
    }

    #[test]
    fn frame_rates_round_to_whole_numbers() {
        assert_eq!(round_fps(29.9997), Some(30.0));
        assert_eq!(round_fps(23.976), Some(23.98));
        assert_eq!(round_fps(0.5), None);
        assert_eq!(round_fps(f32::INFINITY), None);
    }

    #[test]
    fn reads_the_json_of_glb_and_gltf_files() {
        let dir = std::env::temp_dir().join(format!("bevy_editor_model_info_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut json = serde_json::to_vec(&doc()).unwrap();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let bin = [0u8; 8];
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        std::fs::write(dir.join("wolf.glb"), &glb).unwrap();
        std::fs::write(dir.join("wolf.gltf"), serde_json::to_string(&doc()).unwrap()).unwrap();
        std::fs::write(dir.join("broken.glb"), b"glTF").unwrap();
        let from_glb = from_gltf_json(&read_model_json(&dir.join("wolf.glb")).unwrap());
        let from_gltf = from_gltf_json(&read_model_json(&dir.join("wolf.gltf")).unwrap());
        assert_eq!(from_glb, from_gltf);
        assert_eq!(from_glb.clips.len(), 2);
        assert!(read_model_json(&dir.join("broken.glb")).is_err());
        assert!(read_model_json(&dir.join("missing.glb")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
