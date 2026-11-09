//! Lighting in the editor (Unity's Lighting window and Reflection Probe
//! Inspector): baking reflection probes into `assets/lighting/<scene>/`,
//! the probes' boxes in the Scene view, the Scene view's Skybox toggle and
//! the `editor.lighting` / `editor.lighting_bake` API. The window itself is
//! `ui/lighting_window.rs`.
//!
//! The sky, its light and the probes' runtime are `editor_runtime::lighting`
//! (built games load the sky and the baked files); this module drives them.
//!
//! **A bake** (Generate Lighting, a probe's Bake button, the API): each
//! Baked probe's file names are chosen, the runtime renders its six faces
//! (`ProbeRenderRequest { purpose: Bake }`), and when the capture arrives
//! (`ProbeCaptured`) a worker thread filters it (GGX mips + irradiance,
//! `lighting::filter`) into two KTX2 files. When the files are written the
//! probe's `baked` / `baked_diffuse` name them (one undo step) and Bevy
//! loads them.

use std::any::TypeId;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use editor_runtime::lighting::cubemap::{CubeMap, ktx2_cube_bytes};
use editor_runtime::lighting::probe::{CapturePurpose, ProbeCaptured, ProbeCaptures, ProbeMode, ProbeRenderRequest, ReflectionProbe};
use editor_runtime::lighting::{EnvironmentLighting, EnvironmentView, GenerationStatus, RegenerateEnvironment, filter};
use editor_runtime::{EditorOnly, Environment, GameCamera, SimulationState};
use serde_json::{Value, json};

use crate::camera::EditorCamera;
use crate::helpers::EditorGizmos;
use crate::remote::{component_json, entity_ref_json, p, p_bool, resolve_entity, vec3_json};
use crate::state::{EditorState, Selection, set_status};

/// The two files a probe's bake writes (paths relative to assets/).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BakeFiles {
    pub specular: String,
    pub diffuse: String,
}

type FilterResult = Result<(Vec<u8>, Vec<u8>, f32), String>;

/// Where one probe's bake is: one enum, its transitions in [`start_bake`],
/// [`filter_captures`] and [`finish_bakes`].
#[derive(Clone, Debug)]
pub enum ProbeBake {
    /// The runtime is rendering its faces.
    Capturing { files: BakeFiles, started: Instant },
    /// A worker thread is filtering the capture.
    Filtering { files: BakeFiles, started: Instant, unsettled: bool, result: Arc<Mutex<Option<FilterResult>>> },
    Done { files: BakeFiles, milliseconds: f32, unsettled: bool },
    Failed(String),
}

impl ProbeBake {
    pub fn is_running(&self) -> bool {
        matches!(self, ProbeBake::Capturing { .. } | ProbeBake::Filtering { .. })
    }

    pub fn label(&self) -> String {
        match self {
            ProbeBake::Capturing { .. } => "rendering...".into(),
            ProbeBake::Filtering { .. } => "filtering...".into(),
            ProbeBake::Done { files, unsettled: false, .. } => format!("baked: {}", files.specular),
            ProbeBake::Done { files, unsettled: true, .. } => format!("baked (the view never settled): {}", files.specular),
            ProbeBake::Failed(e) => format!("failed: {e}"),
        }
    }
}

/// The bakes, by probe.
#[derive(Resource, Default)]
pub struct ProbeBakes {
    pub states: HashMap<Entity, ProbeBake>,
}

impl ProbeBakes {
    pub fn running(&self) -> usize {
        self.states.values().filter(|s| s.is_running()).count()
    }
}

pub fn build(app: &mut App) {
    app.init_resource::<ProbeBakes>().add_systems(
        crate::game_screen::EditorUpdate,
        (filter_captures, finish_bakes.run_if(bakes_running), draw_probe_gizmos),
    );
}

fn bakes_running(bakes: Res<ProbeBakes>) -> bool {
    bakes.states.values().any(ProbeBake::is_running)
}

// ---------------------------------------------------------------------------
// Scene helpers
// ---------------------------------------------------------------------------

/// The scene's Environment object (the first one).
pub fn environment_entity(world: &mut World) -> Option<Entity> {
    let mut q = world.query_filtered::<Entity, (With<Environment>, Without<EditorOnly>)>();
    let mut all: Vec<Entity> = q.iter(world).collect();
    all.sort_by_key(|e| e.index());
    all.first().copied()
}

/// The scene's Environment object, made when there is none (Unity's
/// Lighting settings always exist for a scene).
pub fn ensure_environment(world: &mut World) -> Entity {
    match environment_entity(world) {
        Some(e) => e,
        None => crate::ops::spawn_object(world, crate::ops::SpawnKind::Environment, None, Some(Transform::default()), None),
    }
}

/// The scene's reflection probes, in a stable order.
pub fn probes(world: &mut World) -> Vec<Entity> {
    let mut q = world.query_filtered::<Entity, (With<ReflectionProbe>, Without<EditorOnly>)>();
    let mut all: Vec<Entity> = q.iter(world).collect();
    all.sort_by_key(|e| e.index());
    all
}

/// The Scene view's Skybox toggle (the editor camera's environment view).
pub fn scene_view_skybox(world: &mut World) -> bool {
    let mut q = world.query_filtered::<&EnvironmentView, With<EditorCamera>>();
    q.iter(world).next().is_none_or(|v| v.skybox)
}

pub fn set_scene_view_skybox(world: &mut World, on: bool) {
    let mut q = world.query_filtered::<Entity, With<EditorCamera>>();
    let cams: Vec<Entity> = q.iter(world).collect();
    for cam in cams {
        world.entity_mut(cam).insert(EnvironmentView { skybox: on });
    }
}

/// The primary game camera (where fog and post effects live).
pub fn primary_camera(world: &mut World) -> Option<Entity> {
    let mut q = world.query_filtered::<(Entity, &GameCamera), Without<EditorOnly>>();
    q.iter(world).find(|(_, c)| c.primary).map(|(e, _)| e)
}

/// `lighting/<scene>`: where the open scene's baked files go ("Untitled"
/// for a scene never saved).
pub fn bake_folder(scene_file_name: &str) -> String {
    let stem = scene_file_name.trim_end_matches(".scn.ron").trim_end_matches(".ron").trim_end_matches(".scn");
    let clean: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("lighting/{}", if clean.is_empty() { "Untitled".to_string() } else { clean })
}

/// The files of probe number `n` in `folder`.
pub fn bake_files(folder: &str, n: u32) -> BakeFiles {
    BakeFiles { specular: format!("{folder}/probe_{n}.ktx2"), diffuse: format!("{folder}/probe_{n}_diffuse.ktx2") }
}

/// The probe's own files when they are in this scene's folder and nobody
/// else in `taken` has them, else the lowest free number (no file on disk,
/// not taken).
pub fn choose_bake_files(folder: &str, current: &str, taken: &HashSet<String>, exists: impl Fn(&str) -> bool) -> BakeFiles {
    let current = current.trim().replace('\\', "/");
    if let Some(n) = current
        .strip_prefix(&format!("{folder}/probe_"))
        .and_then(|rest| rest.strip_suffix(".ktx2"))
        .and_then(|n| n.parse::<u32>().ok())
        && !taken.contains(&current)
    {
        return bake_files(folder, n);
    }
    let mut n = 0;
    loop {
        let files = bake_files(folder, n);
        if !taken.contains(&files.specular) && !exists(&files.specular) && !exists(&files.diffuse) {
            return files;
        }
        n += 1;
    }
}

// ---------------------------------------------------------------------------
// Baking
// ---------------------------------------------------------------------------

/// Generate Lighting: make the sky's maps again and bake `targets` (every
/// Baked probe when None). Returns each probe with the files it will write.
pub fn start_bake(world: &mut World, targets: Option<Vec<Entity>>) -> Result<Vec<(Entity, BakeFiles)>, String> {
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode to bake lighting".into());
    }
    let assets = crate::project_ops::assets_dir(world)?;
    world.write_message(RegenerateEnvironment);
    let all = probes(world);
    let targets: Vec<Entity> = match targets {
        Some(t) => {
            for e in &t {
                if world.get::<ReflectionProbe>(*e).is_none() {
                    return Err(format!("{} has no ReflectionProbe", crate::ops::entity_label(world, *e)));
                }
            }
            t
        }
        None => all.iter().copied().filter(|e| world.get::<ReflectionProbe>(*e).is_some_and(|p| p.mode == ProbeMode::Baked)).collect(),
    };
    let folder = bake_folder(&world.resource::<EditorState>().scene_name());
    // Files other probes (not baked now) keep.
    let mut taken: HashSet<String> = all
        .iter()
        .filter(|e| !targets.contains(e))
        .filter_map(|e| world.get::<ReflectionProbe>(*e).map(|p| p.baked.trim().replace('\\', "/")))
        .filter(|s| !s.is_empty())
        .collect();
    let mut started = Vec::new();
    for probe in targets {
        if world.resource::<ProbeBakes>().states.get(&probe).is_some_and(ProbeBake::is_running) {
            return Err(format!("{} is already baking", crate::ops::entity_label(world, probe)));
        }
        let current = world.get::<ReflectionProbe>(probe).map(|p| p.baked.clone()).unwrap_or_default();
        let files = choose_bake_files(&folder, &current, &taken, |rel| assets.join(rel).exists());
        taken.insert(files.specular.clone());
        world.resource_mut::<ProbeBakes>().states.insert(probe, ProbeBake::Capturing { files: files.clone(), started: Instant::now() });
        world.write_message(ProbeRenderRequest { probe, purpose: CapturePurpose::Bake });
        started.push((probe, files));
    }
    let line = match started.len() {
        0 => "Generating the sky's lighting (no Baked reflection probes to bake)".to_string(),
        n => format!("Baking {n} reflection probe(s) into assets/{folder}/..."),
    };
    set_status(world, line);
    Ok(started)
}

/// Filter a capture into the two files' bytes (worker thread).
fn filter_capture(cube: &CubeMap) -> FilterResult {
    let started = Instant::now();
    let specular = filter::specular_levels(cube, filter::SPECULAR_SAMPLES);
    let diffuse = filter::diffuse_cube(cube);
    Ok((ktx2_cube_bytes(&specular), ktx2_cube_bytes(&[diffuse]), started.elapsed().as_secs_f32() * 1000.0))
}

/// Captures for a bake arrived: filter them on worker threads.
fn filter_captures(mut captured: MessageReader<ProbeCaptured>, mut bakes: ResMut<ProbeBakes>) {
    for c in captured.read() {
        let Some(ProbeBake::Capturing { files, started }) = bakes.states.get(&c.probe).cloned() else { continue };
        let slot: Arc<Mutex<Option<FilterResult>>> = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let cube = c.cube.clone();
        let spawned = std::thread::Builder::new().name("probe-bake".into()).spawn(move || {
            let result = filter_capture(&cube);
            if let Ok(mut s) = out.lock() {
                *s = Some(result);
            }
        });
        let state = match spawned {
            Ok(_) => ProbeBake::Filtering { files, started, unsettled: c.unsettled, result: slot },
            Err(e) => ProbeBake::Failed(format!("could not start the bake's worker thread: {e}")),
        };
        bakes.states.insert(c.probe, state);
    }
}

/// Filtered bakes: write the files, name them in the probes, load them.
fn finish_bakes(world: &mut World) {
    // A worker thread sends no ECS event: the slots are checked each frame
    // while a bake runs (`bakes_running`).
    let done: Vec<(Entity, BakeFiles, Instant, bool, FilterResult)> = {
        let bakes = world.resource::<ProbeBakes>();
        bakes
            .states
            .iter()
            .filter_map(|(e, s)| match s {
                ProbeBake::Filtering { files, started, unsettled, result } => {
                    result.lock().ok().and_then(|mut r| r.take()).map(|r| (*e, files.clone(), *started, *unsettled, r))
                }
                _ => None,
            })
            .collect()
    };
    if done.is_empty() {
        return;
    }
    let Ok(assets) = crate::project_ops::assets_dir(world) else { return };
    let mut changed = false;
    let mut lines = Vec::new();
    for (probe, files, started, unsettled, result) in done {
        let state = match result.and_then(|(spec, diff, _)| {
            write_file(&assets, &files.specular, &spec)?;
            write_file(&assets, &files.diffuse, &diff)
        }) {
            Ok(()) => {
                if let Some(mut p) = world.get_mut::<ReflectionProbe>(probe)
                    && (p.baked != files.specular || p.baked_diffuse != files.diffuse)
                {
                    p.baked = files.specular.clone();
                    p.baked_diffuse = files.diffuse.clone();
                    changed = true;
                }
                // Already loaded (baked before): read the new files.
                let server = world.resource::<AssetServer>();
                server.reload(files.specular.clone());
                server.reload(files.diffuse.clone());
                let ms = started.elapsed().as_secs_f32() * 1000.0;
                lines.push(format!("{} ({:.1} s)", files.specular, ms / 1000.0));
                ProbeBake::Done { files, milliseconds: ms, unsettled }
            }
            Err(e) => {
                lines.push(format!("{}: {e}", crate::ops::entity_label(world, probe)));
                ProbeBake::Failed(e)
            }
        };
        world.resource_mut::<ProbeBakes>().states.insert(probe, state);
    }
    if changed {
        crate::history::commit(world, "Bake Lighting");
    }
    set_status(world, format!("Reflection probes baked: {}", lines.join(", ")));
}

fn write_file(assets: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let path = assets.join(rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, bytes).map_err(|e| format!("can't write assets/{rel}: {e}"))
}

// ---------------------------------------------------------------------------
// Scene view
// ---------------------------------------------------------------------------

/// Unity's probe gizmo: the box (yellow when selected) and the capture point.
fn draw_probe_gizmos(
    mut gizmos: Gizmos<EditorGizmos>,
    state: Res<EditorState>,
    selection: Res<Selection>,
    probes: Query<(Entity, &GlobalTransform, &ReflectionProbe), Without<EditorOnly>>,
) {
    if !state.show_helpers || state.hidden {
        return;
    }
    for (e, gt, probe) in &probes {
        let selected = selection.contains(e);
        let color = if selected { Color::srgb(1.0, 0.85, 0.3) } else { Color::srgba(0.6, 0.8, 1.0, 0.35) };
        let local = Transform::from_translation(probe.offset).with_scale(probe.size.abs().max(Vec3::splat(1e-3)));
        gizmos.cube(gt.mul_transform(local).compute_transform(), color);
        if selected && probe.blend_distance > 0.0 {
            // Where it is at full strength.
            let inner = (probe.size.abs() - Vec3::splat(2.0 * probe.blend_distance)).max(Vec3::splat(1e-3));
            let local = Transform::from_translation(probe.offset).with_scale(inner);
            gizmos.cube(gt.mul_transform(local).compute_transform(), color.with_alpha(0.35));
        }
        gizmos.sphere(Isometry3d::from_translation(gt.translation()), 0.25, color);
    }
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

fn status_json(world: &mut World) -> Value {
    let env = environment_entity(world);
    let lighting = world.resource::<EnvironmentLighting>();
    let (status, waiting) = match lighting.status() {
        GenerationStatus::Idle => ("idle", Vec::new()),
        GenerationStatus::Waiting(paths) => ("waiting", paths),
        GenerationStatus::Running => ("generating", Vec::new()),
    };
    let maps = lighting.maps.as_ref().map(|m| {
        json!({
            "skybox": m.skybox.is_some(),
            "environment_light": m.light.is_some(),
            "intensity": m.light.as_ref().map(|l| l.intensity),
        })
    });
    let generation = json!({
        "status": status,
        "waiting_for": waiting,
        "generated": lighting.generated,
        "milliseconds": (lighting.last_milliseconds * 10.0).round() / 10.0,
        "error": lighting.error,
        "maps": maps,
    });
    let environment = env.map(|e| {
        json!({
            "entity": entity_ref_json(world, e),
            "value": component_json(world, e, TypeId::of::<Environment>()),
        })
    });
    let sun = env.and_then(|e| world.get::<Environment>(e).map(|env| env.sun.clone()));
    let probe_list: Vec<Value> = probes(world)
        .into_iter()
        .map(|e| {
            let p = world.get::<ReflectionProbe>(e).cloned().unwrap_or_default();
            let state = world.resource::<ProbeBakes>().states.get(&e).cloned();
            let capturing = world.resource::<ProbeCaptures>().is_capturing(e);
            json!({
                "entity": entity_ref_json(world, e),
                "mode": format!("{:?}", p.mode),
                "refresh": format!("{:?}", p.refresh),
                "size": vec3_json(p.size),
                "resolution": p.resolution.pixels(),
                "baked": p.baked,
                "baked_diffuse": p.baked_diffuse,
                "capturing": capturing,
                "bake": state.as_ref().map(|s| match s {
                    ProbeBake::Capturing { files, .. } => json!({"state": "capturing", "file": files.specular, "diffuse_file": files.diffuse}),
                    ProbeBake::Filtering { files, .. } => json!({"state": "filtering", "file": files.specular, "diffuse_file": files.diffuse}),
                    ProbeBake::Done { files, milliseconds, unsettled } => json!({"state": "done", "file": files.specular,
                        "diffuse_file": files.diffuse, "milliseconds": milliseconds.round(), "unsettled": unsettled}),
                    ProbeBake::Failed(e) => json!({"state": "failed", "error": e}),
                }),
            })
        })
        .collect();
    let camera = primary_camera(world);
    let fog = camera.map(|c| {
        json!({
            "camera": entity_ref_json(world, c),
            "note": "Fog is per camera: its CameraEffects (fog, fog_color, fog_start, fog_end, fog_density); set it with editor.set_component",
        })
    });
    let running = world.resource::<ProbeBakes>().running();
    let folder = bake_folder(&world.resource::<EditorState>().scene_name());
    json!({
        "environment": environment,
        "sun": sun,
        "generation": generation,
        "scene_view_skybox": scene_view_skybox(world),
        "probes": probe_list,
        "baking": running,
        "bake_folder": folder,
        "fog": fog,
    })
}

/// `editor.lighting {settings?, regenerate?, scene_view_skybox?}`.
pub fn m_lighting(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if let Some(settings) = p(&params, "settings").cloned() {
        if !settings.is_object() {
            return Err("settings: an object of Environment fields, e.g. {sky: {kind: 'Procedural'}, ambient_source: 'Skybox'}".into());
        }
        let env = ensure_environment(world);
        crate::remote::dispatch(
            world,
            "editor.set_component",
            Some(json!({ "entity": env.to_bits(), "component": "editor_runtime::components::Environment", "value": settings })),
        )
        .map_err(|e| format!("settings: {e}"))?;
    }
    if let Some(on) = p_bool(&params, "scene_view_skybox") {
        set_scene_view_skybox(world, on);
    }
    if p_bool(&params, "regenerate") == Some(true) {
        world.write_message(RegenerateEnvironment);
    }
    Ok(status_json(world))
}

/// `editor.lighting_bake {probes?}`: Generate Lighting.
pub fn m_lighting_bake(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let targets = match p(&params, "probes") {
        Some(Value::Array(list)) => {
            let mut out = Vec::new();
            for v in list.clone() {
                out.push(resolve_entity(world, &v)?);
            }
            Some(out)
        }
        Some(v) => Some(vec![resolve_entity(world, &v.clone())?]),
        None => None,
    };
    let started = start_bake(world, targets)?;
    let folder = bake_folder(&world.resource::<EditorState>().scene_name());
    let list: Vec<Value> = started
        .iter()
        .map(|(e, f)| json!({ "entity": entity_ref_json(world, *e), "file": f.specular, "diffuse_file": f.diffuse }))
        .collect();
    Ok(json!({
        "started": list,
        "folder": folder,
        "note": "The bake runs over the next frames: editor.lighting reports each probe's bake state (capturing, filtering, done, failed) and the sky's generation.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bake_paths_follow_the_scene_and_reuse_a_probes_own_number() {
        assert_eq!(bake_folder("LightingDemo.scn.ron"), "lighting/LightingDemo");
        assert_eq!(bake_folder("Untitled"), "lighting/Untitled");
        assert_eq!(bake_folder("my level.scn.ron"), "lighting/my_level");
        let f = bake_files("lighting/A", 3);
        assert_eq!((f.specular.as_str(), f.diffuse.as_str()), ("lighting/A/probe_3.ktx2", "lighting/A/probe_3_diffuse.ktx2"));
        let none = HashSet::new();
        // A new probe takes the lowest free number.
        let on_disk = ["lighting/A/probe_0.ktx2"];
        let pick = choose_bake_files("lighting/A", "", &none, |p| on_disk.contains(&p));
        assert_eq!(pick, bake_files("lighting/A", 1));
        // A probe baked before keeps its number (its files are overwritten).
        let pick = choose_bake_files("lighting/A", "lighting/A/probe_0.ktx2", &none, |p| on_disk.contains(&p));
        assert_eq!(pick, bake_files("lighting/A", 0));
        // ...unless another probe (a duplicate) has it, or it is another scene's.
        let taken: HashSet<String> = ["lighting/A/probe_0.ktx2".to_string()].into();
        assert_eq!(choose_bake_files("lighting/A", "lighting/A/probe_0.ktx2", &taken, |p| on_disk.contains(&p)), bake_files("lighting/A", 1));
        assert_eq!(choose_bake_files("lighting/A", "lighting/B/probe_0.ktx2", &none, |_| false), bake_files("lighting/A", 0));
    }
}
