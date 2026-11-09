//! Keeping the loaded meshes in step with the scene (runs in the editor and
//! in built games):
//! - the project's area costs (Project Settings ▸ Navigation) go into
//!   [`NavMeshes::filter`] when the settings change;
//! - carving obstacles (Play only): each [`NavMeshObstacle`] with Carve runs
//!   its own [`NavCarveState`]: its move (Bevy's change of its transform) is
//!   the event; past `move_threshold` it lifts its hole and, once it stood
//!   still for `time_to_stationary`, cuts it where it is now. Only those
//!   transitions ask for the meshes to be cut again ([`NavCarving`]);
//! - the scene's [`NavMeshLink`]s are snapped onto every mesh when one of
//!   them is added, edited, moved or removed, and when a mesh is loaded,
//!   baked or cut.

use std::sync::Arc;

use bevy::platform::collections::HashMap;
use bevy::prelude::*;

use super::carve::{NavObstacleOutline, carve};
use super::{
    AREA_WALKABLE, NavCarveState, NavMeshLink, NavMeshModifierVolume, NavMeshObstacle, NavMeshes, NavObstacleShape, NavObstacleState,
    OffMeshLink,
};
use crate::EditorOnly;
use crate::play::SimulationState;
use crate::project::GameSettings;
use crate::shape_edit::{EditShape, ShapeEditor};

/// A carved obstacle that turned more than this (radians) cuts again.
const TURN_THRESHOLD: f32 = 0.05;

/// The carving obstacles' outlines where their holes are (not yet grown by
/// an agent radius: each mesh grows them by its own).
#[derive(Resource, Default)]
pub struct NavCarving {
    pub outlines: HashMap<Entity, NavObstacleOutline>,
    /// Set by an obstacle that cut or lifted its hole: the meshes are cut again.
    recarve: bool,
}

pub(super) fn build(app: &mut App) {
    app.init_resource::<NavCarving>()
        .add_systems(
            PreUpdate,
            (
                sync_area_costs.run_if(resource_exists_and_changed::<GameSettings>),
                update_obstacles.run_if(in_state(SimulationState::Playing)),
                apply_upkeep,
            )
                .chain()
                .after(super::load_navmeshes),
        )
        .add_systems(OnEnter(SimulationState::Editing), stop_carving);
}

/// Project Settings ▸ Navigation changed: the area costs paths use.
fn sync_area_costs(settings: Res<GameSettings>, mut meshes: ResMut<NavMeshes>) {
    let filter = settings.navigation.filter();
    if meshes.filter != filter {
        meshes.filter = filter;
    }
}

/// What an obstacle's step does to its hole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CarveAction {
    Keep,
    /// Cut (again) where it is now.
    Cut,
    /// Lift its hole.
    Lift,
}

/// One frame of a carving obstacle (pure): its state, whether it was
/// edited or moved this frame, where it is, the frame's seconds.
pub(crate) fn carve_step(o: &NavMeshObstacle, state: NavCarveState, edited: bool, moved: bool, at: (Vec3, Quat), dt: f32) -> (NavCarveState, CarveAction) {
    let cut = (NavCarveState::Carved { position: at.0, rotation: at.1 }, CarveAction::Cut);
    let wait = NavCarveState::Waiting { still_for: 0.0 };
    if !o.carve {
        return match state {
            NavCarveState::Carved { .. } => (NavCarveState::NotCarving, CarveAction::Lift),
            _ => (NavCarveState::NotCarving, CarveAction::Keep),
        };
    }
    match state {
        NavCarveState::NotCarving => {
            if o.carve_only_stationary {
                (wait, CarveAction::Keep)
            } else {
                cut
            }
        }
        NavCarveState::Waiting { still_for } => {
            if moved || edited {
                (wait, CarveAction::Keep)
            } else if still_for + dt >= o.time_to_stationary {
                cut
            } else {
                (NavCarveState::Waiting { still_for: still_for + dt }, CarveAction::Keep)
            }
        }
        NavCarveState::Carved { position, rotation } => {
            let far = at.0.distance(position) > o.move_threshold.max(0.0) || at.1.angle_between(rotation) > TURN_THRESHOLD;
            if edited {
                cut
            } else if moved && far {
                if o.carve_only_stationary { (wait, CarveAction::Lift) } else { cut }
            } else {
                (state, CarveAction::Keep)
            }
        }
    }
}

/// Play: run every obstacle's carve state.
#[allow(clippy::type_complexity)]
fn update_obstacles(
    mut commands: Commands,
    time: Res<Time>,
    mut carving: ResMut<NavCarving>,
    mut obstacles: Query<(Entity, Ref<NavMeshObstacle>, Ref<GlobalTransform>, Option<&mut NavObstacleState>), Without<EditorOnly>>,
    mut removed: RemovedComponents<NavMeshObstacle>,
) {
    for e in removed.read() {
        if carving.outlines.remove(&e).is_some() {
            carving.recarve = true;
        }
    }
    let dt = time.delta_secs();
    for (e, obstacle, global, state) in &mut obstacles {
        let current = state.as_ref().map_or(NavCarveState::NotCarving, |s| s.carving);
        let at = (global.translation(), global.to_scale_rotation_translation().1);
        let (next, action) = carve_step(&obstacle, current, obstacle.is_changed(), global.is_changed(), at, dt);
        match action {
            CarveAction::Cut => {
                carving.outlines.insert(e, NavObstacleOutline::of(&obstacle, &global));
                carving.recarve = true;
            }
            CarveAction::Lift => {
                if carving.outlines.remove(&e).is_some() {
                    carving.recarve = true;
                }
            }
            CarveAction::Keep => {}
        }
        match state {
            Some(mut s) => {
                if s.carving != next {
                    s.carving = next;
                }
            }
            None => {
                commands.entity(e).insert(NavObstacleState { carving: next });
            }
        }
    }
}

/// Back in Edit mode: no holes, and the obstacles' Play state goes.
fn stop_carving(mut commands: Commands, mut carving: ResMut<NavCarving>, states: Query<Entity, With<NavObstacleState>>) {
    for e in &states {
        commands.entity(e).remove::<NavObstacleState>();
    }
    if !carving.outlines.is_empty() {
        carving.outlines.clear();
        carving.recarve = true;
    }
}

/// Cut the meshes again and snap the scene's links onto them, when an
/// obstacle asked, a link changed or a mesh was loaded or baked.
#[allow(clippy::type_complexity)]
fn apply_upkeep(
    mut carving: ResMut<NavCarving>,
    links: Query<(Entity, Ref<NavMeshLink>, Ref<GlobalTransform>), Without<EditorOnly>>,
    mut removed_links: RemovedComponents<NavMeshLink>,
    settings: Option<Res<GameSettings>>,
    mut meshes: ResMut<NavMeshes>,
) {
    let links_removed = removed_links.read().count() > 0;
    let links_changed = links_removed || links.iter().any(|(_, l, g)| l.is_changed() || g.is_changed());
    let recarve = carving.recarve;
    if recarve {
        carving.recarve = false;
    }
    let fresh = meshes.meshes.iter().any(|m| m.needs_upkeep);
    if !recarve && !links_changed && !fresh {
        return;
    }
    let nav = settings.map(|s| s.navigation.clone()).unwrap_or_default();
    let mut placed: Vec<(Entity, Vec3, Vec3, OffMeshLink)> = links
        .iter()
        .filter(|(_, l, _)| l.activated)
        .map(|(e, l, g)| {
            let link = OffMeshLink {
                width: l.width.max(0.0),
                bidirectional: l.bidirectional,
                area: nav.area_index(&l.area).unwrap_or(AREA_WALKABLE),
                cost: l.override_cost.then_some(l.cost_modifier.max(0.0)),
                motion: l.motion,
                owner: Some(e),
                ..default()
            };
            (e, g.transform_point(l.start), g.transform_point(l.end), link)
        })
        .collect();
    placed.sort_by_key(|p| p.0.to_bits());
    let mut outlines: Vec<(Entity, &NavObstacleOutline)> = carving.outlines.iter().map(|(e, o)| (*e, o)).collect();
    outlines.sort_by_key(|o| o.0.to_bits());
    for m in meshes.meshes.iter_mut() {
        if recarve || m.needs_upkeep {
            m.data = if outlines.is_empty() {
                m.base.clone()
            } else {
                let grown: Vec<NavObstacleOutline> = outlines.iter().map(|(_, o)| o.grown(m.base.settings.agent_radius)).collect();
                Arc::new(carve(&m.base, &grown))
            };
        }
        let snap = (m.data.settings.agent_radius * 2.0).max(0.5);
        m.links = placed.iter().filter_map(|(_, a, b, l)| super::links::place(&m.data, *a, *b, snap + l.width * 0.5, *l)).collect();
        m.needs_upkeep = false;
    }
}

// ---------------------------------------------------------------------------
// Scene view handles (Edit Obstacle, Edit Volume)
// ---------------------------------------------------------------------------

pub(super) const OBSTACLE_SHAPE: ShapeEditor = ShapeEditor { label: "Edit Obstacle", read: read_obstacle, write: write_obstacle };
pub(super) const VOLUME_SHAPE: ShapeEditor = ShapeEditor { label: "Edit Volume", read: read_volume, write: write_volume };

fn read_obstacle(world: &World, e: Entity) -> Option<EditShape> {
    let o = world.get::<NavMeshObstacle>(e)?;
    Some(match o.shape {
        NavObstacleShape::Box => EditShape::Box { center: o.center, size: o.size },
        NavObstacleShape::Capsule => EditShape::Cylinder { center: o.center, radius: o.radius, height: o.height },
    })
}

fn write_obstacle(world: &mut World, e: Entity, shape: EditShape) {
    let Some(mut o) = world.get_mut::<NavMeshObstacle>(e) else { return };
    match shape {
        EditShape::Box { center, size } => {
            o.center = center;
            o.size = size.abs();
        }
        EditShape::Cylinder { center, radius, height } => {
            o.center = center;
            o.radius = radius.abs();
            o.height = height.abs();
        }
        EditShape::Capsule { center, radius, length } => {
            o.center = center;
            o.radius = radius.abs();
            o.height = length.abs() + radius.abs() * 2.0;
        }
        EditShape::Sphere { center, radius } => {
            o.center = center;
            o.radius = radius.abs();
        }
    }
}

fn read_volume(world: &World, e: Entity) -> Option<EditShape> {
    let v = world.get::<NavMeshModifierVolume>(e)?;
    Some(EditShape::Box { center: v.center, size: v.size })
}

fn write_volume(world: &mut World, e: Entity, shape: EditShape) {
    let Some(mut v) = world.get_mut::<NavMeshModifierVolume>(e) else { return };
    if let EditShape::Box { center, size } = shape {
        v.center = center;
        v.size = size.abs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carving_obstacle_cuts_once_still_and_lifts_its_hole_when_it_moves() {
        let o = NavMeshObstacle { carve: true, ..default() };
        let here = (Vec3::ZERO, Quat::IDENTITY);
        // Added: it waits to stand still.
        let (s, a) = carve_step(&o, NavCarveState::NotCarving, true, true, here, 0.1);
        assert_eq!(a, CarveAction::Keep);
        assert_eq!(s, NavCarveState::Waiting { still_for: 0.0 });
        // Still for 0.3 s, then 0.6 s: it cuts.
        let (s, a) = carve_step(&o, s, false, false, here, 0.3);
        assert_eq!(a, CarveAction::Keep);
        let (s, a) = carve_step(&o, s, false, false, here, 0.3);
        assert_eq!(a, CarveAction::Cut);
        assert!(matches!(s, NavCarveState::Carved { .. }));
        // A nudge under the threshold keeps the hole; a real move lifts it.
        let (s, a) = carve_step(&o, s, false, true, (Vec3::new(0.05, 0.0, 0.0), Quat::IDENTITY), 0.1);
        assert_eq!(a, CarveAction::Keep);
        let (s, a) = carve_step(&o, s, false, true, (Vec3::new(1.0, 0.0, 0.0), Quat::IDENTITY), 0.1);
        assert_eq!((s, a), (NavCarveState::Waiting { still_for: 0.0 }, CarveAction::Lift));
        // Without "only stationary" it cuts again straight away where it is.
        let moving = NavMeshObstacle { carve: true, carve_only_stationary: false, ..default() };
        let (s, a) = carve_step(&moving, NavCarveState::Carved { position: Vec3::ZERO, rotation: Quat::IDENTITY }, false, true, (Vec3::X, Quat::IDENTITY), 0.1);
        assert_eq!(a, CarveAction::Cut);
        assert_eq!(s, NavCarveState::Carved { position: Vec3::X, rotation: Quat::IDENTITY });
        // Carve turned off: the hole goes.
        let off = NavMeshObstacle { carve: false, ..default() };
        assert_eq!(carve_step(&off, s, true, false, here, 0.1), (NavCarveState::NotCarving, CarveAction::Lift));
    }
}
