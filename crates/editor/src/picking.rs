//! Click-to-select in the viewport (ray cast against meshes; in the 2D Scene
//! view the topmost object whose bounds contain the point, so sprites can be
//! picked) and drag-to-select (a rectangle; objects whose bounds centre falls
//! inside it are selected).

use bevy::camera::primitives::Aabb;
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
use bevy::prelude::*;
use editor_runtime::pro_mesh::ProMeshPart;
use editor_runtime::{EditorOnly, GltfModel, Prefab};

/// Editor-only entities a click passes through, and whether each is a
/// ProBuilder mesh's material part or another part that stands for its
/// object (a world-space UI canvas's rectangle): those are clicked like their
/// object. A terrain's chunks are hit as themselves: their terrain is an
/// instance root.
pub type EditorOnlyParts<'w, 's> = Query<
    'w,
    's,
    (Has<ProMeshPart>, Has<editor_runtime::scene_pick::PickSelectsParent>),
    (With<EditorOnly>, Without<editor_runtime::terrain::TerrainChunk>),
>;

/// Entities whose parts select the whole thing (imported models, prefab instances,
/// glTF scenes a game spawns, terrains: their chunks).
pub type InstanceRoots = (
    Or<(With<GltfModel>, With<Prefab>, With<bevy::world_serialization::WorldAssetRoot>, With<editor_runtime::terrain::Terrain>)>,
);

/// What the scatter brush's rays pass through: the editor's own and other
/// internal parts, except surfaces (a terrain's chunks, a ProBuilder mesh's
/// material parts).
pub type Unpickable = (With<EditorOnly>, Without<editor_runtime::terrain::TerrainChunk>, Without<ProMeshPart>);

use crate::camera::EditorCamera;
use crate::state::{EditorState, Selection, ViewMode};

/// Set by the viewport UI when the user clicks; consumed by [`process_pick`].
#[derive(Resource, Default)]
pub struct PickRequest {
    pub requested: bool,
    /// Cursor position in logical window pixels (None = current cursor position).
    pub position: Option<Vec2>,
    /// Shift held: toggle instead of replace.
    pub additive: bool,
    /// Ctrl held: pick what has no mesh to click (trigger and other
    /// colliders, particle emitters: [`process_volume_pick`]).
    pub volumes: bool,
}

/// Objects with bounds, for picking in the 2D Scene view (not UI nodes).
pub type Bounded<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static GlobalTransform, &'static Aabb, Option<&'static InheritedVisibility>),
    (Without<EditorOnly>, Without<Node>),
>;

/// The topmost (highest z) visible object whose bounds contain the world
/// point `p` (bounds tested in each object's own space, so rotated and
/// scaled sprites pick exactly).
pub fn pick_by_bounds(p: Vec2, bounded: &Bounded) -> Option<(Entity, Vec3)> {
    let mut best: Option<(f32, Entity, Vec3)> = None;
    for (e, gt, aabb, vis) in bounded {
        if vis.is_some_and(|v| !v.get()) {
            continue;
        }
        let z = gt.translation().z;
        let point = Vec3::new(p.x, p.y, z);
        let local = gt.affine().inverse().transform_point3(point);
        let (c, h) = (Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
        let inside = (local.x - c.x).abs() <= h.x && (local.y - c.y).abs() <= h.y;
        if inside && best.is_none_or(|(bz, be, _)| (z, e.index()) > (bz, be.index())) {
            best = Some((z, e, point));
        }
    }
    best.map(|(_, e, point)| (e, point))
}

#[cfg(test)]
#[test]
fn bounds_pick_the_topmost_sprite() {
    use bevy::ecs::system::RunSystemOnce;
    let mut world = World::new();
    let aabb = Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5));
    // A wide floor (scaled unit quad) under a small box; a rotated bar elsewhere.
    let floor = world.spawn((GlobalTransform::from(Transform::from_scale(Vec3::new(100.0, 10.0, 1.0))), aabb)).id();
    let top = world.spawn((GlobalTransform::from(Transform::from_xyz(5.0, 0.0, 1.0)), aabb)).id();
    let bar = Transform::from_xyz(50.0, 50.0, 0.0)
        .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2))
        .with_scale(Vec3::new(20.0, 2.0, 1.0));
    let bar = world.spawn((GlobalTransform::from(bar), aabb)).id();
    world.spawn((GlobalTransform::default(), aabb, InheritedVisibility::HIDDEN));
    let pick = |world: &mut World, x: f32, y: f32| {
        world.run_system_once(move |q: Bounded| pick_by_bounds(Vec2::new(x, y), &q).map(|(e, _)| e)).unwrap()
    };
    assert_eq!(pick(&mut world, 5.2, 0.1), Some(top), "higher z wins");
    assert_eq!(pick(&mut world, -30.0, 2.0), Some(floor));
    assert_eq!(pick(&mut world, 50.5, 58.0), Some(bar), "rotated: tall in world space");
    assert_eq!(pick(&mut world, 58.0, 50.5), None, "rotated: narrow in world space");
    assert_eq!(pick(&mut world, -30.0, 20.0), None);
}

/// Cast a ray from the scene camera through a window position; returns the hit
/// entity (mapped to its selectable owner) and the hit point.
#[allow(clippy::too_many_arguments)]
pub fn pick_at(
    position: Vec2,
    cams: &Query<(&Camera, &GlobalTransform), With<EditorCamera>>,
    ray_cast: &mut MeshRayCast,
    bounded: &Bounded,
    editor_only: &EditorOnlyParts,
    parents: &Query<&ChildOf>,
    models: &Query<(), InstanceRoots>,
    state: &EditorState,
) -> Option<(Entity, Vec3)> {
    let (camera, cam_t) = cams.iter().next()?;
    let ray = camera.viewport_to_world(cam_t, position).ok()?;
    if state.scene_2d {
        let (hit_entity, hit) = pick_by_bounds(ray.origin.truncate(), bounded)?;
        return Some((selectable_owner(hit_entity, parents, models, state), hit));
    }
    // Not editor-only (Err), or a part clicked like its object (a ProBuilder
    // material part, a world-space canvas's rectangle).
    let filter = |e: Entity| editor_only.get(e).map_or(true, |(part, stands_for_parent)| part || stands_for_parent);
    let settings = MeshRayCastSettings::default()
        .with_visibility(RayCastVisibility::VisibleInView)
        .with_filter(&filter);
    let (hit_entity, hit) = ray_cast.cast_ray(ray, &settings).first().map(|(e, h)| (*e, h.point))?;
    // A ProBuilder mesh's material part: its object.
    let hit_entity = if editor_only.contains(hit_entity) { parents.get(hit_entity).map_or(hit_entity, |p| p.parent()) } else { hit_entity };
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
             bounded: Bounded,
             editor_only: EditorOnlyParts,
             parents: Query<&ChildOf>,
             models: Query<(), InstanceRoots>,
             cursor: crate::synthetic_input::EditorCursor| {
                let pos = cursor.position()?;
                pick_at(pos, &cams, &mut ray_cast, &bounded, &editor_only, &parents, &models, &state).map(|(e, _)| e)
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
    bounded: Bounded,
    editor_only: EditorOnlyParts,
    parents: Query<&ChildOf>,
    models: Query<(), InstanceRoots>,
    cursor: crate::synthetic_input::EditorCursor,
) {
    if !request.requested || request.volumes {
        return;
    }
    request.requested = false;
    let Some(pos) = request.position.take().or_else(|| cursor.position()) else { return };
    if state.view != ViewMode::Scene {
        return;
    }
    match pick_at(pos, &cams, &mut ray_cast, &bounded, &editor_only, &parents, &models, &state) {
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

/// Ctrl+click: the nearest object without a mesh to click that the ray hits
/// (`editor_runtime::scene_pick::VolumePickers`: colliders and triggers,
/// particle emitters). Nothing hit is like a click on nothing.
pub fn process_volume_pick(
    mut request: ResMut<PickRequest>,
    state: Res<EditorState>,
    cams: Query<(&Camera, &GlobalTransform), With<EditorCamera>>,
    cursor: crate::synthetic_input::EditorCursor,
    mut commands: Commands,
) {
    if !request.requested || !request.volumes {
        return;
    }
    request.requested = false;
    let additive = request.additive;
    let Some(pos) = request.position.take().or_else(|| cursor.position()) else { return };
    if state.view != ViewMode::Scene {
        return;
    }
    let Some((camera, cam_t)) = cams.iter().next() else { return };
    let Ok(ray) = camera.viewport_to_world(cam_t, pos) else { return };
    commands.queue(move |world: &mut World| {
        let hit = editor_runtime::scene_pick::VolumePickers::pick(world, ray).map(|(e, _)| e);
        let mut selection = world.resource_mut::<Selection>();
        match hit {
            Some(e) if additive => selection.toggle(e),
            Some(e) => selection.set(e),
            None if !additive => selection.clear(),
            None => {}
        }
    });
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
        Has<Camera2d>,
        Has<Sprite>,
        Has<Mesh2d>,
    ), Without<EditorOnly>>();
    let mut hits: Vec<Entity> = Vec::new();
    for (e, gt, aabb, vis, mesh_3d, point, spot, dir, cam_3d, cam_2d, sprite, mesh_2d) in q.iter(world) {
        let (mesh, cam) = (mesh_3d || sprite || mesh_2d, cam_3d || cam_2d);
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
