//! Terrain, like Unity's: a [`Terrain`] component on an object names a
//! terrain data file in the assets folder (`terrains/<name>.terrain`: the
//! heights and the splat weights, see [`data`]) and says how big it is and
//! which texture layers it blends.
//!
//! - The mesh is built in chunks ([`mesh`]): child entities with
//!   [`TerrainChunk`] and `EditorOnly` (not in the Hierarchy, not saved).
//!   An edit rebuilds only the chunks it touched, and only when a
//!   [`TerrainEdited`] message says so; nothing runs per frame otherwise.
//! - The data of each file is loaded once into [`TerrainStore`] (shared by
//!   every terrain that names the file, like Unity's TerrainData asset).
//!   The splat map (one RGBA texture per file) lives there too; the
//!   `editor_shaders` crate draws the chunks with its splat material.
//! - `editor_physics` gives a terrain with a `Collider3d` (shape Auto) an
//!   avian heightfield collider.
//! - [`height_at`], [`normal_at`] and [`ray_hit`] answer world queries
//!   (scripts' `terrain_height(x, z)`, the editor's brush).
//!
//! Like Unity, a terrain extends from its origin along +X (width) and +Z
//! (length); keep its rotation at zero and its scale at one (the queries
//! follow the transform, but the brush and the splat tiling assume it).

pub mod brush;
pub mod data;
pub mod mesh;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

pub use brush::{Brush, BrushOp, NoiseSettings};
pub use data::{LAYER_COUNT, RESOLUTIONS, TerrainData, TerrainRegion, TexelRect};

use crate::EditorOnly;
use crate::retarget::ModelAssetsDir;
use crate::scene::SceneAppExt;

/// Texture layers a terrain blends (one RGBA splat map).
pub const MAX_LAYERS: usize = LAYER_COUNT;

/// A terrain (Unity's Terrain + its TerrainData settings). The heights and
/// the painted layer weights live in the `data` file.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[require(Transform, Visibility)]
pub struct Terrain {
    /// The terrain data file, relative to the assets folder, e.g.
    /// "terrains/Hills.terrain" (GameObject > 3D Object > Terrain makes one).
    pub data: String,
    /// Width (X) and length (Z) in meters, from the object's position.
    pub size: Vec2,
    /// The height of the highest possible point, in meters (heights are
    /// stored as 0..1 of it, so changing it scales the hills).
    pub max_height: f32,
    /// Up to four texture layers, blended by the painted weights (Paint
    /// Texture). Without layers the terrain is plain grey.
    pub layers: Vec<TerrainLayer>,
}

impl Default for Terrain {
    fn default() -> Self {
        Terrain { data: String::new(), size: Vec2::splat(200.0), max_height: 60.0, layers: Vec::new() }
    }
}

/// One texture layer of a terrain (Unity's Terrain Layer).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone)]
pub struct TerrainLayer {
    /// The color texture, e.g. "textures/grass.png". Empty = mid grey.
    #[reflect(@crate::AssetField::Image)]
    pub texture: String,
    /// An optional tangent-space normal map (set its Texture Type to
    /// Normal Map in its Import Settings).
    #[reflect(@crate::AssetField::Image)]
    pub normal_map: String,
    /// Meters one repeat of the texture covers along X and Z (Unity's Tile Size).
    pub tile_size: Vec2,
    /// Shift of the texture in meters (Unity's Tile Offset).
    pub tile_offset: Vec2,
    /// 0 = dielectric, 1 = metal.
    pub metallic: f32,
    /// 0 = rough, 1 = mirror.
    pub smoothness: f32,
}

impl Default for TerrainLayer {
    fn default() -> Self {
        TerrainLayer {
            texture: String::new(),
            normal_map: String::new(),
            tile_size: Vec2::splat(8.0),
            tile_offset: Vec2::ZERO,
            metallic: 0.0,
            smoothness: 0.0,
        }
    }
}

impl TerrainLayer {
    pub fn with_texture(path: impl Into<String>) -> Self {
        TerrainLayer { texture: path.into(), ..default() }
    }

    /// The name shown for the layer: its texture's file name.
    pub fn label(&self, index: usize) -> String {
        let t = self.texture.trim();
        if t.is_empty() {
            return format!("Layer {index} (no texture)");
        }
        let file = t.rsplit(['/', '\\']).next().unwrap_or(t);
        file.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(file).to_string()
    }
}

/// Runtime, on a terrain's chunk entity (a child of the terrain).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainChunk {
    pub terrain: Entity,
    pub x: u32,
    pub z: u32,
}

/// Runtime, on a terrain: what its chunks were built from, and the chunks
/// (row by row). When the component's file, size or max height no longer
/// match, the chunks are rebuilt.
#[derive(Component, Clone, Debug)]
pub struct TerrainMesh {
    pub data: String,
    pub size: Vec2,
    pub max_height: f32,
    pub resolution: u32,
    pub per_side: u32,
    pub chunks: Vec<Entity>,
}

/// Which values of a terrain data file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainChannels {
    Heights,
    Splat,
    Both,
}

impl TerrainChannels {
    pub fn heights(self) -> bool {
        matches!(self, TerrainChannels::Heights | TerrainChannels::Both)
    }

    pub fn splat(self) -> bool {
        matches!(self, TerrainChannels::Splat | TerrainChannels::Both)
    }
}

/// What changed in a terrain data file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainChange {
    /// These grid points: the chunks touching them are rebuilt and / or
    /// that part of the splat map is updated.
    Region { rect: TexelRect, channels: TerrainChannels },
    /// Everything, maybe the resolution too (generated, resampled, reloaded).
    All,
}

/// Sent by whoever changed a terrain's data in [`TerrainStore`] (the
/// editor's brush, undo, a game): the terrains using the file update their
/// chunks, splat map and collider. Nothing is rebuilt without it.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct TerrainEdited {
    /// The data file (as in [`Terrain::data`]).
    pub data: String,
    pub change: TerrainChange,
}

/// A loaded terrain data file.
pub enum TerrainFile {
    Loaded { data: TerrainData, splat_map: Handle<Image> },
    Failed(String),
}

/// The terrain data files in use, loaded once each (keyed by their path
/// relative to the assets folder, with forward slashes). A file no terrain
/// uses any more is dropped, so opening a scene again reads it again.
#[derive(Resource, Default)]
pub struct TerrainStore {
    files: HashMap<String, TerrainFile>,
}

/// A path as the store keys it.
pub fn data_key(path: &str) -> String {
    path.trim().replace('\\', "/")
}

impl TerrainStore {
    pub fn get(&self, path: &str) -> Option<&TerrainData> {
        match self.files.get(&data_key(path))? {
            TerrainFile::Loaded { data, .. } => Some(data),
            TerrainFile::Failed(_) => None,
        }
    }

    pub fn get_mut(&mut self, path: &str) -> Option<&mut TerrainData> {
        match self.files.get_mut(&data_key(path))? {
            TerrainFile::Loaded { data, .. } => Some(data),
            TerrainFile::Failed(_) => None,
        }
    }

    /// The file's splat map texture (RGBA = layer weights).
    pub fn splat_map(&self, path: &str) -> Option<Handle<Image>> {
        match self.files.get(&data_key(path))? {
            TerrainFile::Loaded { splat_map, .. } => Some(splat_map.clone()),
            TerrainFile::Failed(_) => None,
        }
    }

    /// Why the file could not be read, if it could not.
    pub fn error(&self, path: &str) -> Option<&str> {
        match self.files.get(&data_key(path))? {
            TerrainFile::Failed(e) => Some(e),
            TerrainFile::Loaded { .. } => None,
        }
    }

    /// Read the file (again) from `assets_root`.
    pub fn load(&mut self, path: &str, assets_root: &Path, images: &mut Assets<Image>) {
        let key = data_key(path);
        let read = std::fs::read(assets_root.join(&key))
            .map_err(|e| format!("could not read {key}: {e}"))
            .and_then(|bytes| TerrainData::from_bytes(&bytes).map_err(|e| format!("{key}: {e}")));
        match read {
            Ok(data) => self.set_loaded(key, data, images),
            Err(e) => {
                warn!("Terrain: {e}");
                self.files.insert(key, TerrainFile::Failed(e));
            }
        }
    }

    /// Read the file unless it is loaded (or failed) already.
    pub fn ensure_loaded(&mut self, path: &str, assets_root: &Path, images: &mut Assets<Image>) {
        if !self.files.contains_key(&data_key(path)) {
            self.load(path, assets_root, images);
        }
    }

    /// Put data in for a file: one just created, or replaced as a whole
    /// (then send [`TerrainChange::All`]). Keeps the splat map texture.
    pub fn set(&mut self, path: &str, data: TerrainData) -> bool {
        match self.files.get_mut(&data_key(path)) {
            Some(TerrainFile::Loaded { data: d, .. }) => {
                *d = data;
                true
            }
            _ => false,
        }
    }

    /// Put data in for a file, making its splat map texture.
    pub fn insert(&mut self, path: &str, data: TerrainData, images: &mut Assets<Image>) {
        if !self.set(path, data.clone()) {
            self.set_loaded(data_key(path), data, images);
        }
    }

    fn set_loaded(&mut self, key: String, data: TerrainData, images: &mut Assets<Image>) {
        let splat_map = match self.files.remove(&key) {
            Some(TerrainFile::Loaded { splat_map, .. }) => {
                if let Some(mut image) = images.get_mut(&splat_map) {
                    *image = splat_image(&data);
                }
                splat_map
            }
            _ => images.add(splat_image(&data)),
        };
        self.files.insert(key, TerrainFile::Loaded { data, splat_map });
    }

    /// Copy changed weights into the splat map (all of it for `None`).
    fn refresh_splat(&self, path: &str, rect: Option<TexelRect>, images: &mut Assets<Image>) {
        let Some(TerrainFile::Loaded { data, splat_map }) = self.files.get(&data_key(path)) else { return };
        let Some(mut image) = images.get_mut(splat_map) else { return };
        let same_size = image.width() == data.resolution() && image.height() == data.resolution();
        if let Some(rect) = rect
            && same_size
            && let Some(pixels) = image.data.as_mut()
        {
            data.write_splat_rgba8(rect, pixels);
            return;
        }
        *image = splat_image(data);
    }
}

/// The splat map texture of `data` (linear RGBA8, bilinear filtering).
pub fn splat_image(data: &TerrainData) -> Image {
    let res = data.resolution();
    let mut image = Image::new(
        Extent3d { width: res, height: res, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data.splat_rgba8(),
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::linear();
    image
}

/// The project's assets folder (where `Terrain::data` is relative to).
pub fn assets_root(dir: Option<&ModelAssetsDir>) -> PathBuf {
    dir.map(|d| d.0.clone()).unwrap_or_else(|| PathBuf::from("assets"))
}

/// Write a terrain data file (`path` relative to `assets_root`), making its folder.
pub fn write_data_file(assets_root: &Path, path: &str, data: &TerrainData) -> Result<(), String> {
    let file = assets_root.join(data_key(path));
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    }
    std::fs::write(&file, data.to_bytes()).map_err(|e| format!("could not write {}: {e}", file.display()))
}

// ---------------------------------------------------------------------------
// Building the chunks
// ---------------------------------------------------------------------------

/// Despawn a terrain's chunks and spawn new ones for all of its data.
fn rebuild_all(commands: &mut Commands, e: Entity, t: &Terrain, old: Option<&TerrainMesh>, data: Option<&TerrainData>, meshes: &mut Assets<Mesh>) {
    if let Some(old) = old {
        for c in &old.chunks {
            commands.entity(*c).try_despawn();
        }
    }
    let path = data_key(&t.data);
    let Some(data) = data else {
        commands.entity(e).try_insert(TerrainMesh { data: path, size: t.size, max_height: t.max_height, resolution: 0, per_side: 0, chunks: Vec::new() });
        return;
    };
    let res = data.resolution();
    let n = mesh::chunks_per_side(res);
    let mut chunks = Vec::with_capacity((n * n) as usize);
    for cz in 0..n {
        for cx in 0..n {
            let m = meshes.add(mesh::chunk_mesh(data, t.size, t.max_height, cx, cz));
            let c = commands
                .spawn((
                    TerrainChunk { terrain: e, x: cx, z: cz },
                    Mesh3d(m),
                    Transform::default(),
                    Visibility::default(),
                    EditorOnly,
                    ChildOf(e),
                ))
                .id();
            chunks.push(c);
        }
    }
    commands.entity(e).try_insert(TerrainMesh { data: path, size: t.size, max_height: t.max_height, resolution: res, per_side: n, chunks });
}

/// Rebuild the chunks whose mesh the heights in `rect` change.
fn rebuild_region(commands: &mut Commands, t: &Terrain, built: &TerrainMesh, data: &TerrainData, rect: TexelRect, meshes: &mut Assets<Mesh>) {
    let (xs, zs) = mesh::chunks_touching(rect, data.resolution());
    for cz in zs {
        for cx in xs.clone() {
            let Some(c) = built.chunks.get((cz * built.per_side + cx) as usize) else { continue };
            let m = meshes.add(mesh::chunk_mesh(data, t.size, t.max_height, cx, cz));
            commands.entity(*c).try_insert(Mesh3d(m));
        }
    }
}

/// The built chunks still match the component and the data.
fn up_to_date(t: &Terrain, built: &TerrainMesh, data: Option<&TerrainData>, chunks: &Query<(), With<TerrainChunk>>) -> bool {
    built.data == data_key(&t.data)
        && built.size == t.size
        && built.max_height == t.max_height
        && built.resolution == data.map_or(0, TerrainData::resolution)
        && built.chunks.iter().all(|c| chunks.contains(*c))
}

/// PostUpdate (Sync): terrains added or changed load their file and build
/// their chunks; [`TerrainEdited`] messages update chunks and splat maps;
/// removed terrains drop their chunks and unused files.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn sync_terrains(
    mut commands: Commands,
    mut store: ResMut<TerrainStore>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    dir: Option<Res<ModelAssetsDir>>,
    mut edits: MessageReader<TerrainEdited>,
    mut removed: RemovedComponents<Terrain>,
    changed: Query<Entity, Changed<Terrain>>,
    terrains: Query<(Entity, &Terrain, Option<&TerrainMesh>)>,
    orphans: Query<&TerrainMesh, Without<Terrain>>,
    chunks: Query<(), With<TerrainChunk>>,
) {
    let root = assets_root(dir.as_deref());
    // Removed: the chunks go; files nobody uses are dropped.
    let gone: Vec<Entity> = removed.read().collect();
    if !gone.is_empty() {
        for e in gone {
            if let Ok(built) = orphans.get(e) {
                for c in &built.chunks {
                    commands.entity(*c).try_despawn();
                }
                commands.entity(e).try_remove::<TerrainMesh>();
            }
        }
        let used: HashSet<String> = terrains.iter().map(|(_, t, _)| data_key(&t.data)).collect();
        store.files.retain(|k, _| used.contains(k));
    }
    // Added or changed: load, and rebuild when what the mesh is made of changed.
    let mut rebuilt: HashSet<Entity> = HashSet::new();
    for e in &changed {
        let Ok((e, t, built)) = terrains.get(e) else { continue };
        let path = data_key(&t.data);
        if !path.is_empty() {
            store.ensure_loaded(&path, &root, &mut images);
        }
        let data = store.get(&path);
        if built.is_none_or(|b| !up_to_date(t, b, data, &chunks)) {
            rebuild_all(&mut commands, e, t, built, data, &mut meshes);
            rebuilt.insert(e);
        }
    }
    // Explicit edits.
    for msg in edits.read() {
        let path = data_key(&msg.data);
        let rect = match msg.change {
            TerrainChange::Region { rect, channels } => {
                if channels.splat() {
                    store.refresh_splat(&path, Some(rect), &mut images);
                }
                if !channels.heights() {
                    continue;
                }
                Some(rect)
            }
            TerrainChange::All => {
                store.refresh_splat(&path, None, &mut images);
                None
            }
        };
        let Some(data) = store.get(&path) else { continue };
        for (e, t, built) in &terrains {
            if data_key(&t.data) != path || rebuilt.contains(&e) {
                continue;
            }
            match (rect, built) {
                (Some(rect), Some(b)) if up_to_date(t, b, Some(data), &chunks) => {
                    rebuild_region(&mut commands, t, b, data, rect, &mut meshes);
                }
                _ => {
                    rebuild_all(&mut commands, e, t, built, Some(data), &mut meshes);
                    rebuilt.insert(e);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

/// The terrain-space point under a world point (x, z), if it is over the terrain.
fn local_xz(t: &Terrain, gt: &GlobalTransform, x: f32, z: f32) -> Option<Vec2> {
    let local = gt.affine().inverse().transform_point3(Vec3::new(x, 0.0, z));
    let p = Vec2::new(local.x, local.z);
    (p.x >= 0.0 && p.y >= 0.0 && p.x <= t.size.x && p.y <= t.size.y && p.is_finite()).then_some(p)
}

/// The height (meters, terrain space) at a terrain-space point.
pub fn local_height(t: &Terrain, data: &TerrainData, p: Vec2) -> f32 {
    data.sample_height(p.x / t.size.x.max(1e-4), p.y / t.size.y.max(1e-4)) * t.max_height
}

/// The surface normal (terrain space) at a terrain-space point.
pub fn local_normal(t: &Terrain, data: &TerrainData, p: Vec2) -> Vec3 {
    let cell = brush::cell_size(t.size, data.resolution());
    let h = |dx: f32, dz: f32| local_height(t, data, (p + Vec2::new(dx, dz)).clamp(Vec2::ZERO, t.size));
    let dhdx = (h(cell.x * 0.5, 0.0) - h(-cell.x * 0.5, 0.0)) / cell.x;
    let dhdz = (h(0.0, cell.y * 0.5) - h(0.0, -cell.y * 0.5)) / cell.y;
    Vec3::new(-dhdx, 1.0, -dhdz).normalize()
}

/// The world height of the terrain surface above or below world (x, z);
/// None when the point is not over the terrain or its data isn't loaded.
pub fn height_at(store: &TerrainStore, t: &Terrain, gt: &GlobalTransform, x: f32, z: f32) -> Option<f32> {
    let data = store.get(&t.data)?;
    let p = local_xz(t, gt, x, z)?;
    Some(gt.transform_point(Vec3::new(p.x, local_height(t, data, p), p.y)).y)
}

/// The world-space surface normal of the terrain at world (x, z).
pub fn normal_at(store: &TerrainStore, t: &Terrain, gt: &GlobalTransform, x: f32, z: f32) -> Option<Vec3> {
    let data = store.get(&t.data)?;
    let p = local_xz(t, gt, x, z)?;
    let n = local_normal(t, data, p);
    let normal_matrix = gt.affine().matrix3.inverse().transpose();
    Some(Vec3::from(normal_matrix * bevy::math::Vec3A::from(n)).normalize())
}

/// Where a world ray first meets the terrain's surface, as the distance
/// along the ray (in units of the ray's direction, which is unit length).
pub fn ray_hit(store: &TerrainStore, t: &Terrain, gt: &GlobalTransform, ray: Ray3d) -> Option<f32> {
    let data = store.get(&t.data)?;
    let inv = gt.affine().inverse();
    let o = inv.transform_point3(ray.origin);
    let d = inv.transform_vector3(*ray.direction);
    // The terrain's box in its own space.
    let lo = Vec3::ZERO;
    let hi = Vec3::new(t.size.x, t.max_height.max(1e-3), t.size.y);
    let (mut t0, mut t1) = (0.0f32, f32::MAX);
    for k in 0..3 {
        if d[k].abs() < 1e-9 {
            if o[k] < lo[k] || o[k] > hi[k] {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    if t0 > t1 {
        return None;
    }
    let above = |s: f32| {
        let p = o + d * s;
        p.y - local_height(t, data, Vec2::new(p.x, p.z))
    };
    // March in steps of half a grid cell, then narrow the crossing down.
    let cell = brush::cell_size(t.size, data.resolution()).min_element() * 0.5;
    let across = Vec2::new(d.x, d.z).length() * (t1 - t0);
    let steps = ((across / cell).ceil() as u32).clamp(8, 8192);
    let dt = (t1 - t0) / steps as f32;
    if above(t0) < 0.0 {
        return None; // starts under the ground
    }
    let mut prev = t0;
    for k in 1..=steps {
        let s = t0 + dt * k as f32;
        if above(s) <= 0.0 {
            let (mut a, mut b) = (prev, s);
            for _ in 0..12 {
                let m = (a + b) * 0.5;
                if above(m) > 0.0 {
                    a = m;
                } else {
                    b = m;
                }
            }
            return Some(b);
        }
        prev = s;
    }
    None
}

/// A terrain under a world point: (terrain, world height, world normal).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainSample {
    pub entity: Entity,
    pub height: f32,
    pub normal: Vec3,
}

/// The highest terrain surface at world (x, z), over every terrain in the
/// world (scripts' `terrain_height`). Read-only, for code that has `&World`.
pub fn sample_world(world: &World, x: f32, z: f32) -> Option<TerrainSample> {
    let store = world.get_resource::<TerrainStore>()?;
    let mut q = world.try_query::<(Entity, &Terrain, &GlobalTransform)>()?;
    q.iter(world)
        .filter_map(|(e, t, gt)| {
            let height = height_at(store, t, gt, x, z)?;
            let normal = normal_at(store, t, gt, x, z).unwrap_or(Vec3::Y);
            Some(TerrainSample { entity: e, height, normal })
        })
        .max_by(|a, b| a.height.total_cmp(&b.height))
}

/// The nearest terrain a world ray hits: (terrain, distance). For tools
/// that place things on the ground (the terrain's chunks are `EditorOnly`,
/// so mesh picking that skips those misses them).
pub fn raycast_world(world: &World, ray: Ray3d) -> Option<(Entity, f32)> {
    let store = world.get_resource::<TerrainStore>()?;
    let mut q = world.try_query::<(Entity, &Terrain, &GlobalTransform)>()?;
    q.iter(world)
        .filter_map(|(e, t, gt)| ray_hit(store, t, gt, ray).map(|d| (e, d)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Register the terrain types and systems (called by `RuntimePlugin`).
pub fn build(app: &mut App) {
    app.init_resource::<TerrainStore>()
        .add_message::<TerrainEdited>()
        .register_type::<TerrainLayer>()
        .register_scene_component::<Terrain>("Rendering")
        .add_systems(PostUpdate, sync_terrains.in_set(crate::RuntimeSystems::Sync));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slope() -> (Terrain, TerrainStore) {
        // 33 points over 64 x 32 m; height rises 0..1 along x (max 16 m).
        let mut d = TerrainData::flat(33, 0.0);
        for z in 0..33 {
            for x in 0..33 {
                d.set_height(x, z, x as f32 / 32.0);
            }
        }
        let mut store = TerrainStore::default();
        store.files.insert("terrains/t.terrain".into(), TerrainFile::Loaded { data: d, splat_map: Handle::default() });
        let t = Terrain { data: "terrains\\t.terrain".into(), size: Vec2::new(64.0, 32.0), max_height: 16.0, layers: Vec::new() };
        (t, store)
    }

    #[test]
    fn height_and_normal_queries() {
        let (t, store) = slope();
        let gt = GlobalTransform::from_translation(Vec3::new(10.0, 2.0, -5.0));
        // Half way along x: 8 m up, plus the object's height.
        let h = height_at(&store, &t, &gt, 42.0, 0.0).unwrap();
        assert!((h - 10.0).abs() < 1e-4, "{h}");
        assert_eq!(height_at(&store, &t, &gt, 9.0, 0.0), None, "off the terrain");
        assert_eq!(height_at(&store, &t, &gt, 20.0, 40.0), None);
        // The slope rises 16 m over 64 m: the normal leans back along -x.
        let n = normal_at(&store, &t, &gt, 42.0, 5.0).unwrap();
        let expect = Vec3::new(-0.25, 1.0, 0.0).normalize();
        assert!(n.distance(expect) < 1e-4, "{n} vs {expect}");
        // A scaled terrain: twice as tall.
        let scaled = GlobalTransform::from(Transform::from_scale(Vec3::new(1.0, 2.0, 1.0)));
        assert!((height_at(&store, &t, &scaled, 32.0, 10.0).unwrap() - 16.0).abs() < 1e-4);
    }

    #[test]
    fn a_ray_finds_the_slope() {
        let (t, store) = slope();
        let gt = GlobalTransform::IDENTITY;
        // Straight down onto x = 48: the surface is at 12 m.
        let ray = Ray3d::new(Vec3::new(48.0, 50.0, 10.0), Dir3::NEG_Y);
        let d = ray_hit(&store, &t, &gt, ray).unwrap();
        assert!((d - 38.0).abs() < 0.01, "{d}");
        // A slanted ray from the low side.
        let dir = Dir3::new(Vec3::new(1.0, -0.2, 0.0)).unwrap();
        let ray = Ray3d::new(Vec3::new(-10.0, 10.0, 16.0), dir);
        let d = ray_hit(&store, &t, &gt, ray).unwrap();
        let p = ray.get_point(d);
        assert!((p.y - p.x / 4.0).abs() < 0.05, "{p}");
        // Missing the terrain.
        assert_eq!(ray_hit(&store, &t, &gt, Ray3d::new(Vec3::new(100.0, 50.0, 10.0), Dir3::NEG_Y)), None);
        assert_eq!(ray_hit(&store, &t, &gt, Ray3d::new(Vec3::new(10.0, 50.0, 10.0), Dir3::Y)), None);
    }

    #[test]
    fn layer_labels() {
        assert_eq!(TerrainLayer::with_texture("textures/Grass Lush.png").label(0), "Grass Lush");
        assert_eq!(TerrainLayer::default().label(2), "Layer 2 (no texture)");
    }
}
