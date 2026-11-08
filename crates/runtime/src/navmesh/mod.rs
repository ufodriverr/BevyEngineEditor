//! Navigation meshes, like Unity's AI Navigation package.
//!
//! - [`NavMeshSurface`] says what to bake (agent size, slope, step, voxel
//!   size; render meshes or physics colliders; all objects or its children).
//!   The editor's Bake button (or `editor.navmesh_bake`) collects the scene's
//!   triangles ([`collect`]), runs the pure bake ([`bake::bake`]) and saves
//!   the result as a `.navmesh` file in `assets/`, named in the surface's
//!   `data` field, so built games load it too ([`load_navmeshes`]).
//! - [`NavMeshModifier`] leaves an object out of the bake or makes its
//!   surfaces never walkable.
//! - [`NavMeshAgent`] walks to a destination along the mesh (the physics
//!   crate moves it; [`NavAgentRequest`] asks it to, `this.set_destination(v)`
//!   in scripts). Its live state is [`NavAgentState`].
//! - [`NavMeshes`] holds the loaded meshes and answers queries:
//!   [`NavMeshData::find_path`], [`NavMeshData::nearest_point`],
//!   [`NavMeshData::raycast`], [`NavMeshData::is_on_mesh`].
//!
//! See `docs/NAVIGATION.md`.

pub mod bake;
pub mod collect;
pub mod query;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::components::ReflectLiveState;
use crate::create_menu::{CreateMenuAppExt, CreateMenuItem};
use crate::scene::SceneAppExt;

pub use bake::{BakeStats, NavMeshInput};
pub use query::{NavPoint, NavRayHit};

/// Baked navigation mesh files end with this (`scenes/level1.navmesh`).
pub const NAVMESH_EXTENSION: &str = "navmesh";

// ---------------------------------------------------------------------------
// Bake settings and the baked data
// ---------------------------------------------------------------------------

/// What a bake builds for (Unity's Agent Type settings plus the voxel size).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct NavMeshBuildSettings {
    /// How close the agent's center may come to walls (the mesh is shrunk by it).
    pub agent_radius: f32,
    /// Places lower than this (under a table, a low ceiling) are left out.
    pub agent_height: f32,
    /// Steepest walkable slope, in degrees.
    pub max_slope: f32,
    /// Highest step (stairs, curbs) the agent walks up.
    pub step_height: f32,
    /// Horizontal voxel size (Unity's Voxel Size): smaller is more exact and slower.
    pub cell_size: f32,
    /// Vertical voxel size.
    pub cell_height: f32,
    /// Islands smaller than this (square meters) are dropped (Unity's Min Region Area).
    pub min_region_area: f32,
}

impl Default for NavMeshBuildSettings {
    fn default() -> Self {
        Self {
            agent_radius: 0.5,
            agent_height: 2.0,
            max_slope: 45.0,
            step_height: 0.4,
            cell_size: 0.1667,
            cell_height: 0.0833,
            min_region_area: 2.0,
        }
    }
}

impl NavMeshBuildSettings {
    /// Settings a bake can run with, or what is wrong with them.
    pub fn validate(&self) -> Result<(), String> {
        let finite = [
            self.agent_radius,
            self.agent_height,
            self.max_slope,
            self.step_height,
            self.cell_size,
            self.cell_height,
            self.min_region_area,
        ]
        .iter()
        .all(|v| v.is_finite());
        if !finite {
            return Err("the NavMesh settings must be numbers".into());
        }
        if self.cell_size < 0.01 {
            return Err(format!("cell size {} is too small (at least 0.01)", self.cell_size));
        }
        if self.cell_height < 0.005 {
            return Err(format!("cell height {} is too small (at least 0.005)", self.cell_height));
        }
        if self.agent_radius < 0.0 || self.step_height < 0.0 || self.min_region_area < 0.0 {
            return Err("agent radius, step height and min region area can't be negative".into());
        }
        if self.agent_height <= 0.0 {
            return Err("agent height must be above 0".into());
        }
        if !(0.0..=90.0).contains(&self.max_slope) {
            return Err(format!("max slope {} must be 0..90 degrees", self.max_slope));
        }
        Ok(())
    }
}

/// A baked navigation mesh: convex polygons with the portals between them.
/// Saved as a `.navmesh` file (RON).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NavMeshData {
    /// File format version.
    pub version: u32,
    /// What it was baked for.
    pub settings: NavMeshBuildSettings,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    /// World-space vertices the polygons index.
    pub vertices: Vec<Vec3>,
    pub polygons: Vec<NavPoly>,
}

/// One convex polygon of the mesh.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NavPoly {
    /// Indices into [`NavMeshData::vertices`], counter-clockwise seen from above.
    pub vertices: Vec<u32>,
    /// The polygons it touches, each through a portal (a piece of its edge).
    pub links: Vec<NavLink>,
    /// Its connected island (polygons of different regions never connect).
    pub region: u32,
}

/// A walkable connection to another polygon: the shared edge piece `a`..`b`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NavLink {
    pub to: u32,
    pub a: Vec3,
    pub b: Vec3,
}

/// The current file format.
pub const NAVMESH_VERSION: u32 = 1;

impl NavMeshData {
    pub fn to_ron(&self) -> Result<String, String> {
        ron::to_string(self).map_err(|e| e.to_string())
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str::<Self>(text).map_err(|e| e.to_string())
    }

    /// Read a `.navmesh` file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Write a `.navmesh` file (its folder is made when missing).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(path, self.to_ron()?).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Walkable area in square meters (the polygons seen from above).
    pub fn area(&self) -> f32 {
        (0..self.polygons.len()).map(|p| self.poly_area_xz(p)).sum()
    }

    /// How many connected islands it has.
    pub fn region_count(&self) -> usize {
        let mut regions: Vec<u32> = self.polygons.iter().map(|p| p.region).collect();
        regions.sort_unstable();
        regions.dedup();
        regions.len()
    }
}

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

/// Which objects a [`NavMeshSurface`] bakes (Unity's Collect Objects).
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum NavCollectObjects {
    /// Every object in the scene.
    #[default]
    All,
    /// This object and its children only.
    Children,
}

/// What a [`NavMeshSurface`] bakes from (Unity's Use Geometry).
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum NavMeshGeometry {
    /// The meshes that are drawn.
    #[default]
    RenderMeshes,
    /// The physics colliders (`Collider3d`; triggers are left out).
    PhysicsColliders,
}

/// Bakes a navigation mesh (Unity's NavMeshSurface): select it and press
/// Bake in the Inspector (or GameObject > AI > NavMesh Surface to make one).
/// The mesh is saved to the file in `data`, which built games load.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct NavMeshSurface {
    /// How close agents' centers come to walls.
    pub agent_radius: f32,
    /// Places lower than this are left out.
    pub agent_height: f32,
    /// Steepest walkable slope (degrees).
    pub max_slope: f32,
    /// Highest step agents walk up.
    pub step_height: f32,
    /// Horizontal voxel size (Unity's Voxel Size): smaller is more exact and slower.
    pub cell_size: f32,
    /// Vertical voxel size.
    pub cell_height: f32,
    /// Islands smaller than this (square meters) are dropped.
    pub min_region_area: f32,
    /// Every object, or this object and its children.
    pub collect: NavCollectObjects,
    /// Render meshes or physics colliders.
    pub use_geometry: NavMeshGeometry,
    /// Only objects on these layers (a collider's layer; objects without one
    /// are on "Default"). Empty: every layer.
    pub include_layers: Vec<String>,
    /// The baked mesh file (relative to assets). Bake fills it in:
    /// `<scene folder>/<scene>.navmesh` unless you name one.
    pub data: String,
}

impl Default for NavMeshSurface {
    fn default() -> Self {
        let s = NavMeshBuildSettings::default();
        Self {
            agent_radius: s.agent_radius,
            agent_height: s.agent_height,
            max_slope: s.max_slope,
            step_height: s.step_height,
            cell_size: s.cell_size,
            cell_height: s.cell_height,
            min_region_area: s.min_region_area,
            collect: NavCollectObjects::All,
            use_geometry: NavMeshGeometry::RenderMeshes,
            include_layers: Vec::new(),
            data: String::new(),
        }
    }
}

impl NavMeshSurface {
    pub fn build_settings(&self) -> NavMeshBuildSettings {
        NavMeshBuildSettings {
            agent_radius: self.agent_radius,
            agent_height: self.agent_height,
            max_slope: self.max_slope,
            step_height: self.step_height,
            cell_size: self.cell_size,
            cell_height: self.cell_height,
            min_region_area: self.min_region_area,
        }
    }
}

/// What a [`NavMeshModifier`] makes of an object's surfaces.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum NavArea {
    #[default]
    Walkable,
    /// Never walkable (it still blocks agents).
    NotWalkable,
}

/// Changes how an object is baked (Unity's NavMeshModifier).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct NavMeshModifier {
    /// Leave the object out of the bake (it neither carries nor blocks agents).
    pub ignore_from_build: bool,
    /// Use `area` for its surfaces instead of their slope.
    pub override_area: bool,
    pub area: NavArea,
    /// Also for its children.
    pub apply_to_children: bool,
}

impl Default for NavMeshModifier {
    fn default() -> Self {
        Self { ignore_from_build: false, override_area: true, area: NavArea::NotWalkable, apply_to_children: true }
    }
}

/// Walks along the baked mesh to a destination (Unity's NavMeshAgent).
/// Scripts: `this.set_destination(v)`; game code: a [`NavAgentRequest`].
/// It moves its object directly, kept on the mesh; with a
/// `CharacterController3d` it steers the controller instead (which then
/// walks, collides and falls; the controller's speed caps the agent's).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct NavMeshAgent {
    /// Top speed (units/second).
    pub speed: f32,
    /// Turning speed (degrees/second).
    pub angular_speed: f32,
    /// How fast it speeds up and slows down (units/second²).
    pub acceleration: f32,
    /// It stops this close to the destination.
    pub stopping_distance: f32,
    /// Slow down before the destination (off: arrive at full speed).
    pub auto_braking: bool,
    /// Its size, for keeping apart from other agents.
    pub radius: f32,
    pub height: f32,
    /// Turn to face where it walks.
    pub update_rotation: bool,
    /// Push apart from other agents that come closer than both radii.
    pub avoidance: bool,
}

impl Default for NavMeshAgent {
    fn default() -> Self {
        Self {
            speed: 3.5,
            angular_speed: 120.0,
            acceleration: 8.0,
            stopping_distance: 0.0,
            auto_braking: true,
            radius: 0.5,
            height: 2.0,
            update_rotation: true,
            avoidance: true,
        }
    }
}

/// Where a [`NavMeshAgent`] is with its path (one explicit state).
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum NavPathStatus {
    /// No destination.
    #[default]
    Idle,
    /// A destination, but no navigation mesh is loaded yet: the path is made when one is.
    Pending,
    /// Walking its path.
    Following,
    /// At the destination (within the stopping distance); the path is kept.
    Arrived,
    /// The destination can't be reached (or isn't near the mesh).
    Unreachable,
}

/// A [`NavMeshAgent`]'s live state (Play mode; shown in the Inspector, read
/// by scripts as `this.has_path` / `this.remaining_distance`).
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, LiveState)]
pub struct NavAgentState {
    pub status: NavPathStatus,
    pub destination: Option<Vec3>,
    /// The path's corners, from where it started to the destination.
    pub path: Vec<Vec3>,
    /// The corner it walks toward (an index into `path`).
    pub corner: usize,
    pub velocity: Vec3,
    /// Distance left along the path (0 without one).
    pub remaining_distance: f32,
    /// `nav_stop()`: it brakes and waits until `nav_resume()`.
    pub stopped: bool,
    /// The surface and polygon it stands on.
    #[reflect(ignore)]
    pub on_mesh: Option<(Entity, u32)>,
}

impl NavAgentState {
    /// Unity's hasPath: it has a path (walking it, or arrived at its end).
    pub fn has_path(&self) -> bool {
        matches!(self.status, NavPathStatus::Following | NavPathStatus::Arrived)
    }

    /// Unity's pathPending: a destination waits for a mesh.
    pub fn path_pending(&self) -> bool {
        self.status == NavPathStatus::Pending
    }
}

/// What an agent is asked to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NavAgentCommand {
    /// Walk to this point (Unity's SetDestination).
    SetDestination(Vec3),
    /// Brake and wait (Unity's isStopped = true).
    Stop,
    /// Go on after `Stop`.
    Resume,
    /// Forget the path and destination (Unity's ResetPath).
    ResetPath,
    /// Jump to a point on the mesh (Unity's Warp); the path is dropped.
    Warp(Vec3),
}

/// Ask a [`NavMeshAgent`] to do something; applied by the agent system the
/// same frame (scripts send these after they ran).
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct NavAgentRequest {
    pub entity: Entity,
    pub command: NavAgentCommand,
}

// ---------------------------------------------------------------------------
// The loaded meshes
// ---------------------------------------------------------------------------

/// One surface's loaded mesh.
#[derive(Clone, Debug)]
pub struct LoadedNavMesh {
    pub surface: Entity,
    /// The file it came from (relative to assets).
    pub path: String,
    pub data: Arc<NavMeshData>,
}

/// Every loaded navigation mesh, one per [`NavMeshSurface`]. Changes only
/// when a mesh is loaded, baked or dropped (so `is_changed` is that event).
#[derive(Resource, Default, Clone, Debug)]
pub struct NavMeshes {
    pub meshes: Vec<LoadedNavMesh>,
}

impl NavMeshes {
    pub fn get(&self, surface: Entity) -> Option<&LoadedNavMesh> {
        self.meshes.iter().find(|m| m.surface == surface)
    }

    pub fn insert(&mut self, surface: Entity, path: String, data: Arc<NavMeshData>) {
        self.remove(surface);
        self.meshes.push(LoadedNavMesh { surface, path, data });
    }

    pub fn remove(&mut self, surface: Entity) {
        self.meshes.retain(|m| m.surface != surface);
    }

    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }

    /// The point on any mesh nearest to `p` within `extent` (half size of
    /// the search box), with its surface.
    pub fn nearest(&self, p: Vec3, extent: Vec3) -> Option<(Entity, NavPoint)> {
        let mut best: Option<(f32, Entity, NavPoint)> = None;
        for m in &self.meshes {
            if let Some(hit) = m.data.nearest_point(p, extent) {
                let d = hit.point.distance_squared(p);
                if best.as_ref().is_none_or(|b| d < b.0) {
                    best = Some((d, m.surface, hit));
                }
            }
        }
        best.map(|(_, s, hit)| (s, hit))
    }

    /// The surface whose mesh is nearest to `p` (within its usual search box).
    pub fn mesh_near(&self, p: Vec3) -> Option<&LoadedNavMesh> {
        let mut best: Option<(f32, &LoadedNavMesh)> = None;
        for m in &self.meshes {
            if let Some(hit) = m.data.nearest_point(p, m.data.query_extent()) {
                let d = hit.point.distance_squared(p);
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, m));
                }
            }
        }
        best.map(|(_, m)| m)
    }

    /// A path from `from` to `to` on the mesh `from` stands on (corners,
    /// both ends included), or None when there is no mesh there or `to`
    /// can't be reached.
    pub fn find_path(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        self.mesh_near(from)?.data.find_path(from, to)
    }
}

/// What the physics crate tells the bake (the runtime doesn't know its
/// components). Registered by `editor_physics`; without it, colliders are
/// not collected and nothing counts as moving.
#[derive(Clone, Copy)]
pub struct NavMeshPhysicsHooks {
    /// The object moves in Play (a non-Static `RigidBody3d`, a
    /// `CharacterController3d`): it is never baked.
    pub moves: fn(&World, Entity) -> bool,
    /// Its collision layer, when it has a collider.
    pub layer: fn(&World, Entity) -> Option<String>,
    /// Its own collider as world-space triangles (None: no collider, or a trigger).
    pub collider_triangles: fn(&World, Entity) -> Option<Vec<[Vec3; 3]>>,
}

#[derive(Resource, Default, Clone, Copy)]
pub struct NavMeshHooks {
    pub physics: Option<NavMeshPhysicsHooks>,
}

// ---------------------------------------------------------------------------
// Plugin part
// ---------------------------------------------------------------------------

pub(crate) fn build(app: &mut App) {
    app.register_scene_component::<NavMeshSurface>("Navigation")
        .register_scene_component::<NavMeshModifier>("Navigation")
        .register_scene_component::<NavMeshAgent>("Navigation")
        .register_type::<NavAgentState>()
        .init_resource::<NavMeshes>()
        .init_resource::<NavMeshHooks>()
        .add_message::<NavAgentRequest>()
        .add_systems(PreUpdate, load_navmeshes)
        .add_create_menu_item(CreateMenuItem {
            menu: "AI",
            label: "NavMesh Surface",
            kind: "navmesh_surface",
            spawn: spawn_surface,
        });
}

/// GameObject > AI > NavMesh Surface: an object that bakes every object in the scene.
fn spawn_surface(world: &mut World, _context: Option<Entity>) -> Entity {
    world.spawn((Name::new("NavMesh Surface"), NavMeshSurface::default(), Transform::default(), Visibility::default())).id()
}

/// A surface was added or edited: load its file when it names another one
/// than the loaded mesh came from (the bake puts its result in directly).
/// A removed surface's mesh is dropped.
pub fn load_navmeshes(
    changed: Query<(Entity, &NavMeshSurface), Changed<NavMeshSurface>>,
    mut removed: RemovedComponents<NavMeshSurface>,
    assets: Option<Res<crate::retarget::ModelAssetsDir>>,
    mut meshes: ResMut<NavMeshes>,
) {
    for e in removed.read() {
        if meshes.get(e).is_some() {
            meshes.remove(e);
        }
    }
    for (e, surface) in &changed {
        let path = surface.data.trim().replace('\\', "/");
        if path.is_empty() {
            if meshes.get(e).is_some() {
                meshes.remove(e);
            }
            continue;
        }
        if meshes.get(e).is_some_and(|m| m.path == path) {
            continue;
        }
        let Some(dir) = assets.as_ref() else { continue };
        match NavMeshData::load(&dir.0.join(&path)) {
            Ok(data) => meshes.insert(e, path, Arc::new(data)),
            Err(err) => {
                warn!("NavMeshSurface {e}: can't load its NavMesh ({err}); bake it again");
                if meshes.get(e).is_some() {
                    meshes.remove(e);
                }
            }
        }
    }
}
