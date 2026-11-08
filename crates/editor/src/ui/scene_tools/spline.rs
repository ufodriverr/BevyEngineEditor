//! Spline editing in the Scene view (Unity's Spline tool), the Spline and
//! SplineAnimate Inspector cards, and GameObject > Spline.
//!
//! While the tool is on (the Inspector's Edit Spline, GameObject > Draw
//! Spline, `editor.spline_create {draw: true}`):
//! - click a knot to select it, drag it on the plane through it facing the
//!   camera (Ctrl: onto the surface under the mouse);
//! - drag the selected knot's tangent handles (an Auto knot becomes
//!   Continuous, as in Unity);
//! - click empty space to add a knot at the end, on the surface under the
//!   mouse or else the ground plane; dragging right after the click pulls
//!   its tangents out (a Mirrored knot);
//! - Alt+click the curve to insert a knot there;
//! - Delete removes the selected knot; Escape or Done ends the tool.
//!
//! Every drag is one undo step (the history commits when the button is let go).

use std::any::TypeId;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::EditorOnly;
use editor_runtime::spline::{Spline, SplineAnimate, SplineCache, SplineLut, TangentMode, TangentSide};

use super::{SceneTool, SceneView};
use crate::history::History;
use crate::spline_ops::{self, SplinePreview, SplineStart};
use crate::state::Selection;
use crate::ui::EditorUiState;

/// The tool's knot selection and drag (one spline at a time).
#[derive(Resource, Default)]
pub struct SplineToolState {
    /// The spline the selection belongs to.
    spline: Option<Entity>,
    selected: Option<usize>,
    drag: Option<SplineDrag>,
}

impl SplineToolState {
    /// The selected knot of `e`'s spline.
    pub fn selected_for(&self, e: Entity) -> Option<usize> {
        if self.spline == Some(e) { self.selected } else { None }
    }

    /// Select knot `i` of `e`'s spline (None: no knot).
    pub fn select(&mut self, e: Entity, i: Option<usize>) {
        if self.spline != Some(e) {
            self.drag = None;
        }
        self.spline = Some(e);
        self.selected = i;
    }
}

/// A plane in the world.
#[derive(Clone, Copy, Debug)]
struct Plane {
    point: Vec3,
    normal: Vec3,
}

impl Plane {
    fn hit(&self, origin: Vec3, dir: Vec3) -> Option<Vec3> {
        let denom = dir.dot(self.normal);
        if denom.abs() < 1e-6 {
            return None;
        }
        let t = (self.point - origin).dot(self.normal) / denom;
        (t >= 0.0).then(|| origin + dir * t)
    }
}

/// What the mouse is dragging.
#[derive(Clone, Copy, Debug)]
enum SplineDrag {
    /// A knot, on the plane through it facing the camera (`grab`: from the
    /// point under the mouse to the knot when the drag started).
    Knot { index: usize, plane: Plane, grab: Vec3 },
    /// A tangent handle of a knot, on the plane through the knot.
    Tangent { index: usize, side: TangentSide, plane: Plane },
    /// A knot just added at the end: dragging pulls its tangents out.
    NewKnot { index: usize, press: egui::Pos2, plane: Plane },
}

/// What is under the mouse.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hover {
    Knot(usize),
    Tangent(usize, TangentSide),
    /// The curve (Alt held): the curve parameter and the screen point.
    Curve(f32, egui::Pos2),
}

/// The Scene camera mapped onto the view's rectangle.
struct Projector {
    clip_from_world: Mat4,
    rect: egui::Rect,
}

impl Projector {
    fn new(view: &SceneView) -> Self {
        Projector { clip_from_world: view.camera.clip_from_view() * view.camera_transform.to_matrix().inverse(), rect: view.rect }
    }

    fn to_screen(&self, p: Vec3) -> Option<egui::Pos2> {
        let c = self.clip_from_world * p.extend(1.0);
        if c.w <= 1e-6 {
            return None; // behind the camera
        }
        let n = c.truncate() / c.w;
        Some(egui::pos2(
            self.rect.min.x + (n.x + 1.0) * 0.5 * self.rect.width(),
            self.rect.min.y + (1.0 - n.y) * 0.5 * self.rect.height(),
        ))
    }
}

/// How close (points) the pointer must be to grab a handle or the curve.
const GRAB: f32 = 8.0;
const KNOT: egui::Color32 = egui::Color32::from_rgb(235, 235, 235);
const KNOT_SELECTED: egui::Color32 = egui::Color32::from_rgb(255, 230, 90);
const TANGENT: egui::Color32 = egui::Color32::from_rgb(110, 210, 255);
const HELP: &str = "Click: add a knot · drag knots and tangents (Ctrl: onto surfaces) · Alt+click the curve: insert · Delete: remove · Esc: done";

/// The point of `p` nearest on the segment a-b (screen), and how far along it is.
fn on_segment(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> (egui::Pos2, f32) {
    let ab = b - a;
    let len2 = ab.length_sq();
    let f = if len2 > 1e-6 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (a + ab * f, f)
}

/// The tangent handles of knot `i` (world points), when it has any to drag.
fn tangent_handles(spline: &Spline, i: usize, a: &bevy::math::Affine3A) -> Vec<(TangentSide, Vec3)> {
    let n = spline.knots.len();
    let k = &spline.knots[i];
    if k.mode == TangentMode::Linear || n < 2 {
        return Vec::new();
    }
    let (tin, tout) = spline.effective_tangents(i);
    let at = a.transform_point3(k.position);
    let has_prev = i > 0 || spline.closed;
    let has_next = i + 1 < n || spline.closed;
    let mut out = Vec::new();
    if has_prev && tin.length_squared() > 1e-10 {
        out.push((TangentSide::In, at + a.transform_vector3(tin)));
    }
    if has_next && tout.length_squared() > 1e-10 {
        out.push((TangentSide::Out, at + a.transform_vector3(tout)));
    }
    out
}

/// The first surface under the ray (meshes; not the spline's own mesh and
/// nothing generated).
fn surface_point(world: &mut World, ray: Ray3d, skip: Entity) -> Option<Vec3> {
    use bevy::ecs::system::RunSystemOnce;
    use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility};
    world
        .run_system_once(move |mut cast: MeshRayCast, editor_only: Query<(), With<EditorOnly>>| {
            let filter = |e: Entity| e != skip && !editor_only.contains(e);
            let settings = MeshRayCastSettings::default().with_visibility(RayCastVisibility::VisibleInView).with_filter(&filter);
            cast.cast_ray(ray, &settings).first().map(|(_, hit)| hit.point)
        })
        .ok()
        .flatten()
}

/// Where the ray meets the ground plane (y = 0), in front of the camera.
fn ground_point(origin: Vec3, dir: Vec3) -> Option<Vec3> {
    Plane { point: Vec3::ZERO, normal: Vec3::Y }.hit(origin, dir)
}

/// The Scene view's input while this tool is on; true when it used the pointer.
pub fn scene_input(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, view: &SceneView, target: Entity) -> bool {
    world.init_resource::<SplineToolState>();
    let Some(spline) = world.get::<Spline>(target).cloned() else {
        // The Spline was removed: nothing to edit.
        s.scene_tool = SceneTool::None;
        return false;
    };
    {
        let mut st = world.resource_mut::<SplineToolState>();
        if st.spline != Some(target) {
            *st = SplineToolState { spline: Some(target), ..default() };
        }
    }
    let gt = crate::ops::compute_global_transform(world, target);
    let a = gt.affine();
    let inv = a.inverse();
    let proj = Projector::new(view);
    let cam_forward = *view.camera_transform.forward();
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
    let done = ui.put(done_rect, egui::Button::new("Done")).on_hover_text("Stop editing the spline (Esc)");
    if done.clicked() {
        s.scene_tool = SceneTool::None;
        world.resource_mut::<SplineToolState>().drag = None;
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

    let n = spline.knots.len();
    let knot_w: Vec<Vec3> = spline.knots.iter().map(|k| a.transform_point3(k.position)).collect();
    let (mut selected, drag) = {
        let st = world.resource::<SplineToolState>();
        (st.selected.filter(|i| *i < n), st.drag)
    };
    let mut used = drag.is_some();

    // ---- a drag in progress ----------------------------------------------
    if let Some(d) = drag {
        if !down {
            // Let go: the undo step asked for while dragging is taken now.
            world.resource_mut::<SplineToolState>().drag = None;
        } else if let Some(ray) = view.pointer_ray {
            let (o, dir) = (ray.origin, *ray.direction);
            let mut edited = spline.clone();
            let label = match d {
                SplineDrag::Knot { index, plane, grab } if index < n => {
                    let hit = if ctrl { surface_point(world, ray, target).or_else(|| plane.hit(o, dir)) } else { plane.hit(o, dir).map(|h| h + grab) };
                    if let Some(w) = hit {
                        edited.knots[index].position = inv.transform_point3(w);
                    }
                    "Move Knot"
                }
                SplineDrag::Tangent { index, side, plane } if index < n => {
                    if let Some(h) = plane.hit(o, dir) {
                        edited.set_tangent(index, side, inv.transform_vector3(h - knot_w[index]));
                    }
                    "Move Tangent"
                }
                SplineDrag::NewKnot { index, press, plane } if index < n => {
                    if pointer.is_some_and(|p| p.distance(press) > 4.0)
                        && let Some(h) = plane.hit(o, dir)
                    {
                        let out = inv.transform_vector3(h - knot_w[index]);
                        let k = &mut edited.knots[index];
                        k.mode = TangentMode::Mirrored;
                        k.tangent_out = out;
                        k.tangent_in = -out;
                    }
                    "Add Knot"
                }
                // The knot went away under the drag (undo): drop it.
                _ => {
                    world.resource_mut::<SplineToolState>().drag = None;
                    ""
                }
            };
            if edited != spline {
                if let Some(mut c) = world.get_mut::<Spline>(target) {
                    *c = edited;
                }
                world.resource_mut::<History>().request_commit(label);
            }
        }
    }

    // ---- what is under the mouse -------------------------------------------
    let handles: Vec<(TangentSide, Vec3)> = selected.map(|i| tangent_handles(&spline, i, &a)).unwrap_or_default();
    let hover = if drag.is_none() && pointer_ok {
        pointer.and_then(|p| {
            let near = |w: Vec3| proj.to_screen(w).map(|s| s.distance(p)).filter(|d| *d <= GRAB);
            let tangent = handles
                .iter()
                .filter_map(|(side, w)| near(*w).map(|d| (Hover::Tangent(selected.unwrap_or(0), *side), d)))
                .min_by(|x, y| x.1.total_cmp(&y.1));
            let knot = knot_w
                .iter()
                .enumerate()
                .filter_map(|(i, w)| near(*w).map(|d| (Hover::Knot(i), d)))
                .min_by(|x, y| x.1.total_cmp(&y.1));
            tangent.or(knot).map(|(h, _)| h).or_else(|| {
                if !alt || spline.segment_count() == 0 {
                    return None;
                }
                let lut = world.get::<SplineCache>(target).map(|c| c.lut.clone()).unwrap_or_else(|| SplineLut::new(&spline));
                let screen: Vec<Option<egui::Pos2>> = lut.points.iter().map(|q| proj.to_screen(a.transform_point3(*q))).collect();
                let mut best: Option<(f32, egui::Pos2, f32)> = None;
                for k in 0..screen.len().saturating_sub(1) {
                    let (Some(s0), Some(s1)) = (screen[k], screen[k + 1]) else { continue };
                    let (at, f) = on_segment(p, s0, s1);
                    let d = at.distance(p);
                    if d <= GRAB && best.is_none_or(|b| d < b.2) {
                        best = Some((lut.t[k] + (lut.t[k + 1] - lut.t[k]) * f, at, d));
                    }
                }
                best.map(|(t, at, _)| Hover::Curve(t, at))
            })
        })
    } else {
        None
    };

    // ---- a press -------------------------------------------------------------
    if pressed
        && pointer_ok
        && drag.is_none()
        && let Some(ray) = view.pointer_ray
    {
        let (o, dir) = (ray.origin, *ray.direction);
        let facing = |at: Vec3| Plane { point: at, normal: cam_forward };
        let mut started: Option<SplineDrag> = None;
        match hover {
            Some(Hover::Tangent(i, side)) if i < n => {
                started = Some(SplineDrag::Tangent { index: i, side, plane: facing(knot_w[i]) });
            }
            Some(Hover::Knot(i)) => {
                selected = Some(i);
                let plane = facing(knot_w[i]);
                let grab = plane.hit(o, dir).map_or(Vec3::ZERO, |h| knot_w[i] - h);
                started = Some(SplineDrag::Knot { index: i, plane, grab });
            }
            Some(Hover::Curve(t, _)) if alt => {
                let mut edited = spline.clone();
                if let Some(i) = edited.insert_on_curve(t) {
                    selected = Some(i);
                    if let Some(mut c) = world.get_mut::<Spline>(target) {
                        *c = edited;
                    }
                    world.resource_mut::<History>().request_commit("Insert Knot");
                }
                used = true;
            }
            // Alt on empty space: the camera orbits.
            _ if alt => {}
            _ => {
                // A new knot at the end: on a surface, else the ground, else
                // in front of the camera at the last knot's depth.
                let at = surface_point(world, ray, target)
                    .or_else(|| ground_point(o, dir))
                    .or_else(|| knot_w.last().and_then(|last| facing(*last).hit(o, dir)))
                    .unwrap_or(o + dir * 10.0);
                let mut edited = spline.clone();
                let index = edited.push_knot(inv.transform_point3(at));
                if let Some(mut c) = world.get_mut::<Spline>(target) {
                    *c = edited;
                }
                world.resource_mut::<History>().request_commit("Add Knot");
                selected = Some(index);
                if let Some(p) = pointer {
                    started = Some(SplineDrag::NewKnot { index, press: p, plane: facing(at) });
                }
                used = true;
            }
        }
        if started.is_some() {
            used = true;
        }
        let mut st = world.resource_mut::<SplineToolState>();
        st.selected = selected;
        if started.is_some() {
            st.drag = started;
        }
    }

    // ---- Delete removes the selected knot ------------------------------------
    if let Some(i) = selected
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.input_mut(|inp| inp.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
    {
        let mut edited = spline.clone();
        if edited.remove_knot(i) {
            if let Some(mut c) = world.get_mut::<Spline>(target) {
                *c = edited;
            }
            world.resource_mut::<History>().request_commit("Delete Knot");
        }
        let mut st = world.resource_mut::<SplineToolState>();
        st.selected = None;
        st.drag = None;
    }

    // ---- draw ------------------------------------------------------------------
    // (The curve itself is drawn by `spline_ops::draw_splines`.)
    let now = world.get::<Spline>(target).cloned().unwrap_or_default();
    let st_selected = world.resource::<SplineToolState>().selected.filter(|i| *i < now.knots.len());
    let active_drag = world.resource::<SplineToolState>().drag;
    if let Some(i) = st_selected {
        let at = a.transform_point3(now.knots[i].position);
        for (side, w) in tangent_handles(&now, i, &a) {
            let (Some(k), Some(h)) = (proj.to_screen(at), proj.to_screen(w)) else { continue };
            painter.line_segment([k, h], egui::Stroke::new(1.5f32, TANGENT));
            let on = hover == Some(Hover::Tangent(i, side)) || matches!(active_drag, Some(SplineDrag::Tangent { index, side: s2, .. }) if index == i && s2 == side);
            painter.circle(h, if on { 5.5 } else { 4.0 }, TANGENT, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
        }
    }
    for (i, k) in now.knots.iter().enumerate() {
        let Some(at) = proj.to_screen(a.transform_point3(k.position)) else { continue };
        let is_sel = st_selected == Some(i);
        let hovered = hover == Some(Hover::Knot(i));
        let fill = if is_sel { KNOT_SELECTED } else { KNOT };
        let r = if is_sel || hovered { 6.5 } else { 5.0 };
        painter.circle(at, r, fill, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
        if i == 0 && now.knots.len() > 1 {
            // The start: a ring around the first knot.
            painter.circle_stroke(at, r + 3.0, egui::Stroke::new(1.0f32, fill));
        }
    }
    if let Some(Hover::Curve(_, at)) = hover {
        painter.circle(at, 5.0, KNOT_SELECTED, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
        painter.text(at + egui::vec2(10.0, -10.0), egui::Align2::LEFT_BOTTOM, "Click: insert a knot", egui::FontId::proportional(12.0), KNOT_SELECTED);
    }
    if let (Some(h), Some(p)) = (hover, pointer) {
        let what = match h {
            Hover::Knot(_) => "Drag: move the knot (Ctrl: onto surfaces)",
            Hover::Tangent(..) => "Drag: the tangent",
            Hover::Curve(..) => "",
        };
        if !what.is_empty() {
            painter.text(p + egui::vec2(12.0, -12.0), egui::Align2::LEFT_BOTTOM, what, egui::FontId::proportional(12.0), KNOT_SELECTED);
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    used || hover.is_some()
}

// ---------------------------------------------------------------------------
// Inspector
// ---------------------------------------------------------------------------

/// The Inspector's body for spline components: the Spline card replaces the
/// generic fields (returns true); SplineAnimate gets its preview row above
/// them (returns false).
pub fn inspector_card(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity, t: TypeId) -> bool {
    if t == TypeId::of::<Spline>() {
        spline_card(ui, world, s, e);
        return true;
    }
    if t == TypeId::of::<SplineAnimate>() {
        animate_preview_row(ui, world, e);
    }
    false
}

/// Three numbers in a row; true when one changed.
fn vec3_row(ui: &mut egui::Ui, label: &str, v: &mut Vec3) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        let mut changed = false;
        for f in [&mut v.x, &mut v.y, &mut v.z] {
            changed |= ui.add(egui::DragValue::new(f).speed(0.05).max_decimals(3)).changed();
        }
        changed
    })
    .inner
}

/// Unity's Spline Inspector: Edit Spline, Closed, the knot list (position,
/// tangent mode) and the selected knot's tangents and rotation.
fn spline_card(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    world.init_resource::<SplineToolState>();
    let editing = s.scene_tool == SceneTool::Spline(e);
    let r = ui
        .add(egui::Button::new("✏ Edit Spline").selected(editing))
        .on_hover_text("Edit the knots in the Scene view: click to add, drag knots and tangents, Alt+click the curve to insert, Delete to remove (Unity's Spline tool)");
    if r.clicked() {
        s.scene_tool = if editing { SceneTool::None } else { SceneTool::Spline(e) };
    }
    let Some(original) = world.get::<Spline>(e).cloned() else { return };
    let mut spline = original.clone();
    let length = world.get::<SplineCache>(e).map(|c| c.lut.length()).unwrap_or_else(|| SplineLut::new(&spline).length());
    let was_selected = world.resource::<SplineToolState>().selected_for(e);
    let mut selected = was_selected.filter(|i| *i < spline.knots.len());
    let mut mode_change: Option<(usize, TangentMode)> = None;
    let mut remove: Option<usize> = None;
    ui.horizontal(|ui| {
        ui.checkbox(&mut spline.closed, "Closed").on_hover_text("The last knot joins the first");
        ui.weak(format!("{} knots, length {:.2}", spline.knots.len(), length));
    });
    if spline.knots.is_empty() {
        ui.weak("No knots yet: Edit Spline, then click in the Scene view.");
    }
    egui::Grid::new(("spline_knots", e)).num_columns(4).spacing([6.0, 2.0]).show(ui, |ui| {
        for (i, k) in spline.knots.iter_mut().enumerate() {
            let is_sel = selected == Some(i);
            if ui.selectable_label(is_sel, format!("#{i}")).on_hover_text("Select this knot (its tangents show in the Scene view)").clicked() {
                selected = if is_sel { None } else { Some(i) };
            }
            ui.horizontal(|ui| {
                for v in [&mut k.position.x, &mut k.position.y, &mut k.position.z] {
                    ui.add(egui::DragValue::new(v).speed(0.05).max_decimals(3));
                }
            });
            let mut mode = k.mode;
            egui::ComboBox::from_id_salt(("knot_mode", e, i)).selected_text(mode.label()).width(90.0).show_ui(ui, |ui| {
                for m in TangentMode::ALL {
                    ui.selectable_value(&mut mode, m, m.label());
                }
            });
            if mode != k.mode {
                mode_change = Some((i, mode));
            }
            if ui.small_button("✖").on_hover_text("Remove this knot").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some((i, m)) = mode_change {
        spline.set_mode(i, m);
    }
    if let Some(i) = selected {
        ui.separator();
        ui.label(format!("Knot #{i}"));
        let k = spline.knots[i];
        if k.mode.is_bezier() {
            let (mut tin, mut tout) = (k.tangent_in, k.tangent_out);
            if vec3_row(ui, "Tangent In", &mut tin) {
                spline.set_tangent(i, TangentSide::In, tin);
            }
            if vec3_row(ui, "Tangent Out", &mut tout) {
                spline.set_tangent(i, TangentSide::Out, tout);
            }
        } else if k.mode == TangentMode::Auto {
            ui.weak("Auto: smooth, the tangents come from the neighbouring knots.");
        } else {
            ui.weak("Linear: straight lines to the neighbouring knots.");
        }
        let (y, x, z) = k.rotation.to_euler(EulerRot::YXZ);
        let mut deg = Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees());
        if vec3_row(ui, "Rotation", &mut deg) {
            spline.knots[i].rotation = Quat::from_euler(EulerRot::YXZ, deg.y.to_radians(), deg.x.to_radians(), deg.z.to_radians());
        }
    }
    if ui.button("➕ Add Knot").on_hover_text("A knot 2 m past the last one").clicked() {
        let next = match spline.knots.as_slice() {
            [] => Vec3::ZERO,
            [one] => one.position + Vec3::X * 2.0,
            [.., p, q] => q.position + (q.position - p.position).normalize_or(Vec3::X) * 2.0,
        };
        selected = Some(spline.push_knot(next));
    }
    if let Some(i) = remove {
        spline.remove_knot(i);
        selected = match selected {
            Some(sel) if sel == i => None,
            Some(sel) if sel > i => Some(sel - 1),
            other => other,
        };
    }
    if selected != was_selected {
        world.resource_mut::<SplineToolState>().select(e, selected);
    }
    if spline != original {
        if let Some(mut c) = world.get_mut::<Spline>(e) {
            *c = spline;
        }
        world.resource_mut::<History>().request_commit("Edit Spline");
    }
}

/// SplineAnimate's edit-mode preview: a stand-in runs along the path
/// (`spline_ops::SplinePreview`); the slider scrubs it.
fn animate_preview_row(ui: &mut egui::Ui, world: &mut World, e: Entity) {
    world.init_resource::<SplinePreview>();
    let (running, playing, progress) = match &world.resource::<SplinePreview>().run {
        Some(r) if r.entity == e => (true, r.playing, r.progress),
        _ => (false, false, 0.0),
    };
    let target = spline_ops::animate_target(world, e);
    ui.horizontal(|ui| {
        let has = target.is_some();
        if playing {
            if ui.button("⏸ Pause").on_hover_text("Pause the preview").clicked() {
                spline_ops::preview_pause(world);
            }
        } else if ui
            .add_enabled(has, egui::Button::new("▶ Preview"))
            .on_hover_text("Run a stand-in along the path in the Scene view (the object itself stays)")
            .clicked()
        {
            spline_ops::preview_play(world, e);
        }
        if ui.add_enabled(running, egui::Button::new("⏹ Stop")).on_hover_text("End the preview").clicked() {
            spline_ops::preview_stop(world);
        }
        let mut p = progress;
        if ui.add_enabled(has, egui::Slider::new(&mut p, 0.0..=1.0)).on_hover_text("Scrub along the path").changed() {
            spline_ops::preview_seek(world, e, p);
        }
    });
    if target.is_none() {
        ui.weak("No spline to follow: name the object with the Spline in 'spline', or put this object under it.");
    }
}

// ---------------------------------------------------------------------------
// GameObject > Spline
// ---------------------------------------------------------------------------

/// The Create menu's Spline entries.
pub fn create_menu(ui: &mut egui::Ui, s: &mut EditorUiState, parent: Option<Entity>) {
    if ui.button("Spline").on_hover_text("A curve with three knots (Unity's GameObject > Spline)").clicked() {
        s.queue(move |w| {
            let e = spline_ops::create_spline(w, SplineStart::Curve, None, None, parent);
            w.resource_mut::<Selection>().set(e);
            crate::history::commit(w, "Create Spline");
        });
    }
    if ui.button("Draw Spline").on_hover_text("An empty spline with the Spline tool on: click in the Scene view to add knots").clicked() {
        s.queue(move |w| {
            let e = spline_ops::create_spline(w, SplineStart::Empty, None, None, parent);
            w.resource_mut::<Selection>().set(e);
            crate::history::commit(w, "Create Spline");
            w.resource_mut::<EditorUiState>().scene_tool = SceneTool::Spline(e);
        });
    }
}
