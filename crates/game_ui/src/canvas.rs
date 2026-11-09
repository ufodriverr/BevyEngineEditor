//! [`UiCanvas`]: the root of a UI (Unity's Canvas + Canvas Scaler).

use bevy::prelude::*;
use bevy::ui::{ComputedUiRenderTargetInfo, UiTargetCamera};
use editor_runtime::GameCamera;
pub use editor_runtime::ui_rect::CanvasScale;

use crate::world_canvas::WorldCanvasParts;

/// Where a canvas draws (Unity's Canvas ▸ Render Mode).
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum CanvasRenderMode {
    /// Over a game camera's view (Unity's Screen Space - Overlay, or Screen
    /// Space - Camera when `camera` names one).
    #[default]
    ScreenSpace,
    /// A rectangle in the 3D world, placed by the canvas object's
    /// Transform (Unity's World Space): `world_size` canvas pixels,
    /// `pixels_per_unit` of them per world unit.
    WorldSpace,
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
pub enum CanvasScaleMode {
    /// One canvas pixel is `scale_factor` screen pixels at any screen size.
    ConstantPixelSize,
    /// The canvas is `reference_resolution` big and scales with the screen
    /// (Unity's "Scale With Screen Size").
    #[default]
    ScaleWithScreenSize,
}

/// The root of a UI drawn over a game camera's view, as Unity's Canvas
/// (Screen Space - Overlay) with its Canvas Scaler, or placed in the world
/// (World Space). UI objects (with a [`crate::RectTransform`]) go under it.
/// A screen-space canvas must be a root object (no parent) and shows only
/// while its game camera exists; a world-space one may sit under any
/// object (a health bar under a character).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "editor_game_ui"]
#[require(Node, Transform, CanvasScale)]
pub struct UiCanvas {
    /// Over the screen, or a rectangle in the world.
    pub render_mode: CanvasRenderMode,
    /// `Name` of the game camera to draw over (Unity's Screen Space -
    /// Camera). Empty = on top of the game (Screen Space - Overlay): the
    /// primary camera Bevy renders last, the one with the highest order.
    #[reflect(@editor_runtime::AssetField::Object)]
    pub camera: String,
    /// World Space: the canvas's size in canvas pixels (its texture; the
    /// Canvas Scaler doesn't apply).
    pub world_size: Vec2,
    /// World Space: canvas pixels per world unit (100: an 800 x 600 canvas
    /// is 8 x 6 units; scale the object to size it further).
    pub pixels_per_unit: f32,
    pub scale_mode: CanvasScaleMode,
    /// Constant Pixel Size: screen pixels per canvas pixel.
    pub scale_factor: f32,
    /// Scale With Screen Size: the screen size the UI is laid out for.
    pub reference_resolution: Vec2,
    /// Scale With Screen Size: 0 = follow the screen's width, 1 = its
    /// height, between = a blend (Unity's "Match").
    pub match_width_or_height: f32,
    /// Canvases with a higher order draw on top.
    pub sort_order: i32,
}

impl Default for UiCanvas {
    fn default() -> Self {
        Self {
            render_mode: CanvasRenderMode::ScreenSpace,
            camera: String::new(),
            world_size: Vec2::new(800.0, 600.0),
            pixels_per_unit: 100.0,
            scale_mode: CanvasScaleMode::ScaleWithScreenSize,
            scale_factor: 1.0,
            reference_resolution: Vec2::new(1920.0, 1080.0),
            match_width_or_height: 0.5,
            sort_order: 0,
        }
    }
}

impl UiCanvas {
    /// Logical pixels per canvas pixel on a screen `screen` logical pixels big.
    pub fn scale_for(&self, screen: Vec2) -> f32 {
        let scale = match self.scale_mode {
            CanvasScaleMode::ConstantPixelSize => self.scale_factor,
            CanvasScaleMode::ScaleWithScreenSize => {
                let reference = self.reference_resolution.max(Vec2::ONE);
                if screen.x <= 0.0 || screen.y <= 0.0 {
                    return 1.0;
                }
                // Unity blends in log space, so 2x wider and 2x shorter at
                // match 0.5 gives 1, not 1.25.
                let w = (screen.x / reference.x).log2();
                let h = (screen.y / reference.y).log2();
                2f32.powf(w + (h - w) * self.match_width_or_height.clamp(0.0, 1.0))
            }
        };
        if scale.is_finite() && scale > 0.0 { scale } else { 1.0 }
    }
}

fn find_camera(wanted: &str, cams: &Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>) -> Option<Entity> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        // Each game camera draws over the ones before it (none of them
        // keeps what is under it), so the UI goes on the last: the
        // highest order among the primary (rendering) cameras.
        cams.iter()
            .filter(|(_, c, _)| c.primary)
            .max_by_key(|(_, c, _)| c.order)
            .or_else(|| cams.iter().next())
            .map(|(e, _, _)| e)
    } else {
        cams.iter().find(|(_, _, n)| n.is_some_and(|n| n.as_str() == wanted)).map(|(e, _, _)| e)
    }
}

/// The canvas's node fills its camera's view; without a game camera it is
/// hidden (Bevy would otherwise draw it over the editor's own camera). The
/// Scene view's UI camera ([`editor_runtime::game_code::UiPreviewCamera`]),
/// while on, takes every screen-space canvas; a world-space canvas draws
/// into its own texture camera ([`crate::world_canvas`]). Runs when a canvas
/// changes, a game camera comes, goes or is renamed, or the Scene view's UI
/// camera turns on or off.
#[allow(clippy::type_complexity)]
pub(crate) fn sync_canvases(
    mut commands: Commands,
    mut canvases: Query<(Entity, Ref<UiCanvas>, &mut Node, Option<&UiTargetCamera>, Option<&WorldCanvasParts>)>,
    cams: Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>,
    camera_changes: Query<(), (With<GameCamera>, Or<(Added<Camera>, Changed<Name>, Changed<GameCamera>)>)>,
    mut cameras_gone: RemovedComponents<Camera>,
    preview: Option<Res<editor_runtime::game_code::UiPreviewCamera>>,
) {
    let preview_changed = preview.as_ref().is_some_and(|p| p.is_changed());
    let preview = preview.and_then(|p| p.0);
    let cameras_changed = !camera_changes.is_empty() | (cameras_gone.read().count() > 0) | preview_changed;
    if cameras_changed && !canvases.is_empty() {
        warn_order_ties(&cams);
    }
    for (e, canvas, mut node, target, world) in &mut canvases {
        if !(canvas.is_changed() || cameras_changed) {
            continue;
        }
        let camera = match (canvas.render_mode, world) {
            (CanvasRenderMode::WorldSpace, parts) => parts.map(|p| p.camera),
            (CanvasRenderMode::ScreenSpace, _) => preview.or_else(|| find_camera(&canvas.camera, &cams)),
        };
        let want = Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            display: if camera.is_some() { Display::Flex } else { Display::None },
            ..default()
        };
        node.set_if_neq(want);
        match camera {
            Some(c) if target.map(|t| t.entity()) != Some(c) => {
                commands.entity(e).insert(UiTargetCamera(c));
            }
            None if target.is_some() => {
                commands.entity(e).remove::<UiTargetCamera>();
            }
            _ => {}
        }
        if canvas.is_changed() {
            commands.entity(e).insert(GlobalZIndex(canvas.sort_order));
        }
    }
}

/// Two primary cameras with the same (highest) order: Bevy may draw either
/// one last, over the other and the UI. Said once per camera change.
fn warn_order_ties(cams: &Query<(Entity, &GameCamera, Option<&Name>), With<Camera>>) {
    let Some(top) = cams.iter().filter(|(_, c, _)| c.primary).map(|(_, c, _)| c.order).max() else { return };
    let tied: Vec<&str> =
        cams.iter().filter(|(_, c, _)| c.primary && c.order == top).map(|(_, _, n)| n.map_or("(unnamed)", |n| n.as_str())).collect();
    if tied.len() > 1 {
        warn!(
            "Primary cameras {} share order {top}: either may draw last, over the other and the UI. Give them different \
             orders (Unity's camera Depth) or leave one of them not primary.",
            tied.join(", ")
        );
    }
}

/// The canvas scale follows its camera's view size. Bevy writes the target
/// info every frame and the editor's Game view changes the camera's scale
/// without change detection, so there is no change event to follow: the
/// scale is worked out per canvas each frame (a few float operations) and
/// written only when it differs, which is what tells the UI under it. A
/// world-space canvas's pixels are its texture's (Unity's world canvases
/// ignore the Canvas Scaler).
pub(crate) fn update_canvas_scale(mut canvases: Query<(&UiCanvas, &ComputedUiRenderTargetInfo, &mut CanvasScale)>) {
    for (canvas, info, mut scale) in &mut canvases {
        let s = match canvas.render_mode {
            CanvasRenderMode::ScreenSpace => canvas.scale_for(info.logical_size()),
            CanvasRenderMode::WorldSpace => 1.0,
        };
        scale.set_if_neq(CanvasScale(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_with_screen_size_blends_in_log_space() {
        let c = UiCanvas::default();
        assert!((c.scale_for(Vec2::new(1920.0, 1080.0)) - 1.0).abs() < 1e-5);
        assert!((c.scale_for(Vec2::new(960.0, 540.0)) - 0.5).abs() < 1e-5);
        // 2x wider, half as tall: 1 at match 0.5.
        assert!((c.scale_for(Vec2::new(3840.0, 540.0)) - 1.0).abs() < 1e-5);
        let height = UiCanvas { match_width_or_height: 1.0, ..default() };
        assert!((height.scale_for(Vec2::new(3840.0, 540.0)) - 0.5).abs() < 1e-5);
        let constant = UiCanvas { scale_mode: CanvasScaleMode::ConstantPixelSize, scale_factor: 2.0, ..default() };
        assert_eq!(constant.scale_for(Vec2::new(100.0, 100.0)), 2.0);
        assert_eq!(c.scale_for(Vec2::ZERO), 1.0);
    }
}
