//! Camera preview: when a game camera is selected in the Scene view, a small
//! picture of what it sees is shown in the corner of the view (like Unity).
//!
//! A dedicated editor-only camera copies the selected camera's projection and
//! world transform each frame and renders into a corner rect of the Scene view
//! after the editor camera (higher `order`). It sees only the render layers the
//! game camera sees, so editor gizmos (layer 31) stay out of the picture.

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{RenderTarget, Viewport};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowRef};
use editor_runtime::{EditorOnly, GameCamera};

use crate::state::{EditorState, Selection, ViewMode};

#[derive(Component)]
pub struct CameraPreview {
    /// The camera being previewed.
    pub source: Option<Entity>,
}

/// Preview size as a fraction of the Scene view width.
const PREVIEW_FRACTION: f32 = 0.28;
const MIN_WIDTH: f32 = 160.0;
const MARGIN: f32 = 10.0;

pub fn spawn_preview_camera(commands: &mut Commands, window: Option<Entity>) {
    let mut ec = commands.spawn((
        Name::new("Camera Preview"),
        editor_runtime::EditorView,
        CameraPreview { source: None },
        Camera3d::default(),
        Camera { order: 60, is_active: false, ..default() },
        Transform::default(),
        RenderLayers::layer(0),
    ));
    if let Some(w) = window {
        ec.insert(RenderTarget::Window(WindowRef::Entity(w)));
    }
}

/// The selected camera to preview, if any (game cameras only, never the editor's).
fn previewed_camera(world_sel: &Selection, cams: &Query<(), (With<Camera3d>, Without<EditorOnly>)>) -> Option<Entity> {
    world_sel.primary().filter(|e| cams.contains(*e))
}

/// The preview rect inside the Scene view, in logical pixels.
pub fn preview_rect(state: &EditorState) -> Option<Rect> {
    let r = state.viewport_rect?;
    let w = (r.width() * PREVIEW_FRACTION).max(MIN_WIDTH).min(r.width() - 2.0 * MARGIN);
    let h = w * r.height() / r.width().max(1.0);
    if w < 40.0 || h < 30.0 {
        return None;
    }
    let max = Vec2::new(r.max.x - MARGIN, r.max.y - MARGIN);
    Some(Rect::from_corners(max - Vec2::new(w, h), max))
}

/// Update: turn the preview on while a game camera is selected in the Scene
/// view (camera activity must only change before PostUpdate).
pub fn preview_activity(
    state: Res<EditorState>,
    selection: Res<Selection>,
    sources: Query<(), (With<Camera3d>, Without<EditorOnly>)>,
    mut previews: Query<(&mut Camera, &mut CameraPreview)>,
) {
    let source = previewed_camera(&selection, &sources)
        .filter(|_| state.view == ViewMode::Scene && !state.hidden && preview_rect(&state).is_some());
    for (mut cam, mut preview) in &mut previews {
        let active = source.is_some();
        if cam.is_active != active {
            cam.is_active = active;
        }
        if preview.source != source {
            preview.source = source;
        }
    }
}

/// PostUpdate, before camera updates: viewport, projection and layers.
pub fn update_preview_view(
    state: Res<EditorState>,
    windows: Query<&Window>,
    primary: Query<Entity, With<PrimaryWindow>>,
    ui_window: Res<crate::EditorWindow>,
    sources: Query<(&Projection, Option<&RenderLayers>, Option<&GameCamera>), Without<CameraPreview>>,
    mut previews: Query<(&mut Camera, &mut Projection, &mut RenderLayers, &CameraPreview)>,
) {
    let Some(window) = ui_window.0.or_else(|| primary.single().ok()).and_then(|w| windows.get(w).ok()) else {
        return;
    };
    for (mut cam, mut proj, mut layers, preview) in &mut previews {
        let Some(source) = preview.source else { continue };
        let Ok((src_proj, src_layers, _)) = sources.get(source) else { continue };
        if let Some(rect) = preview_rect(&state) {
            let s = state.pixels_per_point;
            let min = (rect.min * s).max(Vec2::ZERO);
            let max = (rect.max * s).min(Vec2::new(window.physical_width() as f32, window.physical_height() as f32));
            let size = (max - min).max(Vec2::ONE);
            let viewport = Viewport {
                physical_position: UVec2::new(min.x as u32, min.y as u32),
                physical_size: UVec2::new(size.x as u32, size.y as u32),
                ..default()
            };
            let same = cam
                .viewport
                .as_ref()
                .is_some_and(|v| v.physical_position == viewport.physical_position && v.physical_size == viewport.physical_size);
            if !same {
                cam.viewport = Some(viewport);
            }
        }
        *proj = src_proj.clone();
        let want = src_layers.cloned().unwrap_or_default();
        if *layers != want {
            *layers = want;
        }
    }
}

/// PostUpdate, after transform propagation: look through the source camera.
pub fn follow_preview_source(
    sources: Query<&GlobalTransform, Without<CameraPreview>>,
    mut previews: Query<(&mut Transform, &mut GlobalTransform, &CameraPreview)>,
) {
    for (mut t, mut gt, preview) in &mut previews {
        let Some(src) = preview.source.and_then(|s| sources.get(s).ok()) else { continue };
        *gt = *src;
        *t = src.compute_transform();
    }
}
