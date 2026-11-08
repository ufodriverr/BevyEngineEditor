//! NavMesh in the editor (Unity's AI Navigation window and NavMeshSurface
//! Inspector): bake a surface on a worker thread, save its `.navmesh` file,
//! draw the baked mesh in the Scene view as a blue overlay, draw selected
//! agents' paths while playing, and the `editor.navmesh_*` API.
//!
//! The data types and the bake itself are in `editor_runtime::navmesh`
//! (built games load the files); this module only drives them.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use bevy::camera::visibility::RenderLayers;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::navmesh::bake::{self, BakeStats};
use editor_runtime::navmesh::collect::{self, Collected};
use editor_runtime::navmesh::{NAVMESH_EXTENSION, NavAgentState, NavMeshAgent, NavMeshData, NavMeshSurface, NavMeshes};
use editor_runtime::{EditorView, SimulationState};
use serde_json::{Value, json};

use crate::helpers::{EDITOR_LAYER, EditorGizmos};
use crate::remote::{entity_ref_json, json_vec3, p, p_bool, resolve_entity, vec3_json};
use crate::state::{Selection, set_status};

type BakeResult = Result<(NavMeshData, BakeStats), String>;

/// What a bake collected, for its report.
#[derive(Clone, Copy, Debug, Default)]
pub struct Gathered {
    pub objects: usize,
    pub moving: usize,
    pub not_loaded: usize,
}

/// A finished bake.
#[derive(Clone, Debug)]
pub struct BakeReport {
    /// The saved file, relative to assets.
    pub file: String,
    pub stats: BakeStats,
    pub gathered: Gathered,
}

/// Where a surface's bake is (one explicit state per surface).
#[derive(Clone, Debug)]
pub enum BakeState {
    Baking { started: Instant },
    Done(BakeReport),
    Failed(String),
}

struct BakeJob {
    surface: Entity,
    gathered: Gathered,
    /// Filled by the worker thread when it is done.
    result: Arc<Mutex<Option<BakeResult>>>,
}

/// The overlay of one surface's mesh.
struct Overlay {
    fill: Entity,
    edges: Entity,
    edge_lines: Handle<GizmoAsset>,
}

#[derive(Resource, Default)]
pub struct NavMeshEditor {
    /// Window > AI > Show NavMesh: every baked mesh is drawn (else only the
    /// selected surface's).
    pub show: bool,
    pub states: HashMap<Entity, BakeState>,
    jobs: Vec<BakeJob>,
    overlays: HashMap<Entity, Overlay>,
    /// (fill material, an empty gizmo for hidden edges).
    look: Option<(Handle<StandardMaterial>, Handle<GizmoAsset>)>,
}

pub fn build(app: &mut App) {
    app.init_resource::<NavMeshEditor>().add_systems(
        crate::game_screen::EditorUpdate,
        (
            poll_bake_jobs.run_if(bakes_running),
            update_overlays,
            draw_agent_paths.run_if(not(in_state(SimulationState::Editing))),
        ),
    );
}

fn bakes_running(ed: Option<Res<NavMeshEditor>>) -> bool {
    ed.is_some_and(|ed| !ed.jobs.is_empty())
}

fn surfaces(world: &mut World) -> Vec<Entity> {
    let mut q = world.query_filtered::<Entity, (With<NavMeshSurface>, Without<editor_runtime::EditorOnly>)>();
    let mut out: Vec<Entity> = q.iter(world).collect();
    out.sort_by_key(|e| e.index());
    out
}

/// `<scene folder>/<scene>.navmesh` (or `NavMesh.navmesh` for an unsaved
/// scene); with another surface already using that name, `<scene>-<surface name>.navmesh`.
fn default_data_path(world: &mut World, surface: Entity) -> Result<String, String> {
    let assets = crate::project_ops::assets_dir(world)?;
    let scene = world.resource::<crate::state::EditorState>().scene_path.clone();
    let base = scene
        .as_ref()
        .and_then(|p| p.strip_prefix(&assets).ok())
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .map(|rel| rel.trim_end_matches(".scn.ron").trim_end_matches(".ron").to_string())
        .unwrap_or_else(|| "NavMesh".to_string());
    let file = format!("{base}.{NAVMESH_EXTENSION}");
    let mut q = world.query::<(Entity, &NavMeshSurface)>();
    let taken = q.iter(world).any(|(e, s)| e != surface && s.data.trim().replace('\\', "/") == file);
    if !taken {
        return Ok(file);
    }
    let name: String = world
        .get::<Name>(surface)
        .map(|n| n.as_str().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect())
        .unwrap_or_else(|| format!("{}", surface.index()));
    Ok(format!("{base}-{name}.{NAVMESH_EXTENSION}"))
}

/// What a bake of `surface` needs, or why it can't run.
fn prepare(world: &mut World, surface: Entity) -> Result<(Collected, editor_runtime::navmesh::NavMeshBuildSettings), String> {
    if crate::playmode::sim_state(world) != SimulationState::Editing {
        return Err("stop Play mode to bake a NavMesh".into());
    }
    crate::project_ops::assets_dir(world)?;
    let settings = world
        .get::<NavMeshSurface>(surface)
        .ok_or_else(|| format!("{} has no NavMeshSurface", crate::ops::entity_label(world, surface)))?
        .build_settings();
    settings.validate()?;
    let collected = collect::collect_geometry(world, surface)?;
    if collected.input.triangles.is_empty() {
        let mut why = "no meshes to bake".to_string();
        if collected.moving > 0 {
            why += &format!(" ({} moving objects left out: dynamic bodies, characters, agents)", collected.moving);
        }
        if collected.not_loaded > 0 {
            why += &format!(" ({} meshes still loading: try again)", collected.not_loaded);
        }
        return Err(why);
    }
    Ok((collected, settings))
}

fn gathered(c: &Collected) -> Gathered {
    Gathered { objects: c.objects, moving: c.moving, not_loaded: c.not_loaded }
}

/// Start baking `surface` on a worker thread (the Inspector's Bake button).
pub fn start_bake(world: &mut World, surface: Entity) -> Result<(), String> {
    if world.resource::<NavMeshEditor>().jobs.iter().any(|j| j.surface == surface) {
        return Err("this NavMesh is already baking".into());
    }
    let (collected, settings) = prepare(world, surface)?;
    let gathered = gathered(&collected);
    let input = collected.input;
    let slot: Arc<Mutex<Option<BakeResult>>> = Arc::new(Mutex::new(None));
    let out = slot.clone();
    std::thread::Builder::new()
        .name("navmesh-bake".into())
        .spawn(move || {
            let result = bake::bake(&input, &settings);
            if let Ok(mut s) = out.lock() {
                *s = Some(result);
            }
        })
        .map_err(|e| format!("could not start the bake: {e}"))?;
    let mut ed = world.resource_mut::<NavMeshEditor>();
    ed.jobs.push(BakeJob { surface, gathered, result: slot });
    ed.states.insert(surface, BakeState::Baking { started: Instant::now() });
    Ok(())
}

/// Bake `surface` now, on this thread (the API: it returns the result).
pub fn bake_now(world: &mut World, surface: Entity) -> Result<BakeReport, String> {
    let (collected, settings) = prepare(world, surface)?;
    let gathered = gathered(&collected);
    let result = bake::bake(&collected.input, &settings);
    finish(world, surface, result, gathered)
}

/// Save a finished bake and load it; its state and the status line say how it went.
fn finish(world: &mut World, surface: Entity, result: BakeResult, gathered: Gathered) -> Result<BakeReport, String> {
    let outcome = save_bake(world, surface, result, gathered);
    let label = crate::ops::entity_label(world, surface);
    let state = match &outcome {
        Ok(r) => {
            set_status(
                world,
                format!(
                    "NavMesh baked for {label}: {} polygons, {} regions in {:.0} ms ({})",
                    r.stats.polygons, r.stats.regions, r.stats.milliseconds, r.file
                ),
            );
            BakeState::Done(r.clone())
        }
        Err(e) => {
            set_status(world, format!("NavMesh bake failed for {label}: {e}"));
            BakeState::Failed(e.clone())
        }
    };
    world.resource_mut::<NavMeshEditor>().states.insert(surface, state);
    outcome
}

fn save_bake(world: &mut World, surface: Entity, result: BakeResult, gathered: Gathered) -> Result<BakeReport, String> {
    let (data, stats) = result?;
    let current = world
        .get::<NavMeshSurface>(surface)
        .map(|s| s.data.trim().replace('\\', "/"))
        .ok_or("the NavMeshSurface was removed while it baked")?;
    let file = if current.is_empty() { default_data_path(world, surface)? } else { current.clone() };
    let assets = crate::project_ops::assets_dir(world)?;
    data.save(&assets.join(&file))?;
    // Loaded first: the surface's changed `data` then finds it in place.
    world.resource_mut::<NavMeshes>().insert(surface, file.clone(), Arc::new(data));
    if current != file {
        if let Some(mut s) = world.get_mut::<NavMeshSurface>(surface) {
            s.data = file.clone();
        }
        crate::history::commit(world, "Bake NavMesh");
    }
    Ok(BakeReport { file, stats, gathered })
}

/// Unity's Clear: the surface forgets its mesh (the file stays in assets).
pub fn clear(world: &mut World, surface: Entity) {
    world.resource_mut::<NavMeshEditor>().states.remove(&surface);
    if world.resource::<NavMeshes>().get(surface).is_some() {
        world.resource_mut::<NavMeshes>().remove(surface);
    }
    let has_file = world.get::<NavMeshSurface>(surface).is_some_and(|s| !s.data.trim().is_empty());
    if has_file {
        if let Some(mut s) = world.get_mut::<NavMeshSurface>(surface) {
            s.data.clear();
        }
        crate::history::commit(world, "Clear NavMesh");
    }
}

/// Bakes whose worker thread is done: save and load them.
pub fn poll_bake_jobs(world: &mut World) {
    // A worker thread sends no ECS event, so its result slot is checked each
    // frame, and only while a bake runs (`bakes_running`).
    let finished: Vec<(Entity, Gathered, BakeResult)> = {
        let mut ed = world.resource_mut::<NavMeshEditor>();
        let mut done = Vec::new();
        let mut i = 0;
        while i < ed.jobs.len() {
            let taken = ed.jobs[i].result.lock().ok().and_then(|mut s| s.take());
            match taken {
                Some(r) => {
                    let job = ed.jobs.remove(i);
                    done.push((job.surface, job.gathered, r));
                }
                None => i += 1,
            }
        }
        done
    };
    for (surface, gathered, result) in finished {
        // The error is on the status line and in the surface's state.
        let _ = finish(world, surface, result, gathered);
    }
}

// ---------------------------------------------------------------------------
// Scene view: the baked mesh and the agents' paths
// ---------------------------------------------------------------------------

/// Unity's NavMesh blue.
const FILL_COLOR: Color = Color::srgba(0.25, 0.6, 1.0, 0.35);
const EDGE_COLOR: Color = Color::srgba(0.1, 0.35, 0.95, 0.9);
const PATH_COLOR: Color = Color::srgb(1.0, 0.85, 0.2);
/// The overlay floats this far above the mesh so it doesn't flicker with the floor.
const LIFT: f32 = 0.03;

fn overlay_meshes(data: &NavMeshData) -> (Mesh, GizmoAsset) {
    use bevy::asset::RenderAssetUsages;
    use bevy::mesh::PrimitiveTopology;
    let lift = Vec3::Y * LIFT;
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut edges = GizmoAsset::new();
    for poly in 0..data.polygons.len() {
        let pts: Vec<Vec3> = data.points(poly).into_iter().map(|p| p + lift).collect();
        for k in 1..pts.len().saturating_sub(1) {
            positions.extend([pts[0].to_array(), pts[k].to_array(), pts[k + 1].to_array()]);
        }
        for k in 0..pts.len() {
            edges.line(pts[k], pts[(k + 1) % pts.len()], EDGE_COLOR);
        }
    }
    let normals = vec![[0.0f32, 1.0, 0.0]; positions.len()];
    let fill = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    (fill, edges)
}

/// Rebuild the overlays when a mesh was baked, loaded or dropped; show them
/// for the selected surface or all (Show NavMesh) when either changes.
#[allow(clippy::too_many_arguments)]
fn update_overlays(
    mut commands: Commands,
    navmeshes: Res<NavMeshes>,
    selection: Res<Selection>,
    mut ed: ResMut<NavMeshEditor>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut gizmo_assets: ResMut<Assets<GizmoAsset>>,
    mut fills: Query<&mut Visibility>,
    mut edge_gizmos: Query<&mut Gizmo>,
) {
    let rebuilt = navmeshes.is_changed();
    if !rebuilt && !selection.is_changed() && !ed.is_changed() {
        return;
    }
    if ed.look.is_none() {
        let fill = materials.add(StandardMaterial {
            base_color: FILL_COLOR,
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            double_sided: true,
            ..default()
        });
        ed.look = Some((fill, gizmo_assets.add(GizmoAsset::new())));
    }
    let Some((fill_material, empty)) = ed.look.clone() else { return };
    let shown = |ed: &NavMeshEditor, surface: Entity| ed.show || selection.entities.contains(&surface);
    if rebuilt {
        let old: Vec<Overlay> = ed.overlays.drain().map(|(_, o)| o).collect();
        for o in old {
            commands.entity(o.fill).try_despawn();
            commands.entity(o.edges).try_despawn();
        }
        for m in &navmeshes.meshes {
            let visible = shown(&ed, m.surface);
            let (fill, lines) = overlay_meshes(&m.data);
            let edge_lines = gizmo_assets.add(lines);
            let fill = commands
                .spawn((
                    Name::new("NavMesh Overlay"),
                    EditorView,
                    Mesh3d(meshes.add(fill)),
                    MeshMaterial3d(fill_material.clone()),
                    Transform::default(),
                    if visible { Visibility::Visible } else { Visibility::Hidden },
                    RenderLayers::layer(EDITOR_LAYER),
                    bevy::light::NotShadowCaster,
                ))
                .id();
            let edges = commands
                .spawn((
                    Name::new("NavMesh Overlay Edges"),
                    EditorView,
                    // Retained gizmos ignore Visibility: hidden = the empty asset.
                    Gizmo {
                        handle: if visible { edge_lines.clone() } else { empty.clone() },
                        line_config: GizmoLineConfig { width: 1.5, ..default() },
                        depth_bias: -0.001,
                    },
                    Transform::default(),
                    RenderLayers::layer(EDITOR_LAYER),
                ))
                .id();
            ed.overlays.insert(m.surface, Overlay { fill, edges, edge_lines });
        }
        return;
    }
    for (surface, o) in ed.overlays.iter() {
        let visible = shown(&ed, *surface);
        if let Ok(mut v) = fills.get_mut(o.fill) {
            *v = if visible { Visibility::Visible } else { Visibility::Hidden };
        }
        if let Ok(mut g) = edge_gizmos.get_mut(o.edges) {
            g.handle = if visible { o.edge_lines.clone() } else { empty.clone() };
        }
    }
}

/// While playing: the selected agents' paths (corners and destination).
fn draw_agent_paths(selection: Res<Selection>, agents: Query<&NavAgentState, With<NavMeshAgent>>, mut gizmos: Gizmos<EditorGizmos>) {
    for e in &selection.entities {
        let Ok(state) = agents.get(*e) else { continue };
        if !state.has_path() || state.path.len() < 2 {
            continue;
        }
        let lift = Vec3::Y * 0.08;
        gizmos.linestrip(state.path.iter().map(|p| *p + lift), PATH_COLOR);
        for p in &state.path {
            gizmos.line(*p + lift - Vec3::X * 0.1, *p + lift + Vec3::X * 0.1, PATH_COLOR);
            gizmos.line(*p + lift - Vec3::Z * 0.1, *p + lift + Vec3::Z * 0.1, PATH_COLOR);
        }
    }
}

// ---------------------------------------------------------------------------
// UI: the NavMeshSurface Inspector card, Window > AI
// ---------------------------------------------------------------------------

/// Bake / Clear and what the last bake made, at the top of a
/// NavMeshSurface's Inspector card (its settings follow as fields).
pub fn surface_card(ui: &mut egui::Ui, world: &mut World, surface: Entity) {
    let state = world.resource::<NavMeshEditor>().states.get(&surface).cloned();
    let loaded = world.resource::<NavMeshes>().get(surface).map(|m| (m.path.clone(), m.data.polygons.len(), m.data.region_count()));
    let baking = matches!(state, Some(BakeState::Baking { .. }));
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!baking, egui::Button::new("Bake"))
            .on_hover_text("Build the NavMesh from the scene's meshes or colliders (Unity's Bake); saved to the Data file")
            .clicked()
            && let Err(e) = start_bake(world, surface)
        {
            world.resource_mut::<NavMeshEditor>().states.insert(surface, BakeState::Failed(e.clone()));
            set_status(world, format!("NavMesh bake: {e}"));
        }
        if ui
            .add_enabled(!baking && (loaded.is_some() || state.is_some()), egui::Button::new("Clear"))
            .on_hover_text("Forget the baked NavMesh (the file stays in the assets)")
            .clicked()
        {
            clear(world, surface);
        }
        let mut show = world.resource::<NavMeshEditor>().show;
        if ui.checkbox(&mut show, "Show all").on_hover_text("Draw every baked NavMesh, not only the selected one's").changed() {
            world.resource_mut::<NavMeshEditor>().show = show;
        }
    });
    match &state {
        Some(BakeState::Baking { started }) => {
            ui.label(format!("Baking... {:.1} s", started.elapsed().as_secs_f32()));
            // The worker thread sends nothing to egui: keep the timer moving.
            ui.ctx().request_repaint();
        }
        Some(BakeState::Done(r)) => {
            ui.weak(format!(
                "{} polygons, {} regions, {} objects, {:.0} ms",
                r.stats.polygons, r.stats.regions, r.gathered.objects, r.stats.milliseconds
            ));
            if r.gathered.moving > 0 {
                ui.weak(format!("{} moving objects left out (dynamic bodies, characters, agents)", r.gathered.moving));
            }
            if r.gathered.not_loaded > 0 {
                ui.weak(format!("{} meshes were still loading: bake again", r.gathered.not_loaded));
            }
        }
        Some(BakeState::Failed(e)) => {
            ui.colored_label(egui::Color32::from_rgb(230, 120, 100), e);
        }
        None => match &loaded {
            Some((path, polygons, regions)) => {
                ui.weak(format!("{polygons} polygons, {regions} regions ({path})"));
            }
            None => {
                ui.weak("Not baked yet.");
            }
        },
    }
}

/// Window > AI: Show NavMesh, Bake All.
pub fn ai_menu(ui: &mut egui::Ui, world: &mut World) {
    ui.menu_button("AI", |ui| {
        let mut show = world.resource::<NavMeshEditor>().show;
        if ui.checkbox(&mut show, "Show NavMesh").on_hover_text("Draw every baked NavMesh in the Scene view").changed() {
            world.resource_mut::<NavMeshEditor>().show = show;
        }
        if ui.button("Bake All NavMeshes").on_hover_text("Bake every NavMeshSurface in the scene").clicked() {
            let all = surfaces(world);
            if all.is_empty() {
                set_status(world, "No NavMeshSurface in the scene: GameObject > AI > NavMesh Surface makes one");
            }
            for s in all {
                if let Err(e) = start_bake(world, s) {
                    world.resource_mut::<NavMeshEditor>().states.insert(s, BakeState::Failed(e.clone()));
                    set_status(world, format!("NavMesh bake: {e}"));
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

fn report_json(world: &World, surface: Entity, r: &BakeReport) -> Value {
    let area = world.resource::<NavMeshes>().get(surface).map_or(0.0, |m| m.data.area());
    json!({
        "entity": entity_ref_json(world, surface),
        "file": r.file,
        "polygons": r.stats.polygons,
        "vertices": r.stats.vertices,
        "regions": r.stats.regions,
        "walkable_cells": r.stats.cells,
        "area": (area * 100.0).round() / 100.0,
        "triangles": r.stats.triangles,
        "objects": r.gathered.objects,
        "moving_left_out": r.gathered.moving,
        "meshes_loading": r.gathered.not_loaded,
        "grid": [r.stats.grid_width, r.stats.grid_depth],
        "milliseconds": (r.stats.milliseconds * 10.0).round() / 10.0,
    })
}

/// `editor.navmesh_bake {entity?}`: bake one surface, or all.
pub fn m_navmesh_bake(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let targets = match p(&params, "entity") {
        Some(v) => {
            let e = resolve_entity(world, &v.clone())?;
            if world.get::<NavMeshSurface>(e).is_none() {
                return Err(format!("{} has no NavMeshSurface", crate::ops::entity_label(world, e)));
            }
            vec![e]
        }
        None => surfaces(world),
    };
    if targets.is_empty() {
        return Err("no NavMeshSurface in the scene: add one (editor.spawn {kind: \"navmesh_surface\"}, GameObject > AI > NavMesh Surface, or editor.add_component NavMeshSurface)".into());
    }
    let mut baked = Vec::new();
    for s in targets {
        let label = crate::ops::entity_label(world, s);
        let report = bake_now(world, s).map_err(|e| format!("{label}: {e}"))?;
        baked.push(report_json(world, s, &report));
    }
    Ok(json!({ "baked": baked }))
}

/// A point parameter: [x, y, z], or an object (its position).
fn point_param(world: &mut World, params: &Option<Value>, key: &str) -> Result<Vec3, String> {
    let v = p(params, key).ok_or_else(|| format!("'{key}' is required: [x, y, z] or an object"))?.clone();
    if v.is_array() {
        return json_vec3(&v);
    }
    let e = resolve_entity(world, &v)?;
    world.get::<GlobalTransform>(e).map(|g| g.translation()).ok_or_else(|| format!("{key}: that object has no transform"))
}

/// `editor.navmesh_path {from, to}`: a path on the loaded meshes.
pub fn m_navmesh_path(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    let from = point_param(world, &params, "from")?;
    let to = point_param(world, &params, "to")?;
    let meshes = world.resource::<NavMeshes>();
    if meshes.is_empty() {
        return Err("no NavMesh is loaded: bake one first (editor.navmesh_bake)".into());
    }
    let near = |p: Vec3| meshes.mesh_near(p).and_then(|m| m.data.nearest_point(p, m.data.query_extent())).map(|hit| hit.point);
    let (start, end) = (near(from), near(to));
    let path = meshes.find_path(from, to);
    let length: f32 = path.as_ref().map_or(0.0, |p| p.windows(2).map(|w| w[0].distance(w[1])).sum());
    Ok(json!({
        "found": path.is_some(),
        "path": path.as_ref().map_or(Vec::new(), |p| p.iter().map(|v| vec3_json(*v)).collect::<Vec<_>>()),
        "corners": path.as_ref().map_or(0, |p| p.len()),
        "length": (length * 1000.0).round() / 1000.0,
        "from_on_mesh": start.map(vec3_json),
        "to_on_mesh": end.map(vec3_json),
    }))
}

/// `editor.navmesh_info {show?, point?}`: the surfaces, their meshes and the agents.
pub fn m_navmesh_info(world: &mut World, params: Option<Value>) -> Result<Value, String> {
    if let Some(show) = p_bool(&params, "show") {
        world.resource_mut::<NavMeshEditor>().show = show;
    }
    let point = match p(&params, "point") {
        Some(_) => Some(point_param(world, &params, "point")?),
        None => None,
    };
    let mut out_surfaces = Vec::new();
    for s in surfaces(world) {
        let Some(surface) = world.get::<NavMeshSurface>(s).cloned() else { continue };
        let loaded = world.resource::<NavMeshes>().get(s).cloned();
        let state = match world.resource::<NavMeshEditor>().states.get(&s) {
            Some(BakeState::Baking { .. }) => json!("baking"),
            Some(BakeState::Done(_)) => json!("baked"),
            Some(BakeState::Failed(e)) => json!({ "failed": e }),
            None => Value::Null,
        };
        out_surfaces.push(json!({
            "entity": entity_ref_json(world, s),
            "file": surface.data,
            "loaded": loaded.is_some(),
            "polygons": loaded.as_ref().map_or(0, |m| m.data.polygons.len()),
            "vertices": loaded.as_ref().map_or(0, |m| m.data.vertices.len()),
            "regions": loaded.as_ref().map_or(0, |m| m.data.region_count()),
            "area": loaded.as_ref().map_or(0.0, |m| (m.data.area() * 100.0).round() / 100.0),
            "bounds": loaded.as_ref().map(|m| json!([vec3_json(m.data.bounds_min), vec3_json(m.data.bounds_max)])),
            "settings": {
                "agent_radius": surface.agent_radius,
                "agent_height": surface.agent_height,
                "max_slope": surface.max_slope,
                "step_height": surface.step_height,
                "cell_size": surface.cell_size,
                "cell_height": surface.cell_height,
                "min_region_area": surface.min_region_area,
                "collect": format!("{:?}", surface.collect),
                "use_geometry": format!("{:?}", surface.use_geometry),
                "include_layers": surface.include_layers,
            },
            "state": state,
        }));
    }
    let mut q = world.query_filtered::<(Entity, Option<&NavAgentState>), With<NavMeshAgent>>();
    let agent_rows: Vec<(Entity, Option<NavAgentState>)> = q.iter(world).map(|(e, s)| (e, s.cloned())).collect();
    let agents: Vec<Value> = agent_rows
        .into_iter()
        .map(|(e, s)| {
            json!({
                "entity": entity_ref_json(world, e),
                "status": s.as_ref().map_or("Idle".to_string(), |s| format!("{:?}", s.status)),
                "destination": s.as_ref().and_then(|s| s.destination).map(vec3_json),
                "remaining_distance": s.as_ref().map_or(0.0, |s| (s.remaining_distance * 1000.0).round() / 1000.0),
                "has_path": s.as_ref().is_some_and(|s| s.has_path()),
                "stopped": s.as_ref().is_some_and(|s| s.stopped),
                "path": s.as_ref().map_or(Vec::new(), |s| s.path.iter().map(|v| vec3_json(*v)).collect::<Vec<_>>()),
            })
        })
        .collect();
    let meshes = world.resource::<NavMeshes>();
    let point_json = point.map(|pt| {
        let hit = meshes.mesh_near(pt).and_then(|m| m.data.nearest_point(pt, m.data.query_extent()));
        json!({
            "point": vec3_json(pt),
            "on_mesh": meshes.meshes.iter().any(|m| m.data.is_on_mesh(pt)),
            "nearest": hit.map(|h| vec3_json(h.point)),
        })
    });
    Ok(json!({
        "show": world.resource::<NavMeshEditor>().show,
        "surfaces": out_surfaces,
        "agents": agents,
        "point": point_json,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_runtime::navmesh::NavMeshInput;

    #[test]
    fn the_overlay_has_a_triangle_fan_per_polygon_and_its_edges() {
        let mut input = NavMeshInput::default();
        input.add_quad([Vec3::new(-5.0, 0.0, -5.0), Vec3::new(-5.0, 0.0, 5.0), Vec3::new(5.0, 0.0, 5.0), Vec3::new(5.0, 0.0, -5.0)], true);
        let (data, _) = bake::bake(&input, &Default::default()).unwrap();
        let (fill, _) = overlay_meshes(&data);
        let corners: usize = data.polygons.iter().map(|p| p.vertices.len()).sum();
        let triangles = corners - 2 * data.polygons.len();
        assert_eq!(fill.count_vertices(), triangles * 3);
    }
}
