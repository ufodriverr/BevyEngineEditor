//! Systems that turn authoring components into the runtime components Bevy renders.

use std::collections::HashMap;

use bevy::camera::ScalingMode;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::core_pipeline::{Core2d, Core3d};
use bevy::gltf::{Gltf, GltfAssetLabel};
use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;
use bevy::render::camera::CameraRenderGraph;
use bevy::world_serialization::{DynamicWorldRoot, WorldAssetRoot};

use crate::components::*;

/// Shared meshes for identical primitives (keyed by their debug string).
#[derive(Resource, Default)]
pub struct PrimitiveMeshCache(pub HashMap<String, Handle<Mesh>>);

pub fn sync_primitives(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut cache: ResMut<PrimitiveMeshCache>,
    changed: Query<
        (Entity, &MeshPrimitive, Has<MaterialSpec>, Has<UsesCustomMaterial>, Has<crate::SharedMaterial>),
        Changed<MeshPrimitive>,
    >,
    mut removed: RemovedComponents<MeshPrimitive>,
    still_has: Query<(), With<MeshPrimitive>>,
) {
    for (entity, primitive, has_material, custom_material, shared) in &changed {
        let has_material = has_material || shared;
        let key = format!("{primitive:?}");
        let handle = cache
            .0
            .entry(key)
            .or_insert_with(|| meshes.add(primitive.to_mesh()))
            .clone();
        let mut ec = commands.entity(entity);
        ec.insert(Mesh3d(handle));
        if !has_material && !custom_material {
            ec.insert(MaterialSpec::default());
        }
    }
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.remove::<Mesh3d>();
        }
    }
}

/// `MeshAsset` -> `Mesh3d` loaded from the file (and a default material).
pub fn sync_mesh_assets(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    changed: Query<(Entity, &MeshAsset, Has<MaterialSpec>, Has<UsesCustomMaterial>, Has<crate::SharedMaterial>), Changed<MeshAsset>>,
    mut removed: RemovedComponents<MeshAsset>,
    still_has: Query<(), With<MeshAsset>>,
) {
    for (entity, mesh, has_material, custom_material, shared) in &changed {
        let path = mesh.path.trim();
        let mut ec = commands.entity(entity);
        if path.is_empty() {
            ec.remove::<Mesh3d>();
            continue;
        }
        ec.insert(Mesh3d(asset_server.load(path.to_string())));
        if !(has_material || shared || custom_material) {
            ec.insert(MaterialSpec::default());
        }
    }
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.remove::<Mesh3d>();
        }
    }
}

pub fn material_from_spec(spec: &MaterialSpec, asset_server: &AssetServer) -> StandardMaterial {
    let emissive = spec.emissive.to_linear() * spec.emissive_strength;
    StandardMaterial {
        base_color: spec.base_color,
        base_color_texture: if spec.texture.trim().is_empty() {
            None
        } else {
            Some(asset_server.load(spec.texture.trim().to_string()))
        },
        metallic: spec.metallic.clamp(0.0, 1.0),
        perceptual_roughness: spec.roughness.clamp(0.0, 1.0),
        emissive,
        unlit: spec.unlit,
        double_sided: spec.double_sided,
        cull_mode: if spec.double_sided { None } else { Some(bevy::render::render_resource::Face::Back) },
        alpha_mode: if spec.transparent { AlphaMode::Blend } else { AlphaMode::Opaque },
        ..default()
    }
}

pub fn sync_materials(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    changed: Query<
        (Entity, &MaterialSpec, Option<&MeshMaterial3d<StandardMaterial>>),
        (Changed<MaterialSpec>, Without<UsesCustomMaterial>, Without<crate::SharedMaterial>),
    >,
    mut removed: RemovedComponents<MaterialSpec>,
    still_has: Query<(), Or<(With<MaterialSpec>, With<crate::SharedMaterial>)>>,
) {
    for (entity, spec, existing) in &changed {
        let material = material_from_spec(spec, &asset_server);
        if let Some(existing) = existing
            && let Some(mut target) = materials.get_mut(&existing.0)
        {
            *target = material;
            continue;
        }
        commands.entity(entity).insert(MeshMaterial3d(materials.add(material)));
    }
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.remove::<MeshMaterial3d<StandardMaterial>>();
        }
    }
}

/// A sprite sheet whose image is still loading (its frame grid needs the
/// image's size); [`sync_sprites`] tries again each frame.
#[derive(Component)]
pub struct SpriteSheetPending;

/// `SpriteRenderer` → Bevy's `Sprite`. A sheet (columns x rows) gets a
/// `TextureAtlasLayout` once its image has loaded, shared by every sprite
/// with the same image size and grid.
#[allow(clippy::type_complexity)]
pub fn sync_sprites(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    images: Res<Assets<Image>>,
    mut layouts: ResMut<Assets<TextureAtlasLayout>>,
    mut grids: Local<HashMap<(UVec2, UVec2), Handle<TextureAtlasLayout>>>,
    mut changed: Query<
        (Entity, &SpriteRenderer, Option<&mut Sprite>, Has<SpriteSheetPending>),
        Or<(Changed<SpriteRenderer>, With<SpriteSheetPending>)>,
    >,
    mut removed: RemovedComponents<SpriteRenderer>,
    still_has: Query<(), With<SpriteRenderer>>,
) {
    for (entity, spec, sprite, pending) in &mut changed {
        let path = spec.image.trim();
        // The default handle is Bevy's white pixel: a plain rectangle.
        let image: Handle<Image> = if path.is_empty() { Handle::default() } else { asset_server.load(path.to_string()) };
        let cells = spec.cells();
        let texture_atlas = if cells == UVec2::ONE {
            None
        } else if let Some(size) = images.get(&image).map(|i| i.size()) {
            let layout = grids
                .entry((size, cells))
                .or_insert_with(|| layouts.add(TextureAtlasLayout::from_grid(size / cells, cells.x, cells.y, None, None)))
                .clone();
            Some(TextureAtlas { layout, index: (spec.frame % (cells.x * cells.y)) as usize })
        } else {
            // Not loaded yet: wait (the whole sheet would flash first). A
            // failed load stops waiting; the error is in the log.
            let failed = asset_server.load_state(&image).is_failed();
            match (pending, failed) {
                (false, false) => {
                    commands.entity(entity).insert(SpriteSheetPending);
                }
                (true, true) => {
                    commands.entity(entity).remove::<SpriteSheetPending>();
                }
                _ => {}
            }
            continue;
        };
        if pending {
            commands.entity(entity).remove::<SpriteSheetPending>();
        }
        let want = Sprite {
            image,
            color: spec.color,
            custom_size: (spec.size != Vec2::ZERO).then_some(spec.size),
            flip_x: spec.flip_x,
            flip_y: spec.flip_y,
            texture_atlas,
            ..default()
        };
        match sprite {
            Some(mut s) => *s = want,
            None => {
                commands.entity(entity).insert(want);
            }
        }
    }
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.remove::<Sprite>();
        }
    }
}

/// `Prefab` → `DynamicWorldRoot` (Bevy spawns the file's entities as children
/// and respawns them when the file changes on disk).
pub fn sync_prefabs(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    changed: Query<(Entity, &Prefab, Option<&DynamicWorldRoot>), Changed<Prefab>>,
    prefabs: Query<&Prefab>,
    parents: Query<&ChildOf>,
    mut removed: RemovedComponents<Prefab>,
    still_has: Query<(), With<Prefab>>,
) {
    for (entity, prefab, existing) in &changed {
        let path = prefab.path.trim();
        // A prefab that (indirectly) contains itself would spawn forever.
        let recursive = parents
            .iter_ancestors(entity)
            .any(|a| prefabs.get(a).is_ok_and(|p| p.path.trim() == path));
        if path.is_empty() || recursive {
            if recursive {
                warn!("prefab {path} contains itself; not spawning the nested copy");
            }
            if existing.is_some() {
                commands.entity(entity).remove::<DynamicWorldRoot>();
            }
            continue;
        }
        let handle = asset_server.load(path.to_string());
        if existing.is_some_and(|e| e.0 == handle) {
            continue;
        }
        commands.entity(entity).insert(DynamicWorldRoot(handle));
    }
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.remove::<DynamicWorldRoot>();
        }
    }
}

/// The order `ChildOf` links were written in since the last
/// [`repair_child_links`]. Bevy's scene spawner writes a file's entities in
/// file order, but their entity indices are recycled ones (handed out in
/// reverse after a respawn), so the index order is not the sibling order.
#[derive(Resource, Default)]
pub struct ChildLinkOrder {
    next: u64,
    written: bevy::ecs::entity::EntityHashMap<u64>,
}

/// Observer: note when each `ChildOf` was written (observers run even when
/// the scene spawner skips the relationship hooks).
pub fn record_child_link(ev: On<Insert, ChildOf>, mut order: ResMut<ChildLinkOrder>) {
    let n = order.next;
    order.next += 1;
    order.written.insert(ev.entity, n);
}

/// Bevy's scene spawner writes `ChildOf` with relationship hooks off (Bevy
/// scene files store `Children` too; ours store only `ChildOf`), so entities
/// spawned from a prefab file are missing from their parent's `Children` and
/// never get a GlobalTransform. Re-insert `ChildOf` for those, in the order
/// the links were written (the file's sibling order). Only newly added links
/// are checked, so this costs nothing in steady state.
pub fn repair_child_links(
    mut commands: Commands,
    added: Query<(Entity, &ChildOf), Added<ChildOf>>,
    children: Query<&Children>,
    mut order: ResMut<ChildLinkOrder>,
) {
    let mut broken: Vec<(Entity, Entity)> = added
        .iter()
        .filter(|(e, c)| children.get(c.parent()).map_or(true, |ch| !ch.contains(e)))
        .map(|(e, c)| (e, c.parent()))
        .collect();
    if broken.is_empty() {
        order.written.clear();
        return;
    }
    broken.sort_by_key(|(e, _)| (order.written.get(e).copied().unwrap_or(u64::MAX), e.index()));
    order.written.clear();
    for (e, parent) in broken {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.insert(ChildOf(parent));
        }
    }
}

/// Respawn every glTF model and prefab instance from its asset (used when
/// leaving Play mode, so animated or moved parts snap back).
pub fn respawn_instances(world: &mut World) {
    let mut q = world.query_filtered::<Entity, Or<(With<WorldAssetRoot>, With<DynamicWorldRoot>)>>();
    let roots: Vec<Entity> = q.iter(world).collect();
    for &e in &roots {
        crate::prefab_overrides::detach_added(world, e);
    }
    // Only outermost roots: a root inside another instance (a model in a
    // prefab) comes back with it. Touching both makes Bevy's spawner despawn
    // the old outer instance and then parent the inner one to an entity it
    // just despawned, which panics (bevy_world_serialization 0.19.1,
    // world_asset_spawner.rs:517).
    // An object added to an instance (an instance itself, or holding one) was
    // just parked on its instance by `detach_added` and survives the outer
    // respawn: what it holds respawns on its own.
    let is_root = |world: &World, e: Entity| world.get::<WorldAssetRoot>(e).is_some() || world.get::<DynamicWorldRoot>(e).is_some();
    let added = |world: &World, e: Entity| world.get::<crate::prefab_overrides::PrefabAttach>(e).is_some();
    let roots: Vec<Entity> = roots
        .into_iter()
        .filter(|&e| {
            let mut cur = e;
            while !added(world, cur) {
                let Some(p) = world.get::<ChildOf>(cur).map(|c| c.parent()) else { break };
                if is_root(world, p) {
                    return false;
                }
                cur = p;
            }
            true
        })
        .collect();
    for e in roots {
        if let Some(mut r) = world.get_mut::<WorldAssetRoot>(e) {
            r.set_changed();
        }
        if let Some(mut r) = world.get_mut::<DynamicWorldRoot>(e) {
            r.set_changed();
        }
    }
}

/// Keeps a model file's root asset (its `Gltf`: clips, nodes, materials)
/// loaded while an object shows the model.
///
/// The object's scene is a labeled part of the file (`model.glb#Scene0`).
/// Without this handle nothing held the file's root asset, so Bevy dropped
/// it; the next `load("model.glb")` (an Animator or ModelAnimation looking
/// for clips) read the whole file again, which replaced the scene asset,
/// which respawned every object showing it, which restarted the Animator,
/// which loaded the file again... (owner's test 3: an FBX wolf with an
/// Animator respawned five times a second and its Runtime components
/// flickered.)
#[derive(Component)]
pub struct GltfFile(pub Handle<Gltf>);

pub fn sync_models(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    changed: Query<(Entity, &GltfModel, Option<&WorldAssetRoot>), Changed<GltfModel>>,
    mut removed: RemovedComponents<GltfModel>,
    still_has: Query<(), With<GltfModel>>,
) {
    for (entity, model, existing) in &changed {
        let path = model.path.trim();
        if path.is_empty() {
            if existing.is_some() {
                commands.entity(entity).remove::<(WorldAssetRoot, GltfFile)>();
            }
            continue;
        }
        let handle = asset_server.load(GltfAssetLabel::Scene(model.scene).from_asset(path.to_string()));
        if existing.is_some_and(|e| e.0 == handle) {
            continue;
        }
        commands.entity(entity).insert((WorldAssetRoot(handle), GltfFile(asset_server.load(path.to_string()))));
    }
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.remove::<(WorldAssetRoot, GltfFile)>();
        }
    }
}

/// Builds `Camera3d` or `Camera2d` + `Projection` for [`GameCamera`] entities.
pub fn sync_game_cameras(
    mut commands: Commands,
    changed: Query<(Entity, &GameCamera, Option<&Camera>, Has<Camera2d>, Has<Camera3d>), Changed<GameCamera>>,
    mut removed: RemovedComponents<GameCamera>,
    still_has: Query<(), With<GameCamera>>,
) {
    for (entity, cam, existing, was_2d, was_3d) in &changed {
        let projection = if cam.orthographic || cam.two_d {
            let base = if cam.two_d { OrthographicProjection::default_2d() } else { OrthographicProjection::default_3d() };
            Projection::Orthographic(OrthographicProjection {
                near: cam.near,
                far: cam.far,
                scaling_mode: ScalingMode::FixedVertical { viewport_height: cam.ortho_height.max(0.01) },
                ..base
            })
        } else {
            Projection::Perspective(PerspectiveProjection {
                fov: cam.fov_degrees.clamp(1.0, 179.0).to_radians(),
                near: cam.near.max(0.001),
                far: cam.far.max(cam.near + 0.01),
                ..default()
            })
        };
        // New cameras start inactive; `update_game_camera_activity` (in Update)
        // turns them on. Activating a camera in PostUpdate, after Bevy built the
        // directional-light cascades, makes the renderer panic.
        let mut camera = existing.cloned().unwrap_or(Camera { is_active: false, ..default() });
        camera.order = cam.order;
        let mut ec = commands.entity(entity);
        // The render path comes from `CameraRenderGraph`, which Bevy adds only
        // when missing: switching 2D <-> 3D sets it (and the kind's own
        // tonemapping default) explicitly.
        if cam.two_d {
            ec.remove::<Camera3d>().insert((Camera2d, CameraRenderGraph::new(Core2d), camera, projection));
            if was_3d {
                ec.insert(Tonemapping::None);
            }
        } else {
            ec.remove::<Camera2d>().insert((Camera3d::default(), CameraRenderGraph::new(Core3d), camera, projection));
            if was_2d {
                ec.insert(Tonemapping::default());
            }
        }
    }
    for entity in removed.read() {
        if still_has.contains(entity) {
            continue;
        }
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.remove::<(Camera3d, Camera2d, Camera, Projection)>();
        }
    }
}

/// Bumped by systems that fill in scene data derived from files, such as a
/// Script's parameter list from `param("speed", 2.0)` calls in its source. The
/// editor folds such changes into its undo history without an undo step, so a
/// freshly opened scene does not count as modified.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct DerivedDataChanges(pub u64);

/// Whether game cameras render. The editor turns it on only while its Game
/// view shows (editing or playing, like Unity: in the Scene view the game's
/// image would be covered, and Bevy blends cameras after the first one on a
/// window over it); a standalone game leaves it on.
#[derive(Resource, Clone, Copy, Debug)]
pub struct GameCamerasActive(pub bool);

impl Default for GameCamerasActive {
    fn default() -> Self {
        Self(true)
    }
}

pub fn update_game_camera_activity(active: Res<GameCamerasActive>, mut cams: Query<(&GameCamera, &mut Camera)>) {
    for (gc, mut cam) in &mut cams {
        let want = active.0 && gc.primary;
        if cam.is_active != want {
            cam.is_active = want;
        }
    }
}

pub fn sync_environment(
    changed: Query<&Environment, Changed<Environment>>,
    mut removed: RemovedComponents<Environment>,
    remaining: Query<&Environment>,
    mut clear: ResMut<ClearColor>,
    mut ambient: ResMut<GlobalAmbientLight>,
) {
    let apply = |env: &Environment, clear: &mut ClearColor, ambient: &mut GlobalAmbientLight| {
        clear.0 = env.clear_color;
        // The Skybox and Gradient sources light through the environment
        // map instead (crate::lighting).
        let (color, brightness) = crate::lighting::global_ambient(env);
        ambient.color = color;
        ambient.brightness = brightness;
    };
    if let Some(env) = changed.iter().last() {
        apply(env, &mut clear, &mut ambient);
    } else if removed.read().count() > 0 {
        // No Environment left: the plain background and flat ambient light.
        let env = remaining.iter().next().cloned().unwrap_or_else(|| {
            let d = Environment::default();
            Environment::solid(d.clear_color, d.ambient_color, d.ambient_brightness)
        });
        apply(&env, &mut clear, &mut ambient);
    }
}
