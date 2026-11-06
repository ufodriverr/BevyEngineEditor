//! Click-to-select in the viewport (ray cast against meshes).

use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
use bevy::prelude::*;
use editor_runtime::{EditorOnly, GltfModel, Prefab};

/// Entities whose parts select the whole thing (imported models, prefab instances).
pub type InstanceRoots = (Or<(With<GltfModel>, With<Prefab>)>,);

use crate::camera::EditorCamera;
use crate::state::{EditorState, Selection, ViewMode};

/// Set by the viewport UI when the user clicks; consumed by [`process_pick`].
#[derive(Resource, Default)]
pub struct PickRequest {
    pub requested: bool,
    /// Cursor position in logical window pixels (None = current cursor position).
    pub position: Option<Vec2>,
    /// Ctrl/Shift held: toggle instead of replace.
    pub additive: bool,
}

/// Cast a ray from the scene camera through a window position; returns the hit
/// entity (mapped to its selectable owner) and the hit point.
pub fn pick_at(
    position: Vec2,
    cams: &Query<(&Camera, &GlobalTransform), With<EditorCamera>>,
    ray_cast: &mut MeshRayCast,
    editor_only: &Query<(), With<EditorOnly>>,
    parents: &Query<&ChildOf>,
    models: &Query<(), InstanceRoots>,
    state: &EditorState,
) -> Option<(Entity, Vec3)> {
    let (camera, cam_t) = cams.iter().next()?;
    let ray = camera.viewport_to_world(cam_t, position).ok()?;
    let filter = |e: Entity| !editor_only.contains(e);
    let settings = MeshRayCastSettings::default()
        .with_visibility(RayCastVisibility::VisibleInView)
        .with_filter(&filter);
    let (hit_entity, hit) = ray_cast.cast_ray(ray, &settings).first().map(|(e, h)| (*e, h.point))?;
    Some((selectable_owner(hit_entity, parents, models, state), hit))
}

/// Clicking a part of an imported model selects the model root (like Unity selects the prefab root).
fn selectable_owner(
    e: Entity,
    parents: &Query<&ChildOf>,
    models: &Query<(), InstanceRoots>,
    state: &EditorState,
) -> Entity {
    if !state.mode.is_standalone() {
        return e;
    }
    let mut cur = e;
    let mut found = None;
    loop {
        if models.contains(cur) {
            found = Some(cur);
        }
        match parents.get(cur) {
            Ok(p) => cur = p.parent(),
            Err(_) => break,
        }
    }
    found.unwrap_or(e)
}

#[allow(clippy::too_many_arguments)]
pub fn process_pick(
    mut request: ResMut<PickRequest>,
    mut selection: ResMut<Selection>,
    state: Res<EditorState>,
    cams: Query<(&Camera, &GlobalTransform), With<EditorCamera>>,
    mut ray_cast: MeshRayCast,
    editor_only: Query<(), With<EditorOnly>>,
    parents: Query<&ChildOf>,
    models: Query<(), InstanceRoots>,
    windows: Query<(Entity, &Window)>,
    primary: Query<Entity, With<bevy::window::PrimaryWindow>>,
    editor_window: Res<crate::EditorWindow>,
) {
    if !request.requested {
        return;
    }
    request.requested = false;
    let window = editor_window.0.or_else(|| primary.iter().next());
    let cursor = window.and_then(|w| windows.get(w).ok()).and_then(|(_, w)| w.cursor_position());
    let Some(pos) = request.position.take().or(cursor) else { return };
    if state.view != ViewMode::Scene {
        return;
    }
    match pick_at(pos, &cams, &mut ray_cast, &editor_only, &parents, &models, &state) {
        Some((e, _)) => {
            if request.additive {
                selection.toggle(e);
            } else {
                selection.set(e);
            }
        }
        None => {
            if !request.additive {
                selection.clear();
            }
        }
    }
}
