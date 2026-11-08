//! Model material remapping, like Unity's model importer after Extract
//! Materials: a model's material slots use material files
//! (`*.material.ron`) instead of the materials embedded in the model, so
//! the materials can be edited and shared, and editing such a file changes
//! every object showing the model, in the editor and in the built game.
//!
//! The remap is stored in `<model>.materials.ron` next to the model (the
//! model path as the user sees it: `models/wolf.fbx.materials.ron`,
//! `models/Fox.glb.materials.ron`), written by the editor's Materials tab
//! (Extract Materials, an object field per slot) and shipped with builds,
//! the way `<model>.rig.ron` is ([`crate::retarget`]). A slot is named as the
//! model names its material (glTF's material name, else `"Material <n>"`).
//!
//! **When it is applied.** Bevy says a model's scene has spawned with
//! `WorldInstanceReady` ([`on_instance_ready`]); its mesh entities carry
//! `GltfMaterialName` (and a material handle labelled `Material<n>/std`),
//! so each one whose slot is remapped gets the file's shared
//! `StandardMaterial` ([`SharedMaterialCache::material_for`]) and remembers
//! the embedded one ([`RemappedMaterial`]). When the editor changes a remap
//! it calls [`remap_changed`], which applies the new one to the spawned
//! models (a slot no longer remapped gets its embedded material back).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use bevy::gltf::GltfMaterialName;
use bevy::prelude::*;
use bevy::world_serialization::{WorldAssetRoot, WorldInstanceReady};
use serde::{Deserialize, Serialize};

use crate::material_asset::{MaterialAsset, SharedMaterialCache};
use crate::retarget::{ModelAssetsDir, instance_model_file, is_model_path, model_source};

/// Remap files end with this, after the model's own file name.
pub const REMAP_SUFFIX: &str = ".materials.ron";

fn normalize(path: &str) -> String {
    path.trim().replace('\\', "/").trim_start_matches("./").to_string()
}

/// `models/wolf.fbx` -> `models/wolf.fbx.materials.ron`.
pub fn remap_file_of(model: &str) -> String {
    format!("{}{REMAP_SUFFIX}", normalize(model))
}

pub fn is_remap_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(REMAP_SUFFIX)
}

/// The model a remap file belongs to (`models/wolf.fbx.materials.ron` ->
/// `models/wolf.fbx`); None for any other file.
pub fn model_of_remap_file(path: &str) -> Option<String> {
    let path = normalize(path);
    if !is_remap_file(&path) {
        return None;
    }
    let model = &path[..path.len() - REMAP_SUFFIX.len()];
    is_model_path(model).then(|| model.to_string())
}

/// The slot name of an unnamed material (its number in the model), as the
/// editor lists it.
pub fn unnamed_slot(index: usize) -> String {
    format!("Material {index}")
}

/// What `<model>.materials.ron` holds.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct MaterialRemap {
    /// Material slot name -> material file (relative to assets/).
    pub materials: BTreeMap<String, String>,
}

impl MaterialRemap {
    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    /// The file slot `slot` uses (None: the model's own material).
    pub fn file_for(&self, slot: &str) -> Option<&str> {
        self.materials.get(slot).map(String::as_str).filter(|f| !f.trim().is_empty())
    }
}

/// The remap of `model` (path relative to assets/ as the user sees it). No
/// file: nothing is remapped.
pub fn read_remap(assets: &Path, model: &str) -> Result<MaterialRemap, String> {
    let file = remap_file_of(model);
    match std::fs::read_to_string(assets.join(&file)) {
        Ok(text) => MaterialRemap::from_ron(&text).map_err(|e| format!("{file} is not a valid material remap: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(MaterialRemap::default()),
        Err(e) => Err(format!("can't read {file}: {e}")),
    }
}

/// Save the remap of `model` (the editor's Materials tab). Call
/// [`remap_changed`] afterwards so spawned models use it.
pub fn write_remap(assets: &Path, model: &str, remap: &MaterialRemap) -> Result<(), String> {
    let path = assets.join(remap_file_of(model));
    std::fs::write(&path, remap.to_ron()).map_err(|e| format!("can't write {}: {e}", path.display()))
}

/// Remaps read so far, by model (as the user sees it). The editor drops one
/// through [`remap_changed`]; a built game never changes them.
#[derive(Resource, Default)]
pub struct MaterialRemapCache(HashMap<String, MaterialRemap>);

/// On a mesh entity of a model whose slot is remapped: the material the model
/// itself has, put back when the remap goes.
#[derive(Component, Clone, Debug)]
pub struct RemappedMaterial {
    pub original: Handle<StandardMaterial>,
}

/// The material slot index in a glTF material handle's label
/// (`Material3/std`, `Material3 (inverted)/std`); None for the default
/// material or another asset.
pub fn slot_index_of_label(label: &str) -> Option<usize> {
    let label = label.strip_suffix("/std").unwrap_or(label);
    let label = label.strip_suffix(" (inverted)").unwrap_or(label);
    label.strip_prefix("Material")?.parse().ok()
}

/// The slot a mesh entity's material belongs to: its `GltfMaterialName`,
/// else the number in its embedded material's label.
fn slot_name(name: Option<&GltfMaterialName>, embedded: &Handle<StandardMaterial>) -> Option<String> {
    if let Some(n) = name.map(|n| n.0.trim()).filter(|n| !n.is_empty()) {
        return Some(n.to_string());
    }
    let label = embedded.path()?.label()?;
    slot_index_of_label(label).map(unnamed_slot)
}

fn descendants(world: &World, root: Entity) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack: Vec<Entity> = world.get::<Children>(root).map(|c| c.to_vec()).unwrap_or_default();
    while let Some(e) = stack.pop() {
        out.push(e);
        if let Some(c) = world.get::<Children>(e) {
            stack.extend(c.iter());
        }
    }
    out
}

/// The remap of the model a spawned instance shows, and that model (as the
/// user sees it). None: not a model, or no assets folder known.
fn remap_for_instance(world: &mut World, root: Entity) -> Option<(String, MaterialRemap)> {
    let file = instance_model_file(world, root)?;
    if !is_model_path(&file) {
        return None;
    }
    let assets = world.get_resource::<ModelAssetsDir>()?.0.clone();
    let model = model_source(Some(&assets), &file);
    world.init_resource::<MaterialRemapCache>();
    if let Some(r) = world.resource::<MaterialRemapCache>().0.get(&model) {
        return Some((model, r.clone()));
    }
    let remap = read_remap(&assets, &model).unwrap_or_else(|e| {
        warn!("{e}");
        MaterialRemap::default()
    });
    world.resource_mut::<MaterialRemapCache>().0.insert(model.clone(), remap.clone());
    Some((model, remap))
}

/// Make the spawned model under `root` use its remap: remapped slots get
/// their file's shared material, the others their own.
pub fn apply_remap(world: &mut World, root: Entity) {
    if world.get_entity(root).is_err() {
        return;
    }
    let Some((_, remap)) = remap_for_instance(world, root) else { return };
    let mut changes: Vec<(Entity, Option<String>, Handle<StandardMaterial>)> = Vec::new();
    for e in descendants(world, root) {
        let Some(current) = world.get::<MeshMaterial3d<StandardMaterial>>(e) else { continue };
        let remapped = world.get::<RemappedMaterial>(e);
        let embedded = remapped.map_or_else(|| current.0.clone(), |r| r.original.clone());
        let Some(slot) = slot_name(world.get::<GltfMaterialName>(e), &embedded) else { continue };
        let wanted = remap.file_for(&slot).map(str::to_string);
        if wanted.is_none() && remapped.is_none() {
            continue;
        }
        changes.push((e, wanted, embedded));
    }
    if changes.is_empty() {
        return;
    }
    world.init_resource::<SharedMaterialCache>();
    for (e, wanted, embedded) in changes {
        match wanted {
            Some(file) => {
                let handle = world.resource_scope(|world, mut cache: Mut<SharedMaterialCache>| {
                    world.resource_scope(|world, mut standard: Mut<Assets<StandardMaterial>>| {
                        let files = world.resource::<Assets<MaterialAsset>>();
                        cache.material_for(&file, world.resource::<AssetServer>(), &mut standard, files)
                    })
                });
                world.entity_mut(e).insert((MeshMaterial3d(handle), RemappedMaterial { original: embedded }));
            }
            None => {
                world.entity_mut(e).insert(MeshMaterial3d(embedded)).remove::<RemappedMaterial>();
            }
        }
    }
}

/// A model's scene spawned (or respawned): apply its material remap.
pub fn on_instance_ready(ev: On<WorldInstanceReady>, mut commands: Commands) {
    let root = ev.entity;
    commands.queue(move |world: &mut World| apply_remap(world, root));
}

/// The remap of `model` (as the user sees it) changed: read it again and
/// apply it to every spawned instance of the model.
pub fn remap_changed(world: &mut World, model: &str) {
    let model = normalize(model);
    if let Some(mut cache) = world.get_resource_mut::<MaterialRemapCache>() {
        cache.0.remove(&model);
    }
    let roots: Vec<Entity> = world.query_filtered::<Entity, With<WorldAssetRoot>>().iter(world).collect();
    for root in roots {
        let shows_model = remap_for_instance(world, root).is_some_and(|(m, _)| m == model);
        if shows_model {
            apply_remap(world, root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remap_files_round_trip() {
        let mut remap = MaterialRemap::default();
        remap.materials.insert("fox_material".into(), "models/Materials/fox_material.material.ron".into());
        remap.materials.insert(unnamed_slot(2), "materials/gold.material.ron".into());
        let back = MaterialRemap::from_ron(&remap.to_ron()).unwrap();
        assert_eq!(back, remap);
        assert_eq!(back.file_for("fox_material"), Some("models/Materials/fox_material.material.ron"));
        assert_eq!(back.file_for("Material 2"), Some("materials/gold.material.ron"));
        assert_eq!(back.file_for("other"), None);
        // An empty file is no remap.
        assert_eq!(MaterialRemap::from_ron("()").unwrap(), MaterialRemap::default());
        assert!(MaterialRemap::from_ron("(materials: 3)").is_err());

        let dir = std::env::temp_dir().join(format!("bevy_editor_remap_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("models")).unwrap();
        assert_eq!(read_remap(&dir, "models/Fox.glb").unwrap(), MaterialRemap::default(), "no file: nothing remapped");
        write_remap(&dir, "models/Fox.glb", &remap).unwrap();
        assert!(dir.join("models/Fox.glb.materials.ron").is_file());
        assert_eq!(read_remap(&dir, "models/Fox.glb").unwrap(), remap);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remap_file_names_and_labels() {
        assert_eq!(remap_file_of("models\\wolf.fbx"), "models/wolf.fbx.materials.ron");
        assert!(is_remap_file("wolf.FBX.Materials.ron") && !is_remap_file("gold.material.ron"));
        assert_eq!(model_of_remap_file("models/wolf.fbx.materials.ron").as_deref(), Some("models/wolf.fbx"));
        assert_eq!(model_of_remap_file("models/x.materials.ron"), None);
        assert_eq!(slot_index_of_label("Material3/std"), Some(3));
        assert_eq!(slot_index_of_label("Material12 (inverted)/std"), Some(12));
        assert_eq!(slot_index_of_label("DefaultMaterial/std"), None);
        assert_eq!(slot_index_of_label("Mesh0/Primitive0"), None);
    }
}
