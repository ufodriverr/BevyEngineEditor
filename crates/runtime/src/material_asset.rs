//! Shared material assets (`*.material.ron`), like Unity's `.mat` files.
//!
//! A material file holds the fields of [`MaterialSpec`] as RON (missing fields
//! take their defaults). Objects point at a file with a [`SharedMaterial`]
//! component. Every object using the same file shares one `StandardMaterial`,
//! so editing the file (on disk, or the asset in memory as the editor's
//! Inspector does) changes all of them at once.
//!
//! An object has either its own [`MaterialSpec`] or a [`SharedMaterial`]; when
//! both are present the shared one wins.

use std::collections::HashMap;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;

use crate::components::{MaterialSpec, MeshPrimitive, UsesCustomMaterial};
use crate::sync::material_from_spec;

/// File extension of material assets (without the leading dot).
pub const MATERIAL_EXTENSION: &str = "material.ron";

pub fn is_material_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".material.ron")
}

/// A material file, loaded.
#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct MaterialAsset {
    pub spec: MaterialSpec,
}

/// Use a material file (shared with every other object that uses it) instead
/// of a per-object [`MaterialSpec`].
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct SharedMaterial {
    /// Asset path of a material file, e.g. "materials/gold.material.ron".
    pub path: String,
}

/// RON text of a material file.
pub fn material_to_ron(spec: &MaterialSpec) -> String {
    let config = ron::ser::PrettyConfig::default().struct_names(false);
    ron::ser::to_string_pretty(spec, config).unwrap_or_default()
}

pub fn material_from_ron(text: &str) -> Result<MaterialSpec, String> {
    ron::from_str::<MaterialSpec>(text).map_err(|e| e.to_string())
}

#[derive(Default, TypePath)]
pub struct MaterialAssetLoader;

impl AssetLoader for MaterialAssetLoader {
    type Asset = MaterialAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        load_context: &mut LoadContext<'_>,
    ) -> Result<MaterialAsset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let spec = material_from_ron(text)
            .map_err(|e| std::io::Error::other(format!("{}: {e}", load_context.path())))?;
        Ok(MaterialAsset { spec })
    }

    fn extensions(&self) -> &[&str] {
        &[MATERIAL_EXTENSION]
    }
}

struct SharedEntry {
    asset: Handle<MaterialAsset>,
    material: Handle<StandardMaterial>,
}

/// One `StandardMaterial` per material file.
#[derive(Resource, Default)]
pub struct SharedMaterialCache {
    by_path: HashMap<String, SharedEntry>,
}

#[allow(clippy::too_many_arguments)]
pub fn sync_shared_materials(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut cache: ResMut<SharedMaterialCache>,
    mut standard: ResMut<Assets<StandardMaterial>>,
    files: Res<Assets<MaterialAsset>>,
    mut events: MessageReader<AssetEvent<MaterialAsset>>,
    changed: Query<(Entity, &SharedMaterial), (Changed<SharedMaterial>, Without<UsesCustomMaterial>)>,
    mut removed: RemovedComponents<SharedMaterial>,
    still_has: Query<(), With<SharedMaterial>>,
    own: Query<&MaterialSpec>,
    primitives: Query<(), With<MeshPrimitive>>,
) {
    for (entity, shared) in &changed {
        let path = shared.path.trim().replace('\\', "/");
        if path.is_empty() {
            commands.entity(entity).remove::<MeshMaterial3d<StandardMaterial>>();
            continue;
        }
        let entry = cache.by_path.entry(path.clone()).or_insert_with(|| {
            let asset: Handle<MaterialAsset> = asset_server.load(path);
            let initial = files.get(&asset).map(|f| material_from_spec(&f.spec, &asset_server)).unwrap_or_default();
            SharedEntry { asset, material: standard.add(initial) }
        });
        commands.entity(entity).insert(MeshMaterial3d(entry.material.clone()));
    }
    // A file loaded or changed (on disk, or edited in memory): update its material.
    for event in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id }) = event
        else {
            continue;
        };
        let Some(file) = files.get(*id) else { continue };
        for entry in cache.by_path.values().filter(|e| e.asset.id() == *id) {
            if let Some(mut material) = standard.get_mut(&entry.material) {
                *material = material_from_spec(&file.spec, &asset_server);
            }
        }
    }
    // Back to the object's own material (or a default one for primitives).
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        let Ok(mut ec) = commands.get_entity(entity) else { continue };
        ec.remove::<MeshMaterial3d<StandardMaterial>>();
        if let Ok(spec) = own.get(entity) {
            ec.insert(spec.clone());
        } else if primitives.contains(entity) {
            ec.insert(MaterialSpec::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_files_round_trip() {
        let spec = MaterialSpec {
            base_color: Color::srgb(1.0, 0.8, 0.2),
            metallic: 1.0,
            roughness: 0.25,
            emissive_strength: 2.0,
            texture: "textures/gold.png".into(),
            ..default()
        };
        let text = material_to_ron(&spec);
        assert_eq!(material_from_ron(&text).unwrap(), spec);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let spec = material_from_ron("(metallic: 1.0, base_color: Srgba((red: 1.0, green: 0.0, blue: 0.0, alpha: 1.0)))").unwrap();
        assert_eq!(spec.metallic, 1.0);
        assert_eq!(spec.base_color, Color::srgb(1.0, 0.0, 0.0));
        assert_eq!(spec.roughness, MaterialSpec::default().roughness);
        assert!(material_from_ron("(metallic: \"shiny\")").is_err());
    }

    #[test]
    fn material_file_names() {
        assert!(is_material_file("materials/Gold.Material.ron"));
        assert!(!is_material_file("scenes/main.scn.ron"));
    }
}
