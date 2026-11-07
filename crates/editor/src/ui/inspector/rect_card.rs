//! The Inspector's Rect Transform card (Unity's), shown instead of the
//! Transform card on UI objects: Pos X / Y with Width / Height on an axis
//! whose anchors are together, Left / Right / Top / Bottom on a stretched
//! one; anchors, pivot, rotation, scale; and the anchor presets grid
//! (Shift also sets the pivot, Alt also the position).

use bevy::prelude::*;
use bevy::ui::ComputedNode;
use bevy_egui::egui;
use editor_runtime::ui_rect::{CanvasScale, RectTransform};

/// The parent's size in canvas pixels (what the anchors are fractions of),
/// once it has been laid out.
fn parent_size(world: &World, e: Entity) -> Option<Vec2> {
    let parent = world.get::<ChildOf>(e)?.parent();
    let node = world.get::<ComputedNode>(parent)?;
    let logical = node.size() * node.inverse_scale_factor();
    let mut at = Some(parent);
    let mut scale = 1.0;
    while let Some(x) = at {
        if let Some(s) = world.get::<CanvasScale>(x) {
            scale = s.0;
            break;
        }
        at = world.get::<ChildOf>(x).map(|c| c.parent());
    }
    (logical.x > 0.0 && logical.y > 0.0).then(|| logical / scale.max(1e-6))
}

/// One axis of an anchor preset.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Span {
    /// Left, or bottom.
    Min,
    Mid,
    /// Right, or top.
    Max,
    Stretch,
}

impl Span {
    fn anchors(self) -> (f32, f32) {
        match self {
            Span::Min => (0.0, 0.0),
            Span::Mid => (0.5, 0.5),
            Span::Max => (1.0, 1.0),
            Span::Stretch => (0.0, 1.0),
        }
    }

    fn of(min: f32, max: f32) -> Option<Span> {
        [Span::Min, Span::Mid, Span::Max, Span::Stretch].into_iter().find(|s| s.anchors() == (min, max))
    }

    fn label(self, horizontal: bool) -> &'static str {
        match (self, horizontal) {
            (Span::Min, true) => "left",
            (Span::Max, true) => "right",
            (Span::Min, false) => "bottom",
            (Span::Max, false) => "top",
            (Span::Mid, true) => "center",
            (Span::Mid, false) => "middle",
            (Span::Stretch, _) => "stretch",
        }
    }
}

/// Unity's preset picture: the parent's box, the child's box where the
/// preset puts it, and the anchors in red.
fn anchor_icon(painter: &egui::Painter, r: egui::Rect, h: Option<Span>, v: Option<Span>) {
    let p = r.shrink(5.0);
    painter.rect_stroke(p, 1.0, egui::Stroke::new(1.0f32, egui::Color32::GRAY), egui::StrokeKind::Inside);
    // (start, end) of the child's box along an axis; `top_is_max`: on the
    // vertical axis the screen's top is the Max anchor.
    let along = |span: Span, lo: f32, hi: f32, top_is_max: bool| -> (f32, f32) {
        let (size, pad) = (7.0, 3.0);
        match span {
            Span::Stretch => (lo + pad, hi - pad),
            Span::Mid => ((lo + hi - size) / 2.0, (lo + hi + size) / 2.0),
            s if (s == Span::Max) == top_is_max => (lo + pad, lo + pad + size),
            _ => (hi - pad - size, hi - pad),
        }
    };
    let red = egui::Color32::from_rgb(220, 70, 60);
    if let (Some(h), Some(v)) = (h, v) {
        let (x0, x1) = along(h, p.left(), p.right(), false);
        let (y0, y1) = along(v, p.top(), p.bottom(), true);
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1)), 1.0, egui::Color32::from_gray(175));
    }
    let xs = |s: Span| match s {
        Span::Min => vec![p.left()],
        Span::Mid => vec![p.center().x],
        Span::Max => vec![p.right()],
        Span::Stretch => vec![p.left(), p.right()],
    };
    let ys = |s: Span| match s {
        Span::Min => vec![p.bottom()],
        Span::Mid => vec![p.center().y],
        Span::Max => vec![p.top()],
        Span::Stretch => vec![p.top(), p.bottom()],
    };
    let stroke = egui::Stroke::new(1.5f32, red);
    if let Some(h) = h {
        for x in xs(h) {
            painter.line_segment([egui::pos2(x, p.top() - 3.0), egui::pos2(x, p.top() + 3.0)], stroke);
        }
    }
    if let Some(v) = v {
        for y in ys(v) {
            painter.line_segment([egui::pos2(p.left() - 3.0, y), egui::pos2(p.left() + 3.0, y)], stroke);
        }
    }
}

/// Apply a preset: anchors (keeping the rectangle when the parent's size
/// is known), with Shift the pivot, with Alt the position.
fn apply_preset(r: &mut RectTransform, h: Span, v: Span, parent: Option<Vec2>, modifiers: egui::Modifiers) {
    let ((x0, x1), (y0, y1)) = (h.anchors(), v.anchors());
    let (min, max) = (Vec2::new(x0, y0), Vec2::new(x1, y1));
    match parent {
        Some(size) => r.set_anchors_keep_rect(min, max, size),
        None => {
            r.anchor_min = min;
            r.anchor_max = max;
        }
    }
    if modifiers.shift {
        let point = |s: Span| match s {
            Span::Min => 0.0,
            Span::Max => 1.0,
            Span::Mid | Span::Stretch => 0.5,
        };
        r.set_pivot_keep_rect(Vec2::new(point(h), point(v)));
    }
    if modifiers.alt {
        for (axis, span) in [(0, h), (1, v)] {
            r.anchored_position[axis] = 0.0;
            if span == Span::Stretch {
                r.size_delta[axis] = 0.0;
            }
        }
    }
}

fn presets_button(ui: &mut egui::Ui, r: &mut RectTransform, parent: Option<Vec2>) -> bool {
    let current = (Span::of(r.anchor_min.x, r.anchor_max.x), Span::of(r.anchor_min.y, r.anchor_max.y));
    let tip = match current {
        (Some(h), Some(v)) => format!("Anchors: {} {} (click for presets)", v.label(false), h.label(true)),
        _ => "Anchors: custom (click for presets)".to_string(),
    };
    let button = ui.add(egui::Button::new("").min_size(egui::vec2(40.0, 40.0))).on_hover_text(tip);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Anchor Presets"));
    anchor_icon(ui.painter(), button.rect, current.0, current.1);
    let mut changed = false;
    egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.label(egui::RichText::new("Anchor Presets").strong());
        ui.weak("Shift: also set pivot · Alt: also set position");
        let columns = [Span::Min, Span::Mid, Span::Max, Span::Stretch];
        let rows = [Span::Max, Span::Mid, Span::Min, Span::Stretch];
        egui::Grid::new("anchor_presets").spacing([2.0, 2.0]).show(ui, |ui| {
            for v in rows {
                for h in columns {
                    let selected = current == (Some(h), Some(v));
                    let name = format!("{} {}", v.label(false), h.label(true));
                    let b = ui.add(egui::Button::selectable(selected, "").min_size(egui::vec2(40.0, 40.0))).on_hover_text(&name);
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
                    anchor_icon(ui.painter(), b.rect, Some(h), Some(v));
                    if b.clicked() {
                        apply_preset(r, h, v, parent, ui.input(|i| i.modifiers));
                        changed = true;
                        ui.close();
                    }
                }
                ui.end_row();
            }
        });
    });
    changed
}

/// A small label above a number field.
fn field(ui: &mut egui::Ui, label: &str, value: &mut f32, speed: f64) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        ui.label(egui::RichText::new(label).small().weak());
        changed = ui.add(egui::DragValue::new(value).speed(speed).max_decimals(2)).changed();
    });
    changed
}

fn vec2_row(ui: &mut egui::Ui, v: &mut Vec2, speed: f64) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        for (label, value, color) in
            [("X", &mut v.x, egui::Color32::from_rgb(200, 80, 80)), ("Y", &mut v.y, egui::Color32::from_rgb(90, 180, 90))]
        {
            ui.label(egui::RichText::new(label).color(color));
            changed |= ui.add(egui::DragValue::new(value).speed(speed).max_decimals(3)).changed();
        }
    });
    changed
}

/// The card's body; true when the object's RectTransform changed.
pub(super) fn rect_transform_ui(ui: &mut egui::Ui, world: &mut World, e: Entity) -> bool {
    let Some(mut r) = world.get::<RectTransform>(e).cloned() else { return false };
    let parent = parent_size(world, e);
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= presets_button(ui, &mut r, parent);
        // Unity's two rows: position or Left / Top, then size or Right / Bottom.
        let (mut lo, mut hi) = (r.offset_min(), r.offset_max());
        let mut offsets = false;
        egui::Grid::new(("rect_fields", e)).spacing([6.0, 2.0]).show(ui, |ui| {
            if r.stretched(0) {
                offsets |= field(ui, "Left", &mut lo.x, 1.0);
            } else {
                changed |= field(ui, "Pos X", &mut r.anchored_position.x, 1.0);
            }
            if r.stretched(1) {
                let mut top = -hi.y;
                if field(ui, "Top", &mut top, 1.0) {
                    hi.y = -top;
                    offsets = true;
                }
            } else {
                changed |= field(ui, "Pos Y", &mut r.anchored_position.y, 1.0);
            }
            ui.end_row();
            if r.stretched(0) {
                let mut right = -hi.x;
                if field(ui, "Right", &mut right, 1.0) {
                    hi.x = -right;
                    offsets = true;
                }
            } else {
                changed |= field(ui, "Width", &mut r.size_delta.x, 1.0);
            }
            if r.stretched(1) {
                offsets |= field(ui, "Bottom", &mut lo.y, 1.0);
            } else {
                changed |= field(ui, "Height", &mut r.size_delta.y, 1.0);
            }
            ui.end_row();
        });
        if offsets {
            r.set_offsets(lo, hi);
            changed = true;
        }
    });
    egui::Grid::new(("rect_grid", e)).num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
        let (mut min, mut max) = (r.anchor_min, r.anchor_max);
        ui.label("Anchor Min").on_hover_text("Lower-left anchor, a fraction of the parent (y up)");
        let min_changed = vec2_row(ui, &mut min, 0.01);
        ui.end_row();
        ui.label("Anchor Max").on_hover_text("Upper-right anchor, a fraction of the parent");
        let max_changed = vec2_row(ui, &mut max, 0.01);
        ui.end_row();
        if min_changed || max_changed {
            // The rectangle stays where it is, as in Unity.
            match parent {
                Some(size) => r.set_anchors_keep_rect(min, max, size),
                None => {
                    r.anchor_min = min;
                    r.anchor_max = max;
                }
            }
            changed = true;
        }
        ui.label("Pivot").on_hover_text("Its own reference point, a fraction of its size; rotation and scale turn around it");
        let mut pivot = r.pivot;
        if vec2_row(ui, &mut pivot, 0.01) {
            r.set_pivot_keep_rect(pivot);
            changed = true;
        }
        ui.end_row();
        ui.label("Rotation");
        changed |= ui.add(egui::DragValue::new(&mut r.rotation).speed(0.5).suffix("°")).changed();
        ui.end_row();
        ui.label("Scale");
        changed |= vec2_row(ui, &mut r.scale, 0.02);
        ui.end_row();
    });
    if parent.is_none() {
        ui.weak("Not laid out (outside a canvas, or its canvas has no game camera): anchor edits don't keep the rectangle in place.");
    }
    if changed && let Some(mut target) = world.get_mut::<RectTransform>(e) {
        *target = r;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_keep_the_rect_and_alt_snaps() {
        let parent = Vec2::new(800.0, 600.0);
        let mut r = RectTransform { anchored_position: Vec2::new(30.0, -20.0), size_delta: Vec2::new(100.0, 40.0), ..default() };
        let before = r.rect_in(parent);
        apply_preset(&mut r, Span::Min, Span::Max, Some(parent), egui::Modifiers::NONE);
        assert_eq!((r.anchor_min, r.anchor_max), (Vec2::new(0.0, 1.0), Vec2::new(0.0, 1.0)));
        let after = r.rect_in(parent);
        assert!((after.min - before.min).length() < 1e-3 && (after.max - before.max).length() < 1e-3);
        apply_preset(&mut r, Span::Stretch, Span::Stretch, Some(parent), egui::Modifiers { alt: true, ..Default::default() });
        assert_eq!(r.rect_in(parent), Rect::new(0.0, 0.0, 800.0, 600.0));
        assert_eq!(Span::of(0.0, 1.0), Some(Span::Stretch));
        assert_eq!(Span::of(0.2, 0.3), None);
    }
}
