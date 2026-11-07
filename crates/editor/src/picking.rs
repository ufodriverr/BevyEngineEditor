//! Click-to-select in the viewport (ray cast against meshes) and drag-to-select
//! (a rectangle; objects whose bounds centre falls inside it are selected).

use bevy::camera::primitives::Aabb;
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
use bevy::prelude::*;
use editor_runtime::{EditorOnly, GltfModel, Prefab};

/// Entities whose parts select the whole thing (imported models, prefab instances,
/// glTF scenes a game spawns).
pub type InstanceRoots = (Or<(With<GltfModel>, With<Prefab>, With<bevy::world_serialization::WorldAssetRoot>)>,);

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

/// The selectable object under the mouse cursor in the Scene view (for drops).
pub fn pick_under_cursor(world: &mut World) -> Option<Entity> {
    use bevy::ecs::system::RunSystemOnce;
    world
        .run_system_once(
            |state: Res<EditorState>,
             cams: Query<(&Camera, &GlobalTransform), With<EditorCamera>>,
             mut ray_cast: MeshRayCast,
             editor_only: Query<(), With<EditorOnly>>,
             parents: Query<&ChildOf>,
             models: Query<(), InstanceRoots>,
             windows: Query<&Window>,
             primary: Query<Entity, With<bevy::window::PrimaryWindow>>,
             editor_window: Res<crate::EditorWindow>,
             synth: Option<Res<crate::synthetic_input::SyntheticInput>>,
             time: Res<Time<Real>>| {
                let window = editor_window.0.or_else(|| primary.iter().next())?;
                let pos = crate::synthetic_input::cursor(synth.as_deref(), time.elapsed_secs_f64(), windows.get(window).ok()?)?;
                pick_at(pos, &cams, &mut ray_cast, &editor_only, &parents, &models, &state).map(|(e, _)| e)
            },
        )
        .ok()
        .flatten()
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
    synth: Option<Res<crate::synthetic_input::SyntheticInput>>,
    time: Res<Time<Real>>,
) {
    if !request.requested {
        return;
    }
    request.requested = false;
    let window = editor_window.0.or_else(|| primary.iter().next());
    let now = time.elapsed_secs_f64();
    let cursor = window
        .and_then(|w| windows.get(w).ok())
        .and_then(|(_, w)| crate::synthetic_input::cursor(synth.as_deref(), now, w));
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

/// Select every visible object whose bounds centre (or position, for lights and
/// cameras) projects inside `sel`. Both rects are in UI points; `view` is the
/// Scene view rect the editor camera renders into.
pub fn select_in_rect(world: &mut World, sel: Rect, view: Rect, additive: bool) {
    let Some((camera, cam_t)) = world
        .query_filtered::<(&Camera, &GlobalTransform), With<EditorCamera>>()
        .iter(world)
        .next()
        .map(|(c, t)| (c.clone(), *t))
    else {
        return;
    };
    let standalone = world.resource::<EditorState>().mode.is_standalone();
    let mut q = world.query_filtered::<(
        Entity,
        &GlobalTransform,
        Option<&Aabb>,
        Option<&InheritedVisibility>,
        Has<Mesh3d>,
        Has<PointLight>,
        Has<SpotLight>,
        Has<DirectionalLight>,
        Has<Camera3d>,
    ), Without<EditorOnly>>();
    let mut hits: Vec<Entity> = Vec::new();
    for (e, gt, aabb, vis, mesh, point, spot, dir, cam) in q.iter(world) {
        if !(mesh || point || spot || dir || cam) || vis.is_some_and(|v| !v.get()) {
            continue;
        }
        let pos = match aabb {
            Some(b) if mesh => gt.transform_point(Vec3::from(b.center)),
            _ => gt.translation(),
        };
        let Some(ndc) = camera.world_to_ndc(&cam_t, pos) else { continue };
        if !(0.0..=1.0).contains(&ndc.z) {
            continue;
        }
        let p = Vec2::new(
            view.min.x + (ndc.x + 1.0) * 0.5 * view.width(),
            view.min.y + (1.0 - ndc.y) * 0.5 * view.height(),
        );
        if sel.contains(p) {
            hits.push(e);
        }
    }
    // Parts of models and prefab instances select their root.
    let mut owners: Vec<Entity> = Vec::new();
    for e in hits {
        let owner = if standalone { owner_in_world(world, e) } else { e };
        if !owners.contains(&owner) {
            owners.push(owner);
        }
    }
    let mut selection = world.resource_mut::<Selection>();
    if !additive {
        selection.clear();
    }
    for e in owners {
        if !selection.contains(e) {
            selection.entities.push(e);
        }
    }
}

fn owner_in_world(world: &World, e: Entity) -> Entity {
    let mut cur = e;
    let mut found = None;
    loop {
        if editor_runtime::components::is_instance_root(world, cur) {
            found = Some(cur);
        }
        match world.get::<ChildOf>(cur) {
            Some(p) => cur = p.parent(),
            None => break,
        }
    }
    found.unwrap_or(e)
}
