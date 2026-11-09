//! The Physics Debugger's Queries tool in the Scene view (Unity's Physics
//! Debugger ▸ Queries): a click casts from the camera through the cursor; a
//! press on a surface and a drag casts from just off that surface toward
//! where the button is let go. The shape, its size, the distance, layers
//! and triggers are the panel's ([`PhysicsDebugCast`]); the physics crate
//! draws the result and the panel lists its hits. Synthetic input
//! (`editor.ui_click` / `editor.ui_drag` on the Scene view) works the same.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::physics_debug::PhysicsDebugCast;
use editor_runtime::physics_query::QueryFilter;

use super::{SceneTool, SceneView};
use crate::ui::EditorUiState;

/// A press that may become a drag.
#[derive(Clone, Copy, Debug)]
struct Press {
    /// Where it was pressed (egui points).
    screen: egui::Pos2,
    /// The camera ray under the press.
    ray: Ray3d,
    /// Where a dragged cast starts: just off the surface under the press.
    start: Vec3,
}

/// The tool's press in progress (`None`: the button is up).
#[derive(Resource, Default)]
pub struct PhysicsQueryToolState {
    press: Option<Press>,
}

/// How far (points) the pointer must move for a press to be a drag.
const DRAG: f32 = 6.0;
const COLOR: egui::Color32 = egui::Color32::from_rgb(80, 215, 255);
const HELP: &str = "Click: cast from the camera · press on a surface and drag: cast from there toward the release · Esc: done";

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
    Some(egui::pos2(view.rect.min.x + (n.x + 1.0) * 0.5 * view.rect.width(), view.rect.min.y + (1.0 - n.y) * 0.5 * view.rect.height()))
}

/// What the pointer's ray meets first (colliders or meshes; not triggers): (point, normal).
fn surface(world: &mut World, ray: Ray3d) -> Option<(Vec3, Vec3)> {
    let filter = QueryFilter::new().ignore_triggers();
    crate::scene_queries::scene_raycast(world, ray.origin, *ray.direction, crate::scene_queries::DEFAULT_REACH, &filter, true)
        .map(|(hit, _)| (hit.point, hit.normal))
}

/// Where a drag released with this ray points to, from `start`: the surface
/// under it, else the plane through `start` facing the camera.
fn drag_target(world: &mut World, view: &SceneView, start: Vec3, ray: Ray3d) -> Option<Vec3> {
    surface(world, ray).map(|(p, _)| p).or_else(|| plane_hit(start, *view.camera_transform.forward(), ray.origin, *ray.direction))
}

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView) -> bool {
    let Some(cast) = world.get_resource::<PhysicsDebugCast>().cloned() else {
        // No physics plugin: nothing to cast against.
        s.scene_tool = SceneTool::None;
        return false;
    };
    world.init_resource::<PhysicsQueryToolState>();
    let (pointer, pressed, down, released, alt) = ui.input(|i| {
        (
            i.pointer.hover_pos(),
            i.pointer.button_pressed(egui::PointerButton::Primary),
            i.pointer.button_down(egui::PointerButton::Primary),
            i.pointer.button_released(egui::PointerButton::Primary),
            i.modifiers.alt,
        )
    });

    // Done and the help line, bottom-left.
    let done_rect = egui::Rect::from_min_size(egui::pos2(view.rect.left() + 8.0, view.rect.bottom() - 30.0), egui::vec2(64.0, 22.0));
    if ui.put(done_rect, egui::Button::new("Done")).on_hover_text("Stop casting in the Scene view (Esc)").clicked() {
        s.scene_tool = SceneTool::None;
        world.resource_mut::<PhysicsQueryToolState>().press = None;
        return true;
    }
    let painter = ui.painter_at(view.rect);
    super::label(&painter, done_rect.right_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, HELP, 12.0, COLOR);
    let pointer_ok = view.pointer_in && !pointer.is_some_and(|p| done_rect.expand(4.0).contains(p));
    let press = world.resource::<PhysicsQueryToolState>().press;

    // ---- press: remember where (Alt + drag orbits the camera) -----------------
    if pressed
        && press.is_none()
        && pointer_ok
        && !alt
        && let (Some(at), Some(ray)) = (pointer, view.pointer_ray)
    {
        let start = match surface(world, ray) {
            // Off the surface by the shape's reach, so the cast doesn't start inside it.
            Some((point, normal)) => point + normal * (cast.reach() + 0.02),
            None => ray.origin + *ray.direction * 10.0,
        };
        world.resource_mut::<PhysicsQueryToolState>().press = Some(Press { screen: at, ray, start });
        return true;
    }
    let Some(press) = press else {
        return false;
    };
    let dragged = pointer.is_some_and(|p| p.distance(press.screen) > DRAG);

    // ---- drag: preview the direction --------------------------------------------
    if down {
        if dragged
            && let Some(ray) = view.pointer_ray
            && let Some(target) = drag_target(world, view, press.start, ray)
            && let (Some(a), Some(b)) = (to_screen(view, press.start), to_screen(view, target))
        {
            painter.line_segment([a, b], egui::Stroke::new(2.0f32, COLOR));
            painter.circle_filled(a, 4.0, COLOR);
            painter.circle_stroke(b, 5.0, egui::Stroke::new(1.5f32, COLOR));
        }
        return true;
    }

    // ---- release: cast ----------------------------------------------------------
    world.resource_mut::<PhysicsQueryToolState>().press = None;
    if !released {
        // The button went up while the tool was off (Esc mid-drag): no cast.
        return false;
    }
    let (origin, direction) = match (dragged, view.pointer_ray) {
        (true, Some(ray)) => match drag_target(world, view, press.start, ray) {
            Some(target) if target.distance(press.start) > 1e-3 => (press.start, target - press.start),
            _ => (press.ray.origin, *press.ray.direction),
        },
        _ => (press.ray.origin, *press.ray.direction),
    };
    {
        let mut c = world.resource_mut::<PhysicsDebugCast>();
        c.origin = origin;
        c.direction = direction.normalize_or(Vec3::NEG_Z);
    }
    if let Err(e) = crate::physics_query_debug::run_cast(world) {
        crate::state::set_status(world, e);
    }
    true
}
