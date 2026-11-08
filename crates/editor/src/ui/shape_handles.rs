//! Unity's Edit Collider in the Scene view: a dot on each face of a box, on
//! a sphere's radius, and on a capsule's or cylinder's radius and ends. A
//! drag moves that face (or end) and keeps the opposite one where it was;
//! a radius dot sets the radius. The component's crate says how to read and
//! write the shape (`editor_runtime::shape_edit`); the Inspector card's Edit
//! button turns the dots on ([`inspector_button`]).

use std::any::TypeId;

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::shape_edit::{EditShape, ShapeEditor, ShapeEditors};

use super::EditorUiState;
use crate::history::History;
use crate::state::Selection;

/// The shape being edited: `component` of `entity` (the Inspector's Edit
/// button). Its dots show while the object is the selected one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeEdit {
    pub entity: Entity,
    pub component: TypeId,
}

/// One dot: the local axis it sits on (0 = X, 1 = Y, 2 = Z), which side,
/// and what it moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Handle {
    pub axis: usize,
    pub sign: f32,
    pub part: Part,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// A box face: size and center along the axis.
    Face,
    /// A sphere's, capsule's or cylinder's radius.
    Radius,
    /// A capsule's or cylinder's end: its length / height and center.
    End,
}

/// A drag in progress: the dot, and the shape and pose it started from.
#[derive(Clone, Copy, Debug)]
pub struct HandleDrag {
    handle: Handle,
    start: EditShape,
    pose: Pose,
}

/// Where the shape sits in the world: its center, the world directions of
/// the object's local axes, and their scale.
#[derive(Clone, Copy, Debug)]
struct Pose {
    center: Vec3,
    axes: [Vec3; 3],
    scale: Vec3,
}

impl Pose {
    fn of(gt: &GlobalTransform, local_center: Vec3) -> Self {
        let m = gt.affine().matrix3;
        let cols = [Vec3::from(m.x_axis), Vec3::from(m.y_axis), Vec3::from(m.z_axis)];
        let fallback = [Vec3::X, Vec3::Y, Vec3::Z];
        Pose {
            center: gt.transform_point(local_center),
            axes: [0, 1, 2].map(|i| cols[i].try_normalize().unwrap_or(fallback[i])),
            scale: Vec3::new(cols[0].length(), cols[1].length(), cols[2].length()).max(Vec3::splat(1e-6)),
        }
    }

    fn dir(&self, h: Handle) -> Vec3 {
        self.axes[h.axis] * h.sign
    }
}

/// The dots a shape has.
pub fn handles(shape: &EditShape) -> Vec<Handle> {
    let pair = |axis: usize, part: Part| [1.0, -1.0].map(|sign| Handle { axis, sign, part });
    match shape {
        EditShape::Box { .. } => (0..3).flat_map(|a| pair(a, Part::Face)).collect(),
        EditShape::Sphere { .. } => (0..3).flat_map(|a| pair(a, Part::Radius)).collect(),
        EditShape::Capsule { .. } | EditShape::Cylinder { .. } => {
            [pair(0, Part::Radius), pair(2, Part::Radius), pair(1, Part::End)].into_iter().flatten().collect()
        }
    }
}

/// How far a dot sits from the shape's center, in world units (round
/// shapes take the largest scale, as the Scene view draws them).
fn extent(shape: &EditShape, h: Handle, scale: Vec3) -> f32 {
    let radial = scale.x.max(scale.z);
    match (*shape, h.part) {
        (EditShape::Box { size, .. }, _) => size[h.axis] * scale[h.axis] / 2.0,
        (EditShape::Sphere { radius, .. }, _) => radius * scale.max_element(),
        (EditShape::Capsule { radius, .. } | EditShape::Cylinder { radius, .. }, Part::Radius) => radius * radial,
        (EditShape::Capsule { radius, length, .. }, _) => length * scale.y / 2.0 + radius * radial,
        (EditShape::Cylinder { height, .. }, _) => height * scale.y / 2.0,
    }
}

/// The smallest size, radius or length a drag leaves (world units).
const MIN_SIZE: f32 = 0.01;

/// The shape after dragging dot `h` of `start` to `p` world units from the
/// start's center along the dot's direction. The opposite face or end stays.
pub fn dragged(start: EditShape, h: Handle, p: f32, scale: Vec3) -> EditShape {
    let radial = scale.x.max(scale.z);
    let k = h.axis;
    // Move the center `shift` world units along the dot's direction.
    let moved = |center: Vec3, shift: f32| {
        let mut c = center;
        c[k] += h.sign * shift / scale[k];
        c
    };
    match start {
        EditShape::Box { center, size } => {
            let half = size[k] * scale[k] / 2.0;
            // From the opposite face to the dragged one.
            let len = (p + half).max(MIN_SIZE);
            let mut size = size;
            size[k] = len / scale[k];
            EditShape::Box { center: moved(center, len / 2.0 - half), size }
        }
        EditShape::Sphere { center, .. } => EditShape::Sphere { center, radius: p.max(MIN_SIZE) / scale.max_element() },
        EditShape::Capsule { center, radius, length } => match h.part {
            Part::Radius => EditShape::Capsule { center, radius: p.max(MIN_SIZE) / radial, length },
            _ => {
                let cap = radius * radial;
                let tip = length * scale.y / 2.0 + cap;
                // From the opposite tip; never shorter than the two caps.
                let total = (p + tip).max(2.0 * cap + MIN_SIZE);
                EditShape::Capsule { center: moved(center, total / 2.0 - tip), radius, length: (total - 2.0 * cap) / scale.y }
            }
        },
        EditShape::Cylinder { center, radius, height } => match h.part {
            Part::Radius => EditShape::Cylinder { center, radius: p.max(MIN_SIZE) / radial, height },
            _ => {
                let half = height * scale.y / 2.0;
                let len = (p + half).max(MIN_SIZE);
                EditShape::Cylinder { center: moved(center, len / 2.0 - half), radius, height: len / scale.y }
            }
        },
    }
}

/// The `s` of the point on the line `center + s * dir` nearest to the ray
/// (None when they are parallel). Both directions are unit length.
fn along_line(center: Vec3, dir: Vec3, ray_origin: Vec3, ray_dir: Vec3) -> Option<f32> {
    let w0 = center - ray_origin;
    let b = dir.dot(ray_dir);
    let denom = 1.0 - b * b;
    if denom < 1e-5 {
        return None;
    }
    Some((b * ray_dir.dot(w0) - dir.dot(w0)) / denom)
}

/// The Scene view's camera, mapped onto the view's rectangle (as the
/// transform gizmo maps it).
struct View {
    clip_from_world: Mat4,
    world_from_clip: Mat4,
    rect: egui::Rect,
}

impl View {
    fn new(camera: &Camera, cam_t: &GlobalTransform, rect: egui::Rect) -> Self {
        let clip_from_world = camera.clip_from_view() * cam_t.to_matrix().inverse();
        View { clip_from_world, world_from_clip: clip_from_world.inverse(), rect }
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

    /// The ray under a screen point. (Bevy's depth is reversed: the near
    /// plane is at 1.)
    fn ray(&self, s: egui::Pos2) -> Option<(Vec3, Vec3)> {
        let nx = (s.x - self.rect.min.x) / self.rect.width() * 2.0 - 1.0;
        let ny = 1.0 - (s.y - self.rect.min.y) / self.rect.height() * 2.0;
        let near = self.world_from_clip.project_point3(Vec3::new(nx, ny, 1.0));
        let farther = self.world_from_clip.project_point3(Vec3::new(nx, ny, 0.5));
        Some((near, (farther - near).try_normalize()?))
    }
}

/// How close (points) the pointer must be to grab a dot.
const GRAB: f32 = 8.0;
const DOT: egui::Color32 = egui::Color32::from_rgb(120, 230, 120);
const DOT_ACTIVE: egui::Color32 = egui::Color32::from_rgb(255, 230, 90);

/// Draw and drag the edited shape's dots. Returns whether they have the
/// pointer (then a click doesn't select and a drag doesn't box-select).
pub fn scene_handles(
    ui: &egui::Ui,
    world: &mut World,
    s: &mut EditorUiState,
    rect: egui::Rect,
    camera: &Camera,
    cam_t: &GlobalTransform,
    pointer_in: bool,
) -> bool {
    let Some(edit) = s.shape_edit else { return false };
    if world.resource::<Selection>().primary() != Some(edit.entity) {
        s.shape_drag = None;
        return false;
    }
    let Some(editor) = world.get_resource::<ShapeEditors>().and_then(|r| r.get(edit.component)) else { return false };
    let Some(gt) = world.get::<GlobalTransform>(edit.entity).copied() else { return false };
    let Some(mut shape) = (editor.read)(world, edit.entity) else { return false };
    let view = View::new(camera, cam_t, rect);
    let (pointer, down, pressed) = ui.input(|i| {
        (i.pointer.hover_pos(), i.pointer.button_down(egui::PointerButton::Primary), i.pointer.button_pressed(egui::PointerButton::Primary))
    });

    if let Some(drag) = s.shape_drag {
        if !down {
            // Let go: the undo step was asked for while dragging.
            s.shape_drag = None;
        } else if let Some((o, d)) = pointer.and_then(|p| view.ray(p))
            && let Some(p) = along_line(drag.pose.center, drag.pose.dir(drag.handle), o, d)
        {
            let new = dragged(drag.start, drag.handle, p, drag.pose.scale);
            if new != shape {
                (editor.write)(world, edit.entity, new);
                world.resource_mut::<History>().request_commit(editor.label);
                shape = new;
            }
        }
    }

    let pose = Pose::of(&gt, shape.center());
    let dots: Vec<(Handle, egui::Pos2)> = handles(&shape)
        .into_iter()
        .filter_map(|h| view.to_screen(pose.center + pose.dir(h) * extent(&shape, h, pose.scale)).map(|at| (h, at)))
        .collect();
    let hovered = if s.shape_drag.is_none() && pointer_in {
        pointer.and_then(|p| {
            dots.iter()
                .map(|(h, at)| (*h, at.distance(p)))
                .filter(|(_, d)| *d <= GRAB)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(h, _)| h)
        })
    } else {
        None
    };
    if let Some(h) = hovered
        && pressed
    {
        s.shape_drag = Some(HandleDrag { handle: h, start: shape, pose });
    }
    let active = s.shape_drag.map(|d| d.handle).or(hovered);
    let painter = ui.painter_at(rect);
    for (h, at) in &dots {
        let on = active == Some(*h);
        painter.circle(*at, if on { 6.0 } else { 4.5 }, if on { DOT_ACTIVE } else { DOT }, egui::Stroke::new(1.0f32, egui::Color32::BLACK));
    }
    if let Some(h) = active {
        let what = match h.part {
            Part::Face => "Drag: move this face",
            Part::Radius => "Drag: radius",
            Part::End => "Drag: move this end",
        };
        if let Some((_, at)) = dots.iter().find(|(d, _)| *d == h) {
            painter.text(*at + egui::vec2(10.0, -10.0), egui::Align2::LEFT_BOTTOM, what, egui::FontId::proportional(12.0), DOT_ACTIVE);
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    s.shape_drag.is_some() || hovered.is_some()
}

/// The Inspector card's Edit button (Unity's Edit Collider): the Scene view
/// shows the shape's dots while it is on.
pub fn inspector_button(ui: &mut egui::Ui, world: &World, s: &mut EditorUiState, e: Entity, component: TypeId, editor: ShapeEditor) {
    let target = ShapeEdit { entity: e, component };
    let on = s.shape_edit == Some(target);
    let has_handles = (editor.read)(world, e).is_some();
    let r = ui
        .add_enabled(has_handles, egui::Button::new(format!("✏ {}", editor.label)).selected(on))
        .on_hover_text("Drag the dots in the Scene view: each moves a face, the radius or an end (Unity's Edit Collider)")
        .on_disabled_hover_text("This shape has no handles: pick Box, Sphere, Capsule or Cylinder");
    if r.clicked() {
        s.shape_edit = (!on).then_some(target);
        s.shape_drag = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACE_X: Handle = Handle { axis: 0, sign: 1.0, part: Part::Face };

    #[test]
    fn a_box_face_moves_and_the_opposite_face_stays() {
        let start = EditShape::Box { center: Vec3::ZERO, size: Vec3::ONE };
        let got = dragged(start, FACE_X, 1.0, Vec3::ONE);
        assert_eq!(got, EditShape::Box { center: Vec3::new(0.25, 0.0, 0.0), size: Vec3::new(1.5, 1.0, 1.0) });
        // Scaled 2x, the -X face: the +X face stays at +1 world unit.
        let minus_x = Handle { sign: -1.0, ..FACE_X };
        let got = dragged(start, minus_x, 2.0, Vec3::new(2.0, 1.0, 1.0));
        assert_eq!(got, EditShape::Box { center: Vec3::new(-0.25, 0.0, 0.0), size: Vec3::new(1.5, 1.0, 1.0) });
        // Dragged through the opposite face: the smallest size, still there.
        let EditShape::Box { size, center } = dragged(start, FACE_X, -3.0, Vec3::ONE) else { unreachable!() };
        assert!((size.x - MIN_SIZE).abs() < 1e-6 && (center.x - (MIN_SIZE / 2.0 - 0.5)).abs() < 1e-6);
    }

    #[test]
    fn a_capsule_end_moves_and_the_other_tip_stays() {
        let start = EditShape::Capsule { center: Vec3::ZERO, radius: 0.5, length: 1.0 };
        let top = Handle { axis: 1, sign: 1.0, part: Part::End };
        let got = dragged(start, top, 2.0, Vec3::ONE);
        assert_eq!(got, EditShape::Capsule { center: Vec3::new(0.0, 0.5, 0.0), radius: 0.5, length: 2.0 });
        let side = Handle { axis: 2, sign: -1.0, part: Part::Radius };
        let got = dragged(start, side, 0.8, Vec3::new(2.0, 1.0, 1.0));
        assert_eq!(got, EditShape::Capsule { center: Vec3::ZERO, radius: 0.4, length: 1.0 });
    }

    #[test]
    fn a_sphere_radius_takes_the_largest_scale() {
        let start = EditShape::Sphere { center: Vec3::Y, radius: 1.0 };
        let got = dragged(start, Handle { axis: 1, sign: -1.0, part: Part::Radius }, 3.0, Vec3::new(1.0, 2.0, 1.0));
        assert_eq!(got, EditShape::Sphere { center: Vec3::Y, radius: 1.5 });
    }

    #[test]
    fn dots_sit_where_the_shape_is_drawn() {
        let shape = EditShape::Cylinder { center: Vec3::ZERO, radius: 0.5, height: 2.0 };
        let scale = Vec3::new(2.0, 3.0, 1.0);
        let top = Handle { axis: 1, sign: 1.0, part: Part::End };
        assert_eq!(extent(&shape, top, scale), 3.0);
        assert_eq!(extent(&shape, Handle { axis: 0, sign: 1.0, part: Part::Radius }, scale), 1.0);
        assert_eq!(handles(&shape).len(), 6);
    }

    #[test]
    fn the_nearest_point_on_an_axis_to_a_ray() {
        // A ray down -Z through x = 2 meets the X axis at s = 2.
        let s = along_line(Vec3::ZERO, Vec3::X, Vec3::new(2.0, 0.0, 10.0), Vec3::NEG_Z).unwrap();
        assert!((s - 2.0).abs() < 1e-5);
        assert_eq!(along_line(Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X), None);
    }
}
