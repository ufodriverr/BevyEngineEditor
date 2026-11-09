//! Editing UI objects in the Game view while editing (Unity's Rect tool on
//! a canvas): a click selects the topmost UI object under the pointer (Ctrl
//! adds to the selection), dragging it moves it (with every selected UI
//! object), the handles on the selected one's edges and corners resize it,
//! just outside a corner turns it around its pivot (Shift: 15 degree
//! steps), and the pivot's circle moves the pivot (the rectangle stays; in
//! the Scene bar's Pivot mode, Unity's Tool Handle Position).
//! Moving edges and centres snap to the parent's and the siblings' edges and
//! centres (guide lines show where; Alt turns it off). Values are canvas
//! pixels, rounded to whole pixels; one undo step per drag. Canvases show
//! their outline. With Visualize on, arrows show where keys and a gamepad
//! move the focus between controls (Unity's Navigation ▸ Visualize).
//!
//! UI on a world-space canvas is in the 3D world, not on the Game view's
//! picture: it is left out here (move the canvas with the Scene view's
//! gizmo; edit its objects in the Inspector).

use bevy::prelude::*;
use bevy::ui::{ComputedNode, ComputedStackIndex, ComputedUiRenderTargetInfo, ComputedUiTargetCamera, UiGlobalTransform};
use bevy_egui::egui;
use editor_runtime::EditorOnly;
use editor_runtime::ui_rect::{CanvasScale, NavDirection, RectTransform, UiNavArrows, WorldCanvasCamera, WorldSpaceCanvas};

use crate::state::Selection;

/// The editor's UI-editing switches (not saved with the scene).
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct UiEditSettings {
    /// Draw the navigation arrows between controls (Unity's Visualize).
    pub visualize_navigation: bool,
}

impl UiEditSettings {
    pub fn visualize(world: &World) -> bool {
        world.get_resource::<UiEditSettings>().is_some_and(|s| s.visualize_navigation)
    }

    pub fn set_visualize(world: &mut World, on: bool) {
        let mut s = world.get_resource_or_insert_with(UiEditSettings::default);
        if s.visualize_navigation != on {
            s.visualize_navigation = on;
        }
    }
}

/// A UI object's rectangle on screen: its centre, half its size (with its
/// scale) and its turn, in egui points (y down; a positive angle turns
/// clockwise on screen).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    center: egui::Pos2,
    half: egui::Vec2,
    angle: f32,
}

fn turn(v: egui::Vec2, angle: f32) -> egui::Vec2 {
    let (s, c) = angle.sin_cos();
    egui::vec2(v.x * c - v.y * s, v.x * s + v.y * c)
}

impl Frame {
    fn to_screen(&self, local: egui::Vec2) -> egui::Pos2 {
        self.center + turn(local, self.angle)
    }

    fn to_local(&self, p: egui::Pos2) -> egui::Vec2 {
        turn(p - self.center, -self.angle)
    }

    fn contains(&self, p: egui::Pos2) -> bool {
        let l = self.to_local(p);
        l.x.abs() <= self.half.x && l.y.abs() <= self.half.y
    }

    fn corners(&self) -> [egui::Pos2; 4] {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(sx, sy)| self.to_screen(egui::vec2(sx * self.half.x, sy * self.half.y)))
    }

    /// The axis-aligned box around it.
    fn bounds(&self) -> egui::Rect {
        egui::Rect::from_points(&self.corners())
    }

    /// The point at `pivot` (shares of the rectangle, x right, y up).
    fn pivot_point(&self, pivot: Vec2) -> egui::Pos2 {
        self.to_screen(egui::vec2((pivot.x - 0.5) * 2.0 * self.half.x, (0.5 - pivot.y) * 2.0 * self.half.y))
    }

    /// Is `p` just outside a corner (where Unity's rect tool rotates)?
    fn rotate_zone(&self, p: egui::Pos2) -> bool {
        let l = self.to_local(p);
        let outside = l.x.abs() > self.half.x || l.y.abs() > self.half.y;
        let to_corner = egui::vec2(l.x.abs() - self.half.x, l.y.abs() - self.half.y);
        outside && to_corner.length() <= ROTATE_REACH
    }
}

/// A drag in progress: what was grabbed and the object's RectTransform
/// when it started.
#[derive(Clone, Debug)]
pub struct UiDrag {
    entity: Entity,
    grab: Grab,
    start: RectTransform,
    /// Canvas pixels per egui point, per axis.
    per_point: Vec2,
    /// The object on screen when the drag started (its box, and its frame).
    start_rect: egui::Rect,
    frame: Frame,
    /// The pivot on screen when the drag started (rotation turns around it).
    pivot_screen: egui::Pos2,
    /// Where the press was.
    press: egui::Pos2,
    /// What it snaps to: the parent's and siblings' edges and centres, in
    /// points (x lines, y lines).
    snap_x: Vec<f32>,
    snap_y: Vec<f32>,
    /// Move: every selected object that moves (each with its start and
    /// canvas pixels per point); an object under another selected one moves
    /// with it.
    movers: Vec<(Entity, RectTransform, Vec2)>,
}

/// Points within which an edge or centre snaps to a line.
const SNAP: f32 = 6.0;
/// How far outside a corner the rotate grip reaches, in points.
const ROTATE_REACH: f32 = 18.0;
/// The pivot circle's radius, in points.
const PIVOT_RADIUS: f32 = 5.0;
/// Shift while rotating: steps of this many degrees.
const ROTATE_STEP: f32 = 15.0;

fn lines(r: egui::Rect) -> ([f32; 3], [f32; 3]) {
    ([r.left(), r.center().x, r.right()], [r.top(), r.center().y, r.bottom()])
}

/// `start` (on screen) after a drag of `delta` points.
fn moved_rect(start: egui::Rect, grab: Grab, delta: egui::Vec2) -> egui::Rect {
    match grab {
        Grab::Move => start.translate(delta),
        Grab::Handle(hx, hy) => {
            let mut r = start;
            match hx {
                -1 => r.min.x += delta.x,
                1 => r.max.x += delta.x,
                _ => {}
            }
            match hy {
                -1 => r.min.y += delta.y,
                1 => r.max.y += delta.y,
                _ => {}
            }
            r
        }
        Grab::Rotate | Grab::Pivot => start,
    }
}

/// The nearest line within [`SNAP`] of one of `moving`: (correction, line).
fn nearest(moving: &[f32], targets: &[f32]) -> Option<(f32, f32)> {
    moving
        .iter()
        .flat_map(|m| targets.iter().map(move |t| (t - m, *t)))
        .filter(|(d, _)| d.abs() <= SNAP)
        .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
}

/// The drag's delta pulled onto the nearest snap lines, and the lines it
/// snapped to (x, y).
fn snapped(d: &UiDrag, delta: egui::Vec2) -> (egui::Vec2, Option<f32>, Option<f32>) {
    let r = moved_rect(d.start_rect, d.grab, delta);
    let ([l, cx, rt], [t, cy, b]) = lines(r);
    let (xs, ys): (Vec<f32>, Vec<f32>) = match d.grab {
        Grab::Move => (vec![l, cx, rt], vec![t, cy, b]),
        Grab::Handle(hx, hy) => (
            match hx {
                -1 => vec![l],
                1 => vec![rt],
                _ => vec![],
            },
            match hy {
                -1 => vec![t],
                1 => vec![b],
                _ => vec![],
            },
        ),
        Grab::Rotate | Grab::Pivot => (vec![], vec![]),
    };
    let x = nearest(&xs, &d.snap_x);
    let y = nearest(&ys, &d.snap_y);
    (delta + egui::vec2(x.map_or(0.0, |s| s.0), y.map_or(0.0, |s| s.0)), x.map(|s| s.1), y.map(|s| s.1))
}

/// What a drag changes. A handle is (-1 left, 0, 1 right) × (-1 top, 0,
/// 1 bottom) of the object's own (turned) rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Move,
    Handle(i8, i8),
    /// Turn it around its pivot (just outside a corner).
    Rotate,
    /// Move its pivot (the rectangle stays).
    Pivot,
}

/// A UI object on screen.
struct Shown {
    entity: Entity,
    frame: Frame,
    /// The box around it (the frame itself when it isn't turned).
    rect: egui::Rect,
    stack: u32,
    /// Canvas pixels per egui point.
    per_point: Vec2,
    pivot: Vec2,
}

fn canvas_scale(world: &World, e: Entity) -> f32 {
    let mut at = Some(e);
    while let Some(x) = at {
        if let Some(s) = world.get::<CanvasScale>(x) {
            return s.0;
        }
        at = world.get::<ChildOf>(x).map(|c| c.parent());
    }
    1.0
}

/// A laid-out node's frame inside `game` (the Game view's picture), and
/// egui points per physical pixel; `None` when it isn't on the picture
/// (no size, or drawn into a world-space canvas's texture).
fn node_frame(
    world: &World,
    game: egui::Rect,
    node: &ComputedNode,
    gt: &UiGlobalTransform,
    info: &ComputedUiRenderTargetInfo,
    camera: Option<Entity>,
) -> Option<(Frame, Vec2)> {
    if camera.is_some_and(|c| world.get::<WorldCanvasCamera>(c).is_some()) {
        return None;
    }
    let size = node.size();
    let target = info.physical_size().as_vec2();
    if size.x <= 0.0 || size.y <= 0.0 || target.x <= 0.0 || target.y <= 0.0 {
        return None;
    }
    // Points per physical pixel of the game's picture.
    let k = Vec2::new(game.width(), game.height()) / target;
    let (scale, angle, translation) = gt.to_scale_angle_translation();
    let center = game.min + egui::vec2(translation.x * k.x, translation.y * k.y);
    let half = egui::vec2(size.x * scale.x.abs() * k.x, size.y * scale.y.abs() * k.y) / 2.0;
    Some((Frame { center, half, angle }, k))
}

/// Every laid-out, visible UI object on the Game view's picture, back to
/// front, with its frame in egui points inside `game`.
fn shown(world: &mut World, game: egui::Rect) -> Vec<Shown> {
    let mut q = world.query_filtered::<(
        Entity,
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiRenderTargetInfo,
        Option<&ComputedUiTargetCamera>,
        Option<&ComputedStackIndex>,
        &InheritedVisibility,
        &RectTransform,
    ), Without<EditorOnly>>();
    let found: Vec<_> = q
        .iter(world)
        .filter(|(.., visible, _)| visible.get())
        .map(|(e, node, gt, info, cam, stack, _, rect)| (e, *node, *gt, *info, cam.and_then(|c| c.get()), stack.map_or(0, |s| s.0), rect.pivot))
        .collect();
    let mut out: Vec<Shown> = found
        .into_iter()
        .filter_map(|(entity, node, gt, info, camera, stack, pivot)| {
            let (frame, k) = node_frame(world, game, &node, &gt, &info, camera)?;
            let per_point = Vec2::ONE / k / info.scale_factor().max(1e-6) / canvas_scale(world, entity).max(1e-6);
            Some(Shown { entity, frame, rect: frame.bounds(), stack, per_point, pivot })
        })
        .collect();
    out.sort_by_key(|s| s.stack);
    out
}

const HANDLE: f32 = 7.0;

fn handles(frame: Frame) -> impl Iterator<Item = ((i8, i8), egui::Rect)> {
    [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)].into_iter().map(move |(hx, hy): (i8, i8)| {
        let p = frame.to_screen(egui::vec2(hx as f32 * frame.half.x, hy as f32 * frame.half.y));
        ((hx, hy), egui::Rect::from_center_size(p, egui::Vec2::splat(HANDLE)))
    })
}

/// Whole pixels (and 0 rather than -0, which the Inspector would show).
fn whole(v: f32) -> f32 {
    v.round() + 0.0
}

/// `start` moved or resized by a drag of `delta` points (`per_point`:
/// canvas pixels per point). A turned or scaled object resizes along its
/// own sides, the opposite side staying where it is.
fn dragged(start: &RectTransform, grab: Grab, delta: egui::Vec2, per_point: Vec2) -> RectTransform {
    // Canvas pixels, y up.
    let d = Vec2::new(delta.x * per_point.x, -delta.y * per_point.y);
    let mut r = start.clone();
    match grab {
        Grab::Move => r.anchored_position = (start.anchored_position + d).map(whole),
        Grab::Handle(hx, hy) if start.rotation == 0.0 && start.scale == Vec2::ONE => {
            let (mut min, mut max) = (start.offset_min(), start.offset_max());
            match hx {
                -1 => min.x = whole(min.x + d.x),
                1 => max.x = whole(max.x + d.x),
                _ => {}
            }
            match hy {
                -1 => max.y = whole(max.y + d.y),
                1 => min.y = whole(min.y + d.y),
                _ => {}
            }
            r.set_offsets(min, max);
        }
        Grab::Handle(hx, hy) => {
            // In the object's own (turned, unscaled) frame.
            let theta = start.rotation.to_radians();
            let scale = Vec2::new(nonzero(start.scale.x), nonzero(start.scale.y));
            let local = Vec2::from_angle(-theta).rotate(d) / scale;
            let (mut dmin, mut dmax) = (Vec2::ZERO, Vec2::ZERO);
            match hx {
                -1 => dmin.x = local.x,
                1 => dmax.x = local.x,
                _ => {}
            }
            match hy {
                -1 => dmax.y = local.y,
                1 => dmin.y = local.y,
                _ => {}
            }
            // The pivot moves by its share of each moved side.
            let pivot_move = (Vec2::ONE - start.pivot) * dmin + start.pivot * dmax;
            r.size_delta = start.size_delta + dmax - dmin;
            r.anchored_position = start.anchored_position + Vec2::from_angle(theta).rotate(pivot_move * scale);
        }
        Grab::Rotate | Grab::Pivot => {}
    }
    r
}

fn nonzero(v: f32) -> f32 {
    if v.abs() < 1e-6 { 1e-6f32.copysign(v) } else { v }
}

/// `start` turned by the pointer going from `from` to `to` around the
/// pivot (screen angles, radians, y down); `snap`: whole steps of
/// [`ROTATE_STEP`] degrees.
fn rotated(start: &RectTransform, from: f32, to: f32, snap: bool) -> RectTransform {
    let mut turn = to - from;
    // The shorter way round (the angles wrap at half a turn).
    while turn > std::f32::consts::PI {
        turn -= std::f32::consts::TAU;
    }
    while turn < -std::f32::consts::PI {
        turn += std::f32::consts::TAU;
    }
    // Clockwise on screen is a negative (Unity) rotation.
    let mut degrees = start.rotation - turn.to_degrees();
    if snap {
        degrees = (degrees / ROTATE_STEP).round() * ROTATE_STEP;
    }
    // Into -180..180, two decimals.
    degrees = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    RectTransform { rotation: (degrees * 100.0).round() / 100.0 + 0.0, ..start.clone() }
}

/// `start` with its pivot at `pivot` (shares of it), the rectangle staying
/// where it is on screen; `size` is its size in canvas pixels.
fn with_pivot(start: &RectTransform, pivot: Vec2, size: Vec2) -> RectTransform {
    let dp = pivot - start.pivot;
    // The anchors' reference point moves with the pivot too.
    let span = size - start.size_delta;
    let turned = Vec2::from_angle(start.rotation.to_radians()).rotate(dp * size * start.scale);
    RectTransform { pivot, anchored_position: start.anchored_position + turned - dp * span, ..start.clone() }
}

/// The pivot (shares of the rectangle) under the pointer at local `l`
/// (points, from the centre, y down) in a rectangle `half` points from its
/// centre to its sides: snapped to the edges and the middle within
/// [`SNAP`] points, else to hundredths.
fn pivot_under(l: egui::Vec2, half: egui::Vec2) -> Vec2 {
    let axis = |offset: f32, half: f32, flip: bool| {
        let size = (2.0 * half).max(1e-3);
        let share = offset / size + 0.5;
        let share = if flip { 1.0 - share } else { share };
        let snapped = [0.0, 0.5, 1.0].into_iter().find(|s| ((share - s) * size).abs() <= SNAP);
        snapped.unwrap_or((share * 100.0).round() / 100.0)
    };
    Vec2::new(axis(l.x, half.x, false), axis(l.y, half.y, true))
}

fn cursor_for(grab: Grab) -> egui::CursorIcon {
    match grab {
        Grab::Move => egui::CursorIcon::Move,
        Grab::Handle(0, _) => egui::CursorIcon::ResizeVertical,
        Grab::Handle(_, 0) => egui::CursorIcon::ResizeHorizontal,
        Grab::Handle(hx, hy) if hx == hy => egui::CursorIcon::ResizeNwSe,
        Grab::Handle(..) => egui::CursorIcon::ResizeNeSw,
        Grab::Rotate => egui::CursorIcon::Grab,
        Grab::Pivot => egui::CursorIcon::Crosshair,
    }
}

/// The selected objects that a move takes along: each one not under
/// another of them (that one carries it).
fn movers(world: &World, selected: &[&Shown], grabbed: &Shown) -> Vec<(Entity, RectTransform, Vec2)> {
    let mut set: Vec<&Shown> = selected.to_vec();
    if !set.iter().any(|s| s.entity == grabbed.entity) {
        set.push(grabbed);
    }
    let under_another = |e: Entity| {
        let mut at = world.get::<ChildOf>(e).map(|c| c.parent());
        while let Some(p) = at {
            if set.iter().any(|s| s.entity == p) {
                return true;
            }
            at = world.get::<ChildOf>(p).map(|c| c.parent());
        }
        false
    };
    set.iter()
        .filter(|s| !under_another(s.entity))
        .filter_map(|s| world.get::<RectTransform>(s.entity).map(|r| (s.entity, r.clone(), s.per_point)))
        .collect()
}

/// The Game view's UI editing while editing; `drag` is the drag in progress.
///
/// `pass_through` (the Scene view): only a press on a UI object or a handle
/// is taken; elsewhere the view under it gets it.
pub(super) fn game_view_ui_edit(ui: &mut egui::Ui, world: &mut World, game: egui::Rect, drag: &mut Option<UiDrag>, pass_through: bool) {
    draw_canvases(ui, world, game);
    let objects = shown(world, game);
    if objects.is_empty() && drag.is_none() {
        return;
    }
    let selection: Vec<Entity> = world.resource::<Selection>().entities.clone();
    let selected: Vec<&Shown> = objects.iter().filter(|o| selection.contains(&o.entity)).collect();
    let primary = selection.first().and_then(|p| selected.iter().find(|o| o.entity == *p)).copied();
    let topmost = |pos: egui::Pos2| objects.iter().rev().find(|o| o.frame.contains(pos));
    // What a press on the primary's grips would take: its pivot (in the
    // Scene bar's Pivot mode, as Unity's Tool Handle Position), a handle,
    // the rotate grip outside a corner.
    let pivot_mode = !world.resource::<crate::state::EditorState>().pivot_center;
    let grip_at = |pos: egui::Pos2| {
        let p = primary?;
        if pivot_mode && p.frame.pivot_point(p.pivot).distance(pos) <= PIVOT_RADIUS + 1.0 {
            return Some(Grab::Pivot);
        }
        if let Some(((hx, hy), _)) = handles(p.frame).find(|(_, r)| r.expand(2.0).contains(pos)) {
            return Some(Grab::Handle(hx, hy));
        }
        p.frame.rotate_zone(pos).then_some(Grab::Rotate)
    };
    let over_ui = ui
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|p| game.contains(p) && (grip_at(p).is_some() || topmost(p).is_some()));
    if pass_through && drag.is_none() && !over_ui {
        draw_selected(ui, &selected, primary);
        return;
    }
    let resp = ui.interact(game, ui.id().with("game_view_ui_edit"), egui::Sense::click_and_drag());

    // Hover: what a press would grab.
    if let Some(pos) = resp.hover_pos()
        && drag.is_none()
    {
        if let Some(grab) = grip_at(pos) {
            ui.ctx().set_cursor_icon(cursor_for(grab));
        } else if let Some(o) = topmost(pos) {
            outline(ui.painter(), o.frame, egui::Stroke::new(1.0f32, egui::Color32::from_white_alpha(140)));
        }
    }

    // Where the press was: egui reports a drag only after the pointer has
    // moved a few points, by then it may be off a handle.
    if resp.drag_started()
        && let Some(pos) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos())
    {
        // A selected object under the pointer is dragged even when a child
        // (a button's text) lies on top of it, as in Unity.
        let selected_under = selected.iter().filter(|o| o.frame.contains(pos)).max_by_key(|o| o.stack).copied();
        let grabbed = match (grip_at(pos), primary) {
            (Some(grab), Some(p)) => Some((p, grab)),
            _ => selected_under.or_else(|| topmost(pos)).map(|o| (o, Grab::Move)),
        };
        if let Some((o, grab)) = grabbed
            && let Some(start) = world.get::<RectTransform>(o.entity).cloned()
        {
            if !selection.contains(&o.entity) {
                world.resource_mut::<Selection>().set(o.entity);
            }
            // Snap lines: the parent (the canvas fills the picture) and the
            // siblings.
            let parent = world.get::<ChildOf>(o.entity).map(|c| c.parent());
            let parent_rect = objects.iter().find(|s| Some(s.entity) == parent).map_or(game, |s| s.rect);
            let siblings = objects
                .iter()
                .filter(|s| s.entity != o.entity && world.get::<ChildOf>(s.entity).map(|c| c.parent()) == parent);
            let (mut snap_x, mut snap_y) = (Vec::new(), Vec::new());
            for r in std::iter::once(parent_rect).chain(siblings.map(|s| s.rect)) {
                let (xs, ys) = lines(r);
                snap_x.extend(xs);
                snap_y.extend(ys);
            }
            // A click on an unselected object moves only it (it becomes the selection).
            let movers = match grab {
                Grab::Move if selection.contains(&o.entity) => movers(world, &selected, o),
                _ => vec![(o.entity, start.clone(), o.per_point)],
            };
            *drag = Some(UiDrag {
                entity: o.entity,
                grab,
                start,
                per_point: o.per_point,
                start_rect: o.rect,
                frame: o.frame,
                pivot_screen: o.frame.pivot_point(o.pivot),
                press: pos,
                snap_x,
                snap_y,
                movers,
            });
        }
    }
    if let Some(d) = drag.as_ref() {
        ui.ctx().set_cursor_icon(match d.grab {
            Grab::Rotate => egui::CursorIcon::Grabbing,
            other => cursor_for(other),
        });
        // Only while the button is down: on the release frame egui no longer
        // knows where the press started.
        if resp.dragged() {
            let raw = total_delta(ui, &resp);
            let (alt, shift) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift));
            let mut changes: Vec<(Entity, RectTransform)> = Vec::new();
            match d.grab {
                Grab::Move | Grab::Handle(..) => {
                    // A turned object's sides aren't on the snap lines' axes.
                    let turned = d.frame.angle != 0.0 && matches!(d.grab, Grab::Handle(..));
                    let (delta, guide_x, guide_y) = if alt || turned { (raw, None, None) } else { snapped(d, raw) };
                    match d.grab {
                        Grab::Move => {
                            for (e, start, per_point) in &d.movers {
                                changes.push((*e, dragged(start, Grab::Move, delta, *per_point)));
                            }
                        }
                        // Resize (along the object's own sides when it is turned).
                        _ => changes.push((d.entity, dragged(&d.start, d.grab, delta, d.per_point))),
                    }
                    let guide = egui::Stroke::new(1.0f32, egui::Color32::from_rgb(255, 90, 200));
                    if let Some(x) = guide_x {
                        ui.painter().vline(x, game.y_range(), guide);
                    }
                    if let Some(y) = guide_y {
                        ui.painter().hline(game.x_range(), y, guide);
                    }
                }
                Grab::Rotate => {
                    let now = d.press + raw;
                    let angle = |p: egui::Pos2| (p - d.pivot_screen).angle();
                    changes.push((d.entity, rotated(&d.start, angle(d.press), angle(now), shift)));
                }
                Grab::Pivot => {
                    let now = d.press + raw;
                    let pivot = pivot_under(d.frame.to_local(now), d.frame.half);
                    let size = Vec2::new(
                        2.0 * d.frame.half.x * d.per_point.x / nonzero(d.start.scale.x).abs(),
                        2.0 * d.frame.half.y * d.per_point.y / nonzero(d.start.scale.y).abs(),
                    );
                    changes.push((d.entity, with_pivot(&d.start, pivot, size)));
                }
            }
            for (e, new) in changes {
                if let Some(mut r) = world.get_mut::<RectTransform>(e)
                    && *r != new
                {
                    *r = new;
                }
            }
        }
        if resp.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            let label = match d.grab {
                Grab::Move => "Move UI",
                Grab::Handle(..) => "Resize UI",
                Grab::Rotate => "Rotate UI",
                Grab::Pivot => "Move UI Pivot",
            };
            *drag = None;
            crate::history::commit(world, label);
        }
    } else if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let ctrl = ui.input(|i| i.modifiers.command);
        let mut sel = world.resource_mut::<Selection>();
        match (topmost(pos), ctrl) {
            (Some(o), true) => sel.toggle(o.entity),
            (Some(o), false) => sel.set(o.entity),
            (None, false) => sel.clear(),
            (None, true) => {}
        }
    }

    draw_selected(ui, &selected, primary);
}

fn outline(painter: &egui::Painter, frame: Frame, stroke: egui::Stroke) {
    if frame.angle == 0.0 {
        painter.rect_stroke(frame.bounds(), 0.0, stroke, egui::StrokeKind::Outside);
    } else {
        painter.add(egui::Shape::closed_line(frame.corners().to_vec(), stroke));
    }
}

/// The selected objects' rectangles, and the primary's handles and pivot.
fn draw_selected(ui: &egui::Ui, selected: &[&Shown], primary: Option<&Shown>) {
    let blue = egui::Color32::from_rgb(90, 160, 255);
    for o in selected {
        outline(ui.painter(), o.frame, egui::Stroke::new(1.5f32, blue));
    }
    if let Some(p) = primary {
        for (_, h) in handles(p.frame) {
            ui.painter().rect_filled(h, 1.0, egui::Color32::WHITE);
            ui.painter().rect_stroke(h, 1.0, egui::Stroke::new(1.0f32, blue), egui::StrokeKind::Inside);
        }
        // Unity's pivot: a blue ring.
        let at = p.frame.pivot_point(p.pivot);
        ui.painter().circle_stroke(at, PIVOT_RADIUS, egui::Stroke::new(2.0f32, blue));
        ui.painter().circle_filled(at, 1.5, blue);
    }
}

/// Each screen-space canvas's outline (Unity draws the canvas's rectangle
/// while editing UI).
fn draw_canvases(ui: &egui::Ui, world: &mut World, game: egui::Rect) {
    let mut q = world.query_filtered::<(
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiRenderTargetInfo,
        Option<&ComputedUiTargetCamera>,
        &InheritedVisibility,
    ), (With<CanvasScale>, Without<WorldSpaceCanvas>, Without<EditorOnly>)>();
    let found: Vec<_> = q
        .iter(world)
        .filter(|(.., v)| v.get())
        .map(|(n, gt, info, cam, _)| (*n, *gt, *info, cam.and_then(|c| c.get())))
        .collect();
    let stroke = egui::Stroke::new(1.0f32, egui::Color32::from_white_alpha(70));
    for (node, gt, info, camera) in found {
        if let Some((frame, _)) = node_frame(world, game, &node, &gt, &info, camera) {
            outline(&ui.painter_at(game.expand(2.0)), frame, stroke);
        }
    }
}

/// With Visualize on: arrows from each control to where Up / Down / Left /
/// Right move the focus (the UI crate's [`UiNavArrows`], the same function
/// its navigation uses). Drawn editing or playing.
pub(super) fn draw_navigation(ui: &egui::Ui, world: &mut World, game: egui::Rect) {
    if !UiEditSettings::visualize(world) {
        return;
    }
    let Some(arrows) = world.get_resource::<UiNavArrows>().map(|a| a.0.clone()) else { return };
    if arrows.is_empty() {
        return;
    }
    let objects = shown(world, game);
    let rect_of = |e: Entity| objects.iter().find(|o| o.entity == e).map(|o| o.rect);
    let painter = ui.painter_at(game);
    let color = egui::Color32::from_rgb(255, 214, 64);
    for a in arrows {
        let (Some(from), Some(to)) = (rect_of(a.from), rect_of(a.to)) else { continue };
        let [p0, p1, p2, p3] = arrow_curve(from, to, a.direction);
        let stroke = egui::Stroke::new(1.5f32, color);
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke([p0, p1, p2, p3], false, egui::Color32::TRANSPARENT, stroke));
        // The head, along the curve's end.
        let back = (p2 - p3).normalized();
        for side in [-0.45f32, 0.45] {
            painter.line_segment([p3, p3 + turn(back, side) * 7.0], stroke);
        }
    }
}

/// An arrow's curve from `from`'s side facing `dir` to `to`'s side facing
/// back, shifted along the sides so the two ways between a pair don't
/// overlap (Unity's).
fn arrow_curve(from: egui::Rect, to: egui::Rect, dir: NavDirection) -> [egui::Pos2; 4] {
    let (d, side): (egui::Vec2, egui::Vec2) = match dir {
        NavDirection::Up => (egui::vec2(0.0, -1.0), egui::vec2(1.0, 0.0)),
        NavDirection::Down => (egui::vec2(0.0, 1.0), egui::vec2(-1.0, 0.0)),
        NavDirection::Left => (egui::vec2(-1.0, 0.0), egui::vec2(0.0, -1.0)),
        NavDirection::Right => (egui::vec2(1.0, 0.0), egui::vec2(0.0, 1.0)),
    };
    let edge = |r: egui::Rect, out: egui::Vec2| {
        let shift = side * (r.size() * side.abs()).max_elem() * 0.2;
        r.center() + egui::vec2(out.x * r.width(), out.y * r.height()) * 0.5 + shift
    };
    let start = edge(from, d);
    let end = edge(to, -d);
    let reach = ((end - start).length() * 0.4).max(12.0);
    [start, start + d * reach, end - d * reach, end]
}

/// The pointer's distance from where the press started (the drag works
/// from the start, so per-frame rounding doesn't creep).
fn total_delta(ui: &egui::Ui, resp: &egui::Response) -> egui::Vec2 {
    let now = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()));
    match (now, ui.input(|i| i.pointer.press_origin())) {
        (Some(n), Some(o)) => n - o,
        _ => egui::Vec2::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag(grab: Grab) -> UiDrag {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(50.0, 20.0));
        UiDrag {
            entity: Entity::PLACEHOLDER,
            grab,
            start: RectTransform::default(),
            per_point: Vec2::ONE,
            start_rect: rect,
            frame: Frame { center: rect.center(), half: rect.size() / 2.0, angle: 0.0 },
            pivot_screen: rect.center(),
            press: rect.center(),
            snap_x: vec![0.0, 200.0, 400.0],
            snap_y: vec![0.0, 150.0, 300.0],
            movers: Vec::new(),
        }
    }

    #[test]
    fn moves_snap_to_the_nearest_line_within_reach() {
        let d = drag(Grab::Move);
        // Centre x 125 + 73 = 198: snaps 2 points to 200; y 110 + 4 = 114: nothing within reach.
        let (delta, x, y) = snapped(&d, egui::vec2(73.0, 4.0));
        assert_eq!((delta, x, y), (egui::vec2(75.0, 4.0), Some(200.0), None));
        // A resize snaps only the grabbed edge: right 150 + 247 = 397 -> 400.
        let r = drag(Grab::Handle(1, 0));
        assert_eq!(snapped(&r, egui::vec2(247.0, 0.0)).0, egui::vec2(250.0, 0.0));
    }

    #[test]
    fn handles_move_the_dragged_edge_only() {
        let start = RectTransform { size_delta: Vec2::new(100.0, 40.0), ..default() };
        let per_point = Vec2::ONE;
        // Right edge 10 points right: 10 px wider, left edge stays.
        let r = dragged(&start, Grab::Handle(1, 0), egui::vec2(10.0, 0.0), per_point);
        assert_eq!((r.offset_min().x, r.offset_max().x), (start.offset_min().x, start.offset_max().x + 10.0));
        // Top edge 5 points up (screen y down): 5 px taller at the top.
        let r = dragged(&start, Grab::Handle(0, -1), egui::vec2(0.0, -5.0), per_point);
        assert_eq!(r.offset_max().y, start.offset_max().y + 5.0);
        assert_eq!(r.offset_min().y, start.offset_min().y);
        // Move: y flips (screen down = canvas down).
        let r = dragged(&start, Grab::Move, egui::vec2(3.0, 4.0), Vec2::splat(2.0));
        assert_eq!(r.anchored_position, Vec2::new(6.0, -8.0));
    }

    /// The canvas-space corner of a RectTransform (centre-anchored, in a
    /// parent of zero size) at shares `c` of it, turned and scaled around
    /// its pivot.
    fn corner(r: &RectTransform, c: Vec2) -> Vec2 {
        let local = (c - r.pivot) * r.size_delta * r.scale;
        r.anchored_position + Vec2::from_angle(r.rotation.to_radians()).rotate(local)
    }

    #[test]
    fn a_turned_object_resizes_along_its_sides_keeping_the_far_side() {
        let start = RectTransform { size_delta: Vec2::new(100.0, 40.0), rotation: 90.0, ..default() };
        // Turned a quarter CCW its right side faces up; drag the right handle 10 canvas px up.
        let r = dragged(&start, Grab::Handle(1, 0), egui::vec2(0.0, -10.0), Vec2::ONE);
        assert!((r.size_delta - Vec2::new(110.0, 40.0)).length() < 1e-3, "{:?}", r.size_delta);
        for c in [Vec2::new(0.0, 0.0), Vec2::new(0.0, 1.0)] {
            assert!((corner(&r, c) - corner(&start, c)).length() < 1e-3, "the left side stays: {c}");
        }
    }

    #[test]
    fn rotation_turns_around_and_snaps() {
        let start = RectTransform::default();
        // A quarter turn clockwise on screen (y down: from right to down) is -90.
        let r = rotated(&start, 0.0, std::f32::consts::FRAC_PI_2, false);
        assert_eq!(r.rotation, -90.0);
        let r = rotated(&start, 0.0, -0.3, true);
        assert_eq!(r.rotation, 15.0, "17.2 degrees snaps to 15");
        // Past half a turn it wraps the short way.
        let r = rotated(&RectTransform { rotation: 170.0, ..default() }, 0.0, -0.35, false);
        assert!(r.rotation < -169.0 && r.rotation > -171.0, "{}", r.rotation);
    }

    #[test]
    fn moving_the_pivot_keeps_the_rectangle() {
        for rotation in [0.0, 30.0] {
            let start = RectTransform { size_delta: Vec2::new(100.0, 40.0), rotation, scale: Vec2::new(2.0, 1.0), ..default() };
            let r = with_pivot(&start, Vec2::new(0.0, 1.0), start.size_delta);
            assert_eq!(r.pivot, Vec2::new(0.0, 1.0));
            for c in [Vec2::ZERO, Vec2::ONE, Vec2::new(1.0, 0.0)] {
                assert!((corner(&r, c) - corner(&start, c)).length() < 1e-3, "rotation {rotation}, corner {c}");
            }
        }
        // Unturned it agrees with the Inspector's keep-rect pivot change.
        let start = RectTransform { size_delta: Vec2::new(100.0, 40.0), anchored_position: Vec2::new(5.0, 7.0), ..default() };
        let mut expected = start.clone();
        expected.set_pivot_keep_rect(Vec2::new(0.25, 0.75));
        assert_eq!(with_pivot(&start, Vec2::new(0.25, 0.75), start.size_delta), expected);
        // The pointer's place snaps to the edges and the middle.
        let half = egui::vec2(50.0, 20.0);
        assert_eq!(pivot_under(egui::vec2(-48.0, -19.0), half), Vec2::new(0.0, 1.0));
        assert_eq!(pivot_under(egui::vec2(2.0, 0.0), half), Vec2::new(0.5, 0.5));
        assert_eq!(pivot_under(egui::vec2(25.0, 0.0), half), Vec2::new(0.75, 0.5));
    }

    #[test]
    fn frames_turn_and_find_their_grips() {
        let f = Frame { center: egui::pos2(100.0, 100.0), half: egui::vec2(50.0, 20.0), angle: std::f32::consts::FRAC_PI_2 };
        // A quarter turn clockwise: the local right side is now at the bottom.
        let right = f.to_screen(egui::vec2(50.0, 0.0));
        assert!((right - egui::pos2(100.0, 150.0)).length() < 1e-3, "{right:?}");
        assert!(f.contains(egui::pos2(100.0, 140.0)) && !f.contains(egui::pos2(140.0, 100.0)));
        let corner = f.to_screen(egui::vec2(50.0, 20.0));
        assert!(f.rotate_zone(corner + egui::vec2(-8.0, 8.0)), "just outside the corner");
        assert!(!f.rotate_zone(egui::pos2(100.0, 100.0)), "not inside");
        assert!(!f.rotate_zone(corner + egui::vec2(-40.0, 40.0)), "not far away");
        let unturned = Frame { angle: 0.0, ..f };
        assert_eq!(unturned.pivot_point(Vec2::new(0.0, 1.0)), egui::pos2(50.0, 80.0), "top-left");
    }

    #[test]
    fn arrows_leave_and_arrive_on_facing_sides() {
        let a = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 40.0));
        let b = egui::Rect::from_min_size(egui::pos2(0.0, 100.0), egui::vec2(100.0, 40.0));
        let [start, _, _, end] = arrow_curve(a, b, NavDirection::Down);
        assert_eq!(start.y, a.bottom());
        assert_eq!(end.y, b.top());
        let [up_start, _, _, up_end] = arrow_curve(b, a, NavDirection::Up);
        assert_ne!(up_start.x, end.x, "the two ways are side by side");
        assert_eq!((up_start.y, up_end.y), (b.top(), a.bottom()));
    }
}
