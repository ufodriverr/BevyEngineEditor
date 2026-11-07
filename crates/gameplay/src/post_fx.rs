//! Post-processing on game cameras, Unity's post-processing stack: Add
//! Component ▸ Post-processing offers Bevy's own effects as they are
//! (`Vignette`, `ChromaticAberration`, `DepthOfField`, `MotionBlur`, `Fxaa`,
//! `Smaa`, `ContrastAdaptiveSharpening`), [`ColorAdjustments`] (a friendly
//! face on Bevy's `ColorGrading`, which every 3D camera already carries) and
//! `PostProcessShader` (a WGSL effect of your own, in `editor_shaders`).
//! Bloom, tonemapping, exposure, MSAA and fog stay on `CameraEffects`.
//!
//! Like `CameraEffects`, they act in the Game view while editing too, so it
//! shows the final look; the Scene view is drawn without them.
//!
//! Bevy applies hue, white balance and contrast only in its HDR tonemapping
//! pass (a non-HDR camera's materials tonemap themselves with exposure and
//! saturation only), so `ColorAdjustments` turns HDR on for its camera when
//! it uses them, and back off when removed unless `CameraEffects` wants it.

use bevy::anti_alias::contrast_adaptive_sharpening::ContrastAdaptiveSharpening;
use bevy::camera::Hdr;
use bevy::anti_alias::fxaa::Fxaa;
use bevy::anti_alias::smaa::Smaa;
use bevy::post_process::dof::DepthOfField;
use bevy::post_process::effect_stack::{ChromaticAberration, Vignette};
use bevy::post_process::motion_blur::MotionBlur;
use bevy::prelude::*;
use bevy::render::view::{ColorGrading, ColorGradingGlobal, ColorGradingSection};
use editor_runtime::scene::SceneAppExt;

/// Category of these components in Add Component.
pub const CATEGORY: &str = "Post-processing";

/// The camera's colors, like Unity's Color Adjustments and White Balance
/// (written into Bevy's `ColorGrading`; removing it puts that back to
/// neutral). Each field's neutral value leaves the image unchanged.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct ColorAdjustments {
    /// Brightness change in stops (Unity's Post Exposure): +1 = twice as
    /// bright. 0 = unchanged.
    pub exposure: f32,
    /// 1 = unchanged, 0.5 = flat, 1.5 = punchy.
    pub contrast: f32,
    /// 1 = unchanged, 0 = black and white, 1.5 = vivid.
    pub saturation: f32,
    /// Turns every color around the color wheel, in degrees (-180 .. 180).
    pub hue_shift: f32,
    /// White balance: below 0 cooler (bluer), above 0 warmer (redder);
    /// about -0.1 .. 0.1 (0.3 is very strong).
    pub temperature: f32,
    /// Below 0 greener, above 0 more magenta; about -0.1 .. 0.1.
    pub tint: f32,
}

impl Default for ColorAdjustments {
    fn default() -> Self {
        Self { exposure: 0.0, contrast: 1.0, saturation: 1.0, hue_shift: 0.0, temperature: 0.0, tint: 0.0 }
    }
}

impl ColorAdjustments {
    /// Whether these need Bevy's HDR tonemapping pass (hue, white balance and
    /// contrast are applied only there).
    pub fn needs_hdr(&self) -> bool {
        self.hue_shift != 0.0 || self.temperature != 0.0 || self.tint != 0.0 || self.contrast != 1.0
    }

    /// Bevy's `ColorGrading` for these settings.
    pub fn grading(&self) -> ColorGrading {
        let section = ColorGradingSection { contrast: self.contrast, ..default() };
        ColorGrading {
            global: ColorGradingGlobal {
                exposure: self.exposure,
                temperature: self.temperature,
                tint: self.tint,
                hue: self.hue_shift.to_radians(),
                post_saturation: self.saturation,
                ..default()
            },
            shadows: section,
            midtones: section,
            highlights: section,
        }
    }
}

pub(crate) fn build(app: &mut App) {
    app.register_scene_component::<ColorAdjustments>(CATEGORY)
        .register_scene_component::<Vignette>(CATEGORY)
        .register_scene_component::<ChromaticAberration>(CATEGORY)
        .register_scene_component::<DepthOfField>(CATEGORY)
        .register_scene_component::<MotionBlur>(CATEGORY)
        .register_scene_component::<Fxaa>(CATEGORY)
        .register_scene_component::<Smaa>(CATEGORY)
        .register_scene_component::<ContrastAdaptiveSharpening>(CATEGORY)
        // Camera components change in Update (see `apply_camera_effects`).
        .add_systems(Update, sync_color_adjustments);
}

/// A camera that got `Hdr` for its `ColorAdjustments` (given back on removal).
#[derive(Component)]
pub struct HdrForColorAdjustments;

/// Update: `ColorAdjustments` into the camera's `ColorGrading` when they
/// change (or the camera gets a new `ColorGrading`), with HDR when they need
/// it; a removed one leaves a neutral grading, and the HDR it added goes
/// unless `CameraEffects` wants it.
#[allow(clippy::type_complexity)]
pub fn sync_color_adjustments(
    mut commands: Commands,
    mut changed: Query<
        (Entity, &ColorAdjustments, Option<&mut ColorGrading>),
        Or<(Changed<ColorAdjustments>, Added<ColorGrading>)>,
    >,
    without_hdr: Query<(Entity, &ColorAdjustments), (With<Camera>, Without<Hdr>)>,
    mut removed: RemovedComponents<ColorAdjustments>,
    mut gone: Query<(&mut ColorGrading, Has<HdrForColorAdjustments>, Option<&crate::CameraEffects>), Without<ColorAdjustments>>,
) {
    for (entity, adjustments, grading) in &mut changed {
        match grading {
            Some(mut g) => *g = adjustments.grading(),
            None => {
                commands.entity(entity).insert(adjustments.grading());
            }
        }
    }
    // Also after something else turned HDR off.
    for (entity, adjustments) in &without_hdr {
        if adjustments.needs_hdr() {
            commands.entity(entity).insert((Hdr, HdrForColorAdjustments));
        }
    }
    for entity in removed.read() {
        if let Ok((mut g, added_hdr, effects)) = gone.get_mut(entity) {
            *g = ColorGrading::default();
            if added_hdr {
                let mut ec = commands.entity(entity);
                ec.remove::<HdrForColorAdjustments>();
                if !effects.is_some_and(|fx| fx.wants_hdr()) {
                    ec.remove::<Hdr>();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjustments_follow_and_reset() {
        let mut app = App::new();
        app.add_systems(Update, sync_color_adjustments);
        let cam = app.world_mut().spawn(ColorGrading::default()).id();
        let bare = app.world_mut().spawn(ColorAdjustments { saturation: 0.0, ..default() }).id();
        app.update();
        // A camera without one gets a ColorGrading.
        assert_eq!(app.world().get::<ColorGrading>(bare).unwrap().global.post_saturation, 0.0);
        let warm = ColorAdjustments { temperature: 0.2, contrast: 1.3, hue_shift: 90.0, ..default() };
        app.world_mut().entity_mut(cam).insert(warm);
        app.update();
        let g = app.world().get::<ColorGrading>(cam).unwrap().clone();
        assert_eq!((g.global.temperature, g.midtones.contrast, g.shadows.contrast), (0.2, 1.3, 1.3));
        assert!((g.global.hue - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        app.world_mut().entity_mut(cam).remove::<ColorAdjustments>();
        app.update();
        let g = app.world().get::<ColorGrading>(cam).unwrap();
        assert_eq!((g.global.temperature, g.midtones.contrast), (0.0, 1.0), "neutral again");
    }

    #[test]
    fn white_balance_turns_hdr_on_and_gives_it_back() {
        let mut app = App::new();
        app.add_systems(Update, sync_color_adjustments);
        let cam = app.world_mut().spawn((Camera::default(), ColorAdjustments { saturation: 0.5, ..default() })).id();
        app.update();
        assert!(!app.world().entity(cam).contains::<Hdr>(), "saturation works without HDR");
        app.world_mut().get_mut::<ColorAdjustments>(cam).unwrap().temperature = 0.2;
        app.update();
        assert!(app.world().entity(cam).contains::<Hdr>());
        app.world_mut().entity_mut(cam).remove::<ColorAdjustments>();
        app.update();
        assert!(!app.world().entity(cam).contains::<Hdr>(), "given back");
        // Kept when CameraEffects wants HDR.
        app.world_mut().entity_mut(cam).insert((ColorAdjustments { tint: 0.1, ..default() }, crate::CameraEffects::default()));
        app.update();
        app.world_mut().entity_mut(cam).remove::<ColorAdjustments>();
        app.update();
        assert!(app.world().entity(cam).contains::<Hdr>());
    }

    #[test]
    fn neutral_adjustments_are_bevys_default() {
        let n = ColorAdjustments::default().grading();
        let d = ColorGrading::default();
        assert_eq!((n.global.exposure, n.global.post_saturation, n.global.hue), (d.global.exposure, d.global.post_saturation, d.global.hue));
        assert_eq!(n.midtones, d.midtones);
    }
}
