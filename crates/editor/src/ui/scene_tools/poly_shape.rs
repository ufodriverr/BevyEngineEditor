//! ProBuilder's Poly Shape tool in the Scene view: click points on a
//! surface to draw a closed outline, set its height, get a ProBuilder prism
//! (floors, walls, platforms for level blocking).
//!
//! GameObject > ProBuilder > New Poly Shape (or `editor.promesh_polyshape
//! {draw: true}`) turns it on:
//! - **Drawing**: each click adds a point. The first click sets the plane
//!   (the surface under the mouse, else the ground); later points lie on it.
//!   Clicking the first point again (or Enter) closes the outline; Backspace
//!   removes the last point.
//! - **Height**: the mouse sets the height (or type it in the bar); a click
//!   or Enter makes the object (one undo step) and selects it.
//!
//! The object keeps a `ProShape::PolyShape` (its points and height) until
//! its mesh is edited: the ProMesh card's **Edit Poly Shape** turns the tool
//! on for it (**Editing**): drag its points, click the dot in the middle of
//! a side to add a point there, Ctrl+click a point to remove it. Escape or
//! Done ends the tool.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::EditorOnly;
use editor_runtime::pro_mesh::ProShape;

use super::{SceneTool, SceneView};
use crate::history::History;
use crate::promesh_ops;
use crate::state::{EditorState, Selection, set_status};
use crate::ui::EditorUiState;

/// A plane in the world: the surface the outline is drawn on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfacePlane {
    pub point: Vec3,
    /// Unit normal (the side the shape grows towards with a positive height).
    pub normal: Vec3,
}

impl SurfacePlane {
    fn hit(&self, ray: Ray3d) -> Option<Vec3> {
        let denom = ray.direction.dot(self.normal);
        if denom.abs() < 1e-6 {
            return None;
        }
        let t = (self.point - ray.origin).dot(self.normal) / denom;
        (t >= 0.0).then(|| ray.origin + *ray.direction * t)
    }
}

/// What the tool is doing (one explicit state).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PolyPhase {
    /// The tool is off.
    #[default]
    Idle,
    /// Clicking the outline's points (world space); the plane comes with the first click.
    Drawing { points: Vec<Vec3>, plane: Option<SurfacePlane> },
    /// The outline is closed: the height follows the mouse (`follow_mouse`)
    /// until it is typed in the bar; a click or Enter makes the object.
    Height { points: Vec<Vec3>, plane: SurfacePlane, height: f32, follow_mouse: bool },
    /// Moving an existing Poly Shape's points (`dragging`: the point held).
    Editing { entity: Entity, dragging: Option<usize> },
}

/// The tool's state (a resource while the editor runs).
#[derive(Resource, Default)]
pub struct PolyShapeTool {
    pub phase: PolyPhase,
}

/// How close (points) the pointer must be to a point to grab or close on it.
const GRAB: f32 = 9.0;
const LINE: egui::Color32 = egui::Color32::from_rgb(110, 210, 255);
const POINT: egui::Color32 = egui::Color32::from_rgb(255, 230, 90);
const FIRST: egui::Color32 = egui::Color32::from_rgb(120, 230, 120);

/// GameObject > ProBuilder > New Poly Shape: start drawing.
pub fn start(world: &mut World, s: &mut EditorUiState) {
    world.insert_resource(PolyShapeTool { phase: PolyPhase::Drawing { points: Vec::new(), plane: None } });
    s.scene_tool = SceneTool::PolyShape;
    set_status(world, "Poly Shape: click points on a surface; click the first point (or Enter) to close the outline");
}

/// The ProMesh card's Edit Poly Shape: move this object's points.
pub fn edit(world: &mut World, s: &mut EditorUiState, entity: Entity) {
    world.insert_resource(PolyShapeTool { phase: PolyPhase::Editing { entity, dragging: None } });
    world.resource_mut::<Selection>().set(entity);
    s.scene_tool = SceneTool::PolyShape;
}

/// The phase the tool is in (`Idle` before it was ever used).
pub fn phase(world: &World) -> PolyPhase {
    world.get_resource::<PolyShapeTool>().map(|t| t.phase.clone()).unwrap_or_default()
}

/// The first surface under the ray (scene meshes; nothing generated) and its normal.
fn surface_hit(world: &mut World, ray: Ray3d) -> Option<(Vec3, Vec3)> {
    use bevy::ecs::system::RunSystemOnce;
    use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
    world
        .run_system_once(move |mut cast: MeshRayCast, editor_only: Query<(), With<EditorOnly>>| {
            let filter = |e: Entity| !editor_only.contains(e);
            let settings = MeshRayCastSettings::default().with_visibility(RayCastVisibility::VisibleInView).with_filter(&filter);
            cast.cast_ray(ray, &settings).first().map(|(_, hit)| (hit.point, hit.normal.normalize_or(Vec3::Y)))
        })
        .ok()
        .flatten()
}

/// The plane the first click sets: the surface under the mouse (facing the
/// camera; a nearly level one exactly level), else the ground.
fn first_plane(world: &mut World, ray: Ray3d) -> Option<(SurfacePlane, Vec3)> {
    if let Some((point, mut normal)) = surface_hit(world, ray) {
        if normal.dot(*ray.direction) > 0.0 {
            normal = -normal;
        }
        if normal.dot(Vec3::Y) > 0.99 {
            normal = Vec3::Y;
        }
        return Some((SurfacePlane { point, normal }, point));
    }
    let ground = SurfacePlane { point: Vec3::ZERO, normal: Vec3::Y };
    ground.hit(ray).map(|p| (ground, p))
}

/// Grid snapping for points on a level plane (the editor's snap setting).
fn snap(world: &World, plane: &SurfacePlane, p: Vec3, ctrl: bool) -> Vec3 {
    let st = world.resource::<EditorState>();
    if st.snapping == ctrl || plane.normal != Vec3::Y || st.snap_translate <= 0.0 {
        return p;
    }
    let g = st.snap_translate;
    Vec3::new((p.x / g).round() * g, p.y, (p.z / g).round() * g)
}

/// The height under the mouse: how far along the normal from the outline's
/// center the camera ray passes closest.
fn height_at(ray: Ray3d, center: Vec3, normal: Vec3) -> Option<f32> {
    let d = *ray.direction;
    let w = ray.origin - center;
    let b = normal.dot(d);
    let denom = 1.0 - b * b;
    if denom.abs() < 1e-5 {
        return None;
    }
    Some((normal.dot(w) - b * d.dot(w)) / denom)
}

fn to_screen(view: &SceneView, p: Vec3) -> Option<egui::Pos2> {
    let clip_from_world = view.camera.clip_from_view() * view.camera_transform.to_matrix().inverse();
    let c = clip_from_world * p.extend(1.0);
    if c.w <= 1e-6 {
        return None;
    }
    let n = c.truncate() / c.w;
    Some(egui::pos2(view.rect.min.x + (n.x + 1.0) * 0.5 * view.rect.width(), view.rect.min.y + (1.0 - n.y) * 0.5 * view.rect.height()))
}

fn polyline(painter: &egui::Painter, view: &SceneView, points: &[Vec3], closed: bool, color: egui::Color32) {
    let screen: Vec<egui::Pos2> = points.iter().filter_map(|p| to_screen(view, *p)).collect();
    if screen.len() != points.len() || screen.len() < 2 {
        return;
    }
    let shape = if closed { egui::Shape::closed_line(screen, egui::Stroke::new(2.0f32, color)) } else { egui::Shape::line(screen, egui::Stroke::new(2.0f32, color)) };
    painter.add(shape);
}

/// What the bar at the top of the view asked for.
enum BarAction {
    Close,
    Create,
    Undo,
    Done,
}

/// The tool's bar at the top of the Scene view: its rectangle and what was clicked.
fn bar(ui: &mut egui::Ui, view: &SceneView, phase: &mut PolyPhase, world: &World) -> (egui::Rect, Option<BarAction>) {
    let area = egui::Rect::from_min_max(egui::pos2(view.rect.min.x + 48.0, view.rect.min.y + 6.0), egui::pos2((view.rect.max.x - 110.0).max(view.rect.min.x + 60.0), view.rect.max.y));
    let mut action = None;
    let r = ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
        egui::Frame::new()
            .fill(ui.visuals().panel_fill.gamma_multiply(0.92))
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Poly Shape").strong());
                    match phase {
                        PolyPhase::Drawing { points, .. } => {
                            ui.weak(format!("{} points: click to add, click the first point (or Enter) to close, Backspace removes", points.len()));
                            if ui.add_enabled(points.len() >= 3, egui::Button::new("Close Outline")).on_hover_text("Enter").clicked() {
                                action = Some(BarAction::Close);
                            }
                            if ui.add_enabled(!points.is_empty(), egui::Button::new("Remove Point")).on_hover_text("Backspace").clicked() {
                                action = Some(BarAction::Undo);
                            }
                        }
                        PolyPhase::Height { height, follow_mouse, .. } => {
                            ui.label("Height");
                            let r = ui.add(egui::DragValue::new(height).speed(0.02).max_decimals(3));
                            if r.changed() {
                                *follow_mouse = false;
                            }
                            r.on_hover_text("Move the mouse to set it, or type it here (0 = a flat face)");
                            if ui.button("Create").on_hover_text("Make the object (click in the view or Enter)").clicked() {
                                action = Some(BarAction::Create);
                            }
                        }
                        PolyPhase::Editing { entity, .. } => {
                            let name = crate::ops::entity_label(world, *entity);
                            ui.weak(format!("Editing '{name}': drag points, click a side's middle dot to add one, Ctrl+click a point to remove it"));
                        }
                        PolyPhase::Idle => {}
                    }
                    if ui.button("Done").on_hover_text("Leave the tool (Esc)").clicked() {
                        action = Some(BarAction::Done);
                    }
                });
            })
            .response
            .rect
    });
    (r.inner, action)
}

/// Make the object from a closed outline: one undo step; it is selected and the tool ends.
fn create(world: &mut World, s: &mut EditorUiState, points: &[Vec3], plane: SurfacePlane, height: f32) {
    let Some((transform, local)) = promesh_ops::poly_frame(points, plane.normal) else { return };
    match promesh_ops::create_poly_shape(world, local, height, transform, None) {
        Ok(e) => {
            world.resource_mut::<Selection>().set(e);
            crate::history::commit(world, "Create Poly Shape");
            set_status(world, "Poly Shape made: its points and height are in the ProShape card (Edit Poly Shape moves the points)");
        }
        Err(err) => set_status(world, format!("Poly Shape: {err}")),
    }
    world.resource_mut::<PolyShapeTool>().phase = PolyPhase::Idle;
    s.scene_tool = SceneTool::None;
}

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView) -> bool {
    world.init_resource::<PolyShapeTool>();
    let mut phase = std::mem::take(&mut world.resource_mut::<PolyShapeTool>().phase);
    let used = input(ui, world, s, view, &mut phase);
    // (create() may have ended the tool: keep what it set.)
    if s.scene_tool == SceneTool::PolyShape {
        world.resource_mut::<PolyShapeTool>().phase = phase;
    }
    used
}

fn input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView, phase: &mut PolyPhase) -> bool {
    let (bar_rect, bar_action) = bar(ui, view, phase, world);
    let (pos, pressed, down, alt, ctrl) = ui.input(|i| {
        (i.pointer.hover_pos(), i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.alt, i.modifiers.command)
    });
    let keys = !ui.ctx().egui_wants_keyboard_input();
    let enter = keys && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let backspace = keys && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace));
    let over_bar = pos.is_some_and(|p| bar_rect.contains(p));
    if matches!(bar_action, Some(BarAction::Done)) {
        *phase = PolyPhase::Idle;
        s.scene_tool = SceneTool::None;
        return true;
    }
    // Alt + drag orbits the camera; the bar takes its own clicks.
    let click = pressed && view.pointer_in && !over_bar && !alt;
    let painter = ui.painter_at(view.rect);
    let ray = view.pointer_ray.filter(|_| view.pointer_in);
    match phase {
        PolyPhase::Idle => {
            s.scene_tool = SceneTool::None;
            false
        }
        PolyPhase::Drawing { points, plane } => {
            if backspace || matches!(bar_action, Some(BarAction::Undo)) {
                points.pop();
                if points.is_empty() {
                    *plane = None;
                }
            }
            let first_screen = points.first().and_then(|p| to_screen(view, *p));
            let near_first = points.len() >= 3 && first_screen.zip(pos).is_some_and(|(a, b)| a.distance(b) <= GRAB);
            let close = (enter || matches!(bar_action, Some(BarAction::Close)) || (click && near_first)) && points.len() >= 3;
            if close && let Some(pl) = *plane {
                let outline = std::mem::take(points);
                *phase = PolyPhase::Height { points: outline, plane: pl, height: 1.0, follow_mouse: true };
                return true;
            }
            // Where a click would put the next point.
            let next = match (*plane, ray) {
                (Some(pl), Some(r)) => pl.hit(r).map(|p| snap(world, &pl, p, ctrl)),
                (None, Some(r)) if click => first_plane(world, r).map(|(pl, p)| {
                    *plane = Some(pl);
                    snap(world, &pl, p, ctrl)
                }),
                _ => None,
            };
            if click && let Some(p) = next {
                points.push(p);
            }
            polyline(&painter, view, points, false, LINE);
            if let (Some(last), Some(p)) = (points.last(), next.filter(|_| !click)) {
                polyline(&painter, view, &[*last, p], false, LINE.gamma_multiply(0.5));
            }
            for (i, p) in points.iter().enumerate() {
                if let Some(sp) = to_screen(view, *p) {
                    let color = if i == 0 { FIRST } else { POINT };
                    let r = if i == 0 && near_first { 7.0 } else { 4.5 };
                    painter.circle(sp, r, color, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
                }
            }
            if let Some(sp) = next.and_then(|p| to_screen(view, p))
                && view.pointer_in
                && !over_bar
            {
                super::label(&painter, sp + egui::vec2(12.0, 12.0), egui::Align2::LEFT_TOP, if near_first { "Close" } else { "Add point" }, 12.0, LINE);
            }
            view.pointer_in
        }
        PolyPhase::Height { points, plane, height, follow_mouse } => {
            let center = points.iter().sum::<Vec3>() / points.len().max(1) as f32;
            if *follow_mouse
                && !over_bar
                && let Some(h) = ray.and_then(|r| height_at(r, center, plane.normal))
            {
                let g = world.resource::<EditorState>().snap_translate;
                let snapping = world.resource::<EditorState>().snapping != ctrl;
                *height = if snapping && g > 0.0 { (h / g).round() * g } else { (h * 1000.0).round() / 1000.0 };
            }
            let top: Vec<Vec3> = points.iter().map(|p| *p + plane.normal * *height).collect();
            polyline(&painter, view, points, true, LINE);
            polyline(&painter, view, &top, true, POINT);
            for (a, b) in points.iter().zip(&top) {
                polyline(&painter, view, &[*a, *b], false, LINE.gamma_multiply(0.6));
            }
            if let Some(sp) = to_screen(view, center + plane.normal * *height) {
                super::label(&painter, sp, egui::Align2::CENTER_BOTTOM, format!("height {height:.2}  (click or Enter: create)"), 12.0, POINT);
            }
            if enter || click || matches!(bar_action, Some(BarAction::Create)) {
                let (points, plane, height) = (points.clone(), *plane, *height);
                create(world, s, &points, plane, height);
            }
            view.pointer_in
        }
        PolyPhase::Editing { entity, dragging } => edit_points(world, view, &painter, *entity, dragging, pos, click, down, ctrl, over_bar, s),
    }
}

/// Editing an existing Poly Shape: its points as handles on its base plane.
#[allow(clippy::too_many_arguments)]
fn edit_points(
    world: &mut World,
    view: &SceneView,
    painter: &egui::Painter,
    entity: Entity,
    dragging: &mut Option<usize>,
    pos: Option<egui::Pos2>,
    click: bool,
    down: bool,
    ctrl: bool,
    over_bar: bool,
    s: &mut EditorUiState,
) -> bool {
    let Some(ProShape::PolyShape { mut points, height }) = world.get::<ProShape>(entity).cloned() else {
        // Gone, or its mesh was edited (the shape is baked).
        s.scene_tool = SceneTool::None;
        return false;
    };
    let gt = crate::ops::compute_global_transform(world, entity);
    let to_world = |p: Vec2| gt.transform_point(Vec3::new(p.x, 0.0, p.y));
    let base = SurfacePlane { point: gt.translation(), normal: gt.up().as_vec3() };
    let n = points.len();
    let world_pts: Vec<Vec3> = points.iter().map(|p| to_world(*p)).collect();
    let screen: Vec<Option<egui::Pos2>> = world_pts.iter().map(|p| to_screen(view, *p)).collect();
    let mids: Vec<Option<egui::Pos2>> = (0..n).map(|i| to_screen(view, (world_pts[i] + world_pts[(i + 1) % n]) * 0.5)).collect();
    let near = |list: &[Option<egui::Pos2>]| -> Option<usize> {
        let p = pos?;
        list.iter()
            .enumerate()
            .filter_map(|(i, s)| s.map(|s| (i, s.distance(p))))
            .filter(|(_, d)| *d <= GRAB)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    let hover_point = if over_bar { None } else { near(&screen) };
    let hover_mid = if over_bar || hover_point.is_some() { None } else { near(&mids) };
    let mut changed = false;
    if click {
        match (hover_point, hover_mid) {
            (Some(i), _) if ctrl => {
                if n > 3 {
                    points.remove(i);
                    changed = true;
                } else {
                    set_status(world, "A Poly Shape needs at least three points");
                }
            }
            (Some(i), _) => *dragging = Some(i),
            (None, Some(i)) => {
                points.insert(i + 1, (points[i] + points[(i + 1) % n]) * 0.5);
                *dragging = Some(i + 1);
                changed = true;
            }
            (None, None) => {}
        }
    }
    if !down {
        *dragging = None;
    }
    if let (Some(i), Some(ray)) = (*dragging, view.pointer_ray)
        && let Some(hit) = base.hit(ray)
        && i < points.len()
    {
        let local = gt.affine().inverse().transform_point3(hit);
        let p = Vec2::new(local.x, local.z);
        if points[i].distance(p) > 1e-5 {
            points[i] = p;
            changed = true;
        }
    }
    if changed {
        world.entity_mut(entity).insert(ProShape::PolyShape { points: points.clone(), height });
        // One undo step per drag (History commits once the mouse is up).
        world.resource_mut::<History>().request_commit("Edit Poly Shape");
    }
    // Draw.
    let world_pts: Vec<Vec3> = points.iter().map(|p| to_world(*p)).collect();
    polyline(painter, view, &world_pts, true, LINE);
    let n = world_pts.len();
    for i in 0..n {
        if let Some(sp) = to_screen(view, (world_pts[i] + world_pts[(i + 1) % n]) * 0.5) {
            painter.circle_filled(sp, 3.0, LINE.gamma_multiply(if hover_mid == Some(i) { 1.0 } else { 0.6 }));
        }
        if let Some(sp) = to_screen(view, world_pts[i]) {
            let hot = hover_point == Some(i) || *dragging == Some(i);
            painter.circle(sp, if hot { 6.5 } else { 4.5 }, POINT, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
        }
    }
    hover_point.is_some() || hover_mid.is_some() || dragging.is_some() || (over_bar && view.pointer_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mouse_height_is_the_closest_point_on_the_normal() {
        // Looking along -Z at the line x = 0, z = 0 going up: the ray at y = 2 says height 2.
        let ray = Ray3d::new(Vec3::new(0.0, 2.0, 10.0), Dir3::NEG_Z);
        assert!((height_at(ray, Vec3::ZERO, Vec3::Y).unwrap() - 2.0).abs() < 1e-4);
        // Looking straight down the normal: no answer.
        assert!(height_at(Ray3d::new(Vec3::new(0.0, 5.0, 0.0), Dir3::NEG_Y), Vec3::ZERO, Vec3::Y).is_none());
        let plane = SurfacePlane { point: Vec3::new(0.0, 1.0, 0.0), normal: Vec3::Y };
        let hit = plane.hit(Ray3d::new(Vec3::new(3.0, 5.0, 0.0), Dir3::NEG_Y)).unwrap();
        assert!((hit - Vec3::new(3.0, 1.0, 0.0)).length() < 1e-5);
        assert!(plane.hit(Ray3d::new(Vec3::new(3.0, 5.0, 0.0), Dir3::Y)).is_none(), "behind the ray");
    }
}
