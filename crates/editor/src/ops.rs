//! Scene operations shared by the UI, keyboard shortcuts and the remote (LLM) API.
//! Each function performs the change immediately; callers commit history.

use std::any::TypeId;

use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use bevy::reflect::{PartialReflect, ReflectFromPtr};
use editor_runtime::scene::SceneComponentRegistry;
use editor_runtime::*;

use crate::camera::EditorCamera;
use crate::state::{EditorState, Selection};

/// What the Hierarchy lists by default, and the API's scene listings
/// (`editor.tree`, `editor.find`): objects with a `Transform`, and bevy_ui
/// nodes (a game's menus and HUD, like Unity's Canvas objects). Other
/// entities (observers, windows, bookkeeping) show with "All".
pub fn is_scene_object(er: &bevy::ecs::world::EntityRef) -> bool {
    er.contains::<Transform>() || er.contains::<Node>()
}

/// What to create.
#[derive(Clone, Debug)]
pub enum SpawnKind {
    Empty,
    Primitive(MeshPrimitive),
    DirectionalLight,
    PointLight,
    SpotLight,
    Camera,
    /// A 2D game camera (`GameCamera::two_d`).
    Camera2d,
    Model(String),
    /// A 2D sprite with this image (asset path; empty = a plain rectangle).
    Sprite(String),
    Environment,
}

impl SpawnKind {
    /// Parse names like "cube", "sphere", "point_light", "camera", "empty", "model".
    pub fn from_name(name: &str) -> Option<Self> {
        let n = name.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        if let Some(p) = MeshPrimitive::from_name(&n) {
            return Some(SpawnKind::Primitive(p));
        }
        Some(match n.as_str() {
            "empty" | "empty_object" | "group" | "folder" => SpawnKind::Empty,
            "directional_light" | "sun" | "directionallight" => SpawnKind::DirectionalLight,
            "point_light" | "pointlight" | "light" | "lamp" => SpawnKind::PointLight,
            "spot_light" | "spotlight" => SpawnKind::SpotLight,
            "camera" | "game_camera" => SpawnKind::Camera,
            "camera_2d" | "camera2d" | "2d_camera" => SpawnKind::Camera2d,
            "sprite" | "2d_sprite" | "square" => SpawnKind::Sprite(String::new()),
            "environment" => SpawnKind::Environment,
            _ => return None,
        })
    }

    pub fn default_name(&self) -> String {
        match self {
            SpawnKind::Empty => "Empty".into(),
            SpawnKind::Primitive(p) => p.kind_name().into(),
            SpawnKind::DirectionalLight => "Directional Light".into(),
            SpawnKind::PointLight => "Point Light".into(),
            SpawnKind::SpotLight => "Spot Light".into(),
            SpawnKind::Camera | SpawnKind::Camera2d => "Camera".into(),
            SpawnKind::Model(path) => std::path::Path::new(path)
                .file_stem()
                .map(|s| s.to_string_lossy().trim_end_matches(".gltf").to_string())
                .unwrap_or_else(|| "Model".into()),
            SpawnKind::Sprite(path) => std::path::Path::new(path)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Sprite".into()),
            SpawnKind::Environment => "Environment".into(),
        }
    }
}

/// `v` rounded to 1, 2 or 5 × 10ⁿ (tidy sizes for new objects).
fn nice_size(v: f32) -> f32 {
    let v = v.max(1e-3);
    let pow = 10f32.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * pow).min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs())).unwrap_or(v)
}

/// Spawn a Create menu entry a runtime crate registered (GameObject ▸ UI…)
/// and give its root a unique name. `context`: the selected or
/// right-clicked object, which the entry may put the new one under.
pub fn spawn_menu_item(world: &mut World, item: editor_runtime::create_menu::CreateMenuItem, context: Option<Entity>) -> Entity {
    let e = (item.spawn)(world, context);
    let base = world.entity_mut(e).take::<Name>().map(|n| n.as_str().to_string()).unwrap_or_else(|| item.label.to_string());
    let name = unique_name(world, &base);
    world.entity_mut(e).insert(Name::new(name));
    e
}

/// Make a name unique among scene entities ("Cube", "Cube (1)", …).
pub fn unique_name(world: &mut World, base: &str) -> String {
    let mut q = world.query_filtered::<&Name, Without<EditorOnly>>();
    let names: std::collections::HashSet<String> = q.iter(world).map(|n| n.as_str().to_string()).collect();
    if !names.contains(base) {
        return base.to_string();
    }
    let stem = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '(' || c == ')' || c == ' ');
    let stem = if stem.is_empty() { base } else { stem };
    (1..)
        .map(|i| format!("{stem} ({i})"))
        .find(|n| !names.contains(n))
        .unwrap()
}

/// What a new 2D object is sized against: the 2D Scene view's height (or
/// the game's window height outside the 2D view, Bevy's pixel units).
fn view_height_2d(world: &mut World) -> f32 {
    if world.resource::<EditorState>().scene_2d {
        let mut q = world.query::<&EditorCamera>();
        if let Some(cam) = q.iter(world).next() {
            return cam.view_2d.height;
        }
    }
    world.get_resource::<editor_runtime::project::GameResolution>().copied().unwrap_or_default().0.y as f32
}

/// A good default spawn position: in front of the editor camera, on the ground plane if visible.
pub fn default_spawn_position(world: &mut World) -> Vec3 {
    let two_d = world.resource::<EditorState>().scene_2d;
    let mut q = world.query::<&EditorCamera>();
    let Some(cam) = q.iter(world).next() else { return Vec3::ZERO };
    // 2D: the middle of the view, at z = 0.
    let pivot = if two_d { cam.view_2d.center.extend(0.0) } else { cam.pivot };
    // Snap the pivot to a 0.5 grid so new objects land on tidy coordinates.
    (pivot * 2.0).round() / 2.0
}

pub fn spawn_object(
    world: &mut World,
    kind: SpawnKind,
    name: Option<String>,
    transform: Option<Transform>,
    parent: Option<Entity>,
) -> Entity {
    let name = unique_name(world, &name.unwrap_or_else(|| kind.default_name()));
    let view_height = view_height_2d(world);
    let transform = transform.unwrap_or_else(|| {
        let pos = if parent.is_some() { Vec3::ZERO } else { default_spawn_position(world) };
        match kind {
            SpawnKind::DirectionalLight => {
                Transform::from_translation(pos + Vec3::Y * 5.0).looking_at(pos + Vec3::new(-0.5, 0.0, -0.8), Vec3::Y)
            }
            SpawnKind::Camera => Transform::from_translation(pos + Vec3::new(0.0, 3.0, 8.0)).looking_at(pos, Vec3::Y),
            SpawnKind::Camera2d | SpawnKind::Sprite(_) => Transform::from_xyz(pos.x, pos.y, 0.0),
            SpawnKind::PointLight | SpawnKind::SpotLight => {
                let t = Transform::from_translation(pos + Vec3::Y * 3.0);
                if matches!(kind, SpawnKind::SpotLight) { t.looking_at(pos, Vec3::Z) } else { t }
            }
            SpawnKind::Primitive(MeshPrimitive::Plane { .. }) => Transform::from_translation(pos),
            SpawnKind::Primitive(_) => Transform::from_translation(pos + Vec3::Y * 0.5),
            _ => Transform::from_translation(pos),
        }
    });
    let mut ec = world.spawn((Name::new(name), transform, Visibility::default()));
    match kind {
        SpawnKind::Empty => {}
        SpawnKind::Primitive(p) => {
            ec.insert((p, MaterialSpec::default()));
        }
        SpawnKind::DirectionalLight => {
            ec.insert(DirectionalLight { shadow_maps_enabled: true, illuminance: 8000.0, ..default() });
        }
        SpawnKind::PointLight => {
            ec.insert(PointLight { shadow_maps_enabled: true, intensity: 400_000.0, range: 20.0, ..default() });
        }
        SpawnKind::SpotLight => {
            ec.insert(SpotLight { shadow_maps_enabled: true, intensity: 800_000.0, range: 30.0, ..default() });
        }
        SpawnKind::Camera2d => {
            ec.insert(GameCamera::new_2d(view_height));
        }
        SpawnKind::Sprite(image) => {
            // Without an image: a square a fifth of the view tall; an image
            // keeps its own size in pixels.
            let size = if image.is_empty() { Vec2::splat(nice_size(view_height / 5.0)) } else { Vec2::ZERO };
            ec.insert(editor_runtime::SpriteRenderer { image, size, ..default() });
        }
        SpawnKind::Camera => {
            ec.insert(GameCamera::default());
        }
        SpawnKind::Model(path) => {
            ec.insert(GltfModel { path, scene: 0 });
        }
        SpawnKind::Environment => {
            ec.insert(Environment::default());
        }
    }
    let id = ec.id();
    if let Some(p) = parent
        && world.get_entity(p).is_ok()
    {
        // On a model object: under its glTF scene root, with its top nodes.
        let p = editor_runtime::prefab_overrides::content_root(world, p);
        world.entity_mut(id).insert(ChildOf(p));
    }
    id
}

pub fn delete_entities(world: &mut World, entities: &[Entity]) -> usize {
    let mut n = 0;
    for &e in entities {
        if world.get::<EditorOnly>(e).is_some() {
            continue;
        }
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
            n += 1;
        }
    }
    world.resource_mut::<Selection>().entities.retain(|e| !entities.contains(e));
    n
}

pub fn duplicate(world: &mut World, entities: &[Entity]) -> Result<Vec<Entity>, String> {
    let copies = editor_runtime::scene::duplicate_entities(world, entities)?;
    for &c in &copies {
        if let Some(name) = world.get::<Name>(c).map(|n| n.as_str().to_string()) {
            let n = unique_name(world, &name);
            world.entity_mut(c).insert(Name::new(n));
        }
    }
    Ok(copies)
}

/// World transform computed from the `Transform`s up the hierarchy. Unlike the
/// `GlobalTransform` component it is correct right after an edit, before Bevy's
/// transform propagation runs (e.g. several edits in one `editor.batch`).
pub fn compute_global_transform(world: &World, e: Entity) -> GlobalTransform {
    let local = |x: Entity| -> GlobalTransform {
        match world.get::<Transform>(x) {
            Some(t) => GlobalTransform::from(*t),
            None => world.get::<GlobalTransform>(x).copied().unwrap_or_default(),
        }
    };
    let mut global = local(e);
    let mut cur = world.get::<ChildOf>(e).map(|c| c.parent());
    let mut guard = 0;
    while let Some(p) = cur {
        guard += 1;
        if guard > 1024 {
            break;
        }
        global = local(p) * global;
        cur = world.get::<ChildOf>(p).map(|c| c.parent());
    }
    global
}

/// Is `ancestor` an ancestor of (or equal to) `e`?
pub fn is_ancestor_or_self(world: &World, ancestor: Entity, e: Entity) -> bool {
    let mut cur = Some(e);
    while let Some(c) = cur {
        if c == ancestor {
            return true;
        }
        cur = world.get::<ChildOf>(c).map(|p| p.parent());
    }
    false
}

/// Move `e` under `new_parent` (None = make it a root), keeping its world transform.
/// `index` places it at that position among the parent's children.
pub fn reparent(world: &mut World, e: Entity, new_parent: Option<Entity>, index: Option<usize>) -> Result<(), String> {
    if world.get_entity(e).is_err() {
        return Err(format!("entity {e} does not exist"));
    }
    // A part of a prefab instance or model stays where the file puts it (Unity
    // doesn't move them either): moved, it would be saved twice.
    if let Some((owner, _)) = editor_runtime::prefab_overrides::part_of(world, e) {
        let (kind, way_out) = if world.get::<editor_runtime::Prefab>(owner).is_some() {
            ("prefab instance", " (or unpack the instance)")
        } else {
            ("model", "")
        };
        return Err(format!(
            "{} is part of the {kind} {}: its place comes from the file. Add a new object under it instead{way_out}.",
            entity_label(world, e),
            entity_label(world, owner)
        ));
    }
    // Onto a model object: under its glTF scene root, where its top nodes are.
    let new_parent = new_parent.map(|p| editor_runtime::prefab_overrides::content_root(world, p));
    if let Some(p) = new_parent {
        if world.get_entity(p).is_err() {
            return Err(format!("parent {p} does not exist"));
        }
        if is_ancestor_or_self(world, e, p) {
            return Err("cannot parent an entity to itself or its own descendant".into());
        }
    }
    let global = compute_global_transform(world, e);
    match new_parent {
        Some(p) => {
            let parent_global = compute_global_transform(world, p);
            let local = global.reparented_to(&parent_global);
            world.entity_mut(e).insert((ChildOf(p), local));
            if let Some(i) = index {
                place_child(world, p, e, i);
            }
        }
        None => {
            world.entity_mut(e).remove::<ChildOf>();
            world.entity_mut(e).insert(global.compute_transform());
            if let Some(i) = index {
                editor_runtime::scene::place_root(world, e, i);
            }
        }
    }
    Ok(())
}

/// Where `e` sits among its siblings (children of its parent, or the roots),
/// not counting `skip` (the entity being moved).
pub fn sibling_index(world: &World, e: Entity, skip: Entity) -> Option<usize> {
    match world.get::<ChildOf>(e).map(|c| c.parent()) {
        Some(p) => world.get::<Children>(p)?.iter().filter(|c| *c != skip).position(|c| c == e),
        None => {
            let order = world.get_resource::<editor_runtime::scene::RootOrder>()?;
            order.0.iter().filter(|c| **c != skip).position(|c| *c == e)
        }
    }
}

/// Reorder `child` to position `index` in `parent`'s children.
pub fn place_child(world: &mut World, parent: Entity, child: Entity, index: usize) {
    let Some(children) = world.get::<Children>(parent) else { return };
    let mut order: Vec<Entity> = children.iter().filter(|c| *c != child).collect();
    let i = index.min(order.len());
    order.insert(i, child);
    // Re-inserting ChildOf appends to the end, so re-add all in the wanted order.
    for c in order {
        world.entity_mut(c).insert(ChildOf(parent));
    }
}

pub fn rename(world: &mut World, e: Entity, name: &str) -> Result<(), String> {
    let mut ec = world.get_entity_mut(e).map_err(|_| format!("entity {e} does not exist"))?;
    ec.insert(Name::new(name.to_string()));
    Ok(())
}

/// Resolve a component name (short name or full path) to a registered type.
/// Scene components are checked first, then every reflected component.
pub fn resolve_component_type(world: &World, name: &str) -> Result<(TypeId, String), String> {
    if let Some(info) = world.resource::<SceneComponentRegistry>().find(name) {
        return Ok((info.type_id, info.type_path.clone()));
    }
    let registry = world.resource::<AppTypeRegistry>().read();
    let n = name.trim();
    let found = registry
        .iter()
        .filter(|r| r.data::<ReflectComponent>().is_some())
        .find(|r| {
            let t = r.type_info().type_path_table();
            t.path() == n || t.short_path() == n
        })
        .or_else(|| {
            registry.iter().filter(|r| r.data::<ReflectComponent>().is_some()).find(|r| {
                let t = r.type_info().type_path_table();
                t.path().eq_ignore_ascii_case(n) || t.short_path().eq_ignore_ascii_case(n)
            })
        });
    found
        .map(|r| (r.type_id(), r.type_info().type_path().to_string()))
        .ok_or_else(|| format!("unknown component type '{name}'"))
}

/// Add a component with its default value.
pub fn add_component_default(world: &mut World, e: Entity, type_id: TypeId) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = registry.get(type_id).ok_or("type is not registered")?;
    let rc = reg.data::<ReflectComponent>().ok_or("type is not a reflected component")?;
    let default = reg
        .data::<ReflectDefault>()
        .ok_or_else(|| format!("{} has no reflected Default", reg.type_info().type_path()))?
        .default();
    let mut ec = world.get_entity_mut(e).map_err(|_| format!("entity {e} does not exist"))?;
    if rc.contains(ec.as_readonly()) {
        return Ok(());
    }
    rc.insert(&mut ec, default.as_partial_reflect(), &registry);
    Ok(())
}

/// Insert (or replace) a component from a reflected value.
pub fn insert_component_value(
    world: &mut World,
    e: Entity,
    type_id: TypeId,
    value: &dyn PartialReflect,
) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = registry.get(type_id).ok_or("type is not registered")?;
    let rc = reg.data::<ReflectComponent>().ok_or("type is not a reflected component")?;
    let mut ec = world.get_entity_mut(e).map_err(|_| format!("entity {e} does not exist"))?;
    rc.apply_or_insert_mapped(
        &mut ec,
        value,
        &registry,
        &mut bevy::ecs::entity::EntityHashMap::<Entity>::default(),
        bevy::ecs::relationship::RelationshipHookMode::Run,
    );
    Ok(())
}

pub fn remove_component(world: &mut World, e: Entity, type_id: TypeId) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let reg = registry.get(type_id).ok_or("type is not registered")?;
    let rc = reg.data::<ReflectComponent>().ok_or("type is not a reflected component")?;
    let mut ec = world.get_entity_mut(e).map_err(|_| format!("entity {e} does not exist"))?;
    rc.remove(&mut ec);
    Ok(())
}

/// World-space bounding box (min, max) of an entity and its descendants.
pub fn world_box(world: &World, e: Entity) -> Option<(Vec3, Vec3)> {
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut any = false;
    let mut stack = vec![e];
    let mut visited = 0;
    while let Some(cur) = stack.pop() {
        visited += 1;
        if visited > 20_000 {
            break;
        }
        if let Some(gt) = world.get::<GlobalTransform>(cur) {
            if let Some(aabb) = world.get::<Aabb>(cur) {
                let c = Vec3::from(aabb.center);
                let h = Vec3::from(aabb.half_extents);
                for corner in [
                    Vec3::new(-1., -1., -1.),
                    Vec3::new(1., -1., -1.),
                    Vec3::new(-1., 1., -1.),
                    Vec3::new(1., 1., -1.),
                    Vec3::new(-1., -1., 1.),
                    Vec3::new(1., -1., 1.),
                    Vec3::new(-1., 1., 1.),
                    Vec3::new(1., 1., 1.),
                ] {
                    let p = gt.transform_point(c + h * corner);
                    min = min.min(p);
                    max = max.max(p);
                }
                any = true;
            } else if cur == e {
                // No bounds yet (e.g. spawned this frame): use the up-to-date transform.
                let p = compute_global_transform(world, e).translation();
                min = min.min(p - Vec3::splat(0.5));
                max = max.max(p + Vec3::splat(0.5));
                any = true;
            }
        }
        if let Some(children) = world.get::<Children>(cur) {
            stack.extend(children.iter());
        }
    }
    any.then_some((min, max))
}

/// World-space bounding sphere (centre, radius) of an entity and its descendants.
pub fn world_bounds(world: &World, e: Entity) -> Option<(Vec3, f32)> {
    world_box(world, e).map(|(min, max)| ((min + max) * 0.5, ((max - min) * 0.5).length()))
}

/// Point the editor camera at the selection (or the given entities): their
/// bounding sphere in the 3D Scene view, their XY extent in the 2D one.
pub fn frame_entities(world: &mut World, entities: &[Entity]) -> bool {
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut any = false;
    for &e in entities {
        if let Some((lo, hi)) = world_box(world, e) {
            min = min.min(lo);
            max = max.max(hi);
            any = true;
        }
    }
    if !any {
        return false;
    }
    let state = world.resource::<EditorState>();
    let two_d = state.scene_2d;
    let aspect = state.viewport_rect.map_or(16.0 / 9.0, |r| r.width() / r.height().max(1.0));
    let mut q = world.query::<(&mut EditorCamera, &Projection)>();
    if let Some((mut cam, proj)) = q.iter_mut(world).next() {
        if two_d {
            cam.view_2d.frame(min.truncate(), max.truncate(), aspect);
        } else {
            let fov = match proj {
                Projection::Perspective(p) => p.fov,
                _ => crate::camera::PERSPECTIVE_FOV,
            };
            cam.frame((min + max) * 0.5, ((max - min) * 0.5).length(), fov);
        }
    }
    true
}

/// Display label for an entity: its `Name`, otherwise a guess from its components.
pub fn entity_label(world: &World, e: Entity) -> String {
    if let Some(name) = world.get::<Name>(e) {
        return name.as_str().to_string();
    }
    // A glTF scene a game spawned without a name: its file ("tile", "alien").
    if let Some(stem) = world
        .get::<bevy::world_serialization::WorldAssetRoot>(e)
        .and_then(|r| r.0.path())
        .and_then(|p| p.path().file_stem().map(|s| s.to_string_lossy().to_string()))
    {
        return stem;
    }
    let Ok(infos) = world.inspect_entity(e) else { return format!("{e}") };
    let infos: Vec<_> = infos.collect();
    let names: Vec<String> = infos.iter().map(|i| i.name().to_string()).collect();
    // Prefer a component from the game's own crates, reflected ones first
    // (marker/data types like `Enemy` beat plain helpers like `Health`), and
    // of those the most specific: the one on the fewest objects (`Brick` over
    // the `Collider` that every brick and wall has).
    let registry = world.resource::<AppTypeRegistry>().read();
    let game: Vec<_> = infos.iter().filter(|i| !is_engine_type(&i.name().to_string())).collect();
    let archetypes = world.archetypes();
    let users = |id: bevy::ecs::component::ComponentId| -> u32 {
        archetypes
            .component_index()
            .get(&id)
            .map_or(0, |a| a.keys().filter_map(|a| archetypes.get(*a)).map(|a| a.len()).sum())
    };
    let reflected: Vec<_> = game.iter().filter(|i| i.type_id().is_some_and(|t| registry.contains(t))).collect();
    let pick = if reflected.is_empty() { game.iter().collect::<Vec<_>>() } else { reflected };
    if let Some(g) = pick.into_iter().min_by_key(|i| users(i.id())) {
        return short_type_name(&g.name().to_string());
    }
    drop(registry);
    const KNOWN: &[(&str, &str)] = &[
        ("Window", "Window"),
        ("Camera3d", "Camera3d"),
        ("Camera2d", "Camera2d"),
        ("DirectionalLight", "Directional Light"),
        ("PointLight", "Point Light"),
        ("SpotLight", "Spot Light"),
        ("WorldAssetRoot", "Scene Root"),
        ("Mesh3d", "Mesh"),
        ("Sprite", "Sprite"),
        ("Text", "Text"),
        ("Text2d", "Text2d"),
        ("Button", "Button"),
        ("ImageNode", "Image"),
        ("Node", "UI Node"),
        ("Observer", "Observer"),
        ("AudioPlayer", "Audio"),
        ("PointerId", "Pointer"),
        ("Monitor", "Monitor"),
    ];
    for (needle, label) in KNOWN {
        if names.iter().any(|n| short_type_name(n) == *needle) {
            return label.to_string();
        }
    }
    "Entity".into()
}

/// Is this a type from Bevy, the editor or std (as opposed to the game's own code)?
pub fn is_engine_type(path: &str) -> bool {
    const PREFIXES: &[&str] =
        &["bevy", "editor", "core::", "alloc::", "std::", "egui", "transform_gizmo", "avian", "parry", "rhai", "wgpu"];
    PREFIXES.iter().any(|p| path.starts_with(p))
}

/// `a::b::Foo<c::Bar>` → `Foo<Bar>`.
pub fn short_type_name(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut segment = String::new();
    for c in path.chars() {
        match c {
            '<' | '>' | ',' | ' ' | '(' | ')' | '[' | ']' | ';' | '&' => {
                out.push_str(segment.rsplit("::").next().unwrap_or(&segment));
                segment.clear();
                out.push(c);
            }
            _ => segment.push(c),
        }
    }
    out.push_str(segment.rsplit("::").next().unwrap_or(&segment));
    out
}

/// Read a reflected component as `&dyn Reflect` via its registration (for read-only display).
pub fn reflect_component<'w>(
    world: &'w World,
    e: Entity,
    type_id: TypeId,
) -> Option<&'w dyn bevy::reflect::Reflect> {
    let component_id = world.components().get_id(type_id)?;
    let ptr = world.get_entity(e).ok()?.get_by_id(component_id).ok()?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let from_ptr = registry.get_type_data::<ReflectFromPtr>(type_id)?.clone();
    drop(registry);
    // SAFETY: `ptr` points to a component of type `type_id`, matching `from_ptr`.
    Some(unsafe { from_ptr.as_reflect(ptr) })
}

/// Unity's GameObject > Align With View and Move To View.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewAlign {
    /// The Scene view camera's position and rotation (Ctrl+Shift+F).
    AlignWithView,
    /// The point the Scene view looks at (orbits around); the rotation stays
    /// (Ctrl+Alt+F).
    MoveToView,
}

/// The world pose an object gets: `view` is the Scene view camera, `pivot`
/// the point it looks at, `current` the object's world transform (its scale
/// stays).
pub fn view_pose(how: ViewAlign, view: Transform, pivot: Vec3, current: Transform) -> Transform {
    match how {
        ViewAlign::AlignWithView => Transform { translation: view.translation, rotation: view.rotation, scale: current.scale },
        ViewAlign::MoveToView => Transform { translation: pivot, ..current },
    }
}

/// Place `entities` at the Scene view ([`ViewAlign`]); a child's local
/// transform is worked out from its parent, and an object under another of
/// them follows that one. In the 2D Scene view objects keep their depth (z).
/// Returns how many were placed; the caller commits history.
pub fn align_to_view(world: &mut World, entities: &[Entity], how: ViewAlign) -> usize {
    let two_d = world.resource::<EditorState>().scene_2d;
    let (view, pivot) = {
        let mut q = world.query::<&EditorCamera>();
        let Some(cam) = q.iter(world).next() else { return 0 };
        (cam.scene_transform(two_d), if two_d { cam.view_2d.center.extend(0.0) } else { cam.pivot })
    };
    let mut placed = 0;
    for &e in entities {
        if world.get_entity(e).is_err() || world.get::<Transform>(e).is_none() {
            continue;
        }
        if entities.iter().any(|&other| other != e && is_ancestor_or_self(world, other, e)) {
            continue;
        }
        let current = compute_global_transform(world, e).compute_transform();
        let mut target = view_pose(how, view, pivot, current);
        if two_d {
            target.translation.z = current.translation.z;
        }
        let local = match world.get::<ChildOf>(e).map(|c| c.parent()) {
            Some(p) => GlobalTransform::from(target).reparented_to(&compute_global_transform(world, p)),
            None => target,
        };
        if let Some(mut t) = world.get_mut::<Transform>(e) {
            *t = local;
            placed += 1;
        }
    }
    placed
}

/// `editor.align_with_view`: Align With View (or Move To View) for the
/// given objects, else the selected ones.
pub fn m_align_with_view(world: &mut World, params: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    use crate::remote::{p, p_str, resolve_entity, vec3_json};
    let how = match p_str(&params, "mode").as_deref() {
        None | Some("align") => ViewAlign::AlignWithView,
        Some("move") => ViewAlign::MoveToView,
        Some(other) => return Err(format!("unknown mode '{other}' (align or move)")),
    };
    let entities: Vec<Entity> = match p(&params, "entities").and_then(|v| v.as_array()).cloned() {
        Some(list) => list.iter().map(|v| resolve_entity(world, v)).collect::<Result<_, _>>()?,
        None => world.resource::<Selection>().entities.clone(),
    };
    if entities.is_empty() {
        return Err("nothing to place (pass 'entities' or select objects)".into());
    }
    let count = align_to_view(world, &entities, how);
    let placed: Vec<serde_json::Value> = entities
        .iter()
        .filter(|e| world.get_entity(**e).is_ok())
        .map(|&e| {
            let t = compute_global_transform(world, e).compute_transform();
            let (y, x, z) = t.rotation.to_euler(EulerRot::YXZ);
            serde_json::json!({
                "entity": e.to_bits(),
                "name": entity_label(world, e),
                "position": vec3_json(t.translation),
                "rotation": vec3_json(Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())),
            })
        })
        .collect();
    Ok(serde_json::json!({ "placed": count, "objects": placed }))
}

#[cfg(test)]
mod view_align_tests {
    use super::*;

    #[test]
    fn align_takes_the_views_pose_and_move_only_its_point() {
        let view = Transform::from_xyz(1.0, 2.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y);
        let current = Transform::from_xyz(9.0, 9.0, 9.0).with_scale(Vec3::splat(2.0)).with_rotation(Quat::from_rotation_y(1.0));
        let aligned = view_pose(ViewAlign::AlignWithView, view, Vec3::new(5.0, 0.0, 5.0), current);
        assert_eq!(aligned.translation, view.translation);
        assert_eq!(aligned.rotation, view.rotation);
        assert_eq!(aligned.scale, Vec3::splat(2.0), "the scale stays");
        let moved = view_pose(ViewAlign::MoveToView, view, Vec3::new(5.0, 0.0, 5.0), current);
        assert_eq!(moved.translation, Vec3::new(5.0, 0.0, 5.0));
        assert_eq!(moved.rotation, current.rotation, "the rotation stays");
    }

    #[test]
    fn a_child_gets_the_world_pose_through_its_parent() {
        let mut world = World::new();
        world.insert_resource(EditorState::new(crate::state::EditorMode::Attached));
        let mut cam = EditorCamera::default();
        cam.look_from(Vec3::new(0.0, 5.0, 10.0), Vec3::ZERO);
        world.spawn(cam.clone());
        let parent = world.spawn(Transform::from_xyz(10.0, 0.0, 0.0).with_scale(Vec3::splat(2.0))).id();
        let child = world.spawn((Transform::default(), ChildOf(parent))).id();
        assert_eq!(align_to_view(&mut world, &[child], ViewAlign::AlignWithView), 1);
        let got = compute_global_transform(&world, child).compute_transform();
        assert!((got.translation - cam.position()).length() < 1e-3, "{got:?}");
        assert!(got.rotation.angle_between(cam.rotation()) < 1e-3);
    }
}
