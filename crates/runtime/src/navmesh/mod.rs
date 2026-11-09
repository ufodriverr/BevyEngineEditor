//! Navigation meshes, like Unity's AI Navigation package.
//!
//! - [`NavMeshSurface`] says what to bake (agent size, slope, step, voxel
//!   size; render meshes or physics colliders; all objects or its children;
//!   Generate Links: drops and jumps). The editor's Bake button (or
//!   `editor.navmesh_bake`) collects the scene's triangles ([`collect`]), runs
//!   the pure bake ([`bake::bake`]) and saves the result as a `.navmesh` file
//!   in `assets/`, named in the surface's `data` field, so built games load it
//!   too ([`load_navmeshes`]).
//! - [`NavMeshModifier`] leaves an object out of the bake or gives its
//!   surfaces an area (Not Walkable, or one with a cost);
//!   [`NavMeshModifierVolume`] does the same for a box of space.
//! - [`NavMeshLink`] connects two places the mesh doesn't (a ledge to jump
//!   down, a gap, a ladder); the bake's Generate Links makes such links itself.
//! - [`NavMeshObstacle`] is something that moves: agents steer round it, and
//!   with Carve on it cuts a hole in the mesh where it stands ([`carve`]).
//! - [`NavMeshAgent`] walks to a destination along the mesh, links included
//!   (the physics crate moves it; [`NavAgentRequest`] asks it to,
//!   `this.set_destination(v)` in scripts). Its live state is
//!   [`NavAgentState`]; [`NavLinkEvent`] says when it starts and finishes a link.
//! - [`NavMeshes`] holds the loaded meshes and answers queries:
//!   [`NavMeshes::find_path_detailed`] (with the links on the way),
//!   [`NavMeshData::nearest_point`], [`NavMeshData::raycast`], [`NavMeshData::is_on_mesh`].
//! - Areas and their costs are project settings ([`NavigationSettings`],
//!   Unity's Navigation ▸ Areas).
//!
//! See `docs/NAVIGATION.md`.

pub mod bake;
pub mod carve;
pub mod collect;
mod detail;
mod links;
mod polymesh;
pub mod query;
#[cfg(test)]
mod tests;
mod upkeep;

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::components::ReflectLiveState;
use crate::create_menu::{CreateMenuAppExt, CreateMenuItem};
use crate::scene::SceneAppExt;
use crate::shape_edit::ShapeEditorAppExt;

pub use bake::{BakeStats, NavAreaVolume, NavMeshInput};
pub use carve::{NavObstacleOutline, carve};
pub use query::{NavFilter, NavPath, NavPathLink, NavPoint, NavRayHit};

/// Baked navigation mesh files end with this (`scenes/level1.navmesh`).
pub const NAVMESH_EXTENSION: &str = "navmesh";

// ---------------------------------------------------------------------------
// Areas (Unity's Navigation ▸ Areas)
// ---------------------------------------------------------------------------

/// Unity's built-in areas, by their index in [`NavigationSettings::areas`].
pub const AREA_WALKABLE: u8 = 0;
/// Never walkable: what it covers still blocks agents.
pub const AREA_NOT_WALKABLE: u8 = 1;
/// The generated links' area (cost 2 by default, so a jump is taken only when
/// it saves real distance).
pub const AREA_JUMP: u8 = 2;
/// At most this many areas (Unity's 32: an agent's area mask is 32 bits).
pub const MAX_AREAS: usize = 32;

/// One navigation area: its name and what a meter across it costs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct NavAreaDef {
    pub name: String,
    /// Cost per meter (Unity's area cost, at least 1): paths avoid
    /// expensive areas when there is a cheaper way round.
    pub cost: f32,
}

/// Project Settings ▸ Navigation (Unity's Navigation window ▸ Areas): the
/// areas modifiers, volumes and links name, and their costs. The first three
/// are Unity's built-in Walkable, Not Walkable and Jump.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct NavigationSettings {
    pub areas: Vec<NavAreaDef>,
}

impl Default for NavigationSettings {
    fn default() -> Self {
        let area = |name: &str, cost: f32| NavAreaDef { name: name.to_string(), cost };
        Self { areas: vec![area("Walkable", 1.0), area("Not Walkable", 1.0), area("Jump", 2.0)] }
    }
}

/// The built-in areas' names, in order.
pub const BUILT_IN_AREAS: [&str; 3] = ["Walkable", "Not Walkable", "Jump"];

impl NavigationSettings {
    /// The index of the area called `name` (case and spaces at the ends don't matter).
    pub fn area_index(&self, name: &str) -> Option<u8> {
        let name = name.trim();
        self.areas.iter().position(|a| a.name.trim().eq_ignore_ascii_case(name)).filter(|i| *i < MAX_AREAS).map(|i| i as u8)
    }

    /// The area's name (its number when the list has no such area).
    pub fn area_name(&self, area: u8) -> String {
        self.areas.get(area as usize).map_or_else(|| format!("Area {area}"), |a| a.name.clone())
    }

    /// The costs of every area (what paths are planned with).
    pub fn filter(&self) -> NavFilter {
        let mut f = NavFilter::default();
        for (i, a) in self.areas.iter().take(MAX_AREAS).enumerate() {
            f.costs[i] = if a.cost.is_finite() { a.cost.max(1.0) } else { 1.0 };
        }
        f
    }

    /// The bits of the named areas (unknown names are left out, and listed in the error).
    pub fn mask_of<S: AsRef<str>>(&self, names: &[S]) -> (u32, Vec<String>) {
        let mut mask = 0u32;
        let mut unknown = Vec::new();
        for n in names {
            match self.area_index(n.as_ref()) {
                Some(i) => mask |= 1 << i,
                None => unknown.push(n.as_ref().to_string()),
            }
        }
        (mask, unknown)
    }

    /// What is wrong with the list, if anything.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.areas.len() > MAX_AREAS {
            out.push(format!("at most {MAX_AREAS} navigation areas ({} given)", self.areas.len()));
        }
        for (i, name) in BUILT_IN_AREAS.iter().enumerate() {
            if self.areas.get(i).is_none_or(|a| a.name != *name) {
                out.push(format!("navigation area {i} must be the built-in \"{name}\""));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for a in &self.areas {
            if a.name.trim().is_empty() {
                out.push("a navigation area has no name".into());
            } else if !seen.insert(a.name.trim().to_ascii_lowercase()) {
                out.push(format!("two navigation areas are named \"{}\"", a.name));
            }
            if !a.cost.is_finite() || a.cost < 1.0 {
                out.push(format!("navigation area \"{}\": cost {} must be at least 1", a.name, a.cost));
            }
        }
        out
    }
}

/// The colour the Scene view draws an area in (Unity's: Walkable blue, Jump
/// purple, user areas their own hues).
pub fn area_color(area: u8) -> [f32; 3] {
    match area {
        AREA_WALKABLE => [0.25, 0.6, 1.0],
        AREA_NOT_WALKABLE => [0.5, 0.5, 0.5],
        AREA_JUMP => [0.75, 0.4, 1.0],
        n => {
            // A golden-ratio walk round the hue circle: neighbours differ.
            let h = (n as f32 * 0.618_034).fract();
            let c = Color::hsl(h * 360.0, 0.75, 0.55).to_srgba();
            [c.red, c.green, c.blue]
        }
    }
}

// ---------------------------------------------------------------------------
// Bake settings and the baked data
// ---------------------------------------------------------------------------

/// What a bake builds for (Unity's Agent Type settings plus the voxel size
/// and Generate Links).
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
    /// Make links where the agent can drop down a ledge or jump a gap
    /// (Unity's Generate Links).
    pub generate_links: bool,
    /// Highest ledge it drops down (Unity's Drop Height).
    pub drop_height: f32,
    /// Widest gap it jumps across (Unity's Jump Distance).
    pub jump_distance: f32,
    /// Highest ledge it jumps up onto: drop links no higher than this go both
    /// ways (not in Unity; 0: drops are one-way).
    pub jump_up_height: f32,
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
            generate_links: false,
            drop_height: 2.0,
            jump_distance: 1.0,
            jump_up_height: 0.0,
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
            self.drop_height,
            self.jump_distance,
            self.jump_up_height,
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
        if self.drop_height < 0.0 || self.jump_distance < 0.0 || self.jump_up_height < 0.0 {
            return Err("drop height, jump distance and jump-up height can't be negative".into());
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

/// A baked navigation mesh: convex polygons (up to 6 corners) with the
/// portals between them, their detail heights and the generated links.
/// Saved as a `.navmesh` file (RON).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NavMeshData {
    /// File format version ([`NAVMESH_VERSION`]; older files still load).
    pub version: u32,
    /// What it was baked for.
    pub settings: NavMeshBuildSettings,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    /// World-space vertices the polygons index.
    pub vertices: Vec<Vec3>,
    pub polygons: Vec<NavPoly>,
    /// Points of the polygons' detail triangles ([`NavPoly::detail`]).
    pub detail_vertices: Vec<Vec3>,
    /// Links the bake made (Generate Links: drops and jumps).
    pub off_mesh_links: Vec<OffMeshLink>,
}

/// One convex polygon of the mesh.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NavPoly {
    /// Indices into [`NavMeshData::vertices`], counter-clockwise seen from above.
    pub vertices: Vec<u32>,
    /// The polygons it touches, each through a portal (a piece of its edge).
    pub links: Vec<NavLink>,
    /// Its connected island (polygons of different regions never connect
    /// without an off-mesh link).
    pub region: u32,
    /// Its area (an index into [`NavigationSettings::areas`]).
    pub area: u8,
    /// Triangles over [`NavMeshData::detail_vertices`] that follow the
    /// ground's height inside it (a hill under a big polygon). Empty: the
    /// polygon is flat enough that its corners give the height.
    pub detail: Vec<[u32; 3]>,
}

/// A walkable connection to another polygon: the shared edge piece `a`..`b`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NavLink {
    pub to: u32,
    pub a: Vec3,
    pub b: Vec3,
}

/// How an agent crosses an off-mesh link.
#[derive(Reflect, Serialize, Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum NavLinkMotion {
    /// An arc (a drop, a jump across a gap or up a ledge).
    #[default]
    Jump,
    /// A straight line (a ladder, a door, a teleporter's walk).
    Straight,
}

/// A connection between two places of the mesh the polygons don't connect
/// (Unity's Off Mesh Link): placed ([`NavMeshLink`]) or generated by the bake.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(default)]
pub struct OffMeshLink {
    /// Its ends, on the mesh.
    pub start: Vec3,
    pub end: Vec3,
    /// The polygons they are in.
    pub start_poly: u32,
    pub end_poly: u32,
    /// Agents may cross anywhere this wide across the link (0: at its middle).
    pub width: f32,
    /// Usable from the end back to the start too.
    pub bidirectional: bool,
    /// Its area (Jump for generated links).
    pub area: u8,
    /// Cost per meter instead of the area's (Unity's Cost Modifier); None: the area's.
    pub cost: Option<f32>,
    pub motion: NavLinkMotion,
    /// The [`NavMeshLink`] object it comes from; None: the bake made it.
    #[serde(skip)]
    pub owner: Option<Entity>,
}

impl OffMeshLink {
    /// What crossing it costs with `filter`'s area costs.
    pub fn cost(&self, filter: &NavFilter) -> f32 {
        self.start.distance(self.end) * self.cost.map_or_else(|| filter.cost(self.area), |c| c.max(0.0))
    }
}

/// The current file format: 2 = Recast's polygons (up to 6 corners) with
/// areas, detail heights and generated links; 1 = rectangles (still loads).
pub const NAVMESH_VERSION: u32 = 2;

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

    /// Baked with an older version of the bake (bake again for better polygons).
    pub fn is_outdated(&self) -> bool {
        self.version < NAVMESH_VERSION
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
    /// Make links where agents can drop down a ledge or jump a gap (Unity's
    /// Generate Links; area Jump).
    pub generate_links: bool,
    /// Highest ledge agents drop down (Generate Links).
    pub drop_height: f32,
    /// Widest gap agents jump across (Generate Links).
    pub jump_distance: f32,
    /// Highest ledge agents jump up onto: drops no higher than this get
    /// links both ways (Generate Links; 0: drops are one-way).
    pub jump_up_height: f32,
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
            generate_links: s.generate_links,
            drop_height: s.drop_height,
            jump_distance: s.jump_distance,
            jump_up_height: s.jump_up_height,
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
            generate_links: self.generate_links,
            drop_height: self.drop_height,
            jump_distance: self.jump_distance,
            jump_up_height: self.jump_up_height,
        }
    }
}

/// Changes how an object is baked (Unity's NavMeshModifier).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
pub struct NavMeshModifier {
    /// Leave the object out of the bake (it neither carries nor blocks agents).
    pub ignore_from_build: bool,
    /// Use `area` for its surfaces instead of their slope.
    pub override_area: bool,
    /// The area its surfaces get: "Not Walkable" (it still blocks agents),
    /// "Walkable", "Jump" or one of Project Settings ▸ Navigation's areas.
    #[reflect(@crate::asset_field::AssetField::NavArea)]
    pub area: String,
    /// Also for its children.
    pub apply_to_children: bool,
}

impl Default for NavMeshModifier {
    fn default() -> Self {
        Self { ignore_from_build: false, override_area: true, area: BUILT_IN_AREAS[1].to_string(), apply_to_children: true }
    }
}

/// Gives the mesh inside a box an area (Unity's NavMeshModifierVolume): "Not
/// Walkable" cuts a hole (agents keep their radius away from it), an area
/// with a cost makes paths go round unless it's much shorter.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct NavMeshModifierVolume {
    /// The box's size (local, before the object's scale).
    pub size: Vec3,
    /// The box's center (local).
    pub center: Vec3,
    #[reflect(@crate::asset_field::AssetField::NavArea)]
    pub area: String,
}

impl Default for NavMeshModifierVolume {
    fn default() -> Self {
        Self { size: Vec3::new(4.0, 3.0, 4.0), center: Vec3::new(0.0, 1.0, 0.0), area: BUILT_IN_AREAS[1].to_string() }
    }
}

/// Connects two places agents can't walk between (Unity's NavMeshLink /
/// Off Mesh Link): a ledge to jump down, a gap, a ladder. Both ends snap to
/// the nearest mesh; agents plan paths over it and cross it (an arc or a
/// straight move), sending [`NavLinkEvent`]s.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct NavMeshLink {
    /// Where it starts (local to the object).
    pub start: Vec3,
    /// Where it ends (local).
    pub end: Vec3,
    /// Agents may cross anywhere this wide across it (0: at its middle).
    pub width: f32,
    /// Usable from the end back to the start too.
    pub bidirectional: bool,
    /// Use `cost_modifier` instead of the area's cost (Unity's Cost Override).
    pub override_cost: bool,
    /// Cost per meter of crossing it, when `override_cost` is on.
    pub cost_modifier: f32,
    /// Its area (agents that avoid it don't use the link).
    #[reflect(@crate::asset_field::AssetField::NavArea)]
    pub area: String,
    /// How agents cross it: an arc (a jump) or a straight move (a ladder).
    pub motion: NavLinkMotion,
    /// Off: agents don't use it (a closed door).
    pub activated: bool,
}

impl Default for NavMeshLink {
    fn default() -> Self {
        Self {
            start: Vec3::new(0.0, 0.0, -2.5),
            end: Vec3::new(0.0, 0.0, 2.5),
            width: 0.0,
            bidirectional: true,
            override_cost: false,
            cost_modifier: 1.0,
            area: BUILT_IN_AREAS[0].to_string(),
            motion: NavLinkMotion::Jump,
            activated: true,
        }
    }
}

/// A [`NavMeshObstacle`]'s shape.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[reflect(Default, Debug, Clone)]
pub enum NavObstacleShape {
    #[default]
    Box,
    /// Upright: `radius` and `height`.
    Capsule,
}

/// Something agents go round that may move (Unity's NavMeshObstacle): a
/// crate pushed about, a door. Without Carve, agents steer round it as they
/// walk; with Carve it cuts a hole in the mesh where it stands, so paths
/// plan round it (cut again when it moved more than `move_threshold`; with
/// `carve_only_stationary`, once it stood still for `time_to_stationary`).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform)]
pub struct NavMeshObstacle {
    pub shape: NavObstacleShape,
    /// The shape's center (local).
    pub center: Vec3,
    /// The box's size (local, before the object's scale).
    pub size: Vec3,
    /// The capsule's radius and height.
    pub radius: f32,
    pub height: f32,
    /// Cut a hole in the mesh where it stands.
    pub carve: bool,
    /// Cut again after moving this far (meters).
    pub move_threshold: f32,
    /// Seconds it must stand still before it cuts (with `carve_only_stationary`).
    pub time_to_stationary: f32,
    /// Cut only once it stands still (while it moves, agents steer round it).
    pub carve_only_stationary: bool,
}

impl Default for NavMeshObstacle {
    fn default() -> Self {
        Self {
            shape: NavObstacleShape::Box,
            center: Vec3::ZERO,
            size: Vec3::ONE,
            radius: 0.5,
            height: 2.0,
            carve: false,
            move_threshold: 0.1,
            time_to_stationary: 0.5,
            carve_only_stationary: true,
        }
    }
}

/// Where a carving [`NavMeshObstacle`] is with its hole (one explicit state).
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum NavCarveState {
    /// It doesn't carve (Carve is off, or Play hasn't started).
    #[default]
    NotCarving,
    /// It moved: no hole until it stood still for `time_to_stationary`.
    Waiting { still_for: f32 },
    /// Its hole is cut where it stood then.
    Carved { position: Vec3, rotation: Quat },
}

/// A [`NavMeshObstacle`]'s live state (Play mode).
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default, Debug, LiveState)]
pub struct NavObstacleState {
    pub carving: NavCarveState,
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
    /// Its size, for keeping apart from other agents and obstacles.
    pub radius: f32,
    pub height: f32,
    /// Turn to face where it walks.
    pub update_rotation: bool,
    /// Push apart from other agents that come closer than both radii, and
    /// steer round obstacles that don't carve.
    pub avoidance: bool,
    /// Cross off-mesh links on its own (Unity's Auto Traverse Off Mesh Link);
    /// off: it waits at the link's start until told `CompleteLink`.
    pub auto_traverse_links: bool,
    /// Areas it never walks on (Unity's Area Mask, the unticked ones).
    pub avoid_areas: Vec<String>,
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
            auto_traverse_links: true,
            avoid_areas: Vec::new(),
        }
    }
}

/// An agent crossing an off-mesh link.
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct NavLinkTraversal {
    pub start: Vec3,
    pub end: Vec3,
    /// Seconds since it started, and how long the crossing takes.
    pub elapsed: f32,
    pub duration: f32,
    pub motion: NavLinkMotion,
    /// The index of the link's start in the path's corners (its end is the next).
    pub corner: usize,
    /// The [`NavMeshLink`] object; None: a link the bake made.
    pub link: Option<Entity>,
    /// Asked while crossing (a new destination, a mesh baked or cut): plan
    /// the path again once it is across.
    pub replan: bool,
}

impl NavLinkTraversal {
    /// Where it is at `t` (0..1) of the crossing: a straight line, or an
    /// arc that rises a little above the higher end.
    pub fn point_at(&self, t: f32) -> Vec3 {
        let t = t.clamp(0.0, 1.0);
        let p = self.start.lerp(self.end, t);
        match self.motion {
            NavLinkMotion::Straight => p,
            NavLinkMotion::Jump => {
                // A parabola through both ends, `lift` above the straight line at
                // its middle: a hop for a drop, over the edge for a jump up.
                let rise = (self.end.y - self.start.y).max(0.0);
                let flat = Vec2::new(self.end.x - self.start.x, self.end.z - self.start.z).length();
                let lift = rise * 0.5 + 0.25 + flat * 0.15;
                p + Vec3::Y * (4.0 * lift * t * (1.0 - t))
            }
        }
    }
}

/// Where a [`NavMeshAgent`] is with its path (one explicit state).
#[derive(Reflect, Default, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub enum NavPathStatus {
    /// No destination.
    #[default]
    Idle,
    /// A destination, but no navigation mesh is loaded yet: the path is made when one is.
    Pending,
    /// Walking its path.
    Following,
    /// Crossing an off-mesh link of its path (Unity's isOnOffMeshLink).
    OnLink(NavLinkTraversal),
    /// At the destination (within the stopping distance); the path is kept.
    Arrived,
    /// The destination can't be reached (or isn't near the mesh).
    Unreachable,
}

/// A [`NavMeshAgent`]'s live state (Play mode; shown in the Inspector, read
/// by scripts as `this.has_path` / `this.remaining_distance` / `this.is_on_link()`).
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
    /// The off-mesh links on its path (each at a corner of `path`).
    #[reflect(ignore)]
    pub path_links: Vec<NavPathLink>,
    /// The surface and polygon it stands on.
    #[reflect(ignore)]
    pub on_mesh: Option<(Entity, u32)>,
}

impl NavAgentState {
    /// Unity's hasPath: it has a path (walking it, crossing a link of it, or arrived at its end).
    pub fn has_path(&self) -> bool {
        matches!(self.status, NavPathStatus::Following | NavPathStatus::OnLink(_) | NavPathStatus::Arrived)
    }

    /// Unity's pathPending: a destination waits for a mesh.
    pub fn path_pending(&self) -> bool {
        self.status == NavPathStatus::Pending
    }

    /// Unity's isOnOffMeshLink.
    pub fn is_on_link(&self) -> bool {
        matches!(self.status, NavPathStatus::OnLink(_))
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
    /// Finish the link it is on: it is put at the link's end and walks on
    /// (Unity's CompleteOffMeshLink, for agents without auto traverse).
    CompleteLink,
}

/// Ask a [`NavMeshAgent`] to do something; applied by the agent system the
/// same frame (scripts send these after they ran).
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct NavAgentRequest {
    pub entity: Entity,
    pub command: NavAgentCommand,
}

/// Whether an agent starts or finishes a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavLinkPhase {
    Started,
    Finished,
}

/// An agent started or finished crossing an off-mesh link: a game plays its
/// jump (or climb) animation. Scripts get `on_nav_link_start(link)` /
/// `on_nav_link_end(link)`.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct NavLinkEvent {
    pub entity: Entity,
    pub phase: NavLinkPhase,
    pub start: Vec3,
    pub end: Vec3,
    pub motion: NavLinkMotion,
    /// The [`NavMeshLink`] object; None: a link the bake made.
    pub link: Option<Entity>,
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
    /// The baked mesh, as loaded.
    pub base: Arc<NavMeshData>,
    /// What queries use: the baked mesh with the carving obstacles' holes cut.
    pub data: Arc<NavMeshData>,
    /// The scene's [`NavMeshLink`]s, their ends snapped onto `data`.
    pub links: Vec<OffMeshLink>,
    /// Set when it is loaded or baked: obstacles and links are applied to it
    /// by the upkeep system next (then it is cleared).
    pub needs_upkeep: bool,
}

impl LoadedNavMesh {
    /// Every off-mesh link: the bake's, then the placed ones.
    pub fn all_links(&self) -> impl Iterator<Item = &OffMeshLink> {
        self.data.off_mesh_links.iter().chain(self.links.iter())
    }
}

/// Every loaded navigation mesh, one per [`NavMeshSurface`]. Changes only
/// when a mesh is loaded, baked, carved or dropped, its links change, or the
/// area costs do (so `is_changed` is that event).
#[derive(Resource, Default, Clone, Debug)]
pub struct NavMeshes {
    pub meshes: Vec<LoadedNavMesh>,
    /// The project's area costs (Project Settings ▸ Navigation).
    pub filter: NavFilter,
}

impl NavMeshes {
    pub fn get(&self, surface: Entity) -> Option<&LoadedNavMesh> {
        self.meshes.iter().find(|m| m.surface == surface)
    }

    pub fn insert(&mut self, surface: Entity, path: String, data: Arc<NavMeshData>) {
        self.remove(surface);
        self.meshes.push(LoadedNavMesh { surface, path, base: data.clone(), data, links: Vec::new(), needs_upkeep: true });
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
    /// can't be reached. Off-mesh links count; see
    /// [`Self::find_path_detailed`] for which ones the path uses.
    pub fn find_path(&self, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        self.find_path_detailed(from, to, 0).map(|p| p.points)
    }

    /// A path with the off-mesh links it crosses, never through the areas
    /// whose bits are set in `avoid_areas` (an agent's avoided areas).
    pub fn find_path_detailed(&self, from: Vec3, to: Vec3, avoid_areas: u32) -> Option<NavPath> {
        let m = self.mesh_near(from)?;
        let filter = self.filter.excluding(avoid_areas);
        m.data.find_path_with(from, to, &m.links, &filter)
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
        .register_scene_component::<NavMeshModifierVolume>("Navigation")
        .register_scene_component::<NavMeshLink>("Navigation")
        .register_scene_component::<NavMeshObstacle>("Navigation")
        .register_scene_component::<NavMeshAgent>("Navigation")
        .register_type::<NavAgentState>()
        .register_type::<NavObstacleState>()
        .init_resource::<NavMeshes>()
        .init_resource::<NavMeshHooks>()
        .add_message::<NavAgentRequest>()
        .add_message::<NavLinkEvent>()
        .add_systems(PreUpdate, load_navmeshes)
        .add_create_menu_item(CreateMenuItem { menu: "AI", label: "NavMesh Surface", kind: "navmesh_surface", spawn: spawn_surface })
        .add_create_menu_item(CreateMenuItem { menu: "AI", label: "NavMesh Link", kind: "navmesh_link", spawn: spawn_link })
        .add_create_menu_item(CreateMenuItem {
            menu: "AI",
            label: "NavMesh Obstacle",
            kind: "navmesh_obstacle",
            spawn: spawn_obstacle,
        })
        .add_create_menu_item(CreateMenuItem {
            menu: "AI",
            label: "NavMesh Modifier Volume",
            kind: "navmesh_modifier_volume",
            spawn: spawn_volume,
        });
    upkeep::build(app);
    // Edit Obstacle / Edit Volume: the Scene view's dots for their boxes and capsules.
    app.add_shape_editor::<NavMeshObstacle>(upkeep::OBSTACLE_SHAPE).add_shape_editor::<NavMeshModifierVolume>(upkeep::VOLUME_SHAPE);
}

/// GameObject > AI > NavMesh Surface: an object that bakes every object in the scene.
fn spawn_surface(world: &mut World, _context: Option<Entity>) -> Entity {
    world.spawn((Name::new("NavMesh Surface"), NavMeshSurface::default(), Transform::default(), Visibility::default())).id()
}

/// GameObject > AI > NavMesh Link: a link 5 m long along the object's Z.
fn spawn_link(world: &mut World, _context: Option<Entity>) -> Entity {
    world.spawn((Name::new("NavMesh Link"), NavMeshLink::default(), Transform::default(), Visibility::default())).id()
}

/// GameObject > AI > NavMesh Obstacle: a 1 m carving box.
fn spawn_obstacle(world: &mut World, _context: Option<Entity>) -> Entity {
    world
        .spawn((
            Name::new("NavMesh Obstacle"),
            NavMeshObstacle { carve: true, center: Vec3::new(0.0, 0.5, 0.0), ..default() },
            Transform::default(),
            Visibility::default(),
        ))
        .id()
}

/// GameObject > AI > NavMesh Modifier Volume: a Not Walkable box.
fn spawn_volume(world: &mut World, _context: Option<Entity>) -> Entity {
    world.spawn((Name::new("NavMesh Modifier Volume"), NavMeshModifierVolume::default(), Transform::default(), Visibility::default())).id()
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
            Ok(data) => {
                if data.is_outdated() {
                    info!("NavMeshSurface {e}: {path} was baked by an older version ({}); bake it again for the better polygons and links", data.version);
                }
                meshes.insert(e, path, Arc::new(data))
            }
            Err(err) => {
                warn!("NavMeshSurface {e}: can't load its NavMesh ({err}); bake it again");
                if meshes.get(e).is_some() {
                    meshes.remove(e);
                }
            }
        }
    }
}
