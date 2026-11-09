//! [`TrailRenderer`]: a ribbon left behind a moving object (Unity's TrailRenderer).

use std::collections::VecDeque;

use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;

use super::ribbon::{RibbonBuffers, RibbonPoint, build_ribbon};
use super::{LineAlignment, LineColor, LineTextureMode, LineWidth, RibbonMaterials, empty_ribbon_mesh, facing, facing_camera, show_ribbon, write_ribbon_mesh};
use crate::components::EditorOnly;
use crate::instantiate::InPool;

/// Leaves a trail behind the object as it moves (sword swings, bullets,
/// dashes). Like Unity's, it also draws while editing when the object is
/// moved in the Scene view. The trail starts afresh when Play starts and
/// stops, and when the object is taken from an object pool; [`clear_trail`]
/// (scripts: `trail_clear`) empties it, e.g. after a teleport.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct TrailRenderer {
    /// Seconds a point of the trail lives (Unity's Time).
    pub time: f32,
    /// A new point is added once the object is this far from the last one
    /// (world units).
    pub min_vertex_distance: f32,
    /// Width along the trail (world units; 0 = at the object, 1 = the tail).
    pub width: LineWidth,
    /// Colour along the trail (0 = at the object, 1 = the tail); it
    /// multiplies the material's colour (above 1 glows with bloom).
    pub color: LineColor,
    /// Add points while moving. Off: no new points; the trail fades away.
    pub emitting: bool,
    pub alignment: LineAlignment,
    pub texture_mode: LineTextureMode,
    /// A material file. Empty: the built-in unlit, alpha-blended white.
    #[reflect(@crate::AssetField::Material)]
    pub material: String,
}

impl Default for TrailRenderer {
    fn default() -> Self {
        Self {
            time: 0.5,
            min_vertex_distance: 0.1,
            width: LineWidth::StartEnd { start: 0.2, end: 0.0 },
            color: LineColor::StartEnd { start: Color::WHITE, end: Color::WHITE.with_alpha(0.0) },
            emitting: true,
            alignment: LineAlignment::View,
            texture_mode: LineTextureMode::Stretch,
            material: String::new(),
        }
    }
}

/// A point the object left behind: where, and when (seconds of `Time`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailPoint {
    pub position: Vec3,
    pub born: f32,
}

/// Runtime state of a [`TrailRenderer`] (not saved): its points, its mesh
/// and the entity that draws it. Removing it despawns that entity.
#[derive(Component)]
pub struct TrailRendererState {
    /// The helper entity drawing the trail.
    pub render: Entity,
    /// Oldest first.
    points: VecDeque<TrailPoint>,
    mesh: Handle<Mesh>,
    material_path: String,
    scratch: Vec<RibbonPoint>,
    buffers: RibbonBuffers,
    /// The mesh holds a trail to draw.
    drawable: bool,
}

impl TrailRendererState {
    /// Forget the trail (Unity's `TrailRenderer.Clear`).
    pub fn clear(&mut self) {
        self.points.clear();
    }

    /// The points left behind, oldest first.
    pub fn points(&self) -> impl Iterator<Item = &TrailPoint> {
        self.points.iter()
    }
}

/// Runtime marker on the helper entity that draws a trail.
#[derive(Component, Clone, Copy, Debug)]
pub struct TrailRenderMesh {
    pub trail: Entity,
}

/// Empty a trail now (scripts' `trail_clear`; Rust code can call
/// [`TrailRendererState::clear`]).
pub fn clear_trail(world: &mut World, entity: Entity) -> Result<(), String> {
    if world.get::<TrailRenderer>(entity).is_none() {
        return Err(format!("{entity} has no TrailRenderer"));
    }
    if let Some(mut state) = world.get_mut::<TrailRendererState>(entity) {
        state.clear();
    }
    Ok(())
}

/// One frame of a trail: drop the points older than `trail.time`, and while
/// emitting add the object's `position` when it is at least
/// `min_vertex_distance` from the last point (or when there is none).
/// Returns whether the points changed.
pub fn step_trail(points: &mut VecDeque<TrailPoint>, position: Vec3, now: f32, trail: &TrailRenderer) -> bool {
    let before = points.len();
    let life = trail.time.max(0.0);
    while points.front().is_some_and(|p| now - p.born >= life) {
        points.pop_front();
    }
    let mut changed = points.len() != before;
    if trail.emitting {
        let far_enough = match points.back() {
            None => true,
            Some(last) => last.position.distance(position) >= trail.min_vertex_distance.max(1e-4),
        };
        if far_enough {
            points.push_back(TrailPoint { position, born: now });
            changed = true;
        }
    }
    changed
}

/// The ribbon points of a trail, from the object (`head`: its position while
/// emitting) back to the oldest point; width and colour by age (0 at the
/// object, 1 at `trail.time`).
pub fn trail_ribbon_points(points: &VecDeque<TrailPoint>, head: Option<Vec3>, now: f32, trail: &TrailRenderer, out: &mut Vec<RibbonPoint>) {
    out.clear();
    let life = trail.time.max(1e-4);
    if let Some(at) = head
        && points.back().is_none_or(|last| last.position.distance(at) > 1e-4)
    {
        out.push(RibbonPoint { position: at, width: trail.width.at(0.0), color: trail.color.at(0.0) });
    }
    for p in points.iter().rev() {
        let t = ((now - p.born) / life).clamp(0.0, 1.0);
        out.push(RibbonPoint { position: p.position, width: trail.width.at(t), color: trail.color.at(t) });
    }
}

pub(crate) fn start_trails(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: RibbonMaterials,
    new: Query<(Entity, &TrailRenderer, Option<&Name>), Without<TrailRendererState>>,
) {
    if !materials.ready() {
        return;
    }
    for (entity, trail, name) in &new {
        let Some(material) = materials.get(&trail.material) else { continue };
        let mesh = meshes.add(empty_ribbon_mesh());
        let label = name.map(|n| n.as_str()).unwrap_or("Trail");
        let render = commands
            .spawn((
                Name::new(format!("{label} (trail)")),
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material),
                Transform::IDENTITY,
                Visibility::Hidden,
                NoFrustumCulling,
                NotShadowCaster,
                NotShadowReceiver,
                EditorOnly,
                TrailRenderMesh { trail: entity },
            ))
            .id();
        commands.entity(entity).insert(TrailRendererState {
            render,
            points: VecDeque::new(),
            mesh,
            material_path: trail.material.trim().to_string(),
            scratch: Vec::new(),
            buffers: RibbonBuffers::default(),
            drawable: false,
        });
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn update_trails(
    time: Res<Time>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: RibbonMaterials,
    cameras: Query<(Ref<Camera>, Ref<GlobalTransform>), With<Camera3d>>,
    mut trails: Query<(Entity, Ref<TrailRenderer>, Ref<GlobalTransform>, &InheritedVisibility, &mut TrailRendererState, Has<InPool>)>,
    mut renders: Query<
        (&mut Visibility, &mut InheritedVisibility, &mut MeshMaterial3d<StandardMaterial>),
        (With<TrailRenderMesh>, Without<TrailRenderer>),
    >,
) {
    let now = time.elapsed_secs();
    let (eye, _) = facing_camera(&cameras);
    for (entity, trail, xf, inherited, mut state, in_pool) in &mut trails {
        let Ok((mut visibility, mut render_inherited, mut material)) = renders.get_mut(state.render) else {
            commands.entity(entity).remove::<TrailRendererState>();
            continue;
        };
        // Waiting in a pool: hidden; the trail starts afresh when it is taken.
        if in_pool {
            show_ribbon(&mut visibility, &mut render_inherited, false);
            continue;
        }
        let state = &mut *state;
        if trail.is_changed() && trail.material.trim() != state.material_path {
            state.material_path = trail.material.trim().to_string();
            if let Some(m) = materials.get(&state.material_path) {
                material.0 = m;
            }
        }
        let position = xf.translation();
        step_trail(&mut state.points, position, now, &trail);
        let head = trail.emitting.then_some(position);
        trail_ribbon_points(&state.points, head, now, &trail, &mut state.scratch);
        // Nothing to draw now and nothing drawn: no mesh work at all (a
        // trail standing still keeps at most one point).
        if state.scratch.len() < 2 && !state.drawable {
            continue;
        }
        build_ribbon(&state.scratch, false, facing(trail.alignment, eye, &xf), trail.texture_mode, &mut state.buffers);
        state.drawable = !state.buffers.is_empty();
        if state.drawable
            && let Some(mut mesh) = meshes.get_mut(&state.mesh)
        {
            write_ribbon_mesh(&mut mesh, &mut state.buffers);
        }
        show_ribbon(&mut visibility, &mut render_inherited, state.drawable && inherited.get());
    }
}

/// The component was removed (or its object despawned): drop the state.
pub(crate) fn remove_trail_state(ev: On<Remove, TrailRenderer>, mut commands: Commands) {
    if let Ok(mut ec) = commands.get_entity(ev.entity) {
        ec.try_remove::<TrailRendererState>();
    }
}

pub(crate) fn despawn_trail_mesh(ev: On<Remove, TrailRendererState>, q: Query<&TrailRendererState>, mut commands: Commands) {
    if let Ok(state) = q.get(ev.entity) {
        commands.entity(state.render).try_despawn();
    }
}

/// Taken from a pool (its `InPool` mark removed): the trail starts where the
/// object is now, not where it was released.
pub(crate) fn clear_trail_taken_from_pool(ev: On<Remove, InPool>, mut q: Query<&mut TrailRendererState>) {
    if let Ok(mut state) = q.get_mut(ev.entity) {
        state.clear();
    }
}

/// Play started or stopped.
pub(crate) fn clear_all_trails(mut q: Query<&mut TrailRendererState>) {
    for mut state in &mut q {
        state.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trail_adds_points_as_it_moves_and_forgets_old_ones() {
        let trail = TrailRenderer { time: 1.0, min_vertex_distance: 0.5, ..default() };
        let mut points = VecDeque::new();
        assert!(step_trail(&mut points, Vec3::ZERO, 0.0, &trail), "the first point");
        assert!(!step_trail(&mut points, Vec3::new(0.2, 0.0, 0.0), 0.1, &trail), "too close for a new point");
        assert!(step_trail(&mut points, Vec3::new(0.6, 0.0, 0.0), 0.2, &trail));
        assert_eq!(points.len(), 2);
        // At t = 1.0 the first point (born at 0) is a second old.
        assert!(step_trail(&mut points, Vec3::new(0.6, 0.0, 0.0), 1.0, &trail));
        assert_eq!(points.iter().map(|p| p.born).collect::<Vec<_>>(), vec![0.2]);
        // Not emitting: points only age out.
        let off = TrailRenderer { emitting: false, ..trail.clone() };
        assert!(!step_trail(&mut points, Vec3::new(5.0, 0.0, 0.0), 1.1, &off));
        assert!(step_trail(&mut points, Vec3::new(5.0, 0.0, 0.0), 1.3, &off));
        assert!(points.is_empty());
    }

    #[test]
    fn a_trail_runs_from_the_object_to_its_oldest_point() {
        let trail = TrailRenderer {
            time: 2.0,
            width: LineWidth::StartEnd { start: 1.0, end: 0.0 },
            color: LineColor::StartEnd { start: Color::WHITE, end: Color::WHITE.with_alpha(0.0) },
            ..default()
        };
        let points: VecDeque<TrailPoint> =
            [TrailPoint { position: Vec3::ZERO, born: 0.0 }, TrailPoint { position: Vec3::X, born: 1.0 }].into_iter().collect();
        let mut out = Vec::new();
        trail_ribbon_points(&points, Some(Vec3::new(2.0, 0.0, 0.0)), 1.0, &trail, &mut out);
        assert_eq!(out.iter().map(|p| p.position.x).collect::<Vec<_>>(), vec![2.0, 1.0, 0.0], "head first");
        assert_eq!(out[0].width, 1.0);
        assert_eq!(out[1].width, 1.0, "born just now");
        assert_eq!(out[2].width, 0.5, "half its life gone");
        assert!((out[2].color.alpha - 0.5).abs() < 1e-6);
        // The head on top of the newest point is not doubled.
        trail_ribbon_points(&points, Some(Vec3::X), 1.0, &trail, &mut out);
        assert_eq!(out.len(), 2);
        // Not emitting: no head.
        trail_ribbon_points(&points, None, 1.0, &trail, &mut out);
        assert_eq!(out.len(), 2);
    }
}
