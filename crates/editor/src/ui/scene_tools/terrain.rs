//! The Terrain tools (Unity's): the Terrain card's tool row in the
//! Inspector (Raise / Lower, Set Height, Smooth, Paint Texture, Settings)
//! with each tool's brush settings, and the brush in the Scene view.
//!
//! In the Scene view the brush circle lies on the ground under the cursor
//! (its rim sampled on the terrain and projected with the camera). A left
//! drag is one stroke: dabs every quarter of the brush radius along the
//! path, the frame's time shared among them (holding still keeps working,
//! a fast drag leaves a thinner trail, as in Unity). Shift lowers with
//! Raise / Lower; Ctrl+click picks the height under the cursor in Set
//! Height. Each stroke is one undo step; the data file is written when the
//! stroke ends (`terrain_ops`).

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::AssetField;
use editor_runtime::terrain::{self, Brush, BrushOp, RESOLUTIONS, Terrain, TerrainChange, TerrainChannels, TerrainStore, TexelRect, brush};

use super::{SceneTool, SceneView};
use crate::terrain_ops::{self, Stroke};
use crate::ui::EditorUiState;
use crate::ui::assets::AssetPayload;

/// Raise / Lower at full opacity: this part of the max height per second.
const RAISE_RATE: f32 = 0.1;
/// Set Height, Smooth and Paint at full opacity: how fast they blend (per second).
const BLEND_RATE: f32 = 6.0;
/// Dabs along a drag are this part of the brush radius apart.
const SPACING: f32 = 0.25;
/// At most this many dabs per frame (a very fast drag with a small brush).
const MAX_DABS: u32 = 64;
/// Points on the drawn brush circle.
const RIM_POINTS: usize = 48;

/// The Terrain card's tools (Unity's tool row).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerrainMode {
    #[default]
    RaiseLower,
    SetHeight,
    Smooth,
    Paint,
    Settings,
}

impl TerrainMode {
    pub const ALL: [TerrainMode; 5] =
        [TerrainMode::RaiseLower, TerrainMode::SetHeight, TerrainMode::Smooth, TerrainMode::Paint, TerrainMode::Settings];

    pub fn label(self) -> &'static str {
        match self {
            TerrainMode::RaiseLower => "Raise / Lower",
            TerrainMode::SetHeight => "Set Height",
            TerrainMode::Smooth => "Smooth",
            TerrainMode::Paint => "Paint Texture",
            TerrainMode::Settings => "Settings",
        }
    }

    fn tip(self) -> &'static str {
        match self {
            TerrainMode::RaiseLower => "Drag on the terrain to raise it; hold Shift to lower it",
            TerrainMode::SetHeight => "Drag to move the ground towards a height; Ctrl+click picks the height under the cursor",
            TerrainMode::Smooth => "Drag to soften bumps and edges",
            TerrainMode::Paint => "Drag to paint the selected texture layer",
            TerrainMode::Settings => "Size, height and heightmap resolution",
        }
    }

    /// Whether the tool paints in the Scene view (Settings does not).
    pub fn brushes(self) -> bool {
        self != TerrainMode::Settings
    }

    fn color(self, lowering: bool) -> egui::Color32 {
        match self {
            TerrainMode::RaiseLower if lowering => egui::Color32::from_rgb(255, 160, 80),
            TerrainMode::RaiseLower => egui::Color32::from_rgb(90, 170, 255),
            TerrainMode::SetHeight => egui::Color32::from_rgb(120, 230, 120),
            TerrainMode::Smooth => egui::Color32::from_rgb(110, 220, 230),
            TerrainMode::Paint => egui::Color32::from_rgb(240, 200, 90),
            TerrainMode::Settings => egui::Color32::GRAY,
        }
    }
}

/// A drag in progress: the stroke, and where the last dab went (terrain space).
struct ActiveStroke {
    stroke: Stroke,
    last: Vec2,
    mode: TerrainMode,
}

/// The tool and brush settings (shared by all terrains, like Unity's).
#[derive(Resource)]
pub struct TerrainTool {
    pub mode: TerrainMode,
    /// Brush diameter in meters (Unity's Brush Size).
    pub size: f32,
    /// 0..1 (Unity's Opacity / Strength).
    pub opacity: f32,
    /// 0 = soft (fades from the center), 1 = hard edge (Unity's brush falloff).
    pub hardness: f32,
    /// Set Height's target, meters above the terrain's origin.
    pub target_height: f32,
    /// Paint Texture's layer.
    pub layer: usize,
    stroke: Option<ActiveStroke>,
}

impl Default for TerrainTool {
    fn default() -> Self {
        TerrainTool { mode: TerrainMode::default(), size: 12.0, opacity: 0.5, hardness: 0.4, target_height: 0.0, layer: 0, stroke: None }
    }
}

/// The Scene view's input while the Terrain tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView, terrain: Entity) -> bool {
    let _ = s;
    if !world.contains_resource::<TerrainTool>() {
        world.init_resource::<TerrainTool>();
    }
    world.resource_scope(|world, mut tool: Mut<TerrainTool>| brush_input(ui, world, &mut tool, view, terrain))
}

fn brush_input(ui: &mut egui::Ui, world: &mut World, tool: &mut TerrainTool, view: &SceneView, e: Entity) -> bool {
    let Some(t) = world.get::<Terrain>(e).cloned() else {
        finish_stroke(world, tool);
        return false;
    };
    // Like Edit Collider's dots (and Unity's Terrain tools): only while the
    // terrain is the selected object; selecting it again brings the brush back.
    if !tool.mode.brushes() || world.resource::<crate::state::Selection>().primary() != Some(e) {
        finish_stroke(world, tool);
        return false;
    }
    let (pressed, down, shift, ctrl, alt) = ui.input(|i| {
        (
            i.pointer.button_pressed(egui::PointerButton::Primary),
            i.pointer.button_down(egui::PointerButton::Primary),
            i.modifiers.shift,
            i.modifiers.ctrl || i.modifiers.command,
            i.modifiers.alt,
        )
    });
    let gt = world.get::<GlobalTransform>(e).copied().unwrap_or_default();
    let place = terrain_ops::Placement::of(world, e);
    let hit: Option<Vec3> = view.pointer_ray.filter(|_| view.pointer_in).and_then(|ray| {
        let store = world.get_resource::<TerrainStore>()?;
        terrain::ray_hit(store, &t, &gt, ray).map(|d| ray.get_point(d))
    });
    let local_hit = hit.map(|p| place.local_xz(p.x, p.z));
    let dt = world.resource::<Time<Real>>().delta_secs().clamp(0.0, 0.1);

    let stroking = tool.stroke.as_ref().is_some_and(|a| a.stroke.terrain == e && a.mode == tool.mode);
    if tool.stroke.is_some() && (!down || !stroking) {
        finish_stroke(world, tool);
    } else if stroking && let Some(p) = local_hit {
        dab_along(world, tool, &t, p, dt, shift);
    } else if tool.stroke.is_none() && pressed && !alt && let Some(p) = local_hit {
        if tool.mode == TerrainMode::SetHeight && ctrl {
            // Ctrl+click: the height under the cursor becomes the target.
            if let Some(data) = world.get_resource::<TerrainStore>().and_then(|s| s.get(&t.data)) {
                tool.target_height = terrain::local_height(&t, data, p);
            }
        } else if tool.mode == TerrainMode::Paint && tool.layer >= t.layers.len() {
            crate::state::set_status(world, "Add a texture layer first (Terrain > Paint Texture: drop an image on the layer list)");
        } else {
            match terrain_ops::begin_stroke(world, e) {
                Ok(stroke) => {
                    tool.stroke = Some(ActiveStroke { stroke, last: p, mode: tool.mode });
                    dab_along(world, tool, &t, p, dt.max(1.0 / 60.0), shift);
                }
                Err(err) => crate::state::set_status(world, format!("Terrain: {err}")),
            }
        }
    }

    if let Some(p) = local_hit {
        draw_brush(ui, world, tool, view, &t, &gt, p, shift);
    }
    tool.stroke.is_some() || (local_hit.is_some() && !alt)
}

/// The dab of the current tool for `dt` seconds of brushing.
fn tool_op(tool: &TerrainTool, t: &Terrain, dt: f32, lowering: bool) -> BrushOp {
    let blend = (tool.opacity * BLEND_RATE * dt).clamp(0.0, 1.0);
    match tool.mode {
        TerrainMode::RaiseLower => {
            let amount = tool.opacity * RAISE_RATE * dt;
            BrushOp::Raise(if lowering { -amount } else { amount })
        }
        TerrainMode::SetHeight => BrushOp::SetHeight { target: tool.target_height / t.max_height.max(1e-4), amount: blend },
        TerrainMode::Smooth | TerrainMode::Settings => BrushOp::Smooth(blend),
        TerrainMode::Paint => BrushOp::Paint { layer: tool.layer, amount: blend },
    }
}

/// Dab from the last dab to `to` (terrain space), spaced along the way,
/// with this frame's time shared among the dabs.
fn dab_along(world: &mut World, tool: &mut TerrainTool, t: &Terrain, to: Vec2, dt: f32, lowering: bool) {
    let Some(mut active) = tool.stroke.take() else { return };
    let radius = (tool.size * 0.5).max(0.05);
    let res = world.get_resource::<TerrainStore>().and_then(|s| s.get(&t.data)).map_or(2, |d| d.resolution());
    let spacing = (radius * SPACING).max(brush::cell_size(t.size, res).min_element() * 0.5);
    let distance = active.last.distance(to);
    let n = if distance < spacing { 1 } else { ((distance / spacing).ceil() as u32).min(MAX_DABS) };
    let op = tool_op(tool, t, dt / n as f32, lowering);
    let mut changed: Option<TexelRect> = None;
    for k in 1..=n {
        let center = if n == 1 { to } else { active.last.lerp(to, k as f32 / n as f32) };
        let b = Brush { center, radius, hardness: tool.hardness };
        if let Some(r) = terrain_ops::dab(world, &mut active.stroke, &b, op) {
            changed = Some(changed.map_or(r, |c| c.union(r)));
        }
    }
    if let Some(rect) = changed {
        let channels = if op.changes_heights() { TerrainChannels::Heights } else { TerrainChannels::Splat };
        terrain_ops::notify(world, &active.stroke.path, TerrainChange::Region { rect, channels });
    }
    active.last = to;
    tool.stroke = Some(active);
}

/// End the stroke in progress (one undo step, the file written).
fn finish_stroke(world: &mut World, tool: &mut TerrainTool) {
    let Some(active) = tool.stroke.take() else { return };
    let label = match active.mode {
        TerrainMode::RaiseLower => "Raise / Lower Terrain",
        TerrainMode::SetHeight => "Set Terrain Height",
        TerrainMode::Smooth => "Smooth Terrain",
        TerrainMode::Paint => "Paint Terrain",
        TerrainMode::Settings => "Terrain",
    };
    if let Err(err) = terrain_ops::end_stroke(world, active.stroke, label) {
        crate::state::set_status(world, format!("Terrain: {err}"));
    }
}

/// The brush circle on the ground: its rim follows the terrain's surface.
#[allow(clippy::too_many_arguments)]
fn draw_brush(ui: &egui::Ui, world: &World, tool: &TerrainTool, view: &SceneView, t: &Terrain, gt: &GlobalTransform, center: Vec2, lowering: bool) {
    let Some(data) = world.get_resource::<TerrainStore>().and_then(|s| s.get(&t.data)) else { return };
    let clip_from_world = view.camera.clip_from_view() * view.camera_transform.to_matrix().inverse();
    let rect = view.rect;
    let to_screen = |p: Vec3| -> Option<egui::Pos2> {
        let c = clip_from_world * p.extend(1.0);
        if c.w <= 1e-6 {
            return None; // behind the camera
        }
        let n = c.truncate() / c.w;
        Some(egui::pos2(rect.min.x + (n.x + 1.0) * 0.5 * rect.width(), rect.min.y + (1.0 - n.y) * 0.5 * rect.height()))
    };
    let on_ground = |p: Vec2| {
        let q = p.clamp(Vec2::ZERO, t.size);
        gt.transform_point(Vec3::new(q.x, terrain::local_height(t, data, q), q.y))
    };
    let ring = |radius: f32| -> Vec<Option<egui::Pos2>> {
        (0..=RIM_POINTS)
            .map(|k| {
                let a = k as f32 / RIM_POINTS as f32 * std::f32::consts::TAU;
                to_screen(on_ground(center + Vec2::new(a.cos(), a.sin()) * radius))
            })
            .collect()
    };
    let color = tool.mode.color(lowering && tool.mode == TerrainMode::RaiseLower);
    let painter = ui.painter_at(rect);
    let radius = tool.size * 0.5;
    let draw_ring = |points: Vec<Option<egui::Pos2>>, stroke: egui::Stroke| {
        for pair in points.windows(2) {
            if let [Some(a), Some(b)] = pair {
                painter.line_segment([*a, *b], stroke);
            }
        }
    };
    draw_ring(ring(radius), egui::Stroke::new(2.0f32, color));
    if tool.hardness > 0.02 && tool.hardness < 0.98 {
        draw_ring(ring(radius * tool.hardness), egui::Stroke::new(1.0f32, color.gamma_multiply(0.5)));
    }
    if let Some(c) = to_screen(on_ground(center)) {
        painter.circle_filled(c, 2.5, color);
        if tool.mode == TerrainMode::SetHeight {
            let text = format!("{:.2} m  (Ctrl+click: pick)", tool.target_height);
            painter.text(c + egui::vec2(10.0, -10.0), egui::Align2::LEFT_BOTTOM, text, egui::FontId::proportional(12.0), color);
        }
    }
}

// ---------------------------------------------------------------------------
// The Inspector card
// ---------------------------------------------------------------------------

/// The Terrain card's tools, above its fields (Unity's Terrain Inspector).
pub fn inspector_ui(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    if !world.contains_resource::<TerrainTool>() {
        world.init_resource::<TerrainTool>();
    }
    world.resource_scope(|world, mut tool: Mut<TerrainTool>| card(ui, world, s, e, &mut tool));
}

fn card(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, tool: &mut TerrainTool) {
    // A stroke left open when the tool was turned off mid-drag (Escape): end it.
    if tool.stroke.is_some() && !matches!(s.scene_tool, SceneTool::Terrain(_)) {
        finish_stroke(world, tool);
    }
    let Some(t) = world.get::<Terrain>(e).cloned() else { return };
    let editing = s.scene_tool == SceneTool::Terrain(e);
    let edit = ui
        .add(egui::Button::new("✏ Edit Terrain").selected(editing))
        .on_hover_text("Sculpt and paint in the Scene view with the tool picked below (Escape stops)");
    if edit.clicked() {
        s.scene_tool = if editing { SceneTool::None } else { SceneTool::Terrain(e) };
    }
    ui.horizontal_wrapped(|ui| {
        for m in TerrainMode::ALL {
            if ui.selectable_label(tool.mode == m, m.label()).on_hover_text(m.tip()).clicked() {
                tool.mode = m;
                // Picking a brush turns editing on (Unity: picking a tool).
                if m.brushes() {
                    s.scene_tool = SceneTool::Terrain(e);
                }
            }
        }
    });
    ui.separator();
    if tool.mode.brushes() {
        brush_settings(ui, tool, &t);
    }
    match tool.mode {
        TerrainMode::SetHeight => {
            ui.horizontal(|ui| {
                ui.label("Height");
                ui.add(egui::DragValue::new(&mut tool.target_height).speed(0.1).range(0.0..=t.max_height).suffix(" m"))
                    .on_hover_text("Meters above the terrain's origin (Ctrl+click in the Scene view picks it)");
                let h = tool.target_height;
                if ui.button("Flatten All").on_hover_text("Set the whole terrain to this height").clicked() {
                    s.queue(move |w| {
                        if let Err(err) = terrain_ops::replace_data(w, e, "Flatten Terrain", move |t, d| brush::generate_flat(d, t.max_height, h)) {
                            crate::state::set_status(w, format!("Terrain: {err}"));
                        }
                    });
                }
            });
        }
        TerrainMode::Paint => layer_list(ui, s, e, tool, &t),
        TerrainMode::Settings => settings(ui, world, s, e, &t),
        TerrainMode::RaiseLower | TerrainMode::Smooth => {}
    }
    if let Some(err) = world.get_resource::<TerrainStore>().and_then(|s| s.error(&t.data)) {
        ui.colored_label(egui::Color32::from_rgb(230, 110, 110), err.to_string());
    } else if t.data.trim().is_empty() {
        ui.colored_label(egui::Color32::from_rgb(230, 190, 80), "No terrain data file: create the terrain with GameObject > 3D Object > Terrain.");
    }
    ui.separator();
}

fn brush_settings(ui: &mut egui::Ui, tool: &mut TerrainTool, t: &Terrain) {
    let max_size = t.size.max_element().max(2.0);
    egui::Grid::new("terrain_brush").num_columns(2).show(ui, |ui| {
        ui.label("Brush Size");
        ui.add(egui::Slider::new(&mut tool.size, 0.5..=max_size).suffix(" m").logarithmic(true))
            .on_hover_text("The brush's diameter in meters");
        ui.end_row();
        ui.label("Opacity");
        let mut pct = tool.opacity * 100.0;
        if ui.add(egui::Slider::new(&mut pct, 1.0..=100.0).suffix(" %")).on_hover_text("How strongly the brush works").changed() {
            tool.opacity = pct / 100.0;
        }
        ui.end_row();
        ui.label("Falloff");
        ui.add(egui::Slider::new(&mut tool.hardness, 0.0..=1.0))
            .on_hover_text("0: soft, fading from the center; 1: a hard edge (the inner ring shows where the fade starts)");
        ui.end_row();
    });
}

/// Paint Texture: pick a layer; image files dropped on the list add layers.
fn layer_list(ui: &mut egui::Ui, s: &mut EditorUiState, e: Entity, tool: &mut TerrainTool, t: &Terrain) {
    let dragged = egui::DragAndDrop::payload::<AssetPayload>(ui.ctx());
    let list = ui.group(|ui| {
        ui.label(egui::RichText::new("Layers").strong());
        if t.layers.is_empty() {
            ui.weak("No layers yet: drop image files here (or + Add Layer, then set its texture below).");
        }
        for (i, l) in t.layers.iter().enumerate() {
            let label = format!("{i}: {}", l.label(i));
            if ui.selectable_label(tool.layer == i, label).on_hover_text(l.texture.as_str()).clicked() {
                tool.layer = i;
            }
        }
        ui.horizontal(|ui| {
            let full = t.layers.len() >= terrain::MAX_LAYERS;
            if ui.add_enabled(!full, egui::Button::new("+ Add Layer")).on_hover_text("An empty layer; set its texture in the Layers field below").clicked() {
                s.queue(move |w| {
                    terrain_ops::add_layer(w, e, "");
                });
            }
            let can_remove = tool.layer < t.layers.len();
            let index = tool.layer;
            if ui.add_enabled(can_remove, egui::Button::new("✖ Remove")).on_hover_text("Remove the selected layer (the others keep their paint)").clicked() {
                s.queue(move |w| {
                    if let Err(err) = terrain_ops::remove_layer(w, e, index) {
                        crate::state::set_status(w, format!("Terrain: {err}"));
                    }
                });
            }
        });
    });
    let rect = list.response.rect;
    let Some(file) = dragged else { return };
    if !ui.rect_contains_pointer(rect) {
        return;
    }
    let ok = AssetField::Image.accepts(&file.relative) && t.layers.len() < terrain::MAX_LAYERS;
    let color = if ok { egui::Color32::from_rgb(90, 170, 255) } else { egui::Color32::from_rgb(230, 110, 110) };
    ui.painter().rect_stroke(rect, 4.0, egui::Stroke::new(2.0f32, color), egui::StrokeKind::Inside);
    if ui.input(|i| i.pointer.any_released()) {
        // Taken here: the Inspector's own drop (adding a component) doesn't see it.
        egui::DragAndDrop::clear_payload(ui.ctx());
        let rel = file.relative.clone();
        if ok {
            tool.layer = t.layers.len();
            s.queue(move |w| {
                terrain_ops::add_layer(w, e, &rel);
            });
        } else {
            s.queue(move |w| crate::state::set_status(w, format!("{rel}: a terrain layer takes an image, and at most four layers")));
        }
    }
}

/// Settings: the data file, its resolution (resampled), and generation.
fn settings(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, t: &Terrain) {
    let res = world.get_resource::<TerrainStore>().and_then(|s| s.get(&t.data)).map(|d| d.resolution());
    ui.horizontal(|ui| {
        ui.label("Data");
        ui.weak(if t.data.is_empty() { "(none)" } else { t.data.as_str() });
    });
    if let Some(current) = res {
        let mut chosen = current;
        egui::ComboBox::from_label("Heightmap Resolution").selected_text(format!("{current} x {current}")).show_ui(ui, |ui| {
            for r in RESOLUTIONS {
                ui.selectable_value(&mut chosen, r, format!("{r} x {r}"));
            }
        });
        if chosen != current {
            s.queue(move |w| {
                if let Err(err) = terrain_ops::resample(w, e, chosen) {
                    crate::state::set_status(w, format!("Terrain: {err}"));
                }
            });
        }
        let cell = brush::cell_size(t.size, current);
        ui.weak(format!("One height every {:.2} x {:.2} m.", cell.x, cell.y));
    }
    ui.weak("Size (width, length), Max Height and the layers are the fields below.");
    ui.horizontal(|ui| {
        if ui
            .button("Generate Hills")
            .on_hover_text("Replace the heights with fractal noise hills up to half the max height (editor.terrain_generate has more options)")
            .clicked()
        {
            let seed = (world.resource::<Time<Real>>().elapsed_secs_f64() * 1000.0) as u32;
            let settings = terrain::NoiseSettings { seed, scale: t.size.max_element() / 4.0, octaves: 5, height: t.max_height * 0.5 };
            s.queue(move |w| {
                if let Err(err) = terrain_ops::replace_data(w, e, "Generate Terrain", move |t, d| brush::generate_noise(d, t.size, t.max_height, &settings)) {
                    crate::state::set_status(w, format!("Terrain: {err}"));
                }
            });
        }
    });
}
