//! Physics material files (`*.physics.ron`), like Unity's Physic Material:
//! how a collider slides and bounces, shared by every collider that names
//! the file (`Collider3d.material`). The physics crate turns it into
//! avian's `Friction` / `Restitution`; editing the file changes every user,
//! also while playing (Bevy's asset hot reload).

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// File extension of physics materials (without the leading dot).
pub const PHYSICS_MATERIAL_EXTENSION: &str = "physics.ron";

pub fn is_physics_material_file(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".physics.ron")
}

/// How two touching colliders' values mix (Unity's Friction / Bounce
/// Combine). When the two differ, the one lower in this list wins
/// (Maximum over Multiply over Minimum over Average), as in Unity.
#[derive(Serialize, Deserialize, Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub enum Combine {
    #[default]
    Average,
    Minimum,
    Multiply,
    Maximum,
}

/// A physics material file's values (missing fields take Unity's defaults).
#[derive(Serialize, Deserialize, Reflect, Clone, Debug, PartialEq)]
#[serde(default)]
#[reflect(Default, Debug, PartialEq, Clone)]
pub struct PhysicsMaterial {
    /// Friction while sliding: 0 = ice, 1 = rubber (Unity's Dynamic Friction).
    pub dynamic_friction: f32,
    /// Friction holding a resting object in place (Unity's Static Friction).
    pub static_friction: f32,
    /// 0 = no bounce, 1 = keeps all its speed (Unity's Bounciness).
    pub bounciness: f32,
    pub friction_combine: Combine,
    pub bounce_combine: Combine,
}

impl Default for PhysicsMaterial {
    fn default() -> Self {
        Self { dynamic_friction: 0.6, static_friction: 0.6, bounciness: 0.0, friction_combine: Combine::Average, bounce_combine: Combine::Average }
    }
}

impl PhysicsMaterial {
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::default().struct_names(false);
        ron::ser::to_string_pretty(self, config).unwrap_or_default()
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str::<Self>(text).map_err(|e| e.to_string())
    }
}

/// A physics material file, loaded.
#[derive(Asset, TypePath, Clone, Debug, Default)]
pub struct PhysicsMaterialAsset(pub PhysicsMaterial);

#[derive(Default, TypePath)]
pub struct PhysicsMaterialLoader;

impl AssetLoader for PhysicsMaterialLoader {
    type Asset = PhysicsMaterialAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _settings: &(), load_context: &mut LoadContext<'_>) -> Result<PhysicsMaterialAsset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = std::str::from_utf8(&bytes).map_err(std::io::Error::other)?;
        let m = PhysicsMaterial::from_ron(text).map_err(|e| std::io::Error::other(format!("{}: {e}", load_context.path())))?;
        Ok(PhysicsMaterialAsset(m))
    }

    fn extensions(&self) -> &[&str] {
        &[PHYSICS_MATERIAL_EXTENSION]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_are_unitys_defaults() {
        let m = PhysicsMaterial::from_ron("(bounciness: 0.9, bounce_combine: Maximum)").unwrap();
        assert_eq!(m.dynamic_friction, 0.6);
        assert_eq!(m.bounciness, 0.9);
        assert_eq!(m.bounce_combine, Combine::Maximum);
        assert_eq!(PhysicsMaterial::from_ron(&m.to_ron()).unwrap(), m);
        assert!(is_physics_material_file("materials/Ice.PHYSICS.ron"));
        assert!(!is_physics_material_file("materials/ice.material.ron"));
    }
}
