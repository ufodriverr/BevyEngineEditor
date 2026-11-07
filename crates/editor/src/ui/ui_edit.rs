//! Editing UI objects in the Game view while editing (Unity's Rect tool on
//! a canvas): a click selects the topmost UI object under the pointer (Ctrl
//! adds to the selection), dragging it moves it, the handles on the
//! selected one's edges and corners resize it. Values are canvas pixels,
//! rounded to whole pixels; one undo step per drag.

use bevy::prelude::*;
use bevy::ui::{ComputedNode, ComputedStackIndex, ComputedUiRenderTargetInfo, UiGlobalTransform};
use bevy_egui::egui;
use editor_runtime::EditorOnly;
use editor_runtime::ui_rect::{CanvasScale, RectTransform};

use crate::state::Selection;

/// A drag in progress: what was grabbed and the object's RectTransform
/// when it started.
#[derive(Clone, Debug)]
pub struct UiDrag {
    entity: Entity,
    grab: Grab,
    start: RectTransform,
    /// Canvas pixels per egui point, per axis.
    per_point: Vec2,
}

/// What a drag changes. A handle is (-1 left, 0, 1 right) × (-1 top, 0,
/// 1 bottom) on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Move,
    Handle(i8, i8),
}

/// A UI object on screen.
struct Shown {
    entity: Entity,
    rect: egui::Rect,
    stack: u32,
    /// Canvas pixels per egui point.
    per_point: Vec2,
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

/// Every laid-out, visible UI object, back to front, with its rectangle in
/// egui points inside `game` (the Game view's picture).
fn shown(world: &mut World, game: egui::Rect) -> Vec<Shown> {
    let mut q = world.query_filtered::<(
        Entity,
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiRenderTargetInfo,
        Option<&ComputedStackIndex>,
        &InheritedVisibility,
    ), (With<RectTransform>, Without<EditorOnly>)>();
    let found: Vec<_> = q
        .iter(world)
        .filter(|(.., visible)| visible.get())
        .map(|(e, node, gt, info, stack, _)| (e, node.size(), gt.translation, info.physical_size().as_vec2(), info.scale_factor(), stack.map_or(0, |s| s.0)))
        .collect();
    let mut out: Vec<Shown> = found
        .into_iter()
        .filter(|(_, size, _, target, ..)| size.x > 0.0 && size.y > 0.0 && target.x > 0.0 && target.y > 0.0)
        .map(|(entity, size, center, target, scale_factor, stack)| {
            // Points per physical pixel of the game's picture.
            let k = Vec2::new(game.width(), game.height()) / target;
            let min = center - size / 2.0;
            let rect = egui::Rect::from_min_size(game.min + egui::vec2(min.x * k.x, min.y * k.y), egui::vec2(size.x * k.x, size.y * k.y));
            let per_point = Vec2::ONE / k / scale_factor.max(1e-6) / canvas_scale(world, entity).max(1e-6);
            Shown { entity, rect, stack, per_point }
        })
        .collect();
    out.sort_by_key(|s| s.stack);
    out
}

const HANDLE: f32 = 7.0;

fn handles(rect: egui::Rect) -> impl Iterator<Item = ((i8, i8), egui::Rect)> {
    [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)].into_iter().map(move |(hx, hy): (i8, i8)| {
        let x = match hx {
            -1 => rect.left(),
            0 => rect.center().x,
            _ => rect.right(),
        };
        let y = match hy {
            -1 => rect.top(),
            0 => rect.center().y,
            _ => rect.bottom(),
        };
        ((hx, hy), egui::Rect::from_center_size(egui::pos2(x, y), egui::Vec2::splat(HANDLE)))
    })
}

/// `start` moved or resized by a drag of `delta` points.
fn dragged(start: &RectTransform, grab: Grab, delta: egui::Vec2, per_point: Vec2) -> RectTransform {
    // Canvas pixels, y up.
    let d = Vec2::new(delta.x * per_point.x, -delta.y * per_point.y);
    let mut r = start.clone();
    match grab {
        Grab::Move => r.anchored_position = (start.anchored_position + d).round(),
        Grab::Handle(hx, hy) => {
            let (mut min, mut max) = (start.offset_min(), start.offset_max());
            match hx {
                -1 => min.x = (min.x + d.x).round(),
                1 => max.x = (max.x + d.x).round(),
                _ => {}
            }
            match hy {
                -1 => max.y = (max.y + d.y).round(),
                1 => min.y = (min.y + d.y).round(),
                _ => {}
            }
            r.set_offsets(min, max);
        }
    }
    r
}

fn cursor_for(grab: Grab) -> egui::CursorIcon {
    match grab {
        Grab::Move => egui::CursorIcon::Move,
        Grab::Handle(0, _) => egui::CursorIcon::ResizeVertical,
        Grab::Handle(_, 0) => egui::CursorIcon::ResizeHorizontal,
        Grab::Handle(hx, hy) if hx == hy => egui::CursorIcon::ResizeNwSe,
        Grab::Handle(..) => egui::CursorIcon::ResizeNeSw,
    }
}

/// The Game view's UI editing while editing; `drag` is the drag in progress.
pub(super) fn game_view_ui_edit(ui: &mut egui::Ui, world: &mut World, game: egui::Rect, drag: &mut Option<UiDrag>) {
    let objects = shown(world, game);
    if objects.is_empty() && drag.is_none() {
        return;
    }
    let resp = ui.interact(game, ui.id().with("game_view_ui_edit"), egui::Sense::click_and_drag());
    let selection: Vec<Entity> = world.resource::<Selection>().entities.clone();
    let selected: Vec<&Shown> = objects.iter().filter(|o| selection.contains(&o.entity)).collect();
    let primary = selection.first().and_then(|p| selected.iter().find(|o| o.entity == *p)).copied();
    let topmost = |pos: egui::Pos2| objects.iter().rev().find(|o| o.rect.contains(pos));
    let handle_at = |pos: egui::Pos2| primary.and_then(|p| handles(p.rect).find(|(_, r)| r.expand(2.0).contains(pos)).map(|(h, _)| h));

    // Hover: what a press would grab.
    if let Some(pos) = resp.hover_pos()
        && drag.is_none()
    {
        if let Some((hx, hy)) = handle_at(pos) {
            ui.ctx().set_cursor_icon(cursor_for(Grab::Handle(hx, hy)));
        } else if let Some(o) = topmost(pos) {
            ui.painter().rect_stroke(o.rect, 0.0, egui::Stroke::new(1.0f32, egui::Color32::from_white_alpha(140)), egui::StrokeKind::Outside);
        }
    }

    // Where the press was: egui reports a drag only after the pointer has
    // moved a few points, by then it may be off a handle.
    if resp.drag_started()
        && let Some(pos) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos())
    {
        // A selected object under the pointer is dragged even when a child
        // (a button's text) lies on top of it, as in Unity.
        let selected_under = selected.iter().filter(|o| o.rect.contains(pos)).max_by_key(|o| o.stack).copied();
        let grabbed = match (handle_at(pos), primary) {
            (Some((hx, hy)), Some(p)) => Some((p.entity, Grab::Handle(hx, hy), p.per_point)),
            _ => selected_under.or_else(|| topmost(pos)).map(|o| (o.entity, Grab::Move, o.per_point)),
        };
        if let Some((entity, grab, per_point)) = grabbed
            && let Some(start) = world.get::<RectTransform>(entity).cloned()
        {
            if !selection.contains(&entity) {
                world.resource_mut::<Selection>().set(entity);
            }
            *drag = Some(UiDrag { entity, grab, start, per_point });
        }
    }
    if let Some(d) = drag.as_ref() {
        ui.ctx().set_cursor_icon(cursor_for(d.grab));
        // Only while the button is down: on the release frame egui no longer
        // knows where the press started.
        if resp.dragged() {
            let new = dragged(&d.start, d.grab, total_delta(ui, &resp), d.per_point);
            if let Some(mut r) = world.get_mut::<RectTransform>(d.entity)
                && *r != new
            {
                *r = new;
            }
        }
        if resp.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            let label = if d.grab == Grab::Move { "Move UI" } else { "Resize UI" };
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

    // The selected objects' rectangles, and the primary's handles.
    let blue = egui::Color32::from_rgb(90, 160, 255);
    for o in &selected {
        ui.painter().rect_stroke(o.rect, 0.0, egui::Stroke::new(1.5f32, blue), egui::StrokeKind::Outside);
    }
    if let Some(p) = primary {
        for (_, h) in handles(p.rect) {
            ui.painter().rect_filled(h, 1.0, egui::Color32::WHITE);
            ui.painter().rect_stroke(h, 1.0, egui::Stroke::new(1.0f32, blue), egui::StrokeKind::Inside);
        }
    }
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
}
