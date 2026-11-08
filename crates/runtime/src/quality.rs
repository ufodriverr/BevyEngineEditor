//! Project Settings ▸ Quality (Unity's Quality page): how detailed shadows
//! are. Saved in `project.ron`'s `quality`; [`apply_quality_settings`] puts
//! it on the renderer in the editor and the built game alike.
//!
//! Anti-aliasing is not here: it is per camera already (CameraEffects ▸
//! MSAA, the Fxaa / Smaa components), as on Unity's URP cameras.

use bevy::light::{CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLightShadowMap, PointLightShadowMap, ShadowFilteringMethod};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::components::{EditorView, GameCamera};
use crate::project::GameSettings;

/// Shadow map size (Unity's Shadow Resolution).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShadowResolution {
    Low,
    Medium,
    #[default]
    High,
    VeryHigh,
}

impl ShadowResolution {
    pub const ALL: [ShadowResolution; 4] = [Self::Low, Self::Medium, Self::High, Self::VeryHigh];

    /// Texels per side of a directional light's shadow map; point and spot
    /// lights get half (Bevy's defaults keep that ratio: 2048 and 1024).
    pub fn size(self) -> usize {
        match self {
            Self::Low => 512,
            Self::Medium => 1024,
            Self::High => 2048,
            Self::VeryHigh => 4096,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low (512)",
            Self::Medium => "Medium (1024)",
            Self::High => "High (2048)",
            Self::VeryHigh => "Very High (4096)",
        }
    }
}

/// `project.ron`'s `quality`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct QualitySettings {
    pub shadow_resolution: ShadowResolution,
    /// How far from the camera directional lights cast shadows, in metres
    /// (Unity's Shadow Distance). f64 so the file shows 150, not 150.00000.
    pub shadow_distance: f64,
    /// Directional shadow cascades, 1 to [`QualitySettings::MAX_CASCADES`]:
    /// more keep shadows near the camera sharp over a long distance, and cost
    /// a shadow pass each.
    pub shadow_cascades: u32,
    /// Filtered (soft) shadow edges; off = hard edges, a little cheaper.
    pub soft_shadows: bool,
}

impl Default for QualitySettings {
    /// Unity's "High" level, which is also Bevy's own default.
    fn default() -> Self {
        Self { shadow_resolution: ShadowResolution::High, shadow_distance: 150.0, shadow_cascades: 4, soft_shadows: true }
    }
}

impl QualitySettings {
    /// Bevy draws at most four cascades per light.
    pub const MAX_CASCADES: u32 = 4;
    pub const MIN_SHADOW_DISTANCE: f64 = 1.0;
    pub const MAX_SHADOW_DISTANCE: f64 = 10_000.0;

    /// A directional light's cascades. The first one ends at 1/15 of the
    /// distance (10 m of 150, Unity's and Bevy's split), and past the
    /// shadows' near end (Bevy's builder asserts it).
    pub fn cascades(&self) -> CascadeShadowConfig {
        let distance = self.shadow_distance.clamp(Self::MIN_SHADOW_DISTANCE, Self::MAX_SHADOW_DISTANCE) as f32;
        let builder = CascadeShadowConfigBuilder::default();
        CascadeShadowConfigBuilder {
            num_cascades: self.shadow_cascades.clamp(1, Self::MAX_CASCADES) as usize,
            maximum_distance: distance,
            first_cascade_far_bound: (distance / 15.0).max(builder.minimum_distance * 2.0),
            ..builder
        }
        .build()
    }

    pub fn filtering(&self) -> ShadowFilteringMethod {
        if self.soft_shadows { ShadowFilteringMethod::Gaussian } else { ShadowFilteringMethod::Hardware2x2 }
    }
}

/// Puts the project's Quality settings on the renderer: the shadow map
/// sizes, every directional light's cascades and the shadow filtering of the
/// game's cameras and the editor's views. All of it when the settings change
/// (the player inserting them, the editor adopting project.ron); a light or
/// camera alone when it appears.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn apply_quality_settings(
    settings: Option<Res<GameSettings>>,
    directional_map: Option<ResMut<DirectionalLightShadowMap>>,
    point_map: Option<ResMut<PointLightShadowMap>>,
    lights: Query<Entity, With<DirectionalLight>>,
    new_lights: Query<Entity, Added<DirectionalLight>>,
    cameras: Query<Entity, (With<Camera3d>, Or<(With<GameCamera>, With<EditorView>)>)>,
    new_cameras: Query<Entity, (Added<Camera3d>, Or<(With<GameCamera>, With<EditorView>)>)>,
    mut commands: Commands,
) {
    let Some(settings) = settings else { return };
    let q = &settings.quality;
    let all = settings.is_changed();
    if all {
        let size = q.shadow_resolution.size();
        if let Some(mut m) = directional_map
            && m.size != size
        {
            m.size = size;
        }
        if let Some(mut m) = point_map
            && m.size != size / 2
        {
            m.size = size / 2;
        }
    }
    let light_list: Vec<Entity> = if all { lights.iter().collect() } else { new_lights.iter().collect() };
    if !light_list.is_empty() {
        let cascades = q.cascades();
        for e in light_list {
            commands.entity(e).try_insert(cascades.clone());
        }
    }
    let camera_list: Vec<Entity> = if all { cameras.iter().collect() } else { new_cameras.iter().collect() };
    let filtering = q.filtering();
    for e in camera_list {
        commands.entity(e).try_insert(filtering);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_high_is_bevys_default() {
        let q = QualitySettings::default();
        assert_eq!(q.shadow_resolution.size(), DirectionalLightShadowMap::default().size);
        assert_eq!(q.shadow_resolution.size() / 2, PointLightShadowMap::default().size);
        let ours = q.cascades();
        let bevys = CascadeShadowConfigBuilder::default().build();
        assert_eq!(ours.bounds, bevys.bounds);
    }

    #[test]
    fn short_distances_and_one_cascade_build() {
        let q = QualitySettings { shadow_distance: 1.0, shadow_cascades: 1, ..default() };
        assert_eq!(q.cascades().bounds.len(), 1);
        let q = QualitySettings { shadow_distance: 1.0, shadow_cascades: 4, ..default() };
        assert_eq!(q.cascades().bounds.len(), 4);
        let q = QualitySettings { shadow_distance: 0.0, shadow_cascades: 9, ..default() };
        assert_eq!(q.cascades().bounds.len(), 4, "clamped, no Bevy assert");
    }
}
