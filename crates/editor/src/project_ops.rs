//! Project-level operations: scenes (new/open/save), building the game, assets.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use editor_runtime::material_asset;
use editor_runtime::scene::{clear_scene, load_scene_file};
use editor_runtime::*;

use crate::camera::EditorCamera;
use crate::ops::{self, SpawnKind};
use crate::state::{EditorMode, EditorState, Selection, set_status};

pub fn assets_dir(world: &World) -> Result<PathBuf, String> {
    world.resource::<EditorState>().mode.assets_dir().ok_or_else(|| "no project open (attached mode)".to_string())
}

/// A file as messages show it: relative to the assets folder when it is in
/// it (`scenes/main.scn.ron`, as the Assets panel names it), else in full.
pub fn shown_path(world: &World, path: &Path) -> String {
    match assets_dir(world).ok().and_then(|a| path.strip_prefix(&a).ok().map(Path::to_path_buf)) {
        Some(rel) => rel.to_string_lossy().replace('\\', "/"),
        None => path.display().to_string(),
    }
}

/// A path in the project folder as the editor shows it: relative to the
/// project (`build/Sample_Project`), else in full.
pub fn shown_in_project(world: &World, path: &Path) -> String {
    let project = world.resource::<EditorState>().mode.project_dir().cloned();
    match project.and_then(|p| path.strip_prefix(&p).ok().map(Path::to_path_buf)) {
        Some(rel) => rel.to_string_lossy().replace('\\', "/"),
        None => path.display().to_string(),
    }
}

/// Resolve a user-given scene path: absolute, or relative to the assets folder.
pub fn resolve_scene_path(world: &World, path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path.replace('\\', "/"));
    let p = if p.is_absolute() { p } else { assets_dir(world)?.join(p) };
    let mut s = p.to_string_lossy().to_string();
    if !s.ends_with(".scn.ron") {
        s = format!("{}.scn.ron", s.trim_end_matches(".ron").trim_end_matches(".scn"));
    }
    Ok(PathBuf::from(s))
}

pub fn save_scene(world: &mut World) -> Result<PathBuf, String> {
    let path = world.resource::<EditorState>().scene_path.clone().ok_or("the scene has no file yet; use save as")?;
    save_scene_as(world, path)
}

pub fn save_scene_as(world: &mut World, path: PathBuf) -> Result<PathBuf, String> {
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode before saving".into());
    }
    // (Without the values the Animation window's preview shows.)
    let snap = crate::anim_preview::around(world, crate::history::snapshot)?;
    // Without what a ported game's code builds itself (it makes that again every run).
    let text = editor_runtime::scene::file_text(world, &snap)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::scene_watch::note_written(world, &path);
    world.resource_mut::<EditorState>().scene_path = Some(path.clone());
    crate::history::mark_saved_as(world, snap);
    set_status(world, format!("Saved {}", shown_path(world, &path)));
    Ok(path)
}

pub fn open_scene(world: &mut World, path: &Path) -> Result<usize, String> {
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        crate::playmode::stop(world)?;
    }
    crate::prefab_mode::leave_before(world, "opening a scene")?;
    let entities = load_scene_file(world, path)?;
    world.resource_mut::<Selection>().clear();
    world.resource_mut::<EditorState>().scene_path = Some(path.to_path_buf());
    // What was loaded is not a change from outside.
    crate::scene_watch::note_written(world, path);
    crate::history::reset(world);
    frame_scene(world);
    // Components of types this editor doesn't know: kept, shown as Missing, saved back unchanged.
    let missing = editor_runtime::scene_format::missing_count(world, &entities);
    let note = if missing > 0 { format!("; {missing} missing component(s) kept, see the Console") } else { String::new() };
    set_status(world, format!("Opened {} ({} objects{note})", shown_path(world, path), entities.len()));
    Ok(entities.len())
}

/// Replace the scene with a fresh default one (environment, sun, camera, ground).
pub fn new_scene(world: &mut World) {
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        let _ = crate::playmode::stop(world);
    }
    if let Err(e) = crate::prefab_mode::leave_before(world, "a new scene") {
        set_status(world, e);
        return;
    }
    clear_scene(world);
    populate_default_scene(world);
    world.resource_mut::<Selection>().clear();
    world.resource_mut::<EditorState>().scene_path = None;
    crate::history::reset(world);
    reset_editor_camera(world);
    set_status(world, "New scene");
}

pub fn populate_default_scene(world: &mut World) {
    ops::spawn_object(world, SpawnKind::Environment, None, Some(Transform::default()), None);
    ops::spawn_object(
        world,
        SpawnKind::DirectionalLight,
        Some("Sun".into()),
        Some(Transform::from_xyz(4.0, 8.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y)),
        None,
    );
    ops::spawn_object(
        world,
        SpawnKind::Camera,
        Some("Main Camera".into()),
        Some(Transform::from_xyz(0.0, 4.0, 10.0).looking_at(Vec3::new(0.0, 0.5, 0.0), Vec3::Y)),
        None,
    );
    let ground = ops::spawn_object(
        world,
        SpawnKind::Primitive(MeshPrimitive::Plane { size: Vec2::splat(20.0) }),
        Some("Ground".into()),
        Some(Transform::default()),
        None,
    );
    world.entity_mut(ground).insert(MaterialSpec::with_color(Color::srgb(0.35, 0.42, 0.35)));
}

/// The text of a new scene file: what File > New Scene makes (environment,
/// sun, camera, ground), built in a world of its own so the open scene is
/// untouched.
pub fn default_scene_text(world: &World) -> Result<String, String> {
    let mut scratch = World::new();
    scratch.insert_resource(world.resource::<AppTypeRegistry>().clone());
    scratch.insert_resource(world.resource::<editor_runtime::scene::SceneComponentRegistry>().clone());
    let mut state = world.resource::<EditorState>().clone();
    state.scene_2d = false;
    scratch.insert_resource(state);
    populate_default_scene(&mut scratch);
    let entities = editor_runtime::scene::collect_scene_entities(&mut scratch);
    editor_runtime::scene::serialize_entities(&scratch, &entities)
}

/// Assets > Create > Scene: a new scene file in `dir` named `name` (a number
/// is added when it is taken), with what File > New Scene makes. The open
/// scene stays open (double-click the file to open it).
pub fn new_scene_file(world: &mut World, dir: &Path, name: &str) -> Option<PathBuf> {
    let stem: String = name
        .trim()
        .trim_end_matches(".ron")
        .trim_end_matches(".scn")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' || c == ' ' { c } else { '_' })
        .collect();
    let stem = stem.trim();
    let stem = if stem.is_empty() { "new_scene" } else { stem };
    let mut path = dir.join(format!("{stem}.scn.ron"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.scn.ron"));
        n += 1;
    }
    let written = default_scene_text(world)
        .and_then(|text| std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, text)).map_err(|e| e.to_string()));
    match written {
        Ok(()) => {
            set_status(world, format!("Created {} (double-click it to open it)", path.display()));
            Some(path)
        }
        Err(e) => {
            set_status(world, format!("Could not create the scene: {e}"));
            None
        }
    }
}

pub fn reset_editor_camera(world: &mut World) {
    let mut q = world.query::<&mut EditorCamera>();
    for mut cam in q.iter_mut(world) {
        cam.look_from(Vec3::new(8.0, 6.0, 10.0), Vec3::ZERO);
        cam.view_2d = default();
    }
}

/// Frame the scene once its meshes have bounds (set by [`frame_scene`]).
#[derive(Resource, Default)]
pub struct PendingFrameScene(Option<u32>);

/// Point the editor camera at the whole scene, as soon as everything has
/// bounds (right after opening a scene, meshes have no `Aabb` yet and glTF
/// models are still loading).
pub fn frame_scene(world: &mut World) {
    world.get_resource_or_insert_with(PendingFrameScene::default).0 = Some(0);
}

/// Drop a pending [`frame_scene`] (e.g. when a saved camera pose was restored).
pub fn cancel_pending_frame(world: &mut World) {
    if let Some(mut p) = world.get_resource_mut::<PendingFrameScene>() {
        p.0 = None;
    }
}

/// Last: run a pending [`frame_scene`] when all primitives have bounds and the
/// models have spawned, or after ~2 seconds at most.
pub fn apply_pending_frame_scene(world: &mut World) {
    let Some(frames) = world.get_resource::<PendingFrameScene>().and_then(|p| p.0) else { return };
    let mut waiting = world
        .query_filtered::<(), (With<MeshPrimitive>, Without<bevy::camera::primitives::Aabb>)>()
        .iter(world)
        .next()
        .is_some();
    waiting |= world
        .query_filtered::<(), (With<GltfModel>, Without<Children>)>()
        .iter(world)
        .next()
        .is_some();
    if waiting && frames < 120 {
        world.resource_mut::<PendingFrameScene>().0 = Some(frames + 1);
        return;
    }
    world.resource_mut::<PendingFrameScene>().0 = None;
    frame_scene_now(world);
}

/// Whether a freshly opened scene is a 2D one (Unity's 2D mode): its primary
/// cameras are all 2D; without cameras, it has sprites and no 3D meshes or
/// models. `None` (nothing either way, e.g. an empty scene) keeps the mode.
fn scene_wants_2d(world: &mut World) -> Option<bool> {
    let cams: Vec<bool> = world
        .query::<&editor_runtime::GameCamera>()
        .iter(world)
        .filter(|c| c.primary)
        .map(|c| c.two_d)
        .collect();
    if !cams.is_empty() {
        return Some(cams.iter().all(|t| *t));
    }
    let flat = world.query_filtered::<(), (With<Sprite>, Without<EditorOnly>)>().iter(world).next().is_some();
    let solid = world
        .query_filtered::<(), (Or<(With<Mesh3d>, With<MeshPrimitive>, With<GltfModel>)>, Without<EditorOnly>)>()
        .iter(world)
        .next()
        .is_some();
    match (flat, solid) {
        (_, true) => Some(false),
        (true, false) => Some(true),
        (false, false) => None,
    }
}

fn frame_scene_now(world: &mut World) {
    if let Some(two_d) = scene_wants_2d(world) {
        world.resource_mut::<EditorState>().scene_2d = two_d;
    }
    let two_d = world.resource::<EditorState>().scene_2d;
    let roots: Vec<Entity> = editor_runtime::scene::collect_scene_entities(world)
        .into_iter()
        .filter(|e| {
            // 2D: everything with bounds (sprites); 3D: models and primitives but the ground.
            if two_d {
                return world.get::<Transform>(*e).is_some();
            }
            (world.get::<MeshPrimitive>(*e).is_some() || world.get::<GltfModel>(*e).is_some())
                && !matches!(world.get::<MeshPrimitive>(*e), Some(MeshPrimitive::Plane { .. }))
        })
        .collect();
    if roots.is_empty() || !ops::frame_entities(world, &roots) {
        reset_editor_camera(world);
    }
}

/// All scene files in the assets folder: (relative path, absolute path).
pub fn list_scenes(world: &World) -> Vec<(String, PathBuf)> {
    list_with_suffix(world, ".scn.ron")
}

/// All Rhai scripts in the assets folder: (relative path, absolute path).
pub fn list_scripts(world: &World) -> Vec<(String, PathBuf)> {
    list_with_suffix(world, ".rhai")
}

/// The assets folder's files whose name ends with `suffix`, sorted.
fn list_with_suffix(world: &World, suffix: &str) -> Vec<(String, PathBuf)> {
    let Ok(root) = assets_dir(world) else { return Vec::new() };
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.to_string_lossy().ends_with(suffix) {
                let rel = p.strip_prefix(&root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                out.push((rel, p));
            }
        }
    }
    out.sort();
    out
}

/// List files under the assets folder (relative paths), optionally inside `sub`.
pub fn list_assets(world: &World, sub: Option<&str>) -> Result<Vec<String>, String> {
    let root = assets_dir(world)?;
    let start = match sub {
        Some(s) if !s.is_empty() => root.join(s),
        _ => root.clone(),
    };
    let mut out = Vec::new();
    let mut stack = vec![start];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(&root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
            if out.len() > 5000 {
                break;
            }
        }
    }
    out.sort();
    Ok(out)
}

pub fn set_startup_scene(world: &mut World) {
    let (dir, rel) = {
        let st = world.resource::<EditorState>();
        (st.mode.project_dir().cloned(), st.scene_asset_path())
    };
    let (Some(_), Some(rel)) = (dir, rel) else {
        set_status(world, "Save the scene inside the assets folder first");
        return;
    };
    let Ok((_, mut cfg)) = crate::project_settings::current(world) else { return };
    // The old startup scene stays in the build (File > Build Settings).
    cfg.make_first(&rel);
    match crate::project_settings::apply(world, cfg) {
        Ok(_) => set_status(world, format!("Startup scene: {rel}")),
        Err(e) => set_status(world, format!("Could not set the startup scene: {e}")),
    }
}

pub fn open_in_file_manager(path: &Path) {
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(path).spawn();
}

pub fn default_build_dir(world: &World) -> PathBuf {
    let st = world.resource::<EditorState>();
    match &st.mode {
        EditorMode::Standalone { project_dir, config } => {
            let safe: String = config
                .name
                .chars()
                .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                .collect();
            project_dir.join("build").join(if safe.is_empty() { "game".into() } else { safe })
        }
        EditorMode::Attached => PathBuf::from("build"),
    }
}

/// A finished build.
pub struct BuiltGame {
    pub exe: PathBuf,
    /// What shipped (see `build_deps`).
    pub plan: crate::build_deps::BuildPlan,
    /// `build_report.txt` in the build folder.
    pub report: PathBuf,
    /// Files of an earlier build that this one doesn't ship, removed from the build folder.
    pub removed: usize,
}

/// What a build of the open project ships: the Scenes In Build, or only
/// `scene` (relative to assets/) when given (`editor.build_dependencies`).
pub fn build_plan(world: &World, scene: Option<&str>) -> Result<(crate::build_deps::BuildPlan, Vec<String>), String> {
    let project_dir = world.resource::<EditorState>().mode.project_dir().cloned().ok_or("no project open")?;
    let cfg = editor_runtime::project::load_project(&project_dir);
    let scenes = match scene {
        Some(s) => vec![s.trim().replace('\\', "/")],
        None => cfg.scenes_in_build(),
    };
    let assets = editor_runtime::project::assets_dir(&project_dir);
    let code = crate::build_deps::project_code(&project_dir);
    let plan = crate::build_deps::plan(&crate::build_deps::PlanInput {
        assets: &assets,
        scenes: &scenes,
        always_include: &cfg.build.always_include,
        strip: cfg.build.strip_unused_assets,
        code: &code,
    });
    Ok((plan, scenes))
}

/// Copy the player executable, project.ron and the assets the build uses
/// into `out_dir` (all of them with Strip Unused Assets off), and write
/// `build_report.txt` there.
pub fn build_game(world: &mut World, out_dir: &Path) -> Result<BuiltGame, String> {
    let project_dir = world.resource::<EditorState>().mode.project_dir().cloned().ok_or("no project open")?;
    if world.resource::<crate::history::History>().is_dirty() && world.resource::<EditorState>().scene_path.is_some() {
        crate::project_ops::save_scene(world)?;
    }
    let exe_name = if cfg!(windows) { "bevy-player.exe" } else { "bevy-player" };
    let editor_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // A project with its own Rust code ships its own player, built now: a
    // game linked into this editor, or a project that is its own cargo
    // package (its player is built without the engine's dynamic libraries,
    // whether this editor has its code loaded or not).
    let game = world.get_resource::<editor_runtime::game_code::GameCrate>().cloned().or_else(|| {
        crate::game_build::target(world).filter(|game| game.kind == editor_runtime::game_code::GameCrateKind::Project)
    });
    let player = match game.as_ref().and_then(|g| g.player_bin.clone().map(|b| (g, b))) {
        Some((game, bin)) => {
            set_status(world, format!("Building {bin}…"));
            crate::game_build::build_player(game, &bin)?
        }
        None => match crate::game_build::standalone_spec(world)? {
            // An editor with hot reload: the player is built on its own, without the editor's shared libraries.
            Some(spec) => {
                use crate::game_build::PlayerState;
                match crate::game_build::standalone_player(world, &spec, std::time::Duration::from_secs(20)) {
                    PlayerState::Ready(exe) => exe,
                    PlayerState::Failed(e) => return Err(e),
                    PlayerState::Building => {
                        crate::game_build::continue_when_built(world, out_dir);
                        return Err(format!(
                            "{} is being built for shipping (on its own, without the editor's shared libraries): the first time \
                             that is a build of Bevy and takes several minutes. Build Game finishes by itself when it is done \
                             (the status bar says so; editor.info build).",
                            spec.bin
                        ));
                    }
                }
            }
            None => editor_exe.parent().map(|d| d.join(exe_name)).ok_or("cannot locate the editor folder")?,
        },
    };
    if !player.exists() {
        return Err(format!(
            "{} not found next to the editor. Build it with `cargo build --workspace` (same profile as the editor; the player is crate `player`, binary `bevy-player`).",
            player.display()
        ));
    }
    let cfg = editor_runtime::project::load_project(&project_dir);
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let game_exe_name = {
        let safe: String = cfg.name.chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
        let base = if safe.is_empty() { "game".to_string() } else { safe };
        if cfg!(windows) { format!("{base}.exe") } else { base }
    };
    let game_exe = out_dir.join(&game_exe_name);
    std::fs::copy(&player, &game_exe).map_err(|e| format!("copy player: {e}"))?;
    std::fs::copy(project_dir.join(editor_runtime::project::PROJECT_FILE), out_dir.join(editor_runtime::project::PROJECT_FILE))
        .or_else(|_| editor_runtime::project::save_project(out_dir, &cfg).map(|_| 0).map_err(std::io::Error::other))
        .map_err(|e| format!("copy project.ron: {e}"))?;
    // FBX models ship as their generated GLBs (imported now if missing or stale).
    crate::model_import::prepare_for_build(world)?;
    let src_assets = editor_runtime::project::assets_dir(&project_dir);
    let dst_assets = out_dir.join("assets");
    // What the Scenes In Build use (build_deps.rs); FBX sources and their import settings never ship.
    let (plan, scenes) = build_plan(world, None)?;
    std::fs::create_dir_all(&dst_assets).map_err(|e| format!("copy assets: {e}"))?;
    crate::build_deps::copy_planned(&src_assets, &dst_assets, &plan).map_err(|e| format!("copy assets: {e}"))?;
    // An earlier build's files this one doesn't ship go (only in the editor's own build folder).
    let removed = if dst_assets.starts_with(project_dir.join("build")) { crate::build_deps::remove_stale(&dst_assets, &plan) } else { Vec::new() };
    let mut text = plan.report_text(&cfg.name, &scenes);
    if !removed.is_empty() {
        text.push_str(&format!("\nRemoved from the build folder (left from an earlier build): {}\n", removed.join(", ")));
    }
    let report = out_dir.join("build_report.txt");
    std::fs::write(&report, text).map_err(|e| format!("write {}: {e}", report.display()))?;
    set_status(world, format!("Built {}: {}", shown_in_project(world, &game_exe), plan.summary()));
    Ok(BuiltGame { exe: game_exe, plan, report, removed: removed.len() })
}

/// Spawn an asset (model) into the scene; returns the new entity.
pub fn spawn_asset(world: &mut World, rel: &str, position: Option<Vec3>) -> Option<Entity> {
    let lower = rel.to_ascii_lowercase();
    if crate::model_import::is_model_file(&lower) {
        // An FBX places its generated GLB (imported now if needed).
        let model = match crate::model_import::resolve_model(world, rel) {
            Ok(m) => m,
            Err(e) => {
                set_status(world, e);
                return None;
            }
        };
        let transform = position.map(Transform::from_translation);
        let e = ops::spawn_object(world, SpawnKind::Model(model.path), model.name, transform, None);
        world.resource_mut::<Selection>().set(e);
        crate::history::commit(world, "Add Model");
        set_status(world, format!("Added {rel}"));
        Some(e)
    } else if lower.ends_with(".scn.ron") {
        // Dropping a scene file into the scene adds it as a prefab instance.
        let transform = position.map(Transform::from_translation);
        let e = crate::prefab_ops::instantiate(world, rel, transform, None);
        world.resource_mut::<Selection>().set(e);
        crate::history::commit(world, "Add Prefab");
        set_status(world, format!("Added prefab {rel}"));
        Some(e)
    } else if lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        apply_texture_to_selection(world, rel);
        None
    } else if material_asset::is_material_file(&lower) {
        crate::material_ops::assign_to_selection(world, rel);
        None
    } else {
        set_status(world, format!("Don't know how to add {rel} to the scene"));
        None
    }
}

/// Scene view drop: scripts, shaders and textures go onto the object under the
/// cursor; models and prefabs spawn where the cursor ray hits the ground (y = 0).
pub fn spawn_asset_at_cursor(world: &mut World, rel: &str) {
    let lower = rel.to_ascii_lowercase();
    let onto_object = lower.ends_with(".rhai")
        || editor_shaders::is_shader_file(&lower)
        || is_image_path(&lower)
        || material_asset::is_material_file(&lower)
        || editor_runtime::physics_material::is_physics_material_file(&lower)
        || editor_runtime::animator::is_animator_file(&lower)
        || crate::presets::is_preset_file(&lower);
    if onto_object {
        match crate::picking::pick_under_cursor(world) {
            Some(target) => drop_asset_on(world, target, rel),
            None if lower.ends_with(".rhai") => set_status(world, "Drop the script onto an object"),
            None if editor_runtime::animator::is_animator_file(&lower) => set_status(world, "Drop the Animator Controller onto a model object"),
            None if material_asset::is_material_file(&lower) => crate::material_ops::assign_to_selection(world, rel),
            None if is_image_path(&lower) && world.resource::<EditorState>().scene_2d => {
                let at = cursor_ground_point(world).map(Transform::from_translation);
                let e = ops::spawn_object(world, SpawnKind::Sprite(rel.to_string()), None, at, None);
                world.resource_mut::<Selection>().set(e);
                crate::history::commit(world, "Add Sprite");
                set_status(world, format!("Added sprite {rel}"));
            }
            None if is_image_path(&lower) => apply_texture_to_selection(world, rel),
            None => apply_shader_to_selection(world, rel),
        }
        return;
    }
    let pos = cursor_ground_point(world);
    spawn_asset(world, rel, pos);
}

/// Where something dropped into the Scene view goes: the point under the
/// cursor. 2D: at z = 0. 3D: on the surface there (a terrain, a floor, any
/// mesh in view; Unity places a dragged prefab the same way), else on the
/// ground plane.
pub fn cursor_ground_point(world: &mut World) -> Option<Vec3> {
    let window_entity = world.resource::<crate::EditorWindow>().0;
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let window = match window_entity {
        Some(w) => world.get::<Window>(w),
        None => world.query_filtered::<&Window, With<PrimaryWindow>>().iter(world).next(),
    }?;
    let cursor = crate::synthetic_input::cursor(world.get_resource::<crate::synthetic_input::SyntheticInput>(), now, window)?;
    let (camera, cam_t) = world
        .query_filtered::<(&Camera, &GlobalTransform), With<EditorCamera>>()
        .iter(world)
        .next()?;
    let ray = camera.viewport_to_world(cam_t, cursor).ok()?;
    if world.resource::<EditorState>().scene_2d {
        return Some(snap_to_half(ray.origin.truncate().extend(0.0)));
    }
    let surface = crate::ui::scene_tools::surface_under(world, ray, None);
    drop_point(surface, ray)
}

fn snap_to_half(p: Vec3) -> Vec3 {
    (p * 2.0).round() / 2.0
}

/// The 3D drop point: the surface hit as it is (snapping it would lift it
/// off a slope or sink it in), else the ground plane y = 0 snapped to half
/// a unit; none when the ray meets neither.
fn drop_point(surface: Option<Vec3>, ray: Ray3d) -> Option<Vec3> {
    surface.or_else(|| {
        let t = ray.intersect_plane(Vec3::ZERO, InfinitePlane3d::new(Vec3::Y))?;
        Some(snap_to_half(ray.get_point(t)))
    })
}

pub fn apply_texture_to_selection(world: &mut World, rel: &str) {
    let sel = world.resource::<Selection>().entities.clone();
    let mut n = 0;
    for e in sel {
        if let Some(mut m) = world.get_mut::<MaterialSpec>(e) {
            m.texture = rel.to_string();
            n += 1;
        }
    }
    if n > 0 {
        crate::history::commit(world, "Set Texture");
        set_status(world, format!("Applied {rel} to {n} object(s)"));
    } else {
        set_status(world, "Select an object with a MaterialSpec first");
    }
}

/// Whether the shader file `rel` (relative to assets) is a full-screen effect
/// (it imports `editor::post_process`): it goes on cameras.
fn is_post_process_file(world: &World, rel: &str) -> bool {
    assets_dir(world)
        .ok()
        .and_then(|d| std::fs::read_to_string(d.join(rel)).ok())
        .is_some_and(|s| editor_shaders::is_post_process_source(&s))
}

/// Put the shader (a .wgsl path relative to assets) on every selected object
/// (adds or updates its `ShaderMaterial`); a full-screen effect goes on the
/// selected cameras instead (`PostProcessShader`).
pub fn apply_shader_to_selection(world: &mut World, rel: &str) {
    let sel = world.resource::<Selection>().entities.clone();
    let effect = is_post_process_file(world, rel);
    let apply = |world: &mut World, e: Entity| {
        if effect { editor_shaders::apply_post_process(world, e, rel) } else { crate::shadergraph_ops::apply_shader(world, e, rel) }
    };
    let n = sel.into_iter().filter(|e| apply(world, *e)).count();
    if n > 0 {
        crate::history::commit(world, if effect { "Set Effect" } else { "Set Shader" });
        let what = if effect { "camera(s)" } else { "object(s)" };
        set_status(world, format!("Applied {rel} to {n} {what}"));
    } else if effect {
        set_status(world, format!("{rel} is a full-screen effect: select a camera first"));
    } else {
        set_status(world, "Select an object first");
    }
}

/// Create a commented shader file in `dir` (inside the assets folder): an
/// object shader, or a full-screen effect with `effect`.
pub fn new_shader_file(world: &mut World, dir: &Path, name: &str, effect: bool) {
    match editor_shaders::create_shader_file(dir, name, effect) {
        Ok(path) => set_status(world, format!("Created {}", path.display())),
        Err(e) => set_status(world, format!("Could not create shader: {e}")),
    }
}

const SCRIPT_TEMPLATE: &str = include_str!("templates/new_script.rhai");

/// Write a commented script (start / update / messages / physics callbacks) to
/// `dir/<name>.rhai` (numbered if taken) and open it in the Code tab.
pub fn new_script_file(world: &mut World, dir: &Path, name: &str) -> Option<PathBuf> {
    let stem: String = name
        .trim()
        .trim_end_matches(".rhai")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let stem = if stem.is_empty() { "new_script".to_string() } else { stem };
    if let Err(e) = std::fs::create_dir_all(dir) {
        set_status(world, format!("Could not create {}: {e}", dir.display()));
        return None;
    }
    let mut path = dir.join(format!("{stem}.rhai"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.rhai"));
        n += 1;
    }
    let file_stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(stem);
    match std::fs::write(&path, SCRIPT_TEMPLATE.replace("{{NAME}}", &file_stem)) {
        Ok(()) => {
            set_status(world, format!("Created {}", path.display()));
            crate::ui::code::request_open(world, path.clone(), 13);
            Some(path)
        }
        Err(e) => {
            set_status(world, format!("Could not create script: {e}"));
            None
        }
    }
}

/// Path of `file` relative to the project's assets folder, with forward slashes.
pub fn assets_relative(world: &World, file: &Path) -> Option<String> {
    let root = world.resource::<EditorState>().mode.assets_dir()?;
    Some(file.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/"))
}

/// Attach the script at `rel` (relative to assets/) to `targets`: adds a Script
/// component, or points an existing one at the new file. The Script type comes
/// from the type registry, so the editor does not depend on the scripting crate.
pub fn attach_script(world: &mut World, targets: &[Entity], rel: &str) -> usize {
    let Ok((t, _)) = ops::resolve_component_type(world, "Script") else {
        set_status(world, "Scripting is not available here (no Script component is registered)");
        return 0;
    };
    let registry = world.resource::<AppTypeRegistry>().clone();
    let mut n = 0;
    for &e in targets {
        if world.get_entity(e).is_err() || ops::add_component_default(world, e, t).is_err() {
            continue;
        }
        let reg = registry.read();
        let Some(rc) = reg.get(t).and_then(|r| r.data::<ReflectComponent>()) else { break };
        let mut ec = world.entity_mut(e);
        if let Some(mut value) = rc.reflect_mut(&mut ec)
            && let Ok(field) = value.reflect_path_mut("path")
            && let Some(path) = field.try_downcast_mut::<String>()
        {
            *path = rel.to_string();
            n += 1;
        }
    }
    if n > 0 {
        crate::history::commit(world, "Attach Script");
        set_status(world, format!("Attached {rel} to {n} object(s)"));
    }
    n
}

/// The script path (relative to assets/) of `e`'s Script component, if it has one.
pub fn script_path(world: &World, e: Entity) -> Option<String> {
    let (t, _) = ops::resolve_component_type(world, "Script").ok()?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let reg = registry.read();
    let rc = reg.get(t)?.data::<ReflectComponent>()?;
    let value = rc.reflect(world.get_entity(e).ok()?)?;
    let path = value.reflect_path("path").ok()?.try_downcast_ref::<String>()?.trim().replace('\\', "/");
    (!path.is_empty()).then_some(path)
}

/// Scene objects per attached script path (`scripts/player.rhai` -> [(entity, label)]).
pub fn script_users(world: &World) -> std::collections::HashMap<String, Vec<(Entity, String)>> {
    let mut out: std::collections::HashMap<String, Vec<(Entity, String)>> = Default::default();
    let Ok((t, _)) = ops::resolve_component_type(world, "Script") else { return out };
    let Some(cid) = world.components().get_id(t) else { return out };
    let registry = world.resource::<AppTypeRegistry>().clone();
    let reg = registry.read();
    let Some(rc) = reg.get(t).and_then(|r| r.data::<ReflectComponent>()) else { return out };
    let entities: Vec<Entity> = world
        .archetypes()
        .iter()
        .filter(|a| a.contains(cid))
        .flat_map(|a| a.entities().iter().map(|e| e.id()))
        .collect();
    for e in entities {
        if world.get::<editor_runtime::EditorOnly>(e).is_some() {
            continue;
        }
        let Some(value) = rc.reflect(world.entity(e)) else { continue };
        let Some(path) = value.reflect_path("path").ok().and_then(|f| f.try_downcast_ref::<String>()) else { continue };
        let path = path.trim().replace('\\', "/");
        if !path.is_empty() {
            out.entry(path).or_default().push((e, ops::entity_label(world, e)));
        }
    }
    out
}

pub fn attach_script_to_selection(world: &mut World, rel: &str) {
    let sel = world.resource::<Selection>().entities.clone();
    if sel.is_empty() {
        set_status(world, "Select an object first");
        return;
    }
    attach_script(world, &sel, rel);
}

/// Write a physics material file `dir/<name>.physics.ron` with Unity's
/// defaults (numbered if taken).
pub fn new_physics_material_file(world: &mut World, dir: &Path, name: &str) -> Option<PathBuf> {
    use editor_runtime::physics_material::{PHYSICS_MATERIAL_EXTENSION, PhysicsMaterial};
    let stem: String = name
        .trim()
        .trim_end_matches(".ron")
        .trim_end_matches(".physics")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let stem = if stem.is_empty() { "new_physics_material".to_string() } else { stem };
    let mut path = dir.join(format!("{stem}.{PHYSICS_MATERIAL_EXTENSION}"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.{PHYSICS_MATERIAL_EXTENSION}"));
        n += 1;
    }
    match std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, PhysicsMaterial::default().to_ron())) {
        Ok(()) => {
            set_status(world, format!("Created {}", path.display()));
            Some(path)
        }
        Err(e) => {
            set_status(world, format!("Could not create the physics material: {e}"));
            None
        }
    }
}

/// Give `target`'s Collider3d the physics material `rel` (the physics crate
/// owns the component: set through reflection, like editor.set_component).
fn assign_physics_material(world: &mut World, target: Entity, rel: &str) {
    let label = ops::entity_label(world, target);
    let params = serde_json::json!({ "entity": target.to_bits(), "component": "Collider3d", "value": { "material": rel } });
    let has_collider = crate::remote_world::resolve_component(world, "Collider3d")
        .is_ok_and(|(t, _)| world.get_entity(target).is_ok_and(|er| er.contains_type_id(t)));
    if !has_collider {
        set_status(world, format!("{label} has no Collider3d: add one first (Add Component > Physics)"));
        return;
    }
    match crate::remote_world::m_set_component(world, Some(params)) {
        Ok(_) => {
            crate::history::commit(world, "Set Physics Material");
            set_status(world, format!("{label} uses {rel}"));
        }
        Err(e) => set_status(world, format!("Could not set the physics material: {e}")),
    }
}

fn is_image_path(lower: &str) -> bool {
    lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg")
}

/// What a file dropped on an object is, for what the drop does: the one list
/// the Hierarchy, the Scene view ([`drop_asset_on`]) and the Inspector
/// ([`drop_asset_on_inspector`]) share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropKind {
    Material,
    PhysicsMaterial,
    AnimatorController,
    Preset,
    Script,
    /// A full-screen effect shader (PostProcessShader, on a camera).
    Effect,
    /// An object shader (ShaderMaterial).
    Shader,
    Image,
    Audio,
    Model,
    Prefab,
    Unknown,
}

/// What `rel` (relative to assets/) is when dropped on an object. A `.wgsl`
/// file is read to tell an effect from an object shader.
pub fn drop_kind(world: &World, rel: &str) -> DropKind {
    let lower = rel.to_ascii_lowercase();
    if material_asset::is_material_file(&lower) {
        DropKind::Material
    } else if editor_runtime::physics_material::is_physics_material_file(&lower) {
        DropKind::PhysicsMaterial
    } else if editor_runtime::animator::is_animator_file(&lower) {
        DropKind::AnimatorController
    } else if crate::presets::is_preset_file(&lower) {
        DropKind::Preset
    } else if lower.ends_with(".rhai") {
        DropKind::Script
    } else if editor_shaders::is_shader_file(&lower) && is_post_process_file(world, rel) {
        DropKind::Effect
    } else if editor_shaders::is_shader_file(&lower) {
        DropKind::Shader
    } else if is_image_path(&lower) {
        DropKind::Image
    } else if editor_runtime::asset_field::file_kind(&lower) == editor_runtime::asset_field::FileKind::Audio {
        DropKind::Audio
    } else if crate::model_import::is_model_file(&lower) {
        DropKind::Model
    } else if lower.ends_with(".scn.ron") {
        DropKind::Prefab
    } else {
        DropKind::Unknown
    }
}

/// The component type `name` is registered here (`None`), and `e` has it.
fn has_component_named(world: &World, e: Entity, name: &str) -> Option<bool> {
    let (t, _) = ops::resolve_component_type(world, name).ok()?;
    Some(world.get_entity(e).is_ok_and(|er| er.contains_type_id(t)))
}

/// The game's audio source component (the gameplay crate's, found by name).
const AUDIO_SOURCE: &str = "AudioSource3d";

/// An asset dropped onto an object (a Hierarchy row, or the object under the
/// cursor in the Scene view): scripts attach, shaders and textures apply,
/// sounds get an audio source, models and prefabs become its children.
pub fn drop_asset_on(world: &mut World, target: Entity, rel: &str) {
    let label = ops::entity_label(world, target);
    match drop_kind(world, rel) {
        DropKind::Material => {
            crate::material_ops::assign_material(world, &[target], rel);
        }
        DropKind::PhysicsMaterial => assign_physics_material(world, target, rel),
        DropKind::AnimatorController => crate::animator_ops::assign_controller(world, target, rel),
        DropKind::Preset => {
            let status = match crate::presets::apply_preset(world, &[target], rel) {
                Ok((_, short)) => format!("Applied {rel} to {label}'s {short}"),
                Err(err) => err,
            };
            set_status(world, status);
        }
        DropKind::Script => {
            attach_script(world, &[target], rel);
        }
        DropKind::Effect => {
            if editor_shaders::apply_post_process(world, target, rel) {
                crate::history::commit(world, "Set Effect");
                set_status(world, format!("Applied effect {rel} to {label}"));
            } else {
                set_status(world, format!("{rel} is a full-screen effect: drop it on a camera"));
            }
        }
        DropKind::Shader => {
            // (A Shader Graph also gets its property defaults.)
            if crate::shadergraph_ops::apply_shader(world, target, rel) {
                crate::history::commit(world, "Set Shader");
                set_status(world, format!("Applied shader {rel} to {label}"));
            }
        }
        DropKind::Image => {
            if let Some(mut sprite) = world.get_mut::<editor_runtime::SpriteRenderer>(target) {
                sprite.image = rel.to_string();
                crate::history::commit(world, "Set Sprite Image");
                set_status(world, format!("Set the image of {label} to {rel}"));
                return;
            }
            match world.get_mut::<MaterialSpec>(target) {
                Some(mut m) => {
                    m.texture = rel.to_string();
                    crate::history::commit(world, "Set Texture");
                    set_status(world, format!("Applied {rel} to {label}"));
                }
                None => set_status(world, format!("{label} has no MaterialSpec or SpriteRenderer to put the image on")),
            }
        }
        DropKind::Audio => attach_audio(world, target, rel),
        DropKind::Model => {
            let model = match crate::model_import::resolve_model(world, rel) {
                Ok(m) => m,
                Err(e) => {
                    set_status(world, e);
                    return;
                }
            };
            let e = ops::spawn_object(world, SpawnKind::Model(model.path), model.name, None, Some(target));
            world.resource_mut::<Selection>().set(e);
            crate::history::commit(world, "Add Model");
            set_status(world, format!("Added {rel} under {label}"));
        }
        DropKind::Prefab => {
            let e = crate::prefab_ops::instantiate(world, rel, None, Some(target));
            world.resource_mut::<Selection>().set(e);
            crate::history::commit(world, "Add Prefab");
            set_status(world, format!("Added prefab {rel} under {label}"));
        }
        DropKind::Unknown => set_status(world, format!("Don't know how to put {rel} on an object")),
    }
}

/// Give `target` an audio source playing `rel` (adds the component, or
/// points the one it has at the file), like Unity's drop of an AudioClip.
fn attach_audio(world: &mut World, target: Entity, rel: &str) {
    let label = ops::entity_label(world, target);
    let Ok((t, _)) = ops::resolve_component_type(world, AUDIO_SOURCE) else {
        set_status(world, "No audio source component is registered here (the gameplay plugin adds AudioSource3d)");
        return;
    };
    if let Err(e) = ops::add_component_default(world, target, t) {
        set_status(world, format!("Could not add an audio source to {label}: {e}"));
        return;
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let set = {
        let reg = registry.read();
        let Some(rc) = reg.get(t).and_then(|r| r.data::<ReflectComponent>()) else { return };
        let mut ec = world.entity_mut(target);
        rc.reflect_mut(&mut ec)
            .and_then(|mut value| {
                let field = value.reflect_path_mut("path").ok()?.try_downcast_mut::<String>()?;
                *field = rel.replace('\\', "/");
                Some(())
            })
            .is_some()
    };
    if set {
        crate::history::commit(world, "Set Audio Clip");
        set_status(world, format!("{label} plays {rel}"));
    } else {
        set_status(world, format!("The {AUDIO_SOURCE} component has no path field"));
    }
}

/// What dropping `rel` on `target`'s Inspector does (Unity: the component the
/// file belongs to is added, or the one there gets the file), or why it
/// can't: shown while the file is dragged over the Inspector.
pub fn inspector_drop(world: &World, target: Entity, rel: &str) -> Result<String, String> {
    let label = ops::entity_label(world, target);
    let add_or_set = |name: &str, what: &str| match has_component_named(world, target, name) {
        None => Err(format!("No {name} component is registered here")),
        Some(true) => Ok(format!("Set the {name}'s {what}")),
        Some(false) => Ok(format!("Add {name} with this {what}")),
    };
    match drop_kind(world, rel) {
        DropKind::Material => {
            if world.get::<UsesCustomMaterial>(target).is_some() {
                Err(format!("{label} uses a custom shader (ShaderMaterial): remove it first"))
            } else {
                Ok("Use this material".into())
            }
        }
        DropKind::PhysicsMaterial => match has_component_named(world, target, "Collider3d") {
            Some(true) => Ok("Set the collider's physics material".into()),
            _ => Err(format!("{label} has no Collider3d: add one first (Add Component > Physics)")),
        },
        DropKind::AnimatorController => add_or_set("Animator", "controller"),
        DropKind::Preset => Ok("Apply this preset".into()),
        DropKind::Script => add_or_set("Script", "script"),
        DropKind::Effect => {
            if world.get::<Camera>(target).is_some() {
                Ok(if world.get::<editor_shaders::PostProcessShader>(target).is_some() {
                    "Set the PostProcessShader's effect".into()
                } else {
                    "Add PostProcessShader with this effect".into()
                })
            } else {
                Err("A full-screen effect goes on a camera".into())
            }
        }
        DropKind::Shader => Ok(if world.get::<editor_shaders::ShaderMaterial>(target).is_some() {
            "Set the ShaderMaterial's shader".into()
        } else {
            "Add ShaderMaterial with this shader".into()
        }),
        DropKind::Image => {
            if world.get::<editor_runtime::SpriteRenderer>(target).is_some() {
                Ok("Set the sprite's image".into())
            } else if world.get::<MaterialSpec>(target).is_some() {
                Ok("Set the material's texture".into())
            } else {
                Err(format!("{label} has no MaterialSpec or SpriteRenderer to put the image on"))
            }
        }
        DropKind::Audio => add_or_set(AUDIO_SOURCE, "clip"),
        DropKind::Model => {
            if world.get::<GltfModel>(target).is_some() {
                Err(format!("{label} has a model already: drop it on its Hierarchy row to add it as a child"))
            } else {
                Ok("Add GltfModel with this model".into())
            }
        }
        DropKind::Prefab => Err("A prefab goes into the Hierarchy or the Scene view".into()),
        DropKind::Unknown => Err(format!("Don't know how to put {rel} on an object")),
    }
}

/// A file dropped on the Inspector while `target` is shown (Unity): the
/// component it belongs to is added and given the file, or the one there
/// gets it ([`inspector_drop`] says which); one undo step. A model becomes
/// the object's own GltfModel (a Hierarchy row drop adds a child instead).
pub fn drop_asset_on_inspector(world: &mut World, target: Entity, rel: &str) {
    if world.get_entity(target).is_err() {
        return;
    }
    if let Err(why) = inspector_drop(world, target, rel) {
        set_status(world, why);
        return;
    }
    if drop_kind(world, rel) != DropKind::Model {
        drop_asset_on(world, target, rel);
        return;
    }
    let label = ops::entity_label(world, target);
    let model = match crate::model_import::resolve_model(world, rel) {
        Ok(m) => m,
        Err(e) => {
            set_status(world, e);
            return;
        }
    };
    world.entity_mut(target).insert(GltfModel { path: model.path, scene: 0 });
    crate::history::commit(world, "Add Model");
    set_status(world, format!("{label} shows {rel}"));
}

/// Open a file with the program the OS associates with it (e.g. a code editor for .wgsl).
pub fn open_with_default_app(path: &Path) {
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";
    let _ = std::process::Command::new(cmd).arg(path).spawn();
}

/// Keep the window title in sync: "Bevy Editor — project — scene*".
pub fn update_window_title(world: &mut World) {
    let st = world.resource::<EditorState>();
    let title = match &st.mode {
        EditorMode::Standalone { config, .. } => {
            let dirty = world.resource::<crate::history::History>().is_dirty();
            format!("Bevy Editor — {} — {}{}", config.name, st.scene_name(), if dirty { " *" } else { "" })
        }
        EditorMode::Attached => return,
    };
    let window_entity = world.resource::<crate::EditorWindow>().0;
    let mut q = world.query_filtered::<(Entity, &mut Window), With<PrimaryWindow>>();
    for (e, mut w) in q.iter_mut(world) {
        if (window_entity.is_none() || window_entity == Some(e)) && w.title != title {
            w.title = title.clone();
        }
    }
}

/// The projects this editor knows without being told a folder: the engine's
/// sample project and the games in its `games/` folder (name, folder).
pub fn known_projects() -> Vec<(String, PathBuf)> {
    let root = crate::new_game::engine_root();
    let mut dirs = vec![root.join("sample_project")];
    if let Ok(entries) = std::fs::read_dir(root.join("games")) {
        let mut games: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        games.sort();
        dirs.extend(games);
    }
    dirs.into_iter()
        .filter(|dir| dir.join(editor_runtime::project::PROJECT_FILE).is_file())
        .map(|dir| (editor_runtime::project::load_project(&dir).name, editor_runtime::project::absolute(&dir)))
        .collect()
}

/// This editor's command line for another project: the same arguments with
/// `--project <dir>` in place of the project (or `--new-game`) it was
/// started with.
pub fn arguments_for_project(args: &[std::ffi::OsString], project: &Path) -> Vec<std::ffi::OsString> {
    let mut out = Vec::new();
    let mut skip = false;
    for arg in args {
        let text = arg.to_string_lossy();
        if skip {
            skip = false;
        } else if text == "--project" || text == "--new-game" {
            skip = true;
        } else if !(text.starts_with("--project=") || text.starts_with("--new-game=")) {
            out.push(arg.clone());
        }
    }
    out.push("--project".into());
    out.push(project.as_os_str().to_owned());
    out
}

/// Open another project: this editor closes and the same program starts on
/// `dir` (`editor.open_project`). The scene's unsaved
/// changes are the caller's to ask about. Returns the project's folder.
pub fn switch_project(world: &mut World, dir: &Path) -> Result<PathBuf, String> {
    let current = world.resource::<EditorState>().mode.project_dir().cloned().ok_or("this editor has no project of its own")?;
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode before opening another project".into());
    }
    let dir = editor_runtime::project::absolute(dir);
    if !dir.join(editor_runtime::project::PROJECT_FILE).is_file() {
        return Err(format!("{} has no {} (not a project folder)", dir.display(), editor_runtime::project::PROJECT_FILE));
    }
    if dir == editor_runtime::project::absolute(&current) {
        return Err(format!("{} is the project that is open", dir.display()));
    }
    // The stock editor opens every project (a project's own editor is one
    // it built and started): this program when it is the stock editor, else
    // the one that started it.
    let exe = crate::project_hub::launcher(crate::project_hub::is_stock(world)).ok_or(
        "this editor is one project's own and can't show another: start the stock editor on it \
         (bevy-editor --project <folder>)",
    )?;
    crate::session::save_now(world);
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut cmd = std::process::Command::new(&exe);
    // (It waits for this editor to let go of the API's port.)
    cmd.args(arguments_for_project(&args, &dir))
        .env(crate::game_build::SWITCHED_ENV, "1")
        .env(crate::project_hub::LAUNCHER_ENV, &exe)
        .env_remove(crate::game_build::RESTARTED_ENV);
    if let Ok(cwd) = std::env::current_dir() {
        cmd.current_dir(cwd);
    }
    let child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", exe.display()))?;
    info!("Opening {}: restarting as {} (pid {})", dir.display(), exe.display(), child.id());
    set_status(world, format!("Opening {}…", dir.display()));
    crate::playmode::exit_editor(world, AppExit::Success);
    Ok(dir)
}

/// `editor.new_game`: a new game with Rust code in
/// the engine's `games/` folder ([`crate::new_game`]). Returns its folder.
pub fn new_game(name: &str) -> Result<PathBuf, String> {
    crate::new_game::create(&crate::new_game::engine_root(), name).map(|dir| editor_runtime::project::absolute(&dir))
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    /// A drop lands on what is under the cursor, and only without a surface
    /// on the ground plane (a model dragged onto a terrain went to y = 0,
    /// under the ground).
    #[test]
    fn a_drop_lands_on_the_surface_under_the_cursor() {
        let down = Ray3d::new(Vec3::new(1.26, 10.0, -3.4), Dir3::NEG_Y);
        let hill = Vec3::new(1.26, 3.07, -3.4);
        assert_eq!(drop_point(Some(hill), down), Some(hill), "the surface point, unsnapped");
        assert_eq!(drop_point(None, down), Some(Vec3::new(1.5, 0.0, -3.5)), "the ground plane, snapped to half units");
        let up = Ray3d::new(Vec3::new(0.0, 10.0, 0.0), Dir3::Y);
        assert_eq!(drop_point(None, up), None, "looking at the sky");
    }

    fn world() -> World {
        let mut w = World::new();
        w.insert_resource(EditorState::new(EditorMode::Attached));
        w.init_resource::<AppTypeRegistry>();
        w.init_resource::<editor_runtime::scene::SceneComponentRegistry>();
        w
    }

    #[test]
    fn the_command_line_for_another_project() {
        let args = |list: &[&str]| -> Vec<std::ffi::OsString> { list.iter().map(|a| a.into()).collect() };
        let to = Path::new("/games/next");
        assert_eq!(arguments_for_project(&args(&[]), to), args(&["--project", "/games/next"]));
        assert_eq!(
            arguments_for_project(&args(&["--project", "games/old", "--port", "15800", "--background"]), to),
            args(&["--port", "15800", "--background", "--project", "/games/next"])
        );
        assert_eq!(arguments_for_project(&args(&["--new-game", "My Game", "--no-remote"]), to), args(&["--no-remote", "--project", "/games/next"]));
        assert_eq!(arguments_for_project(&args(&["--project=games/old"]), to), args(&["--project", "/games/next"]));
    }

    #[test]
    fn files_are_told_apart_by_name() {
        let w = world();
        assert_eq!(drop_kind(&w, "anim/wolf.animator.ron"), DropKind::AnimatorController);
        assert_eq!(drop_kind(&w, "m/gold.material.ron"), DropKind::Material);
        assert_eq!(drop_kind(&w, "m/ice.physics.ron"), DropKind::PhysicsMaterial);
        assert_eq!(drop_kind(&w, "presets/UiButton.preset.ron"), DropKind::Preset);
        assert_eq!(drop_kind(&w, "scripts/spin.rhai"), DropKind::Script);
        // Without a project to read it from, a .wgsl is an object shader.
        assert_eq!(drop_kind(&w, "shaders/toon.wgsl"), DropKind::Shader);
        assert_eq!(drop_kind(&w, "t/brick.PNG"), DropKind::Image);
        assert_eq!(drop_kind(&w, "audio/hit.ogg"), DropKind::Audio);
        assert_eq!(drop_kind(&w, "audio/hit.WAV"), DropKind::Audio);
        assert_eq!(drop_kind(&w, "models/wolf.fbx"), DropKind::Model);
        assert_eq!(drop_kind(&w, "models/fox.glb"), DropKind::Model);
        assert_eq!(drop_kind(&w, "prefabs/Lamp.scn.ron"), DropKind::Prefab);
        assert_eq!(drop_kind(&w, "notes.txt"), DropKind::Unknown);
    }

    #[test]
    fn the_inspector_says_what_a_drop_does() {
        let mut w = world();
        let bare = w.spawn(Name::new("Bare")).id();
        let modelled = w.spawn((Name::new("Wolf"), GltfModel { path: "models/wolf.glb".into(), scene: 0 })).id();
        // A model: the object's own GltfModel, only when it has none.
        assert!(inspector_drop(&w, bare, "models/fox.glb").is_ok());
        assert!(inspector_drop(&w, modelled, "models/fox.glb").is_err());
        // Prefabs go into the Hierarchy or the Scene view.
        assert!(inspector_drop(&w, bare, "prefabs/Lamp.scn.ron").is_err());
        // An image needs something that shows it.
        assert!(inspector_drop(&w, bare, "t/brick.png").is_err());
        let painted = w.spawn(MaterialSpec::default()).id();
        assert!(inspector_drop(&w, painted, "t/brick.png").is_ok());
        // Components this app doesn't register are refused, saying so.
        let err = inspector_drop(&w, bare, "scripts/spin.rhai").unwrap_err();
        assert!(err.contains("Script"), "{err}");
        assert!(inspector_drop(&w, bare, "audio/hit.ogg").is_err());
        // A material, unless the object has its own shader.
        assert!(inspector_drop(&w, bare, "m/gold.material.ron").is_ok());
        let custom = w.spawn(UsesCustomMaterial).id();
        assert!(inspector_drop(&w, custom, "m/gold.material.ron").is_err());
    }

    #[test]
    fn a_new_scene_file_leaves_the_open_scene_alone() {
        let w = world();
        let before = w.entities().len();
        assert!(default_scene_text(&w).is_ok());
        assert_eq!(w.entities().len(), before);
    }
}
