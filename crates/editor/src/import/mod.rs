//! Import a Bevy game made outside the editor (`editor.import_project`).
//!
//! Run the game with the editor attached (docs/ATTACH_YOUR_GAMES.md), bring it
//! to the state worth keeping, then import: the game's live world becomes an
//! editor project that opens, edits and plays on its own.
//!
//! - Names, transforms, visibility, hierarchy, lights, cameras, the clear
//!   colour and ambient light become the editor's own components.
//! - Meshes the game built in code are written as GLB files (`MeshAsset`);
//!   glTF scenes it loaded are copied and become `GltfModel`s.
//! - `StandardMaterial`s become `MaterialSpec`s (textures copied, or saved as PNG).
//! - The game's own components are kept as data (`ImportedData`), and
//!   IMPORT.md lists which of the game's systems use each one, so the
//!   behaviour can be rebuilt with scripts.
//! - The game's source folders go into `project.ron` (`source_dirs`): its code
//!   stays searchable in the Code tab.
//!
//! The game's Rust systems don't come along (they are code, not data); nor do
//! UI nodes, custom materials or physics colliders (IMPORT.md lists them).

mod glb;

use std::any::TypeId;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};


use bevy::asset::io::file::FileAssetReader;
use bevy::camera::{Projection, ScalingMode};
use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;
use bevy::reflect::serde::TypedReflectSerializer;
use bevy::world_serialization::{DynamicWorldBuilder, WorldAssetRoot, WorldFilter};
use editor_runtime::{
    EditorOnly, Environment, GameCamera, GltfModel, ImportedComponent, ImportedData, MaterialSpec, MeshAsset,
    SceneComponentRegistry,
};
use serde_json::{Value, json};

pub use glb::mesh_to_glb;

/// What an import did (also written to IMPORT.md and returned by the API).
#[derive(Default, Debug)]
pub struct ImportReport {
    pub project_dir: PathBuf,
    pub scene: String,
    pub entities: usize,
    pub meshes_written: usize,
    pub files_copied: usize,
    pub textures_written: usize,
    pub lights: usize,
    pub cameras: usize,
    /// The game's own component types: (entities, reflected).
    pub game_components: BTreeMap<String, (usize, bool)>,
    /// Engine components with no editor equivalent yet: entities per type.
    pub not_carried: BTreeMap<String, usize>,
    pub ui_nodes_skipped: usize,
    pub resources: Vec<(String, String)>,
    pub warnings: Vec<String>,
    /// Game component type -> the game's functions that use it.
    pub used_by: BTreeMap<String, Vec<String>>,
}

/// Engine and editor crates: their components are mapped or skipped, never
/// kept as game data.
fn is_engine_type(type_path: &str) -> bool {
    let krate = type_path.trim_start_matches('&').split("::").next().unwrap_or("");
    ["bevy", "avian", "editor", "core", "alloc", "std", "glam", "parry", "egui", "transform_gizmo", "smallvec"]
        .iter()
        .any(|p| krate.starts_with(p))
}

/// Engine components that are part of rendering / bookkeeping, not worth listing.
fn is_plumbing(type_path: &str) -> bool {
    [
        "GlobalTransform", "InheritedVisibility", "ViewVisibility", "Aabb", "Children", "ChildOf",
        "VisibilityClass", "TransformTreeChanged", "Frustum", "CascadesFrusta", "CubemapFrusta",
        "VisibleEntities", "VisibleMeshEntities", "CubemapVisibleEntities", "CascadesVisibleEntities",
        "Cascades", "CascadeShadowConfig", "Camera3d", "Camera", "Projection", "Mesh3d", "MeshMaterial3d",
        "Name", "Transform", "Visibility", "WorldAssetRoot", "WorldInstance", "RenderEntity", "SyncToRenderWorld",
        "MainPassResolutionOverride", "Msaa", "Tonemapping", "DebandDither", "ColorGrading", "Exposure",
        "CameraMainTextureUsages", "RenderTarget", "ClusterConfig", "Hdr", "Camera3dDepthLoadOp",
        "NoFrustumCulling", "DirectionalLight", "PointLight", "SpotLight", "NotShadowCaster", "NotShadowReceiver",
        "MeshTag", "Mesh3dWireframe", "AnimationPlayer", "AnimationTarget", "AnimationGraphHandle",
        "SkinnedMesh", "MorphWeights", "MeshMorphWeights", "PreviousGlobalTransform", "PreviousViewData",
        "LightProbe", "EnvironmentMapLight", "AtmosphereEnvironmentMapLight", "ShadowFilteringMethod",
        "Readback", "TemporalJitter", "MipBias", "ExtractedView", "RetainedViewEntity", "ObserverDescriptor",
        "Clusters", "ScreenSpaceTransmission", "CameraRenderGraph",
    ]
    .iter()
    .any(|n| {
        let short = type_path.rsplit("::").next().unwrap_or(type_path);
        let short = short.split('<').next().unwrap_or(short);
        short == *n || type_path.split('<').next().is_some_and(|base| base.ends_with(&format!("::{n}")))
    })
}

/// The game's assets folder, as Bevy's file reader resolves it.
fn game_assets_dir() -> PathBuf {
    FileAssetReader::get_base_path().join("assets")
}

/// Entities to import, parents before children in hierarchy order: every
/// entity with a Transform that isn't the editor's, a window or a UI node.
/// A glTF instance is one entity (its spawned children come from the file).
fn collect(world: &mut World, report: &mut ImportReport) -> Vec<Entity> {
    let mut q = world.query_filtered::<(Entity, Has<EditorOnly>, Has<bevy::window::Window>, Has<Node>), With<Transform>>();
    let rows: Vec<(Entity, bool, bool, bool)> = q.iter(world).collect();
    let mut candidates: HashSet<Entity> = HashSet::new();
    for (e, editor_only, window, node) in rows {
        if node {
            report.ui_nodes_skipped += 1;
            continue;
        }
        if editor_only || window {
            continue;
        }
        let editor_ancestor = world
            .entity(e)
            .get::<ChildOf>()
            .is_some_and(|_| {
                let mut p = world.get::<ChildOf>(e).map(|c| c.parent());
                while let Some(a) = p {
                    if world.get::<EditorOnly>(a).is_some() {
                        return true;
                    }
                    p = world.get::<ChildOf>(a).map(|c| c.parent());
                }
                false
            });
        if !editor_ancestor {
            candidates.insert(e);
        }
    }
    let mut roots: Vec<Entity> = candidates
        .iter()
        .copied()
        .filter(|e| world.get::<ChildOf>(*e).is_none_or(|c| !candidates.contains(&c.parent())))
        .collect();
    roots.sort_by_key(|e| e.index());
    let mut out = Vec::new();
    let mut stack: Vec<Entity> = roots.into_iter().rev().collect();
    while let Some(e) = stack.pop() {
        out.push(e);
        if world.get::<WorldAssetRoot>(e).is_some() {
            continue;
        }
        if let Some(children) = world.get::<Children>(e) {
            for c in children.iter().rev() {
                if candidates.contains(&c) {
                    stack.push(c);
                }
            }
        }
    }
    out
}

/// Copies files from the game's assets folder into the project's (once each).
struct Files {
    game_assets: PathBuf,
    project_assets: PathBuf,
    copied: HashSet<PathBuf>,
}

impl Files {
    /// Copy `rel` (relative to assets); for a `.gltf`, also the buffers and
    /// images it references. Returns false when the source file isn't there.
    fn copy(&mut self, rel: &Path, report: &mut ImportReport) -> bool {
        if self.copied.contains(rel) {
            return true;
        }
        let src = self.game_assets.join(rel);
        let dst = self.project_assets.join(rel);
        if !src.is_file() {
            return false;
        }
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::copy(&src, &dst) {
            report.warnings.push(format!("could not copy {}: {e}", src.display()));
            return false;
        }
        self.copied.insert(rel.to_path_buf());
        report.files_copied += 1;
        if rel.extension().is_some_and(|x| x == "gltf")
            && let Ok(text) = std::fs::read_to_string(&src)
            && let Ok(doc) = serde_json::from_str::<Value>(&text)
        {
            let dir = rel.parent().unwrap_or(Path::new(""));
            for list in ["buffers", "images"] {
                for item in doc[list].as_array().into_iter().flatten() {
                    if let Some(uri) = item["uri"].as_str().filter(|u| !u.starts_with("data:")) {
                        self.copy(&dir.join(uri), report);
                    }
                }
            }
        }
        true
    }
}

fn material_spec(m: &StandardMaterial) -> MaterialSpec {
    MaterialSpec {
        base_color: m.base_color,
        metallic: m.metallic,
        roughness: m.perceptual_roughness,
        emissive: Color::LinearRgba(m.emissive),
        emissive_strength: 1.0,
        texture: String::new(),
        unlit: m.unlit,
        double_sided: m.double_sided,
        transparent: !matches!(m.alpha_mode, AlphaMode::Opaque | AlphaMode::Mask(_)),
    }
}

fn game_camera(cam: &Camera, projection: Option<&Projection>) -> GameCamera {
    let mut gc = GameCamera { primary: cam.is_active, order: cam.order, ..default() };
    match projection {
        Some(Projection::Perspective(p)) => {
            gc.fov_degrees = p.fov.to_degrees();
            gc.near = p.near;
            gc.far = p.far;
        }
        Some(Projection::Orthographic(o)) => {
            gc.orthographic = true;
            gc.near = o.near;
            gc.far = o.far;
            if let ScalingMode::FixedVertical { viewport_height } = o.scaling_mode {
                gc.ortho_height = viewport_height * o.scale;
            }
        }
        _ => {}
    }
    gc
}

/// Short display name of a type path (`my_game::enemy::Enemy` -> `Enemy`).
fn short(type_path: &str) -> &str {
    let base = type_path.split('<').next().unwrap_or(type_path);
    base.rsplit("::").next().unwrap_or(base)
}

/// Import the attached game's world into a new editor project at `dir`.
pub fn import_project(world: &mut World, dir: &Path, scene_name: &str, overwrite: bool) -> Result<ImportReport, String> {
    let scene_rel = format!("scenes/{scene_name}.scn.ron");
    let scene_file = dir.join("assets").join(&scene_rel);
    if scene_file.exists() && !overwrite {
        return Err(format!("{} already exists (pass overwrite: true to replace it)", scene_file.display()));
    }
    std::fs::create_dir_all(dir.join("assets").join("scenes")).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut report = ImportReport { project_dir: dir.to_path_buf(), scene: scene_rel.clone(), ..default() };
    let entities = collect(world, &mut report);

    let registry = world.resource::<AppTypeRegistry>().clone();
    let mut out = World::new();
    out.insert_resource(registry.clone());
    let mut files = Files { game_assets: game_assets_dir(), project_assets: dir.join("assets"), copied: HashSet::new() };
    let mut mesh_files: HashMap<AssetId<Mesh>, String> = HashMap::new();
    let mut texture_files: HashMap<AssetId<Image>, String> = HashMap::new();
    let mut map: HashMap<Entity, Entity> = HashMap::new();
    let mut order: Vec<Entity> = Vec::new();

    // The clear colour and ambient light become an Environment object.
    {
        let mut env = Environment::default();
        if let Some(c) = world.get_resource::<ClearColor>() {
            env.clear_color = c.0;
        }
        if let Some(a) = world.get_resource::<GlobalAmbientLight>() {
            env.ambient_color = a.color;
            env.ambient_brightness = a.brightness;
        }
        order.push(out.spawn((Name::new("Environment"), env)).id());
    }

    let asset_server = world.resource::<AssetServer>().clone();
    for &e in &entities {
        let new = out.spawn_empty().id();
        map.insert(e, new);
        order.push(new);
        let er = world.entity(e);
        let mut name = er.get::<Name>().map(|n| n.as_str().to_string());
        let mut ec = out.entity_mut(new);
        ec.insert(er.get::<Transform>().copied().unwrap_or_default());
        if let Some(v) = er.get::<Visibility>() {
            ec.insert(*v);
        }
        if let Some(parent) = er.get::<ChildOf>().and_then(|c| map.get(&c.parent())) {
            ec.insert(ChildOf(*parent));
        }

        // A glTF scene instance: copy the file, keep it as one model.
        let mut is_model = false;
        if let Some(root) = er.get::<WorldAssetRoot>() {
            match asset_server.get_path(root.0.id()) {
                Some(path) if files.copy(path.path(), &mut report) => {
                    let scene = path.label().and_then(|l| l.strip_prefix("Scene")).and_then(|n| n.parse().ok()).unwrap_or(0);
                    ec.insert(GltfModel { path: path.path().to_string_lossy().replace('\\', "/"), scene });
                    is_model = true;
                }
                Some(path) => report.warnings.push(format!("model {path} not found under {}", files.game_assets.display())),
                None => report.warnings.push("a scene instance whose asset has no path was skipped".into()),
            }
        }

        // A mesh: the original file when there is one, else its data as GLB.
        if !is_model && let Some(mesh) = er.get::<Mesh3d>() {
            let id = mesh.0.id();
            let path = match mesh_files.get(&id) {
                Some(p) => Some(p.clone()),
                None => {
                    let from_file = asset_server
                        .get_path(id)
                        .filter(|p| p.path().extension().is_some_and(|x| x == "glb" || x == "gltf"))
                        .filter(|p| files.copy(p.path(), &mut report))
                        .map(|p| p.to_string().replace('\\', "/"));
                    let written = from_file.or_else(|| {
                        let meshes = world.resource::<Assets<Mesh>>();
                        let m = meshes.get(id)?;
                        match glb::mesh_to_glb(m) {
                            Ok(bytes) => {
                                let rel = format!("models/imported/mesh_{}.glb", mesh_files.len());
                                let file = dir.join("assets").join(&rel);
                                let _ = std::fs::create_dir_all(file.parent().unwrap());
                                match std::fs::write(&file, bytes) {
                                    Ok(()) => {
                                        report.meshes_written += 1;
                                        Some(format!("{rel}#Mesh0/Primitive0"))
                                    }
                                    Err(e) => {
                                        report.warnings.push(format!("{}: {e}", file.display()));
                                        None
                                    }
                                }
                            }
                            Err(err) => {
                                report.warnings.push(format!("mesh of {}: {err}", name.as_deref().unwrap_or("an entity")));
                                None
                            }
                        }
                    });
                    if let Some(p) = &written {
                        mesh_files.insert(id, p.clone());
                    }
                    written
                }
            };
            if let Some(path) = path {
                out.entity_mut(new).insert(MeshAsset { path });
            }
            // Its material.
            let mat = er.get::<MeshMaterial3d<StandardMaterial>>().and_then(|m| world.resource::<Assets<StandardMaterial>>().get(m.0.id()));
            match mat {
                Some(m) => {
                    let mut spec = material_spec(m);
                    if let Some(tex) = &m.base_color_texture {
                        spec.texture = texture_file(world, &asset_server, tex.id(), dir, &mut files, &mut texture_files, &mut report);
                    }
                    out.entity_mut(new).insert(spec);
                }
                None => {
                    if er.get::<MeshMaterial3d<StandardMaterial>>().is_none() {
                        report.warnings.push(format!(
                            "{} uses a custom material; it gets a default MaterialSpec",
                            name.as_deref().unwrap_or("an entity")
                        ));
                    }
                    out.entity_mut(new).insert(MaterialSpec::default());
                }
            }
        }

        // Lights and cameras.
        let er = world.entity(e);
        let mut ec = out.entity_mut(new);
        if let Some(l) = er.get::<DirectionalLight>() {
            ec.insert(l.clone());
            report.lights += 1;
        }
        if let Some(l) = er.get::<PointLight>() {
            ec.insert(l.clone());
            report.lights += 1;
        }
        if let Some(l) = er.get::<SpotLight>() {
            ec.insert(l.clone());
            report.lights += 1;
        }
        if let (Some(cam), true) = (er.get::<Camera>(), er.contains::<Camera3d>()) {
            ec.insert(game_camera(cam, er.get::<Projection>()));
            report.cameras += 1;
        }

        // The game's own components as data; engine ones without a mapping are listed.
        let mut imported = Vec::new();
        {
            let reg = registry.read();
            let ids: Vec<_> = er.archetype().components().to_vec();
            for cid in ids {
                let Some(info) = world.components().get_info(cid) else { continue };
                let type_path = info.name().to_string();
                if is_engine_type(&type_path) {
                    if !is_plumbing(&type_path) {
                        *report.not_carried.entry(type_path).or_default() += 1;
                    }
                    continue;
                }
                let value = info
                    .type_id()
                    .and_then(|t: TypeId| reg.get(t))
                    .and_then(|r| r.data::<ReflectComponent>())
                    .and_then(|rc| rc.reflect(er))
                    .and_then(|v| ron::ser::to_string(&TypedReflectSerializer::new(v.as_partial_reflect(), &reg)).ok());
                let entry = report.game_components.entry(type_path.clone()).or_insert((0, value.is_some()));
                entry.0 += 1;
                imported.push(ImportedComponent { type_path, value: value.unwrap_or_default() });
            }
        }
        if name.is_none() {
            name = Some(match imported.first() {
                Some(c) => short(&c.type_path).to_string(),
                None if er.contains::<Camera>() => "Camera".into(),
                None if er.contains::<DirectionalLight>() || er.contains::<PointLight>() || er.contains::<SpotLight>() => "Light".into(),
                None if er.contains::<Mesh3d>() => "Mesh".into(),
                None => "Entity".into(),
            });
        }
        let mut ec = out.entity_mut(new);
        ec.insert(Name::new(name.unwrap_or_default()));
        if !imported.is_empty() {
            ec.insert(ImportedData { components: imported });
        }
    }
    report.entities = entities.len();

    // The game's resources (reflected ones, with their values) for the report.
    {
        let found: Vec<(String, Option<TypeId>)> =
            world.iter_resources().map(|(info, _)| (info.name().to_string(), info.type_id())).collect();
        for (type_path, type_id) in found {
            if is_engine_type(&type_path) {
                continue;
            }
            let value = type_id
                .and_then(|t| crate::remote::resource_json(world, t))
                .map(|v| v.to_string())
                .unwrap_or_else(|| "(not reflected)".into());
            report.resources.push((type_path, value));
        }
        report.resources.sort();
    }

    // Which of the game's functions use each of its component types.
    if let Some(index) = world.get_resource::<crate::source_index::SourceIndexer>().and_then(|i| i.wait_for_index(std::time::Duration::from_secs(10))) {
        let types: Vec<String> = report.game_components.keys().cloned().collect();
        for t in types {
            let uses = crate::type_uses::uses(world, &index, &t);
            let mut fns: Vec<String> = Vec::new();
            for u in uses.iter() {
                if !fns.contains(&u.function) {
                    fns.push(u.function.clone());
                }
            }
            report.used_by.insert(t, fns);
        }
    }

    // The scene file.
    let text = {
        let reg = registry.read();
        let allowed = world.resource::<SceneComponentRegistry>().type_ids();
        let mut dyn_world = DynamicWorldBuilder::from_world(&out, &reg)
            .with_component_filter(WorldFilter::Allowlist(allowed))
            .extract_entities(order.iter().copied())
            .build();
        let pos: HashMap<Entity, usize> = order.iter().enumerate().map(|(i, e)| (*e, i)).collect();
        dyn_world.entities.sort_by_key(|de| pos.get(&de.entity).copied().unwrap_or(usize::MAX));
        dyn_world.serialize(&reg).map_err(|e| format!("failed to serialize the scene: {e}"))?
    };
    std::fs::write(&scene_file, text).map_err(|e| format!("{}: {e}", scene_file.display()))?;

    // project.ron: the scene starts the game; the game's code is indexed with it.
    let game = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_string())).unwrap_or_else(|| "game".into());
    let mut cfg = if dir.join(editor_runtime::project::PROJECT_FILE).exists() {
        editor_runtime::project::load_project(dir)
    } else {
        editor_runtime::project::ProjectConfig { name: format!("{game} (imported)"), ..default() }
    };
    cfg.startup_scene = scene_rel.clone();
    if let Some(index) = world.get_resource::<crate::source_index::SourceIndexer>().and_then(|i| i.wait_for_index(std::time::Duration::from_secs(1))) {
        for root in &index.roots {
            let s = root.to_string_lossy().to_string();
            if !cfg.source_dirs.contains(&s) {
                cfg.source_dirs.push(s);
            }
        }
    }
    editor_runtime::project::save_project(dir, &cfg)?;
    std::fs::write(dir.join("IMPORT.md"), report_markdown(&report, &game)).map_err(|e| e.to_string())?;
    Ok(report)
}

/// A texture as a file in the project: the original copied, else its pixels as PNG.
fn texture_file(
    world: &World,
    asset_server: &AssetServer,
    id: AssetId<Image>,
    dir: &Path,
    files: &mut Files,
    known: &mut HashMap<AssetId<Image>, String>,
    report: &mut ImportReport,
) -> String {
    if let Some(p) = known.get(&id) {
        return p.clone();
    }
    let path = match asset_server.get_path(id) {
        Some(p) if p.label().is_none() && files.copy(p.path(), report) => p.path().to_string_lossy().replace('\\', "/"),
        _ => {
            let Some(image) = world.resource::<Assets<Image>>().get(id) else { return String::new() };
            let rel = format!("textures/imported/texture_{}.png", known.len());
            let size = image.size();
            let rgba = image
                .data
                .clone()
                .filter(|_| {
                    matches!(
                        image.texture_descriptor.format,
                        bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb | bevy::render::render_resource::TextureFormat::Rgba8Unorm
                    )
                })
                .and_then(|d| image::RgbaImage::from_raw(size.x, size.y, d));
            let Some(rgba) = rgba else {
                report.warnings.push(format!("a {:?} texture could not be saved as PNG", image.texture_descriptor.format));
                return String::new();
            };
            let file = dir.join("assets").join(&rel);
            let _ = std::fs::create_dir_all(file.parent().unwrap());
            if let Err(e) = rgba.save(&file) {
                report.warnings.push(format!("{}: {e}", file.display()));
                return String::new();
            }
            report.textures_written += 1;
            rel
        }
    };
    known.insert(id, path.clone());
    path
}

fn report_markdown(r: &ImportReport, game: &str) -> String {
    let mut s = format!(
        "# Imported from `{game}`\n\nMade by BevyEngineEditor's importer (`editor.import_project`) from the running game.\n\
         Open it with `bevy-editor --project \"{}\"`; the scene is `assets/{}`.\n\n## What came over\n\n\
         | | |\n|---|---|\n| Entities | {} |\n| Meshes written as GLB | {} |\n| Files copied (models, textures) | {} |\n\
         | Textures saved as PNG | {} |\n| Lights | {} |\n| Cameras | {} |\n\n",
        r.project_dir.display(),
        r.scene,
        r.entities,
        r.meshes_written,
        r.files_copied,
        r.textures_written,
        r.lights,
        r.cameras
    );
    s.push_str(
        "## The game's own components\n\nKept as data in `ImportedData` (Inspector, scripts: `this.get(\"ImportedData\")`). \
         Their behaviour lives in the game's systems below; rebuild it with scripts or components.\n\n\
         | Component | Entities | Value kept | Used by (game functions) |\n|---|---|---|---|\n",
    );
    for (t, (n, reflected)) in &r.game_components {
        let used = r.used_by.get(t).map(|f| f.iter().take(8).map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        s.push_str(&format!("| `{t}` | {n} | {} | {used} |\n", if *reflected { "yes" } else { "no (not reflected)" }));
    }
    s.push_str("\n## Not carried over\n\n");
    if r.not_carried.is_empty() && r.ui_nodes_skipped == 0 {
        s.push_str("Nothing.\n");
    }
    for (t, n) in &r.not_carried {
        s.push_str(&format!("- `{t}` on {n} entities (no editor equivalent yet)\n"));
    }
    if r.ui_nodes_skipped > 0 {
        s.push_str(&format!("- {} UI nodes (the editor's HUD components replace game UI)\n", r.ui_nodes_skipped));
    }
    if !r.resources.is_empty() {
        s.push_str("\n## The game's resources at import time\n\n");
        for (t, v) in &r.resources {
            let v = if v.len() > 300 { format!("{}…", &v[..v.floor_char_boundary(300)]) } else { v.clone() };
            s.push_str(&format!("- `{t}`: `{v}`\n"));
        }
    }
    if !r.warnings.is_empty() {
        s.push_str("\n## Warnings\n\n");
        for w in &r.warnings {
            s.push_str(&format!("- {w}\n"));
        }
    }
    s
}

/// `editor.import_project`: the attached game's world -> a new editor project.
pub fn m_import_project(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if world.resource::<crate::state::EditorState>().mode.is_standalone() {
        return Err("import_project works when the editor is attached to a running game (see docs/ATTACH_YOUR_GAMES.md); \
                    in the standalone editor the scene is already an editor project"
            .into());
    }
    let dir = crate::remote::p_str(&params, "dir").ok_or("missing 'dir': the folder for the new project")?;
    let dir = editor_runtime::project::absolute(Path::new(&dir));
    let scene = crate::remote::p_str(&params, "scene").unwrap_or_else(|| "imported".into());
    if scene.is_empty() || scene.contains(['/', '\\', '.']) {
        return Err(format!("'scene' is a plain file name without extension, e.g. \"level1\" (got {scene:?})"));
    }
    let overwrite = crate::remote::p_bool(&params, "overwrite").unwrap_or(false);
    let r = import_project(world, &dir, &scene, overwrite)?;
    Ok(json!({
        "project_dir": r.project_dir.display().to_string(),
        "scene": r.scene,
        "entities": r.entities,
        "meshes_written": r.meshes_written,
        "files_copied": r.files_copied,
        "textures_written": r.textures_written,
        "lights": r.lights,
        "cameras": r.cameras,
        "game_components": r.game_components.iter().map(|(t, (n, reflected))| json!({
            "type": t, "entities": n, "reflected": reflected, "used_by": r.used_by.get(t).cloned().unwrap_or_default(),
        })).collect::<Vec<_>>(),
        "not_carried": r.not_carried.iter().map(|(t, n)| json!({ "type": t, "entities": n })).collect::<Vec<_>>(),
        "ui_nodes_skipped": r.ui_nodes_skipped,
        "warnings": r.warnings,
        "report": r.project_dir.join("IMPORT.md").display().to_string(),
        "open_with": format!("bevy-editor --project \"{}\"", r.project_dir.display()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_and_game_types_are_told_apart() {
        assert!(is_engine_type("bevy_transform::components::transform::Transform"));
        assert!(is_engine_type("avian3d::dynamics::rigid_body::RigidBody"));
        assert!(is_engine_type("editor_runtime::components::MaterialSpec"));
        assert!(!is_engine_type("attach_demo::Enemy"));
        assert!(!is_engine_type("ck_game::creature::Creature"));
        assert!(is_plumbing("bevy_render::view::visibility::ViewVisibility"));
        assert!(is_plumbing("bevy_pbr::mesh_material::MeshMaterial3d<bevy_pbr::pbr_material::StandardMaterial>"));
        assert!(!is_plumbing("avian3d::collision::collider::Collider"));
        assert_eq!(short("my_game::enemy::Enemy"), "Enemy");
        assert_eq!(short("my_game::Tagged<my_game::A>"), "Tagged");
    }
}
