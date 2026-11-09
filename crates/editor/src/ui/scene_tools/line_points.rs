//! Editing a LineRenderer's points in the Scene view (Unity's Line Renderer
//! Edit Points mode) and its Edit Points button in the Inspector.
//!
//! While the tool is on (the Inspector's Edit Points):
//! - drag a point on the plane through it facing the camera (Ctrl: onto the
//!   surface under the mouse);
//! - click empty space to add a point at the end, on the surface under the
//!   mouse or else the ground plane;
//! - Delete removes the selected point; Escape or Done ends the tool.
//!
//! Every drag is one undo step (the history commits when the button is let go).

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::EditorOnly;
use editor_runtime::effects::LineRenderer;

use super::{SceneTool, SceneView};
use crate::history::History;
use crate::ui::EditorUiState;

/// The tool's point selection and drag (one line at a time).
#[derive(Resource, Default)]
pub struct LinePointsToolState {
    /// The line the selection belongs to.
    line: Option<Entity>,
    selected: Option<usize>,
    drag: Option<PointDrag>,
}

/// A point being dragged on the plane through it facing the camera (`grab`:
/// from the point under the mouse to the point when the drag started).
#[derive(Clone, Copy, Debug)]
struct PointDrag {
    index: usize,
    plane_point: Vec3,
    plane_normal: Vec3,
    grab: Vec3,
}

/// How close (points) the pointer must be to grab a point.
const GRAB: f32 = 8.0;
const POINT: egui::Color32 = egui::Color32::from_rgb(235, 235, 235);
const POINT_SELECTED: egui::Color32 = egui::Color32::from_rgb(255, 230, 90);
const HELP: &str = "Click: add a point at the end · drag points (Ctrl: onto surfaces) · Delete: remove · Esc: done";

/// Where the ray from `origin` along `dir` meets the plane, in front of it.
fn plane_hit(point: Vec3, normal: Vec3, origin: Vec3, dir: Vec3) -> Option<Vec3> {
    let denom = dir.dot(normal);
    if denom.abs() < 1e-6 {
        return None;
    }
    let t = (point - origin).dot(normal) / denom;
    (t >= 0.0).then(|| origin + dir * t)
}

/// A world point on the Scene view's screen (egui points), or None behind the camera.
fn to_screen(view: &SceneView, p: Vec3) -> Option<egui::Pos2> {
    let clip_from_world = view.camera.clip_from_view() * view.camera_transform.to_matrix().inverse();
    let c = clip_from_world * p.extend(1.0);
    if c.w <= 1e-6 {
        return None;
    }
    let n = c.truncate() / c.w;
    Some(egui::pos2(
        view.rect.min.x + (n.x + 1.0) * 0.5 * view.rect.width(),
        view.rect.min.y + (1.0 - n.y) * 0.5 * view.rect.height(),
    ))
}

/// The first surface under the ray (meshes; not the line's own helper mesh
/// or anything else generated).
fn surface_point(world: &mut World, ray: Ray3d) -> Option<Vec3> {
    use bevy::ecs::system::RunSystemOnce;
    use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
    world
        .run_system_once(move |mut cast: MeshRayCast, editor_only: Query<(), With<EditorOnly>>| {
            let filter = |e: Entity| !editor_only.contains(e);
            let settings = MeshRayCastSettings::default().with_visibility(RayCastVisibility::VisibleInView).with_filter(&filter);
            cast.cast_ray(ray, &settings).first().map(|(_, hit)| hit.point)
        })
        .ok()
        .flatten()
}

/// The line's points in the world, and the matrix back to its own space.
fn world_points(line: &LineRenderer, gt: &GlobalTransform) -> (Vec<Vec3>, bevy::math::Affine3A) {
    let a = gt.affine();
    if line.use_world_space {
        (line.points.clone(), bevy::math::Affine3A::IDENTITY)
    } else {
        (line.points.iter().map(|p| a.transform_point3(*p)).collect(), a.inverse())
    }
}

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView, target: Entity) -> bool {
    world.init_resource::<LinePointsToolState>();
    let Some(line) = world.get::<LineRenderer>(target).cloned() else {
        // The LineRenderer was removed: nothing to edit.
        s.scene_tool = SceneTool::None;
        return false;
    };
    {
        let mut st = world.resource_mut::<LinePointsToolState>();
        if st.line != Some(target) {
            *st = LinePointsToolState { line: Some(target), ..default() };
        }
    }
    let gt = crate::ops::compute_global_transform(world, target);
    let (points, to_line) = world_points(&line, &gt);
    let n = points.len();
    let (pointer, pressed, down, alt, ctrl) = ui.input(|i| {
        (
            i.pointer.hover_pos(),
            i.pointer.button_pressed(egui::PointerButton::Primary),
            i.pointer.button_down(egui::PointerButton::Primary),
            i.modifiers.alt,
            i.modifiers.ctrl || i.modifiers.command,
        )
    });

    // Done and the help line, bottom-left.
    let done_rect = egui::Rect::from_min_size(egui::pos2(view.rect.left() + 8.0, view.rect.bottom() - 30.0), egui::vec2(64.0, 22.0));
    if ui.put(done_rect, egui::Button::new("Done")).on_hover_text("Stop editing the points (Esc)").clicked() {
        s.scene_tool = SceneTool::None;
        world.resource_mut::<LinePointsToolState>().drag = None;
        return true;
    }
    let painter = ui.painter_at(view.rect);
    painter.text(
        done_rect.right_center() + egui::vec2(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        HELP,
        egui::FontId::proportional(12.0),
        egui::Color32::from_white_alpha(170),
    );
    let pointer_ok = view.pointer_in && !pointer.is_some_and(|p| done_rect.expand(4.0).contains(p));
    let (mut selected, drag) = {
        let st = world.resource::<LinePointsToolState>();
        (st.selected.filter(|i| *i < n), st.drag)
    };
    let mut used = drag.is_some();

    // ---- a drag in progress ----------------------------------------------
    if let Some(d) = drag {
        if !down || d.index >= n {
            // Let go (or the point went away under the drag, by undo): the
            // undo step asked for while dragging is taken now.
            world.resource_mut::<LinePointsToolState>().drag = None;
        } else if let Some(ray) = view.pointer_ray {
            let (o, dir) = (ray.origin, *ray.direction);
            let hit = if ctrl {
                surface_point(world, ray).or_else(|| plane_hit(d.plane_point, d.plane_normal, o, dir))
            } else {
                plane_hit(d.plane_point, d.plane_normal, o, dir).map(|h| h + d.grab)
            };
            if let Some(w) = hit {
                let local = to_line.transform_point3(w);
                let moved = match world.get_mut::<LineRenderer>(target) {
                    Some(mut c) if c.points.get(d.index).is_some_and(|p| *p != local) => {
                        c.points[d.index] = local;
                        true
                    }
                    _ => false,
                };
                if moved {
                    world.resource_mut::<History>().request_commit("Move Line Point");
                }
            }
        }
    }

    // ---- what is under the mouse -------------------------------------------
    let hover = if drag.is_none() && pointer_ok {
        pointer.and_then(|p| {
            points
                .iter()
                .enumerate()
                .filter_map(|(i, w)| to_screen(view, *w).map(|s| (i, s.distance(p))))
                .filter(|(_, d)| *d <= GRAB)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        })
    } else {
        None
    };

    // ---- a press -------------------------------------------------------------
    if pressed
        && pointer_ok
        && drag.is_none()
        && !alt
        && let Some(ray) = view.pointer_ray
    {
        let (o, dir) = (ray.origin, *ray.direction);
        let cam_forward = *view.camera_transform.forward();
        let mut started: Option<PointDrag> = None;
        match hover {
            Some(i) => {
                selected = Some(i);
                let grab = plane_hit(points[i], cam_forward, o, dir).map_or(Vec3::ZERO, |h| points[i] - h);
                started = Some(PointDrag { index: i, plane_point: points[i], plane_normal: cam_forward, grab });
            }
            None => {
                // A new point at the end: on a surface, else the ground, else
                // in front of the camera at the last point's depth.
                let at = surface_point(world, ray)
                    .or_else(|| plane_hit(Vec3::ZERO, Vec3::Y, o, dir))
                    .or_else(|| points.last().and_then(|last| plane_hit(*last, cam_forward, o, dir)))
                    .unwrap_or(o + dir * 10.0);
                if let Some(mut c) = world.get_mut::<LineRenderer>(target) {
                    c.points.push(to_line.transform_point3(at));
                    selected = Some(c.points.len() - 1);
                }
                world.resource_mut::<History>().request_commit("Add Line Point");
            }
        }
        used = true;
        let mut st = world.resource_mut::<LinePointsToolState>();
        st.selected = selected;
        st.drag = started;
    }

    // ---- Delete removes the selected point ------------------------------------
    if let Some(i) = selected
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.input_mut(|inp| inp.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
    {
        let removed = match world.get_mut::<LineRenderer>(target) {
            Some(mut c) if i < c.points.len() => {
                c.points.remove(i);
                true
            }
            _ => false,
        };
        if removed {
            world.resource_mut::<History>().request_commit("Delete Line Point");
        }
        let mut st = world.resource_mut::<LinePointsToolState>();
        st.selected = None;
        st.drag = None;
    }

    // ---- draw ------------------------------------------------------------------
    // (The line itself is drawn by its LineRenderer.)
    let now = world.get::<LineRenderer>(target).map(|l| world_points(l, &gt).0).unwrap_or_default();
    let st_selected = world.resource::<LinePointsToolState>().selected.filter(|i| *i < now.len());
    for (i, w) in now.iter().enumerate() {
        let Some(at) = to_screen(view, *w) else { continue };
        let is_sel = st_selected == Some(i);
        let fill = if is_sel { POINT_SELECTED } else { POINT };
        let r = if is_sel || hover == Some(i) { 6.5 } else { 5.0 };
        painter.circle(at, r, fill, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
        if i == 0 && now.len() > 1 {
            // The start: a ring around the first point.
            painter.circle_stroke(at, r + 3.0, egui::Stroke::new(1.0f32, fill));
        }
    }
    if let (Some(_), Some(p)) = (hover, pointer) {
        painter.text(
            p + egui::vec2(12.0, -12.0),
            egui::Align2::LEFT_BOTTOM,
            "Drag: move the point (Ctrl: onto surfaces)",
            egui::FontId::proportional(12.0),
            POINT_SELECTED,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    used || hover.is_some()
}

/// The LineRenderer card's Edit Points button (the fields follow it).
pub fn inspector_button(ui: &mut egui::Ui, s: &mut EditorUiState, e: Entity) {
    let editing = s.scene_tool == SceneTool::LinePoints(e);
    let r = ui
        .add(egui::Button::new("✏ Edit Points").selected(editing))
        .on_hover_text("Edit the points in the Scene view: drag them, click to add one at the end, Delete to remove (Unity's Edit Points)");
    if r.clicked() {
        s.scene_tool = if editing { SceneTool::None } else { SceneTool::LinePoints(e) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_points_go_to_the_world_and_back() {
        let line = LineRenderer { points: vec![Vec3::ZERO, Vec3::X], use_world_space: false, ..default() };
        let gt = GlobalTransform::from(Transform::from_xyz(0.0, 2.0, 0.0).with_scale(Vec3::splat(2.0)));
        let (w, back) = world_points(&line, &gt);
        assert_eq!(w, vec![Vec3::new(0.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 0.0)]);
        assert!((back.transform_point3(w[1]) - Vec3::X).length() < 1e-5);
        let world = LineRenderer { use_world_space: true, ..line };
        let (w, back) = world_points(&world, &gt);
        assert_eq!(w[1], Vec3::X);
        assert_eq!(back.transform_point3(Vec3::ONE), Vec3::ONE);
        assert_eq!(plane_hit(Vec3::ZERO, Vec3::Y, Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y), Some(Vec3::ZERO));
        assert_eq!(plane_hit(Vec3::ZERO, Vec3::Y, Vec3::new(0.0, 5.0, 0.0), Vec3::Y), None, "behind");
    }
}
