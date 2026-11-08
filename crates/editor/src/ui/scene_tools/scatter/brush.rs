//! The Scatter brush's settings (the Scatter Brush window's state) and what
//! one dab does in the world: ray cast points onto the surfaces under the
//! brush, apply the spacing and slope rules, spawn the palette's objects;
//! erase and re-randomize the brush's own objects. Used by the Scene-view
//! tool (one dab per brush step) and by `editor.scatter` (one dab per point).
//!
//! The brush's objects carry [`ScatterInstance`]. A [`PaintContext`] holds a
//! spatial grid of them, read once when a stroke (or an API call) starts and
//! then updated by every place / erase / re-randomize of that stroke, so a
//! dab never scans the scene. (It is read at the start because undo, a
//! scene load or a hand move change those objects without telling the brush.)

use std::any::TypeId;
use std::collections::{HashMap, HashSet};

use bevy::ecs::system::RunSystemOnce;
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
use bevy::prelude::*;
use editor_runtime::scatter::ScatterInstance;
use editor_runtime::{EditorOnly, GltfModel, MaterialSpec, MeshPrimitive};

use super::math::{self, ObjectRules, ScatterRng, SpatialGrid};
use crate::ops;

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// What a palette entry places.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteItem {
    /// A prefab or scene file (`.scn.ron`), relative to assets/.
    Prefab(String),
    /// A model file (`.glb`, `.gltf`, `.fbx`), relative to assets/.
    Model(String),
    /// A built-in shape (default size, default material).
    Primitive(MeshPrimitive),
}

/// The primitives the window offers (names [`MeshPrimitive::from_name`] reads).
pub const PRIMITIVES: [&str; 6] = ["cube", "sphere", "cylinder", "capsule", "cone", "torus"];

impl PaletteItem {
    /// A prefab / scene file or a model; None for other files.
    pub fn from_asset(rel: &str) -> Option<Self> {
        let rel = rel.trim().replace('\\', "/");
        let lower = rel.to_ascii_lowercase();
        if lower.ends_with(".scn.ron") {
            Some(PaletteItem::Prefab(rel))
        } else if crate::model_import::is_model_file(&lower) {
            Some(PaletteItem::Model(rel))
        } else {
            None
        }
    }

    pub fn from_primitive_name(name: &str) -> Option<Self> {
        MeshPrimitive::from_name(name.trim()).map(PaletteItem::Primitive)
    }

    /// What [`ScatterInstance::source`] records: the asset path, or the primitive's name.
    pub fn key(&self) -> String {
        match self {
            PaletteItem::Prefab(p) | PaletteItem::Model(p) => p.clone(),
            PaletteItem::Primitive(p) => p.kind_name().to_string(),
        }
    }

    /// The objects' name: the file's name without its extension, or the primitive's.
    pub fn label(&self) -> String {
        match self {
            PaletteItem::Prefab(p) | PaletteItem::Model(p) => {
                let file = p.rsplit('/').next().unwrap_or(p);
                let lower = file.to_ascii_lowercase();
                let cut = if lower.ends_with(".scn.ron") { file.len() - ".scn.ron".len() } else { file.rfind('.').unwrap_or(file.len()) };
                file[..cut].to_string()
            }
            PaletteItem::Primitive(p) => p.kind_name().to_string(),
        }
    }
}

/// How far a primitive's pivot (its center) sits above its base at scale 1,
/// so it stands on the surface instead of half in it. Models and prefabs
/// stand on their own pivot (0).
pub fn primitive_lift(p: &MeshPrimitive) -> f32 {
    match *p {
        MeshPrimitive::Cube { size } => size.y * 0.5,
        MeshPrimitive::Sphere { radius } => radius,
        MeshPrimitive::Plane { .. } => 0.0,
        MeshPrimitive::Cylinder { height, .. } | MeshPrimitive::Cone { height, .. } => height * 0.5,
        MeshPrimitive::Capsule { radius, length } => length * 0.5 + radius,
        MeshPrimitive::Torus { minor_radius, .. } => minor_radius,
    }
}

/// One palette slot (Unity's Prefab Brush palette).
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteEntry {
    pub item: PaletteItem,
    /// How often it is picked relative to the others.
    pub weight: f32,
    /// Off: kept in the palette but not painted.
    pub enabled: bool,
}

impl PaletteEntry {
    pub fn new(item: PaletteItem) -> Self {
        Self { item, weight: 1.0, enabled: true }
    }
}

/// Along which direction each point of a dab is ray cast onto the surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    /// Along the surface normal under the cursor (walls and slopes too).
    SurfaceNormal,
    /// Straight down (world -Y), like Unity's terrain tree painting.
    Down,
    /// From the Scene camera through each point (what you see).
    View,
}

impl Projection {
    pub const ALL: [Projection; 3] = [Projection::SurfaceNormal, Projection::Down, Projection::View];

    pub fn name(self) -> &'static str {
        match self {
            Projection::SurfaceNormal => "normal",
            Projection::Down => "down",
            Projection::View => "view",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Projection::SurfaceNormal => "Along the surface normal",
            Projection::Down => "Straight down",
            Projection::View => "Along the view",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(s.trim()))
    }
}

/// Which surfaces the brush paints on.
#[derive(Clone, Debug, PartialEq)]
pub enum SurfaceFilter {
    /// Every mesh (terrain, floors, other objects).
    AnyMesh,
    /// The objects selected when the stroke starts (and their parts).
    Selected,
    /// These objects (and their parts).
    Objects(Vec<Entity>),
    /// Objects whose Collider3d is on one of these collision layers
    /// (Project Settings > Physics > Layers).
    Layers(Vec<String>),
}

/// What Shift (erase) and Ctrl (re-randomize) act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EraseFilter {
    /// The brush's objects that came from the palette's enabled entries.
    Palette,
    /// Every object the brush painted.
    AnyScattered,
}

/// Where painted objects go in the Hierarchy.
#[derive(Clone, Debug, PartialEq)]
pub enum ParentChoice {
    /// A root object "Scatter: <first palette entry>", made on the first stroke.
    AutoGroup,
    /// A root object with this name, made on the first stroke if there is none.
    Group(String),
    /// Under this object.
    Object(Entity),
    /// At the scene's root.
    SceneRoot,
}

/// The Scatter Brush window's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ScatterSettings {
    pub palette: Vec<PaletteEntry>,
    /// The brush's radius in meters.
    pub radius: f32,
    /// Objects per square meter: a dab tops the area under the brush up to
    /// this (painting over a filled area adds nothing).
    pub density: f32,
    /// No two objects of the group closer than this (meters).
    pub min_spacing: f32,
    /// 0: a regular layout, 1: random positions.
    pub jitter: f32,
    pub projection: Projection,
    pub rules: ObjectRules,
    pub surface: SurfaceFilter,
    /// Also paint on objects the brush made earlier (moss on rocks).
    pub on_scattered: bool,
    pub erase: EraseFilter,
    pub parent: ParentChoice,
    /// The random numbers' seed; a stroke uses seed + its number.
    pub seed: u64,
}

impl Default for ScatterSettings {
    fn default() -> Self {
        Self {
            palette: Vec::new(),
            radius: 3.0,
            density: 0.5,
            min_spacing: 0.75,
            jitter: 1.0,
            projection: Projection::SurfaceNormal,
            rules: ObjectRules::default(),
            surface: SurfaceFilter::AnyMesh,
            on_scattered: false,
            erase: EraseFilter::Palette,
            parent: ParentChoice::AutoGroup,
            seed: 0,
        }
    }
}

impl ScatterSettings {
    /// The group name [`ParentChoice::AutoGroup`] uses.
    pub fn auto_group_name(&self) -> String {
        let first = self.palette.iter().find(|p| p.enabled).or(self.palette.first());
        match first {
            Some(p) => format!("Scatter: {}", p.item.label()),
            None => "Scatter".to_string(),
        }
    }

    /// The keys ([`PaletteItem::key`]) of the enabled entries.
    pub fn palette_keys(&self) -> HashSet<String> {
        self.palette.iter().filter(|p| p.enabled).map(|p| p.item.key()).collect()
    }

    /// Add an item, or turn an existing entry for it on.
    pub fn add(&mut self, item: PaletteItem) {
        match self.palette.iter_mut().find(|p| p.item == item) {
            Some(p) => p.enabled = true,
            None => self.palette.push(PaletteEntry::new(item)),
        }
    }
}

// ---------------------------------------------------------------------------
// The brush's state (a resource, inserted when first used)
// ---------------------------------------------------------------------------

/// What a stroke does (chosen by the keys held when it starts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeMode {
    /// Left drag.
    Paint,
    /// Shift + left drag.
    Erase,
    /// Ctrl + left drag: new rotation and scale for the objects under the brush.
    Randomize,
}

impl StrokeMode {
    pub fn undo_label(self) -> &'static str {
        match self {
            StrokeMode::Paint => "Scatter paint",
            StrokeMode::Erase => "Scatter erase",
            StrokeMode::Randomize => "Scatter re-randomize",
        }
    }
}

/// A stroke in progress (the left button is down).
pub struct Stroke {
    pub mode: StrokeMode,
    pub ctx: PaintContext,
    /// Where the last dab was: the next one waits until the brush moved on.
    pub last_dab: Option<Vec3>,
    /// Objects re-randomized in this stroke (each once).
    pub touched: HashSet<Entity>,
    /// How many objects this stroke placed / erased / changed.
    pub changed: usize,
}

/// The brush outline under the cursor, kept until the pointer ray or a setting changes.
#[derive(Clone, Debug)]
pub struct BrushOutline {
    pub ray: Ray3d,
    pub hit: SurfaceHit,
    /// The rim, projected onto the surfaces like the dab's points.
    pub rim: Vec<Vec3>,
}

#[derive(Resource, Default)]
pub struct ScatterBrush {
    pub settings: ScatterSettings,
    pub stroke: Option<Stroke>,
    /// Strokes started so far (each stroke's random numbers start at seed + this).
    pub strokes: u64,
    /// See [`BrushOutline`]; cleared when a setting changes or the brush paints.
    pub outline: Option<BrushOutline>,
    /// What the last stroke did, for the window ("Placed 12 objects").
    pub last_result: Option<String>,
}

/// The brush's state (inserted on first use).
pub fn brush(world: &mut World) -> Mut<'_, ScatterBrush> {
    if !world.contains_resource::<ScatterBrush>() {
        world.insert_resource(ScatterBrush::default());
    }
    world.resource_mut::<ScatterBrush>()
}

// ---------------------------------------------------------------------------
// Ray casts
// ---------------------------------------------------------------------------

/// Where a ray met a surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceHit {
    /// The mesh entity hit (a part of a model or prefab, a terrain chunk ...).
    pub entity: Entity,
    pub point: Vec3,
    /// Unit length, facing back along the ray.
    pub normal: Vec3,
}

struct CastJob {
    rays: Vec<Ray3d>,
    /// Objects (and their parts) the rays go through: this stroke's own.
    skip: HashSet<Entity>,
    /// Also go through every object the brush made.
    skip_scattered: bool,
    /// All hits along each ray (a surface filter picks among them), not only the nearest.
    all_hits: bool,
}

fn cast_system(
    In(job): In<CastJob>,
    mut ray_cast: MeshRayCast,
    // As click-picking: editor-only objects are skipped, a terrain's chunks are surfaces.
    editor_only: Query<(), crate::picking::Unpickable>,
    parents: Query<&ChildOf>,
    scattered: Query<(), With<ScatterInstance>>,
) -> Vec<Vec<SurfaceHit>> {
    let filter = |e: Entity| {
        if editor_only.contains(e) {
            return false;
        }
        let mut cur = Some(e);
        while let Some(a) = cur {
            if job.skip.contains(&a) || (job.skip_scattered && scattered.contains(a)) {
                return false;
            }
            cur = parents.get(a).ok().map(|c| c.parent());
        }
        true
    };
    let never = |_: Entity| false;
    let mut settings = MeshRayCastSettings::default().with_visibility(RayCastVisibility::Visible).with_filter(&filter);
    if job.all_hits {
        settings = settings.with_early_exit_test(&never);
    }
    job.rays
        .iter()
        .map(|ray| {
            ray_cast
                .cast_ray(*ray, &settings)
                .iter()
                .map(|(e, h)| {
                    let n = h.normal.try_normalize().unwrap_or(Vec3::Y);
                    // Facing the ray (a two-sided surface hit from behind).
                    let normal = if n.dot(*ray.direction) > 0.0 { -n } else { n };
                    SurfaceHit { entity: *e, point: h.point, normal }
                })
                .collect()
        })
        .collect()
}

/// The surfaces a stroke may paint on, read when it starts.
#[derive(Clone, Debug)]
pub enum Surfaces {
    Any,
    /// These objects and their parts.
    Objects(HashSet<Entity>),
    /// Objects whose collider (the component `collider`, found by name) is on one of `layers`.
    Layers { collider: TypeId, layers: Vec<String> },
}

impl Surfaces {
    pub fn resolve(world: &World, filter: &SurfaceFilter) -> Result<Self, String> {
        Ok(match filter {
            SurfaceFilter::AnyMesh => Surfaces::Any,
            SurfaceFilter::Selected => {
                let sel = world.resource::<crate::state::Selection>().entities.clone();
                if sel.is_empty() {
                    return Err("Surface is 'Selected objects' but nothing is selected: select the ground first".into());
                }
                Surfaces::Objects(sel.into_iter().collect())
            }
            SurfaceFilter::Objects(list) => Surfaces::Objects(list.iter().copied().collect()),
            SurfaceFilter::Layers(layers) => {
                let (collider, _) = ops::resolve_component_type(world, "Collider3d")
                    .map_err(|_| "Surface by collision layer needs the physics plugin (Collider3d)".to_string())?;
                Surfaces::Layers { collider, layers: layers.clone() }
            }
        })
    }

    fn all_hits(&self) -> bool {
        !matches!(self, Surfaces::Any)
    }

    /// May the brush paint on `e` (a mesh entity)?
    pub fn allows(&self, world: &World, e: Entity) -> bool {
        match self {
            Surfaces::Any => true,
            Surfaces::Objects(set) => ancestors(world, e).any(|a| set.contains(&a)),
            Surfaces::Layers { collider, layers } => {
                let Some(owner) = ancestors(world, e).find(|a| world.get_entity(*a).is_ok_and(|er| er.contains_type_id(*collider))) else {
                    return false;
                };
                let Some(value) = ops::reflect_component(world, owner, *collider) else { return false };
                let bevy::reflect::ReflectRef::Struct(s) = value.reflect_ref() else { return false };
                s.field("layer").and_then(|f| f.try_downcast_ref::<String>()).is_some_and(|l| layers.iter().any(|x| x == l))
            }
        }
    }
}

/// `e`, its parent, its parent's parent ...
fn ancestors(world: &World, e: Entity) -> impl Iterator<Item = Entity> + '_ {
    std::iter::successors(Some(e), move |x| world.get::<ChildOf>(*x).map(|c| c.parent())).take(1024)
}

/// Cast `rays`; for each, the nearest hit on a surface `surfaces` allows.
/// Skips editor-only objects (not terrain chunks), `skip` (and their parts) and, with
/// `skip_scattered`, every object the brush made.
pub fn cast(world: &mut World, rays: Vec<Ray3d>, skip: &HashSet<Entity>, skip_scattered: bool, surfaces: &Surfaces) -> Vec<Option<SurfaceHit>> {
    let n = rays.len();
    let job = CastJob { rays, skip: skip.clone(), skip_scattered, all_hits: surfaces.all_hits() };
    let hits = world.run_system_once_with(cast_system, job).unwrap_or_else(|_| vec![Vec::new(); n]);
    let world: &World = world;
    hits.into_iter().map(|list| list.into_iter().find(|h| surfaces.allows(world, h.entity))).collect()
}

/// How the points of a dab are cast onto the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RayRule {
    /// From `lift` above each point along `normal`, back down along it.
    Along { normal: Vec3, lift: f32 },
    /// From the camera at this position through each point.
    FromCamera(Vec3),
}

impl RayRule {
    pub fn ray(self, p: Vec3) -> Option<Ray3d> {
        match self {
            RayRule::Along { normal, lift } => {
                let n = normal.try_normalize()?;
                Some(Ray3d::new(p + n * lift, Dir3::new(-n).ok()?))
            }
            RayRule::FromCamera(cam) => Some(Ray3d::new(cam, Dir3::new(p - cam).ok()?)),
        }
    }
}

/// The disc's plane normal and the ray rule for a dab of `radius` at `hit`
/// (the brush's projection setting; `camera`: the Scene camera's position).
pub fn dab_geometry(projection: Projection, hit: &SurfaceHit, radius: f32, camera: Vec3) -> (Vec3, RayRule) {
    let lift = radius.max(0.5);
    match projection {
        Projection::SurfaceNormal => (hit.normal, RayRule::Along { normal: hit.normal, lift }),
        Projection::Down => (Vec3::Y, RayRule::Along { normal: Vec3::Y, lift }),
        Projection::View => (hit.normal, RayRule::FromCamera(camera)),
    }
}

/// The brush's rim at `hit`, projected onto the surfaces like a dab's points
/// (where a rim ray finds nothing, the point stays on the disc).
pub fn outline(world: &mut World, s: &ScatterSettings, hit: &SurfaceHit, camera: Vec3, skip: &HashSet<Entity>, surfaces: &Surfaces) -> Vec<Vec3> {
    const SEGMENTS: usize = 40;
    let (n, rule) = dab_geometry(s.projection, hit, s.radius, camera);
    let (t, b) = math::plane_axes(n);
    let points: Vec<Vec3> = (0..SEGMENTS)
        .map(|i| {
            let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            hit.point + (t * a.cos() + b * a.sin()) * s.radius
        })
        .collect();
    let rays: Vec<Ray3d> = points.iter().filter_map(|p| rule.ray(*p)).collect();
    if rays.len() != points.len() {
        return points;
    }
    let hits = cast(world, rays, skip, !s.on_scattered, surfaces);
    points.iter().zip(hits).map(|(p, h)| h.map_or(*p, |h| h.point)).collect()
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

/// A palette entry ready to spawn.
#[derive(Clone, Debug)]
pub struct ResolvedEntry {
    pub spawn: SpawnItem,
    /// [`PaletteItem::key`].
    pub key: String,
    pub label: String,
    pub weight: f32,
    /// [`primitive_lift`] (0 for models and prefabs).
    pub lift: f32,
}

#[derive(Clone, Debug)]
pub enum SpawnItem {
    Prefab(String),
    /// The model file `GltfModel` loads (an FBX's generated GLB).
    Model(String),
    Primitive(MeshPrimitive),
}

/// The enabled entries with a weight above 0, ready to spawn (an FBX is
/// imported to its GLB once here, not per object).
pub fn resolve_palette(world: &mut World, palette: &[PaletteEntry]) -> Result<Vec<ResolvedEntry>, String> {
    let mut out = Vec::new();
    for p in palette.iter().filter(|p| p.enabled && p.weight > 0.0) {
        let spawn = match &p.item {
            PaletteItem::Prefab(path) => SpawnItem::Prefab(path.clone()),
            PaletteItem::Model(path) => SpawnItem::Model(crate::model_import::resolve_model(world, path)?.path),
            PaletteItem::Primitive(prim) => SpawnItem::Primitive(prim.clone()),
        };
        let lift = match &p.item {
            PaletteItem::Primitive(prim) => primitive_lift(prim),
            _ => 0.0,
        };
        out.push(ResolvedEntry { spawn, key: p.item.key(), label: p.item.label(), weight: p.weight, lift });
    }
    if out.is_empty() {
        return Err("the Scatter palette is empty: drop prefabs or models on Window > Scatter Brush, or add a primitive".into());
    }
    Ok(out)
}

/// A grid entry: a live object, or a point a dry run planned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GridKey {
    Object(Entity),
    Planned(usize),
}

/// Where the painted objects go, as far as a stroke knows it.
#[derive(Clone, Debug, PartialEq)]
pub enum ParentSlot {
    /// Under this object (None: the scene's root).
    Known(Option<Entity>),
    /// A group with this name, made when the first object is placed.
    MakeGroup(String),
}

/// Why points of a dab placed nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rejected {
    pub no_surface: usize,
    pub too_steep: usize,
    pub too_close: usize,
}

/// One stroke's (or API call's) working state.
pub struct PaintContext {
    pub rng: ScatterRng,
    /// The brush's objects by position (all of them, any group).
    pub grid: SpatialGrid<GridKey>,
    /// Each grid entry's parent (None: a root object).
    pub group_of: HashMap<GridKey, Option<Entity>>,
    /// Objects this stroke made: the rays go through them.
    pub created: HashSet<Entity>,
    pub palette: Vec<ResolvedEntry>,
    /// The enabled palette entries' keys (what "palette objects" erase).
    pub palette_keys: HashSet<String>,
    pub parent: ParentSlot,
    pub surfaces: Surfaces,
    pub rejected: Rejected,
    planned: usize,
}

/// Read the brush's objects into a grid and get ready to paint. `need_palette`:
/// painting needs palette entries to spawn; erasing does not.
pub fn new_context(world: &mut World, s: &ScatterSettings, seed: u64, need_palette: bool) -> Result<PaintContext, String> {
    let palette = if need_palette { resolve_palette(world, &s.palette)? } else { Vec::new() };
    let surfaces = Surfaces::resolve(world, &s.surface)?;
    let parent = match &s.parent {
        ParentChoice::SceneRoot => ParentSlot::Known(None),
        ParentChoice::Object(e) => {
            if world.get_entity(*e).is_err() {
                return Err("the Scatter Brush's parent object is gone: pick another one".into());
            }
            ParentSlot::Known(Some(editor_runtime::prefab_overrides::content_root(world, *e)))
        }
        ParentChoice::AutoGroup => group_slot(world, &s.auto_group_name()),
        ParentChoice::Group(name) => group_slot(world, name),
    };
    let cell = (s.radius * 0.5).max(s.min_spacing).max(0.25);
    let mut grid = SpatialGrid::new(cell);
    let mut group_of = HashMap::new();
    let mut q = world.query_filtered::<(Entity, Option<&ChildOf>), (With<ScatterInstance>, Without<EditorOnly>)>();
    let objects: Vec<(Entity, Option<Entity>)> = q.iter(world).map(|(e, c)| (e, c.map(|c| c.parent()))).collect();
    for (e, parent) in objects {
        // (Not GlobalTransform: objects placed this frame have none yet.)
        let at = ops::compute_global_transform(world, e).translation();
        grid.insert(GridKey::Object(e), at);
        group_of.insert(GridKey::Object(e), parent);
    }
    Ok(PaintContext {
        rng: ScatterRng::new(seed),
        grid,
        group_of,
        created: HashSet::new(),
        palette,
        palette_keys: s.palette_keys(),
        parent,
        surfaces,
        rejected: Rejected::default(),
        planned: 0,
    })
}

/// A root object named `name`, or one to make.
fn group_slot(world: &mut World, name: &str) -> ParentSlot {
    let mut q = world.query_filtered::<(Entity, &Name), (Without<ChildOf>, Without<EditorOnly>)>();
    match q.iter(world).find(|(_, n)| n.as_str() == name) {
        Some((e, _)) => ParentSlot::Known(Some(e)),
        None => ParentSlot::MakeGroup(name.to_string()),
    }
}

impl PaintContext {
    /// Is the grid entry in the group this stroke paints into?
    fn same_group(&self, k: GridKey) -> bool {
        match &self.parent {
            ParentSlot::Known(p) => self.group_of.get(&k) == Some(p),
            // The group does not exist yet: nothing is in it.
            ParentSlot::MakeGroup(_) => false,
        }
    }

    /// The group object (made now if it does not exist yet).
    fn parent_now(&mut self, world: &mut World) -> Option<Entity> {
        if let ParentSlot::MakeGroup(name) = &self.parent {
            let g = world.spawn((Name::new(name.clone()), Transform::default(), Visibility::default())).id();
            self.parent = ParentSlot::Known(Some(g));
        }
        match self.parent {
            ParentSlot::Known(p) => p,
            ParentSlot::MakeGroup(_) => None,
        }
    }

    /// The group object, if it exists.
    pub fn group(&self) -> Option<Entity> {
        match self.parent {
            ParentSlot::Known(p) => p,
            ParentSlot::MakeGroup(_) => None,
        }
    }
}

/// How many objects a dab places.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Amount {
    /// Exactly this many points are tried.
    Count(usize),
    /// Top the disc up to this many objects per square meter (the brush).
    Density(f32),
}

/// An object a dab placed (or, in a dry run, would place).
#[derive(Clone, Debug)]
pub struct Placed {
    /// None in a dry run.
    pub entity: Option<Entity>,
    pub label: String,
    /// Its world transform.
    pub transform: Transform,
    /// The surface it stands on.
    pub surface: Entity,
}

/// One dab: points in the disc of `s.radius` around `center` (on the plane
/// whose normal is `plane_normal`), cast onto the surfaces with `rule`, kept
/// where the slope and spacing rules allow, each a palette object with a
/// random transform. `dry_run`: nothing is spawned, the result says what would be.
#[allow(clippy::too_many_arguments)]
pub fn paint_dab(
    world: &mut World,
    s: &ScatterSettings,
    ctx: &mut PaintContext,
    center: Vec3,
    plane_normal: Vec3,
    rule: RayRule,
    amount: Amount,
    dry_run: bool,
) -> Vec<Placed> {
    let radius = s.radius.max(0.01);
    let count = match amount {
        Amount::Count(n) => n,
        Amount::Density(d) => {
            let wanted = ctx.rng.round_random(d.max(0.0) * std::f32::consts::PI * radius * radius);
            let have = ctx.grid.within(center, radius).into_iter().filter(|(k, _)| ctx.same_group(*k)).count();
            wanted.saturating_sub(have)
        }
    };
    if count == 0 || ctx.palette.is_empty() {
        return Vec::new();
    }
    let (t, b) = math::plane_axes(plane_normal);
    let disc = math::sample_disc(&mut ctx.rng, radius, count, s.min_spacing, s.jitter);
    let points: Vec<Vec3> = disc.iter().map(|p| center + t * p.x + b * p.y).collect();
    let rays: Vec<Option<Ray3d>> = points.iter().map(|p| rule.ray(*p)).collect();
    let valid: Vec<Ray3d> = rays.iter().flatten().copied().collect();
    let mut hits = cast(world, valid, &ctx.created, !s.on_scattered, &ctx.surfaces).into_iter();
    let weights: Vec<f32> = ctx.palette.iter().map(|p| p.weight).collect();
    let mut out = Vec::new();
    for ray in rays {
        let hit = match ray {
            Some(_) => hits.next().flatten(),
            None => None,
        };
        let Some(hit) = hit else {
            ctx.rejected.no_surface += 1;
            continue;
        };
        if !math::slope_ok(hit.normal, s.rules.slope_limit) {
            ctx.rejected.too_steep += 1;
            continue;
        }
        if s.min_spacing > 0.0 && ctx.grid.any_within(hit.point, s.min_spacing, |k| ctx.same_group(k)) {
            ctx.rejected.too_close += 1;
            continue;
        }
        let Some(i) = math::pick_weighted(&mut ctx.rng, &weights) else { break };
        let entry = ctx.palette[i].clone();
        let transform = math::random_transform(&mut ctx.rng, &s.rules, hit.point, hit.normal, entry.lift);
        let (key, entity) = if dry_run {
            ctx.planned += 1;
            (GridKey::Planned(ctx.planned), None)
        } else {
            let parent = ctx.parent_now(world);
            let e = spawn_item(world, &entry, transform, parent);
            ctx.created.insert(e);
            (GridKey::Object(e), Some(e))
        };
        // (The spacing rule measures between surface points, so a lifted
        // primitive and a model keep the same spacing.)
        ctx.grid.insert(key, hit.point);
        let group = ctx.group();
        ctx.group_of.insert(key, group);
        out.push(Placed { entity, label: entry.label.clone(), transform, surface: hit.entity });
    }
    out
}

/// Spawn one palette object with world transform `world_t` under `parent`.
fn spawn_item(world: &mut World, entry: &ResolvedEntry, world_t: Transform, parent: Option<Entity>) -> Entity {
    let local = match parent {
        Some(p) => GlobalTransform::from(world_t).reparented_to(&ops::compute_global_transform(world, p)),
        None => world_t,
    };
    let e = match &entry.spawn {
        SpawnItem::Prefab(path) => crate::prefab_ops::instantiate(world, path, Some(local), None),
        SpawnItem::Model(path) => {
            world.spawn((Name::new(entry.label.clone()), local, Visibility::default(), GltfModel { path: path.clone(), scene: 0 })).id()
        }
        SpawnItem::Primitive(p) => {
            world.spawn((Name::new(entry.label.clone()), local, Visibility::default(), p.clone(), MaterialSpec::default())).id()
        }
    };
    world.entity_mut(e).insert(ScatterInstance { source: entry.key.clone() });
    if let Some(p) = parent {
        world.entity_mut(e).insert(ChildOf(p));
    }
    e
}

/// The brush's objects within `radius` of `center` that `filter` (and, when
/// given, `only_group`: their parent) lets the eraser / re-randomizer touch.
fn under_brush(world: &World, ctx: &PaintContext, center: Vec3, radius: f32, filter: EraseFilter, only_group: Option<Entity>) -> Vec<Entity> {
    ctx.grid
        .within(center, radius)
        .into_iter()
        .filter_map(|(k, _)| match k {
            GridKey::Object(e) => Some((k, e)),
            GridKey::Planned(_) => None,
        })
        .filter(|(k, _)| only_group.is_none_or(|g| ctx.group_of.get(k) == Some(&Some(g))))
        .filter(|(_, e)| match filter {
            EraseFilter::AnyScattered => world.get::<ScatterInstance>(*e).is_some(),
            EraseFilter::Palette => world.get::<ScatterInstance>(*e).is_some_and(|m| ctx.palette_keys.contains(&m.source)),
        })
        .map(|(_, e)| e)
        .collect()
}

/// Delete the brush's objects within `radius` of `center` (never hand-placed
/// ones: only objects with [`ScatterInstance`]). Returns them (now gone).
pub fn erase_at(world: &mut World, ctx: &mut PaintContext, center: Vec3, radius: f32, filter: EraseFilter, only_group: Option<Entity>) -> Vec<(Entity, String)> {
    let doomed = under_brush(world, ctx, center, radius, filter, only_group);
    let named: Vec<(Entity, String)> = doomed.iter().map(|e| (*e, ops::entity_label(world, *e))).collect();
    ops::delete_entities(world, &doomed);
    for e in doomed {
        ctx.grid.remove(GridKey::Object(e));
        ctx.group_of.remove(&GridKey::Object(e));
        ctx.created.remove(&e);
    }
    named
}

/// New random rotation and scale (the settings' rules) for the brush's
/// objects within `radius` of `center`, each once per stroke (`touched`).
/// Each is put back on the surface under it (cast along `rule`'s normal).
#[allow(clippy::too_many_arguments)]
pub fn rerandomize_at(
    world: &mut World,
    s: &ScatterSettings,
    ctx: &mut PaintContext,
    center: Vec3,
    plane_normal: Vec3,
    touched: &mut HashSet<Entity>,
) -> usize {
    let objects: Vec<Entity> =
        under_brush(world, ctx, center, s.radius, s.erase, None).into_iter().filter(|e| !touched.contains(e)).collect();
    if objects.is_empty() {
        return 0;
    }
    let n = plane_normal.try_normalize().unwrap_or(Vec3::Y);
    let at: Vec<Vec3> = objects.iter().map(|e| ops::compute_global_transform(world, *e).translation()).collect();
    let lift = s.radius.max(0.5) + 2.0;
    let rays: Vec<Ray3d> = at.iter().filter_map(|p| Some(Ray3d::new(*p + n * lift, Dir3::new(-n).ok()?))).collect();
    if rays.len() != objects.len() {
        return 0;
    }
    // Through every scattered object: the surface under it, not itself.
    let mut skip = ctx.created.clone();
    skip.extend(objects.iter().copied());
    let hits = cast(world, rays, &skip, true, &ctx.surfaces);
    let mut changed = 0;
    for (e, hit) in objects.into_iter().zip(hits) {
        touched.insert(e);
        let Some(hit) = hit else { continue };
        let lift = world.get::<MeshPrimitive>(e).map(primitive_lift).unwrap_or(0.0);
        let world_t = math::random_transform(&mut ctx.rng, &s.rules, hit.point, hit.normal, lift);
        let local = match world.get::<ChildOf>(e).map(|c| c.parent()) {
            Some(p) => GlobalTransform::from(world_t).reparented_to(&ops::compute_global_transform(world, p)),
            None => world_t,
        };
        if let Some(mut t) = world.get_mut::<Transform>(e) {
            *t = local;
        }
        ctx.grid.insert(GridKey::Object(e), hit.point);
        changed += 1;
    }
    changed
}
