//! Node previews of the Shader Graph window (Unity's small preview under a
//! node, toggled from the node's context menu or `editor.shadergraph_preview`).
//! `editor_shaders::graph::preview` writes each one's shader (the graph with
//! that node's output as the color); this module draws every previewed node
//! of the shown graph into one image, a grid of cells seen by one
//! orthographic camera, which the canvas shows under the nodes.
//!
//! Cheap by design: nothing exists until a preview is shown. Shaders and
//! materials are rebuilt only on explicit events: a preview turned on, or
//! the graph changed ([`ShaderGraphChanged`]: an edit, undo, revert, the
//! file changed). The camera renders for a few seconds after such an event
//! (the new shaders compile in the render world, which sends nothing back
//! when they are ready) and, for previews fed by a Time node, while the
//! window draws them: the canvas requests its previews each frame it draws
//! (as the Inspector's asset preview does), so a hidden window renders
//! nothing. A previewed node off the canvas is hidden in the image.

use std::collections::{HashMap, HashSet};

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget, ScalingMode};
use bevy::ecs::message::{MessageCursor, Messages};
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::shader::Shader;
use bevy_egui::egui;
use editor_shaders::docs::SurfaceOptions;
use editor_shaders::graph::{self, preview};
use editor_shaders::{CustomShaderMaterial, ShaderMaterial};

use crate::shadergraph_ops::{GraphDocs, ShaderGraphChanged};

/// Render layer of the previews (the editor camera sees 0..32 only).
pub const NODE_PREVIEW_LAYER: usize = 40;
const COLUMNS: usize = 6;
const ROWS: usize = 4;
/// At most this many previews per graph.
pub const MAX_PREVIEWS: usize = COLUMNS * ROWS;
/// Pixels per cell of the image.
const CELL_PX: u32 = 128;
/// Far from any scene and from the other preview stages.
const ORIGIN: Vec3 = Vec3::new(5000.0, -5000.0, 0.0);
const CLEAR: Color = Color::srgb(0.16, 0.16, 0.18);
/// After an event, how long the camera renders (the new shaders compile, then draw).
const SETTLE_SECONDS: f64 = 3.0;
/// The canvas asks for its previews each frame it draws them: this long
/// without a request (the window hidden or closed) turns the camera off.
const REQUEST_TIMEOUT: f64 = 0.25;

/// One previewed node.
struct Cell {
    node: String,
    /// Its place in the image grid.
    slot: usize,
    subject: Option<Entity>,
    shader: Option<Handle<Shader>>,
    material: Option<Handle<CustomShaderMaterial>>,
    /// The shader's source as last generated (an unchanged one isn't recompiled).
    wgsl: String,
    sphere: bool,
    animated: bool,
    /// Why there is no preview (the node has no output, the graph has a problem).
    error: Option<String>,
}

struct Stage {
    camera: Entity,
    texture: egui::TextureId,
    quad: Handle<Mesh>,
    sphere: Handle<Mesh>,
}

#[derive(Resource, Default)]
pub struct NodePreviews {
    /// The graph the previews are of (the window's).
    rel: Option<String>,
    cells: Vec<Cell>,
    stage: Option<Stage>,
    /// The camera renders until then (real seconds): see [`SETTLE_SECONDS`].
    render_until: f64,
    /// The canvas drew the previews last at this time (real seconds).
    requested_at: f64,
    changes: MessageCursor<ShaderGraphChanged>,
}

/// What the canvas needs of one preview.
#[derive(Clone, Debug)]
pub struct CellView {
    /// Its part of the preview image (0..1).
    pub uv: egui::Rect,
    pub sphere: bool,
    pub animated: bool,
    pub error: Option<String>,
}

/// The previews of `rel`: the image and each previewed node's cell.
pub struct PreviewView {
    pub texture: Option<egui::TextureId>,
    pub cells: HashMap<String, CellView>,
}

fn cell_uv(slot: usize) -> egui::Rect {
    let (col, row) = ((slot % COLUMNS) as f32, (slot / COLUMNS) as f32);
    egui::Rect::from_min_max(
        egui::pos2(col / COLUMNS as f32, row / ROWS as f32),
        egui::pos2((col + 1.0) / COLUMNS as f32, (row + 1.0) / ROWS as f32),
    )
}

/// The middle of a grid cell, in the world.
fn cell_center(slot: usize) -> Vec3 {
    ORIGIN + Vec3::new((slot % COLUMNS) as f32 + 0.5, -((slot / COLUMNS) as f32 + 0.5), 0.0)
}

pub fn view(world: &World, rel: &str) -> PreviewView {
    let Some(p) = world.get_resource::<NodePreviews>().filter(|p| p.rel.as_deref() == Some(rel)) else {
        return PreviewView { texture: None, cells: HashMap::new() };
    };
    let cells = p
        .cells
        .iter()
        .map(|c| (c.node.clone(), CellView { uv: cell_uv(c.slot), sphere: c.sphere, animated: c.animated, error: c.error.clone() }))
        .collect();
    PreviewView { texture: p.stage.as_ref().map(|s| s.texture), cells }
}

/// Show (`on`) or hide the preview of `node` in `rel` (the graph the window
/// shows; previews of another graph are dropped).
pub fn set(world: &mut World, rel: &str, node: &str, on: bool) -> Result<(), String> {
    let graph = world.get_resource::<GraphDocs>().and_then(|d| d.docs.get(rel)).map(|d| d.graph.clone()).ok_or("the graph is not open")?;
    if on && graph.node(node).is_none() {
        return Err(format!("no node '{node}'"));
    }
    if world.get_resource::<NodePreviews>().is_some_and(|p| p.rel.as_deref() != Some(rel)) {
        clear(world);
    }
    let mut p = world.get_resource_or_insert_with(NodePreviews::default);
    p.rel = Some(rel.to_string());
    match (on, p.cells.iter().position(|c| c.node == node)) {
        (true, Some(_)) | (false, None) => Ok(()),
        (false, Some(k)) => {
            let cell = p.cells.remove(k);
            if let Some(e) = cell.subject {
                world.despawn(e);
            }
            Ok(())
        }
        (true, None) => {
            let used: HashSet<usize> = p.cells.iter().map(|c| c.slot).collect();
            let slot = (0..MAX_PREVIEWS).find(|s| !used.contains(s)).ok_or(format!("at most {MAX_PREVIEWS} node previews per graph"))?;
            p.cells.push(Cell {
                node: node.to_string(),
                slot,
                subject: None,
                shader: None,
                material: None,
                wgsl: String::new(),
                sphere: false,
                animated: false,
                error: None,
            });
            let k = p.cells.len() - 1;
            build(world, rel, &[k]);
            Ok(())
        }
    }
}

/// Drop every preview (the window shows another graph).
pub fn clear(world: &mut World) {
    let Some(mut p) = world.get_resource_mut::<NodePreviews>() else { return };
    let subjects: Vec<Entity> = p.cells.drain(..).filter_map(|c| c.subject).collect();
    p.rel = None;
    for e in subjects {
        world.despawn(e);
    }
}

/// The canvas draws the previews of `rel` this frame; `visible` are the
/// previewed nodes on screen (the others are hidden in the image).
pub fn request(world: &mut World, rel: &str, visible: &HashSet<String>) {
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let Some(mut p) = world.get_resource_mut::<NodePreviews>().filter(|p| p.rel.as_deref() == Some(rel)) else { return };
    p.requested_at = now;
    let wanted: Vec<(Entity, Visibility)> = p
        .cells
        .iter()
        .filter_map(|c| Some((c.subject?, if visible.contains(&c.node) { Visibility::Visible } else { Visibility::Hidden })))
        .collect();
    for (e, v) in wanted {
        if let Some(mut current) = world.get_mut::<Visibility>(e)
            && *current != v
        {
            *current = v;
        }
    }
}

/// The preview image and its camera (made on first use).
fn ensure_stage(world: &mut World) {
    if world.get_resource::<NodePreviews>().is_some_and(|p| p.stage.is_some()) {
        return;
    }
    let size = UVec2::new(CELL_PX * COLUMNS as u32, CELL_PX * ROWS as u32);
    let image = world.resource_mut::<Assets<Image>>().add(Image::new_target_texture(size.x, size.y, TextureFormat::Rgba8UnormSrgb, None));
    let texture = world.resource_mut::<bevy_egui::EguiUserTextures>().add_image(bevy_egui::EguiTextureHandle::Strong(image.clone()));
    let middle = ORIGIN + Vec3::new(COLUMNS as f32 / 2.0, -(ROWS as f32) / 2.0, 0.0);
    let camera = world
        .spawn((
            Name::new("Shader Graph Node Previews Camera"),
            editor_runtime::EditorView,
            Camera3d::default(),
            Camera { order: -22, is_active: false, clear_color: ClearColorConfig::Custom(CLEAR), ..default() },
            RenderTarget::Image(image.into()),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::Fixed { width: COLUMNS as f32, height: ROWS as f32 },
                ..OrthographicProjection::default_3d()
            }),
            Transform::from_translation(middle + Vec3::Z * 10.0).looking_at(middle, Vec3::Y),
            RenderLayers::layer(NODE_PREVIEW_LAYER),
        ))
        .id();
    let quad = world.resource_mut::<Assets<Mesh>>().add(Rectangle::new(0.92, 0.92));
    let sphere = world.resource_mut::<Assets<Mesh>>().add(Sphere::new(0.44));
    world.get_resource_or_insert_with(NodePreviews::default).stage = Some(Stage { camera, texture, quad, sphere });
}

/// (Re)build the shaders, materials and objects of cells `which` from the
/// graph as edited; the camera renders while they compile.
fn build(world: &mut World, rel: &str, which: &[usize]) {
    let Some(graph) = world.get_resource::<GraphDocs>().and_then(|d| d.docs.get(rel)).map(|d| d.graph.clone()) else { return };
    ensure_stage(world);
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    // Every preview shows the properties' defaults, as the Main Preview does.
    let mut sm = ShaderMaterial::default();
    graph::apply_defaults(&graph, &mut sm);
    let surface = SurfaceOptions { transparent: false, unlit: true, double_sided: true, alpha_clip: false };
    for &k in which {
        let Some((node, slot, old_wgsl, shader, material, subject)) = world.get_resource::<NodePreviews>().and_then(|p| p.cells.get(k)).map(|c| {
            (c.node.clone(), c.slot, c.wgsl.clone(), c.shader.clone(), c.material.clone(), c.subject)
        }) else {
            continue;
        };
        let source = format!("shadergraph_preview/{rel}/{node}.wgsl");
        let made = match preview::generate_preview(&graph, &node, &source) {
            Ok(made) => made,
            Err(err) => {
                if let Some(e) = subject {
                    world.despawn(e);
                }
                if let Some(c) = world.resource_mut::<NodePreviews>().cells.get_mut(k) {
                    c.error = Some(err.message);
                    c.subject = None;
                }
                continue;
            }
        };
        // The shader: new, or its source replaced (Bevy recompiles what uses it).
        let shader = match shader {
            Some(h) => {
                if made.wgsl != old_wgsl {
                    let _ = world.resource_mut::<Assets<Shader>>().insert(h.id(), Shader::from_wgsl(made.wgsl.clone(), source));
                }
                h
            }
            None => world.resource_mut::<Assets<Shader>>().add(Shader::from_wgsl(made.wgsl.clone(), source)),
        };
        let built = editor_shaders::material_with_shader(&sm, shader.clone(), surface, world.resource::<AssetServer>());
        let material = match material {
            Some(h) => {
                let _ = world.resource_mut::<Assets<CustomShaderMaterial>>().insert(h.id(), built);
                h
            }
            None => world.resource_mut::<Assets<CustomShaderMaterial>>().add(built),
        };
        let Some(mesh) = world.resource::<NodePreviews>().stage.as_ref().map(|s| if made.sphere { s.sphere.clone() } else { s.quad.clone() }) else {
            continue;
        };
        let subject = match subject.filter(|e| world.get_entity(*e).is_ok()) {
            Some(e) => {
                world.entity_mut(e).insert((Mesh3d(mesh), MeshMaterial3d(material.clone())));
                e
            }
            None => world
                .spawn((
                    Name::new(format!("Shader Graph Preview {node}")),
                    editor_runtime::EditorView,
                    Mesh3d(mesh),
                    MeshMaterial3d(material.clone()),
                    Transform::from_translation(cell_center(slot)),
                    Visibility::Visible,
                    RenderLayers::layer(NODE_PREVIEW_LAYER),
                    NotShadowCaster,
                ))
                .id(),
        };
        let mut p = world.resource_mut::<NodePreviews>();
        p.render_until = now + SETTLE_SECONDS;
        if let Some(c) = p.cells.get_mut(k) {
            c.wgsl = made.wgsl;
            c.shader = Some(shader);
            c.material = Some(material);
            c.subject = Some(subject);
            c.sphere = made.sphere;
            c.animated = made.animated;
            c.error = None;
        }
    }
}

/// EditorUpdate: rebuild the previews of a graph that changed, and keep the
/// camera on only while something has to be drawn.
pub fn update_node_previews(world: &mut World) {
    if !world.contains_resource::<NodePreviews>() {
        return;
    }
    // Graphs that changed since the last frame (explicit edit events).
    let changed: Vec<String> = world.resource_scope(|world, mut p: Mut<NodePreviews>| {
        let Some(messages) = world.get_resource::<Messages<ShaderGraphChanged>>() else { return Vec::new() };
        p.changes.read(messages).map(|m| m.rel.clone()).collect()
    });
    let rel = world.resource::<NodePreviews>().rel.clone();
    if let Some(rel) = rel.filter(|r| changed.contains(r)) {
        // Previews of deleted nodes go; the others are rebuilt.
        let graph = world.get_resource::<GraphDocs>().and_then(|d| d.docs.get(&rel)).map(|d| d.graph.clone());
        let gone: Vec<String> = world
            .resource::<NodePreviews>()
            .cells
            .iter()
            .filter(|c| graph.as_ref().is_none_or(|g| g.node(&c.node).is_none()))
            .map(|c| c.node.clone())
            .collect();
        for node in gone {
            let _ = set(world, &rel, &node, false);
        }
        let all: Vec<usize> = (0..world.resource::<NodePreviews>().cells.len()).collect();
        build(world, &rel, &all);
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let p = world.resource::<NodePreviews>();
    let drawn = now - p.requested_at < REQUEST_TIMEOUT;
    let animated = p.cells.iter().any(|c| c.animated && c.subject.is_some());
    let active = drawn && !p.cells.is_empty() && (now < p.render_until || animated);
    let Some(camera) = p.stage.as_ref().map(|s| s.camera) else { return };
    if let Some(mut cam) = world.get_mut::<Camera>(camera)
        && cam.is_active != active
    {
        cam.is_active = active;
    }
}

/// The previews as `editor.shadergraph_info` / `shadergraph_preview` show them.
pub fn status_json(world: &World, rel: &str) -> serde_json::Value {
    let v = view(world, rel);
    let mut rows: Vec<(String, CellView)> = v.cells.into_iter().collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    serde_json::Value::Array(
        rows.into_iter()
            .map(|(node, c)| serde_json::json!({ "node": node, "sphere": c.sphere, "animated": c.animated, "error": c.error }))
            .collect(),
    )
}
