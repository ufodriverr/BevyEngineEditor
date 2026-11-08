//! Terrain in the editor (Unity's Terrain tools): creating a terrain and its
//! data file, brush strokes, landscape generation, resampling, and the
//! `editor.terrain_*` API. The runtime side (data, chunks, queries) is
//! `editor_runtime::terrain`; the Scene-view brush and the Inspector card are
//! `ui::scene_tools::terrain`.
//!
//! Every stroke (a mouse drag, or one `editor.terrain_brush` call) is one
//! undo step holding the changed rectangle before and after. The data file
//! is written when the stroke ends (and by undo / redo), so the file on disk
//! always matches what the Scene view shows and saving the scene has nothing
//! to add.

use bevy::prelude::*;
use editor_runtime::terrain::{
    self, Brush, BrushOp, NoiseSettings, RESOLUTIONS, Terrain, TerrainChange, TerrainChannels, TerrainData, TerrainEdited,
    TerrainLayer, TerrainRegion, TerrainStore, TexelRect, brush, data_key,
};
use serde_json::{Value, json};

use crate::history::{self, UndoAction};
use crate::ops;
use crate::remote::{entity_param, entity_ref_json, json_vec2, json_vec3, p, p_f32, p_str, resolve_entity, vec3_json};
use crate::state::{Selection, set_status};

/// Where new terrain data files go (inside assets/).
pub const DEFAULT_FOLDER: &str = "terrains";

/// What a new terrain looks like.
#[derive(Clone, Debug)]
pub struct CreateOptions {
    pub name: String,
    /// Width (X) and length (Z) in meters.
    pub size: Vec2,
    pub max_height: f32,
    /// Grid points per side (one of `RESOLUTIONS`).
    pub resolution: u32,
    /// Where its corner goes; None = centered on the world origin.
    pub position: Option<Vec3>,
    /// Folder for the data file, relative to assets/.
    pub folder: String,
    pub parent: Option<Entity>,
}

impl Default for CreateOptions {
    fn default() -> Self {
        let t = Terrain::default();
        CreateOptions {
            name: "Terrain".into(),
            size: t.size,
            max_height: t.max_height,
            resolution: terrain::data::DEFAULT_RESOLUTION,
            position: None,
            folder: DEFAULT_FOLDER.into(),
            parent: None,
        }
    }
}

/// `folder/<name>.terrain`, numbered when taken ("Hills 1.terrain").
fn free_data_path(assets: &std::path::Path, folder: &str, name: &str) -> String {
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    let safe = if safe.trim().is_empty() { "Terrain".to_string() } else { safe.trim().to_string() };
    let folder = folder.trim().replace('\\', "/").trim_matches('/').to_string();
    let rel = |file: String| if folder.is_empty() { file } else { format!("{folder}/{file}") };
    let mut candidate = rel(format!("{safe}.terrain"));
    let mut n = 1;
    while assets.join(&candidate).exists() {
        candidate = rel(format!("{safe} {n}.terrain"));
        n += 1;
    }
    candidate
}

/// Make a terrain object and a new flat data file for it. Returns the object.
pub fn create(world: &mut World, o: &CreateOptions) -> Result<Entity, String> {
    let assets = crate::project_ops::assets_dir(world)?;
    if !RESOLUTIONS.contains(&o.resolution) {
        return Err(format!("resolution must be one of {RESOLUTIONS:?}, got {}", o.resolution));
    }
    let positive = o.size.min_element() > 0.0 && o.max_height > 0.0;
    if !positive {
        return Err("size and max_height must be greater than 0".into());
    }
    let name = ops::unique_name(world, &o.name);
    let rel = free_data_path(&assets, &o.folder, &name);
    let data = TerrainData::flat(o.resolution, 0.0);
    terrain::write_data_file(&assets, &rel, &data)?;
    // In the store at once (and replacing anything stale under that name).
    world.resource_scope(|world, mut store: Mut<TerrainStore>| {
        let mut images = world.resource_mut::<Assets<Image>>();
        store.insert(&rel, data, &mut images);
    });
    let position = o.position.unwrap_or(Vec3::new(-o.size.x / 2.0, 0.0, -o.size.y / 2.0));
    let terrain = Terrain { data: rel, size: o.size, max_height: o.max_height, layers: Vec::new() };
    let mut ec = world.spawn((Name::new(name), Transform::from_translation(position), terrain));
    if let Some(parent) = o.parent {
        ec.insert(ChildOf(parent));
    }
    let e = ec.id();
    // Unity's Terrain Collider: a Collider3d whose Auto shape is the heightfield
    // (when the physics crate is in the app).
    if let Ok((collider, _)) = ops::resolve_component_type(world, "Collider3d") {
        let _ = ops::add_component_default(world, e, collider);
    }
    Ok(e)
}

/// GameObject > 3D Object > Terrain.
pub fn create_from_menu(world: &mut World, parent: Option<Entity>) {
    match create(world, &CreateOptions { parent, ..default() }) {
        Ok(e) => {
            world.resource_mut::<Selection>().set(e);
            history::commit(world, "Create Terrain");
            let data = world.get::<Terrain>(e).map(|t| t.data.clone()).unwrap_or_default();
            set_status(world, format!("Created a terrain with its data in {data}"));
        }
        Err(e) => set_status(world, format!("Could not create a terrain: {e}")),
    }
}

/// The terrain component of `e`.
pub fn terrain_of(world: &World, e: Entity) -> Result<Terrain, String> {
    world.get::<Terrain>(e).cloned().ok_or_else(|| format!("{} has no Terrain", ops::entity_label(world, e)))
}

/// Load a terrain data file into the store if it is not there; an error
/// when it can't be read.
pub fn ensure_loaded(world: &mut World, path: &str) -> Result<(), String> {
    if data_key(path).is_empty() {
        return Err("the Terrain has no data file".into());
    }
    let assets = crate::project_ops::assets_dir(world)?;
    world.resource_scope(|world, mut store: Mut<TerrainStore>| {
        let mut images = world.resource_mut::<Assets<Image>>();
        store.ensure_loaded(path, &assets, &mut images);
    });
    let store = world.resource::<TerrainStore>();
    match (store.get(path), store.error(path)) {
        (Some(_), _) => Ok(()),
        (None, Some(e)) => Err(e.to_string()),
        (None, None) => Err(format!("{path} is not loaded")),
    }
}

/// Write the store's data for `path` to its file.
pub fn save(world: &mut World, path: &str) -> Result<(), String> {
    let assets = crate::project_ops::assets_dir(world)?;
    let store = world.resource::<TerrainStore>();
    let data = store.get(path).ok_or_else(|| format!("{path} is not loaded"))?;
    terrain::write_data_file(&assets, path, data)
}

/// Tell the terrains using `path` what changed (they rebuild chunks, the
/// splat map, the collider).
pub fn notify(world: &mut World, path: &str, change: TerrainChange) {
    world.write_message(TerrainEdited { data: data_key(path), change });
}

// ---------------------------------------------------------------------------
// Undo
// ---------------------------------------------------------------------------

/// What an undo step puts back.
enum Patch {
    /// The changed rectangle.
    Region(TerrainRegion),
    /// The whole data, as file bytes (generation, resampling).
    Whole(Vec<u8>),
}

/// One stroke / generation of a terrain data file.
struct TerrainUndo {
    path: String,
    before: Patch,
    after: Patch,
}

impl UndoAction for TerrainUndo {
    fn undo(&self, world: &mut World) -> Result<(), String> {
        apply_patch(world, &self.path, &self.before)
    }

    fn redo(&self, world: &mut World) -> Result<(), String> {
        apply_patch(world, &self.path, &self.after)
    }
}

fn apply_patch(world: &mut World, path: &str, patch: &Patch) -> Result<(), String> {
    ensure_loaded(world, path)?;
    let change = {
        let mut store = world.resource_mut::<TerrainStore>();
        let data = store.get_mut(path).ok_or_else(|| format!("{path} is not loaded"))?;
        match patch {
            Patch::Region(r) => {
                if !data.put_region(r) {
                    return Err(format!("{path}: its resolution changed since this edit"));
                }
                TerrainChange::Region { rect: r.rect, channels: TerrainChannels::Both }
            }
            Patch::Whole(bytes) => {
                *data = TerrainData::from_bytes(bytes)?;
                TerrainChange::All
            }
        }
    };
    notify(world, path, change);
    save(world, path)
}

// ---------------------------------------------------------------------------
// Strokes
// ---------------------------------------------------------------------------

/// A brush stroke in progress (a mouse drag, or one API call).
pub struct Stroke {
    pub terrain: Entity,
    pub path: String,
    /// The terrain's size and max height when the stroke began.
    pub size: Vec2,
    pub max_height: f32,
    /// The whole data before the stroke (the undo step keeps only the changed part).
    before: TerrainData,
    /// The points the stroke changed so far.
    changed: Option<TexelRect>,
}

impl Stroke {
    pub fn changed(&self) -> Option<TexelRect> {
        self.changed
    }
}

/// Start a stroke on terrain `e`.
pub fn begin_stroke(world: &mut World, e: Entity) -> Result<Stroke, String> {
    let t = terrain_of(world, e)?;
    ensure_loaded(world, &t.data)?;
    let before = world.resource::<TerrainStore>().get(&t.data).cloned().ok_or("terrain data is not loaded")?;
    Ok(Stroke { terrain: e, path: data_key(&t.data), size: t.size, max_height: t.max_height, before, changed: None })
}

/// One dab of the stroke's brush (terrain space); returns the points it changed.
/// Call [`notify`] for them (once per frame is enough).
pub fn dab(world: &mut World, stroke: &mut Stroke, b: &Brush, op: BrushOp) -> Option<TexelRect> {
    let mut store = world.resource_mut::<TerrainStore>();
    let data = store.get_mut(&stroke.path)?;
    let rect = brush::apply_brush(data, b, stroke.size, op)?;
    stroke.changed = Some(stroke.changed.map_or(rect, |r| r.union(rect)));
    Some(rect)
}

/// End a stroke: one undo step with the changed rectangle, and the file
/// written. Returns the changed rectangle (None: nothing changed).
pub fn end_stroke(world: &mut World, stroke: Stroke, label: &str) -> Result<Option<TexelRect>, String> {
    let Some(rect) = stroke.changed else { return Ok(None) };
    let after = {
        let store = world.resource::<TerrainStore>();
        store.get(&stroke.path).ok_or("terrain data is not loaded")?.region(rect)
    };
    let before = stroke.before.region(rect);
    if before == after {
        return Ok(None);
    }
    history::push_action(
        world,
        label,
        Box::new(TerrainUndo { path: stroke.path.clone(), before: Patch::Region(before), after: Patch::Region(after) }),
    );
    save(world, &stroke.path)?;
    Ok(Some(rect))
}

/// Change a terrain's whole data (generate, flatten, resample) as one undo
/// step; the file is written.
pub fn replace_data(world: &mut World, e: Entity, label: &str, edit: impl FnOnce(&Terrain, &mut TerrainData)) -> Result<(), String> {
    let t = terrain_of(world, e)?;
    ensure_loaded(world, &t.data)?;
    let path = data_key(&t.data);
    let before = world.resource::<TerrainStore>().get(&path).cloned().ok_or("terrain data is not loaded")?;
    let mut after = before.clone();
    edit(&t, &mut after);
    if after == before {
        return Ok(());
    }
    let (before_bytes, after_bytes) = (before.to_bytes(), after.to_bytes());
    world.resource_mut::<TerrainStore>().set(&path, after);
    notify(world, &path, TerrainChange::All);
    history::push_action(world, label, Box::new(TerrainUndo { path: path.clone(), before: Patch::Whole(before_bytes), after: Patch::Whole(after_bytes) }));
    save(world, &path)
}

/// Settings > Heightmap Resolution: resample the data (Unity's resize).
pub fn resample(world: &mut World, e: Entity, resolution: u32) -> Result<(), String> {
    if !RESOLUTIONS.contains(&resolution) {
        return Err(format!("resolution must be one of {RESOLUTIONS:?}"));
    }
    replace_data(world, e, "Terrain Resolution", |_, d| *d = d.resampled(resolution))
}

/// Add a layer with this texture (a file dropped on the layer list). One
/// undo step. False when the terrain has all four already.
pub fn add_layer(world: &mut World, e: Entity, texture: &str) -> bool {
    {
        let Some(mut t) = world.get_mut::<Terrain>(e) else { return false };
        if t.layers.len() >= terrain::MAX_LAYERS {
            return false;
        }
        t.layers.push(TerrainLayer::with_texture(texture.replace('\\', "/")));
    }
    history::commit(world, "Add Terrain Layer");
    true
}

/// Remove layer `index`: the painted weights of the layers after it move
/// down with them (a data undo step), then the layer goes (a scene undo step).
pub fn remove_layer(world: &mut World, e: Entity, index: usize) -> Result<(), String> {
    let t = terrain_of(world, e)?;
    if index >= t.layers.len() {
        return Err(format!("the terrain has no layer {index}"));
    }
    replace_data(world, e, "Remove Terrain Layer Weights", |_, d| d.remove_layer_weights(index))?;
    if let Some(mut t) = world.get_mut::<Terrain>(e) {
        t.layers.remove(index);
    }
    history::commit(world, "Remove Terrain Layer");
    Ok(())
}

// ---------------------------------------------------------------------------
// World <-> terrain space
// ---------------------------------------------------------------------------

/// A terrain's placement: world -> terrain space.
pub struct Placement {
    inverse: bevy::math::Affine3A,
    /// Meters of terrain space per world meter along x / z (scale).
    horizontal: f32,
    vertical: f32,
}

impl Placement {
    pub fn of(world: &World, e: Entity) -> Placement {
        let gt = world.get::<GlobalTransform>(e).copied().unwrap_or_default();
        let s = gt.to_scale_rotation_translation().0.abs().max(Vec3::splat(1e-6));
        Placement { inverse: gt.affine().inverse(), horizontal: 1.0 / ((s.x + s.z) * 0.5), vertical: 1.0 / s.y }
    }

    /// Terrain-space (x, z) of a world point.
    pub fn local_xz(&self, x: f32, z: f32) -> Vec2 {
        let p = self.inverse.transform_point3(Vec3::new(x, 0.0, z));
        Vec2::new(p.x, p.z)
    }

    /// Terrain-space height of a world height.
    pub fn local_y(&self, y: f32) -> f32 {
        self.inverse.transform_point3(Vec3::new(0.0, y, 0.0)).y
    }
}

// ---------------------------------------------------------------------------
// The API
// ---------------------------------------------------------------------------

fn size_param(params: &Option<Value>, key: &str) -> Result<Option<Vec2>, String> {
    match p(params, key) {
        None => Ok(None),
        Some(v) if v.is_number() => Ok(Some(Vec2::splat(v.as_f64().unwrap_or(0.0) as f32))),
        Some(v) => json_vec2(v).map(Some),
    }
}

fn u32_param(params: &Option<Value>, key: &str) -> Option<u32> {
    p(params, key).and_then(|v| v.as_u64()).map(|v| v.min(u32::MAX as u64) as u32)
}

fn rect_json(r: Option<TexelRect>) -> Value {
    match r {
        Some(r) => json!({ "x0": r.x0, "z0": r.z0, "x1": r.x1, "z1": r.z1 }),
        None => Value::Null,
    }
}

/// The terrain's lowest and highest world heights.
fn height_range_json(world: &World, e: Entity) -> Value {
    let Some(t) = world.get::<Terrain>(e) else { return Value::Null };
    let Some(data) = world.resource::<TerrainStore>().get(&t.data) else { return Value::Null };
    let gt = world.get::<GlobalTransform>(e).copied().unwrap_or_default();
    let (lo, hi) = data.height_range();
    let y = |h: f32| gt.transform_point(Vec3::new(0.0, h * t.max_height, 0.0)).y;
    json!([y(lo), y(hi)])
}

fn layer_json(l: &TerrainLayer) -> Value {
    json!({
        "texture": l.texture,
        "normal_map": l.normal_map,
        "tile_size": [l.tile_size.x, l.tile_size.y],
        "tile_offset": [l.tile_offset.x, l.tile_offset.y],
        "metallic": l.metallic,
        "smoothness": l.smoothness,
    })
}

fn layer_from_json(v: &Value) -> Result<TerrainLayer, String> {
    if let Some(path) = v.as_str() {
        return Ok(TerrainLayer::with_texture(path));
    }
    let o = v.as_object().ok_or_else(|| format!("a layer is an object or a texture path, got {v}"))?;
    let mut l = TerrainLayer::default();
    let text = |k: &str| o.get(k).and_then(|x| x.as_str()).map(|s| s.replace('\\', "/"));
    let pair = |k: &str| -> Result<Option<Vec2>, String> {
        match o.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(x) if x.is_number() => Ok(Some(Vec2::splat(x.as_f64().unwrap_or(0.0) as f32))),
            Some(x) => json_vec2(x).map(Some),
        }
    };
    let num = |k: &str| o.get(k).and_then(|x| x.as_f64()).map(|x| x as f32);
    if let Some(t) = text("texture") {
        l.texture = t;
    }
    if let Some(t) = text("normal_map") {
        l.normal_map = t;
    }
    if let Some(s) = pair("tile_size")? {
        l.tile_size = s.max(Vec2::splat(0.01));
    }
    if let Some(s) = pair("tile_offset")? {
        l.tile_offset = s;
    }
    if let Some(m) = num("metallic") {
        l.metallic = m.clamp(0.0, 1.0);
    }
    if let Some(s) = num("smoothness") {
        l.smoothness = s.clamp(0.0, 1.0);
    }
    Ok(l)
}

/// `editor.terrain_create`
pub fn m_terrain_create(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let defaults = CreateOptions::default();
    let parent = match p(&params, "parent").cloned() {
        Some(v) => Some(resolve_entity(world, &v)?),
        None => None,
    };
    let o = CreateOptions {
        name: p_str(&params, "name").unwrap_or(defaults.name),
        size: size_param(&params, "size")?.unwrap_or(defaults.size),
        max_height: p_f32(&params, "max_height").unwrap_or(defaults.max_height),
        resolution: u32_param(&params, "resolution").unwrap_or(defaults.resolution),
        position: p(&params, "position").map(json_vec3).transpose()?,
        folder: p_str(&params, "folder").unwrap_or(defaults.folder),
        parent,
    };
    let e = create(world, &o)?;
    if crate::remote::p_bool(&params, "select").unwrap_or(true) {
        world.resource_mut::<Selection>().set(e);
    }
    let t = terrain_of(world, e)?;
    Ok(json!({
        "id": e.to_bits(),
        "name": ops::entity_label(world, e),
        "data": t.data,
        "size": [t.size.x, t.size.y],
        "max_height": t.max_height,
        "resolution": o.resolution,
        "position": vec3_json(world.get::<Transform>(e).map(|t| t.translation).unwrap_or_default()),
    }))
}

/// The brush tools by API name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiTool {
    Raise,
    Lower,
    SetHeight,
    Smooth,
    Paint,
}

impl ApiTool {
    pub fn parse(s: &str) -> Result<ApiTool, String> {
        match s.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "raise" => Ok(ApiTool::Raise),
            "lower" => Ok(ApiTool::Lower),
            "set_height" | "flatten" => Ok(ApiTool::SetHeight),
            "smooth" => Ok(ApiTool::Smooth),
            "paint" | "paint_texture" => Ok(ApiTool::Paint),
            other => Err(format!("unknown tool '{other}': raise, lower, set_height, smooth or paint")),
        }
    }
}

/// `editor.terrain_brush`: one stroke, one undo step.
pub fn m_terrain_brush(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let tool = ApiTool::parse(&p_str(&params, "tool").ok_or("missing 'tool' (raise, lower, set_height, smooth, paint)")?)?;
    let points: Vec<Vec2> = p(&params, "points")
        .and_then(|v| v.as_array())
        .ok_or("missing 'points' ([[x, z], ...] world coordinates)")?
        .iter()
        .map(json_vec2)
        .collect::<Result<_, _>>()?;
    if points.is_empty() {
        return Err("'points' is empty".into());
    }
    let place = Placement::of(world, e);
    let radius = p_f32(&params, "radius").unwrap_or(5.0).max(0.01) * place.horizontal;
    let hardness = p_f32(&params, "hardness").unwrap_or(0.5).clamp(0.0, 1.0);
    let mut stroke = begin_stroke(world, e)?;
    let max_h = stroke.max_height.max(1e-4);
    let op = match tool {
        ApiTool::Raise | ApiTool::Lower => {
            let meters = p_f32(&params, "strength").unwrap_or(1.0).abs() * place.vertical;
            let signed = if tool == ApiTool::Lower { -meters } else { meters };
            BrushOp::Raise(signed / max_h)
        }
        ApiTool::SetHeight => {
            let target = p_f32(&params, "height").ok_or("set_height needs 'height' (world Y)")?;
            BrushOp::SetHeight { target: place.local_y(target) / max_h, amount: p_f32(&params, "strength").unwrap_or(1.0).clamp(0.0, 1.0) }
        }
        ApiTool::Smooth => BrushOp::Smooth(p_f32(&params, "strength").unwrap_or(0.5).clamp(0.0, 1.0)),
        ApiTool::Paint => {
            let layer = u32_param(&params, "layer").unwrap_or(0) as usize;
            let count = terrain_of(world, e)?.layers.len();
            if layer >= terrain::MAX_LAYERS {
                return Err(format!("layer must be 0..{}", terrain::MAX_LAYERS - 1));
            }
            if layer >= count {
                return Err(format!("the terrain has {count} layer(s); add layers with editor.terrain_layers first"));
            }
            BrushOp::Paint { layer, amount: p_f32(&params, "strength").unwrap_or(1.0).clamp(0.0, 1.0) }
        }
    };
    let mut dabs = 0;
    let mut frame: Option<TexelRect> = None;
    for pt in &points {
        let b = Brush { center: place.local_xz(pt.x, pt.y), radius, hardness };
        if let Some(r) = dab(world, &mut stroke, &b, op) {
            dabs += 1;
            frame = Some(frame.map_or(r, |f| f.union(r)));
        }
    }
    if let Some(rect) = frame {
        let channels = if op.changes_heights() { TerrainChannels::Heights } else { TerrainChannels::Splat };
        notify(world, &stroke.path, TerrainChange::Region { rect, channels });
    }
    let label = format!("Terrain {tool:?}");
    let changed = end_stroke(world, stroke, &label)?;
    Ok(json!({
        "entity": entity_ref_json(world, e),
        "dabs": dabs,
        "changed": rect_json(changed),
        "height_range": height_range_json(world, e),
    }))
}

/// `editor.terrain_generate`
pub fn m_terrain_generate(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    let kind = p_str(&params, "kind").unwrap_or_else(|| "noise".into()).to_ascii_lowercase();
    let t = terrain_of(world, e)?;
    let place = Placement::of(world, e);
    match kind.as_str() {
        "noise" => {
            let s = NoiseSettings {
                seed: u32_param(&params, "seed").unwrap_or(0),
                scale: p_f32(&params, "scale").unwrap_or(t.size.max_element() / 4.0).max(0.01) * place.horizontal,
                octaves: u32_param(&params, "octaves").unwrap_or(5).clamp(1, 12),
                height: p_f32(&params, "height").unwrap_or(t.max_height * 0.5).max(0.0) * place.vertical,
            };
            replace_data(world, e, "Generate Terrain", |t, d| brush::generate_noise(d, t.size, t.max_height, &s))?;
        }
        "flat" => {
            let h = p_f32(&params, "height").unwrap_or(0.0).max(0.0) * place.vertical;
            replace_data(world, e, "Flatten Terrain", |t, d| brush::generate_flat(d, t.max_height, h))?;
        }
        other => return Err(format!("unknown kind '{other}': noise or flat")),
    }
    Ok(json!({ "entity": entity_ref_json(world, e), "kind": kind, "height_range": height_range_json(world, e) }))
}

/// `editor.terrain_height`
pub fn m_terrain_height(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let x = p_f32(&params, "x").ok_or("missing 'x'")?;
    let z = p_f32(&params, "z").ok_or("missing 'z'")?;
    let sample = if p(&params, "entity").is_some() {
        let e = entity_param(world, &params)?;
        let t = terrain_of(world, e)?;
        ensure_loaded(world, &t.data)?;
        let gt = world.get::<GlobalTransform>(e).copied().unwrap_or_default();
        let store = world.resource::<TerrainStore>();
        terrain::height_at(store, &t, &gt, x, z).map(|height| terrain::TerrainSample {
            entity: e,
            height,
            normal: terrain::normal_at(store, &t, &gt, x, z).unwrap_or(Vec3::Y),
        })
    } else {
        terrain::sample_world(world, x, z)
    };
    let s = sample.ok_or_else(|| format!("no terrain under ({x}, {z})"))?;
    Ok(json!({ "entity": entity_ref_json(world, s.entity), "height": s.height, "normal": vec3_json(s.normal) }))
}

/// `editor.terrain_layers`
pub fn m_terrain_layers(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let e = entity_param(world, &params)?;
    terrain_of(world, e)?;
    if let Some(set) = p(&params, "set") {
        let list = set.as_array().ok_or("'set' is an array of layers")?;
        if list.len() > terrain::MAX_LAYERS {
            return Err(format!("a terrain has at most {} layers", terrain::MAX_LAYERS));
        }
        let layers: Vec<TerrainLayer> = list.iter().map(layer_from_json).collect::<Result<_, _>>()?;
        if let Some(mut t) = world.get_mut::<Terrain>(e) {
            t.layers = layers;
        }
    }
    let t = terrain_of(world, e)?;
    Ok(json!({ "entity": entity_ref_json(world, e), "layers": t.layers.iter().map(layer_json).collect::<Vec<_>>() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_from_json() {
        let l = layer_from_json(&json!({"texture": "textures\\grass.png", "tile_size": 4, "metallic": 3})).unwrap();
        assert_eq!(l.texture, "textures/grass.png");
        assert_eq!(l.tile_size, Vec2::splat(4.0));
        assert_eq!(l.metallic, 1.0);
        assert_eq!(layer_from_json(&json!("textures/rock.png")).unwrap().texture, "textures/rock.png");
        assert!(layer_from_json(&json!(5)).is_err());
        assert_eq!(ApiTool::parse("Set Height"), Ok(ApiTool::SetHeight));
        assert!(ApiTool::parse("dig").is_err());
    }

    #[test]
    fn new_data_files_get_free_names() {
        let dir = std::env::temp_dir().join(format!("terrain_names_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("terrains")).unwrap();
        assert_eq!(free_data_path(&dir, "terrains", "Hills"), "terrains/Hills.terrain");
        std::fs::write(dir.join("terrains/Hills.terrain"), b"x").unwrap();
        assert_eq!(free_data_path(&dir, "terrains/", "Hills"), "terrains/Hills 1.terrain");
        assert_eq!(free_data_path(&dir, "", "a/b"), "a_b.terrain");
        std::fs::remove_file(dir.join("terrains/Hills.terrain")).unwrap();
        std::fs::remove_dir(dir.join("terrains")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
