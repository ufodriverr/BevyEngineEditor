//! What the editor's Scatter brush (Window > Scatter Brush) leaves on the
//! objects it paints. The objects are ordinary scene objects (prefab
//! instances, models, primitives); this marker only tells the brush's eraser
//! and re-randomizer which ones it made, so they never touch hand-placed
//! objects. A built game loads it like any other component and ignores it.

use bevy::prelude::*;

/// An object the Scatter brush painted. Saved with the scene, so the eraser
/// still knows it after the scene is opened again.
#[derive(Component, Reflect, Clone, Debug, PartialEq, Default)]
#[reflect(Component, Default, Debug, Clone)]
pub struct ScatterInstance {
    /// The palette entry it came from: an asset path relative to assets/
    /// ("prefabs/Rock.scn.ron", "models/tree.glb"), or a primitive's name
    /// ("Sphere"). Erasing "palette objects only" compares it with the palette.
    pub source: String,
}
