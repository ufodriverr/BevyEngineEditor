//! Curve fields in the Inspector, for every component that uses
//! `editor_runtime::curves`:
//!
//! - [`MinMaxCurve`] (Unity's MinMaxCurve): its value(s) and, for the curve
//!   modes, a small picture of the curve; ▾ picks the mode (Constant, Random
//!   Between Two Constants, Curve, Random Between Two Curves).
//! - [`AnimCurve`]: the picture.
//!
//! Clicking a picture opens the Curve Editor window (one at a time, as
//! Unity's): drag a key to move it, double-click empty space to add one,
//! right-click a key to delete it or set its tangents; the selected key's
//! time, value and tangents are numbers below the graph (Smooth / Linear /
//! Flat set them for you); presets replace the whole curve. With two curves,
//! Min / Max picks the one to edit (the other is drawn dim).

use std::any::{Any, TypeId};

use bevy::prelude::*;
use bevy::reflect::PartialReflect;
use bevy_egui::egui;
use bevy_inspector_egui::inspector_egui_impls::InspectorEguiImpl;
use bevy_inspector_egui::reflect_inspector::{InspectorUi, ProjectorReflect};
use editor_runtime::curves::{AnimCurve, CurveMode, Keyframe, MinMaxCurve};

/// Install the widgets (the types are registered here if no plugin did yet).
pub fn register(registry: &mut bevy::reflect::TypeRegistry) {
    registry.register::<MinMaxCurve>();
    registry.register::<AnimCurve>();
    if let Some(reg) = registry.get_mut(TypeId::of::<MinMaxCurve>()) {
        reg.insert(InspectorEguiImpl::new(min_max_mut, min_max_readonly, many));
    }
    if let Some(reg) = registry.get_mut(TypeId::of::<AnimCurve>()) {
        reg.insert(InspectorEguiImpl::new(curve_mut, curve_readonly, many));
    }
}

/// The open Curve Editor (the id of the field it edits).
const OPEN_KEY: &str = "curve_editor_open";

fn open_id(ctx: &egui::Context) -> Option<egui::Id> {
    ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::new(OPEN_KEY)))
}

fn set_open(ctx: &egui::Context, id: Option<egui::Id>) {
    ctx.data_mut(|d| match id {
        Some(id) => {
            d.insert_temp(egui::Id::new(OPEN_KEY), id);
        }
        None => {
            d.remove::<egui::Id>(egui::Id::new(OPEN_KEY));
        }
    });
}

fn min_max_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) -> bool {
    value.downcast_mut::<MinMaxCurve>().is_some_and(|v| min_max_curve_ui(ui, v, id))
}

fn min_max_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) {
    if let Some(v) = value.downcast_ref::<MinMaxCurve>() {
        let mut copy = v.clone();
        ui.add_enabled_ui(false, |ui| min_max_curve_ui(ui, &mut copy, id));
    }
}

fn curve_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) -> bool {
    value.downcast_mut::<AnimCurve>().is_some_and(|c| anim_curve_ui(ui, c, id))
}

fn curve_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) {
    if let Some(c) = value.downcast_ref::<AnimCurve>() {
        let mut copy = c.clone();
        ui.add_enabled_ui(false, |ui| anim_curve_ui(ui, &mut copy, id));
    }
}

fn many(_: &mut egui::Ui, _: &dyn Any, _: egui::Id, _: InspectorUi<'_, '_>, _: &mut [&mut dyn PartialReflect], _: &dyn ProjectorReflect) -> bool {
    false
}

fn drag(ui: &mut egui::Ui, v: &mut f32) -> bool {
    ui.add(egui::DragValue::new(v).speed(0.02).max_decimals(3)).changed()
}

/// A MinMaxCurve's row: its value(s) or curve picture, and the mode menu.
pub fn min_max_curve_ui(ui: &mut egui::Ui, v: &mut MinMaxCurve, id: egui::Id) -> bool {
    let mut changed = false;
    let mut open = false;
    ui.horizontal(|ui| {
        match v {
            MinMaxCurve::Constant(c) => changed |= drag(ui, c),
            MinMaxCurve::RandomBetweenTwoConstants { min, max } => {
                changed |= drag(ui, min);
                changed |= drag(ui, max);
            }
            MinMaxCurve::Curve { multiplier, curve } => {
                changed |= drag(ui, multiplier);
                open |= thumbnail(ui, &[&*curve]).clicked();
            }
            MinMaxCurve::RandomBetweenTwoCurves { multiplier, min, max } => {
                changed |= drag(ui, multiplier);
                open |= thumbnail(ui, &[&*min, &*max]).clicked();
            }
        }
        let current = v.mode();
        ui.menu_button("⏷", |ui| {
            for mode in CurveMode::ALL {
                if ui.selectable_label(current == mode, mode.label()).clicked() {
                    if mode != current {
                        *v = v.with_mode(mode);
                        changed = true;
                    }
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(current.label());
    });
    if open {
        set_open(ui.ctx(), Some(id));
    }
    if open_id(ui.ctx()) == Some(id) {
        match v {
            MinMaxCurve::Curve { multiplier, curve } => changed |= curve_window(ui.ctx(), id, &mut [curve], *multiplier),
            MinMaxCurve::RandomBetweenTwoCurves { multiplier, min, max } => changed |= curve_window(ui.ctx(), id, &mut [min, max], *multiplier),
            // The mode changed under an open editor: close it.
            _ => set_open(ui.ctx(), None),
        }
    }
    changed
}

/// An AnimCurve field: its picture; a click opens the Curve Editor.
pub fn anim_curve_ui(ui: &mut egui::Ui, c: &mut AnimCurve, id: egui::Id) -> bool {
    if thumbnail(ui, &[&*c]).clicked() {
        set_open(ui.ctx(), Some(id));
    }
    open_id(ui.ctx()) == Some(id) && curve_window(ui.ctx(), id, &mut [c], 1.0)
}

/// The value range curves are drawn over: their values, with 0 and 1 in view.
fn view_range(curves: &[&AnimCurve]) -> (f32, f32) {
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for c in curves {
        let (a, b) = c.value_range();
        lo = lo.min(a);
        hi = hi.max(b);
    }
    if hi - lo < 1e-3 { (lo, lo + 1.0) } else { (lo, hi) }
}

fn to_screen(rect: egui::Rect, (lo, hi): (f32, f32), t: f32, v: f32) -> egui::Pos2 {
    egui::pos2(rect.left() + t * rect.width(), rect.bottom() - (v - lo) / (hi - lo) * rect.height())
}

fn from_screen(rect: egui::Rect, (lo, hi): (f32, f32), p: egui::Pos2) -> (f32, f32) {
    ((p.x - rect.left()) / rect.width(), lo + (rect.bottom() - p.y) / rect.height() * (hi - lo))
}

const CURVE_COLORS: [egui::Color32; 2] = [egui::Color32::from_rgb(110, 200, 120), egui::Color32::from_rgb(230, 140, 90)];

fn draw_curve(painter: &egui::Painter, rect: egui::Rect, range: (f32, f32), c: &AnimCurve, stroke: egui::Stroke) {
    const N: usize = 48;
    let points: Vec<egui::Pos2> = (0..=N).map(|s| {
        let t = s as f32 / N as f32;
        to_screen(rect, range, t, c.evaluate(t))
    })
    .collect();
    painter.line(points, stroke);
}

/// A small picture of the curve(s) (two: the band between them shaded).
fn thumbnail(ui: &mut egui::Ui, curves: &[&AnimCurve]) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(72.0, 18.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let inner = rect.shrink2(egui::vec2(2.0, 2.0));
    let range = view_range(curves);
    if let [a, b] = curves {
        const N: usize = 24;
        for s in 0..N {
            let t = (s as f32 + 0.5) / N as f32;
            let top = to_screen(inner, range, t, a.evaluate(t).max(b.evaluate(t)));
            let bottom = to_screen(inner, range, t, a.evaluate(t).min(b.evaluate(t)));
            let w = inner.width() / N as f32;
            let band = egui::Rect::from_min_max(egui::pos2(top.x - w * 0.5, top.y), egui::pos2(top.x + w * 0.5, bottom.y.max(top.y + 0.5)));
            painter.rect_filled(band, 0.0, CURVE_COLORS[0].gamma_multiply(0.3));
        }
    }
    for (i, c) in curves.iter().enumerate() {
        draw_curve(&painter, inner, range, c, egui::Stroke::new(1.5_f32, CURVE_COLORS[i.min(1)]));
    }
    if ui.is_enabled() {
        response.on_hover_text("Click to edit the curve")
    } else {
        response
    }
}

/// What a click on a key asks for.
enum KeyAction {
    Delete(usize),
    Smooth(usize),
    Linear(usize),
    Flat(usize),
}

/// Ready-made curves (Unity's presets at the bottom of the Curve Editor).
fn presets() -> [(&'static str, AnimCurve); 7] {
    let mut bell = AnimCurve::from_points(&[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
    bell.set_smooth_tangents();
    [
        ("Constant", AnimCurve::constant(1.0)),
        ("Linear ↗", AnimCurve::linear(0.0, 0.0, 1.0, 1.0)),
        ("Linear ↘", AnimCurve::linear(0.0, 1.0, 1.0, 0.0)),
        ("Ease In-Out", AnimCurve::ease_in_out(0.0, 1.0)),
        ("Ease In", AnimCurve { keys: vec![Keyframe::new(0.0, 0.0), Keyframe::with_tangents(1.0, 1.0, 2.0, 2.0)] }),
        ("Ease Out", AnimCurve { keys: vec![Keyframe::with_tangents(0.0, 0.0, 2.0, 2.0), Keyframe::new(1.0, 1.0)] }),
        ("Bell", bell),
    ]
}

/// The Curve Editor window for the field `id` (shown while it is the open
/// one); `curves` are one curve or a min / max pair. True when edited.
fn curve_window(ctx: &egui::Context, id: egui::Id, curves: &mut [&mut AnimCurve], multiplier: f32) -> bool {
    let mut open = true;
    let mut changed = false;
    let edit_id = id.with("curve_editor_edit");
    let selected_id = id.with("curve_editor_selected");
    egui::Window::new("Curve Editor")
        .id(id.with("curve_editor_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .show(ctx, |ui| {
            let mut edit: usize = ui.data(|d| d.get_temp(edit_id)).unwrap_or(0).min(curves.len() - 1);
            if curves.len() == 2 {
                ui.horizontal(|ui| {
                    ui.label("Edit:");
                    for (i, name) in ["Min", "Max"].into_iter().enumerate() {
                        if ui.selectable_label(edit == i, name).clicked() {
                            edit = i;
                        }
                    }
                });
            }
            ui.weak(format!("Values times the multiplier ({multiplier}). Double-click: add a key; drag: move; right-click: delete / tangents."));
            let mut selected: Option<usize> = ui.data(|d| d.get_temp(selected_id));
            changed |= curve_graph(ui, id, curves, edit, &mut selected);
            let curve = &mut *curves[edit];
            if let Some(i) = selected.filter(|i| *i < curve.keys.len()) {
                ui.separator();
                ui.horizontal(|ui| {
                    let k = &mut curve.keys[i];
                    ui.label("Time");
                    changed |= ui.add(egui::DragValue::new(&mut k.time).speed(0.005).range(0.0..=1.0).max_decimals(3)).changed();
                    ui.label("Value");
                    changed |= drag(ui, &mut k.value);
                    ui.label("In");
                    changed |= drag(ui, &mut k.in_tangent);
                    ui.label("Out");
                    changed |= drag(ui, &mut k.out_tangent);
                });
                ui.horizontal(|ui| {
                    if ui.button("Smooth").clicked() {
                        curve.set_key_smooth(i);
                        changed = true;
                    }
                    if ui.button("Linear").clicked() {
                        curve.set_key_linear(i);
                        changed = true;
                    }
                    if ui.button("Flat").clicked() {
                        curve.keys[i].in_tangent = 0.0;
                        curve.keys[i].out_tangent = 0.0;
                        changed = true;
                    }
                    if ui.add_enabled(curve.keys.len() > 1, egui::Button::new("Delete Key")).clicked() && curve.remove_key(i) {
                        selected = None;
                        changed = true;
                    }
                });
                if changed {
                    curve.sort();
                }
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label("Presets:");
                for (name, preset) in presets() {
                    if ui.small_button(name).clicked() {
                        *curve = preset;
                        selected = None;
                        changed = true;
                    }
                }
                ui.separator();
                if ui.small_button("All Smooth").clicked() {
                    curve.set_smooth_tangents();
                    changed = true;
                }
                if ui.small_button("All Linear").clicked() {
                    curve.set_linear_tangents();
                    changed = true;
                }
            });
            ui.data_mut(|d| {
                d.insert_temp(edit_id, edit);
                match selected {
                    Some(i) => {
                        d.insert_temp(selected_id, i);
                    }
                    None => {
                        d.remove::<usize>(selected_id);
                    }
                }
            });
        });
    if !open {
        set_open(ctx, None);
    }
    changed
}

/// The graph: the curves, the edited one's keys to drag, add and delete.
fn curve_graph(ui: &mut egui::Ui, id: egui::Id, curves: &mut [&mut AnimCurve], edit: usize, selected: &mut Option<usize>) -> bool {
    let mut changed = false;
    let (rect, background) = ui.allocate_exact_size(egui::vec2(400.0, 220.0), egui::Sense::click());
    let painter = ui.painter_at(rect.expand(6.0));
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    // The view keeps its range while a key is dragged (it would jump otherwise).
    let range_id = id.with("curve_editor_range");
    let dragging = ui.ctx().dragged_id().is_some_and(|d| (0..64).any(|i| d == id.with(("curve_key", i))));
    let range = match ui.data(|d| d.get_temp::<(f32, f32)>(range_id)) {
        Some(r) if dragging => r,
        _ => {
            let refs: Vec<&AnimCurve> = curves.iter().map(|c| &**c).collect();
            let (lo, hi) = view_range(&refs);
            let pad = (hi - lo) * 0.08;
            (lo - pad, hi + pad)
        }
    };
    ui.data_mut(|d| d.insert_temp(range_id, range));
    let grid = egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    for i in 0..=4 {
        let x = rect.left() + rect.width() * i as f32 / 4.0;
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], grid);
    }
    for v in [0.0f32, 1.0] {
        if v > range.0 && v < range.1 {
            let y = to_screen(rect, range, 0.0, v).y;
            painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], grid);
        }
    }
    let font = egui::FontId::proportional(10.0);
    let weak = ui.visuals().weak_text_color();
    painter.text(rect.left_top() + egui::vec2(3.0, 2.0), egui::Align2::LEFT_TOP, format!("{:.2}", range.1), font.clone(), weak);
    painter.text(rect.left_bottom() + egui::vec2(3.0, -2.0), egui::Align2::LEFT_BOTTOM, format!("{:.2}", range.0), font, weak);
    for (i, c) in curves.iter().enumerate() {
        let color = CURVE_COLORS[i.min(1)];
        let stroke = if i == edit { egui::Stroke::new(2.0_f32, color) } else { egui::Stroke::new(1.0_f32, color.gamma_multiply(0.4)) };
        draw_curve(&painter, rect, range, c, stroke);
    }

    let curve = &mut *curves[edit];
    let mut action: Option<KeyAction> = None;
    let count = curve.keys.len().min(64);
    for i in 0..count {
        let k = curve.keys[i];
        let at = to_screen(rect, range, k.time.clamp(0.0, 1.0), k.value);
        let r = ui.interact(egui::Rect::from_center_size(at, egui::vec2(12.0, 12.0)), id.with(("curve_key", i)), egui::Sense::click_and_drag());
        if r.clicked() || r.drag_started() {
            *selected = Some(i);
        }
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let (t, v) = from_screen(rect, range, p);
            let lo = if i > 0 { curve.keys[i - 1].time + 1e-3 } else { 0.0 };
            let hi = if i + 1 < curve.keys.len() { curve.keys[i + 1].time - 1e-3 } else { 1.0 };
            curve.keys[i].time = t.clamp(lo.min(hi), hi.max(lo));
            curve.keys[i].value = v;
            changed = true;
        }
        r.context_menu(|ui| {
            if ui.button("Delete Key").clicked() {
                action = Some(KeyAction::Delete(i));
                ui.close();
            }
            if ui.button("Smooth").clicked() {
                action = Some(KeyAction::Smooth(i));
                ui.close();
            }
            if ui.button("Linear").clicked() {
                action = Some(KeyAction::Linear(i));
                ui.close();
            }
            if ui.button("Flat").clicked() {
                action = Some(KeyAction::Flat(i));
                ui.close();
            }
        });
        let is_selected = *selected == Some(i);
        let fill = if is_selected { egui::Color32::WHITE } else if r.hovered() { egui::Color32::LIGHT_GRAY } else { egui::Color32::GRAY };
        painter.circle_filled(at, if is_selected { 5.0 } else { 4.0 }, fill);
        // The selected key's tangents, as short handles.
        if is_selected {
            let scale = rect.height() / (range.1 - range.0) / rect.width();
            for (slope, side) in [(k.in_tangent, -1.0f32), (k.out_tangent, 1.0)] {
                let dir = egui::vec2(side, -slope * scale * side).normalized() * 28.0;
                painter.line_segment([at, at + dir], egui::Stroke::new(1.0_f32, egui::Color32::LIGHT_BLUE));
            }
        }
    }
    if background.double_clicked()
        && let Some(p) = background.interact_pointer_pos()
    {
        let (t, v) = from_screen(rect, range, p);
        *selected = Some(curve.add_key(t.clamp(0.0, 1.0), v));
        changed = true;
    }
    match action {
        Some(KeyAction::Delete(i)) => {
            if curve.remove_key(i) {
                *selected = None;
                changed = true;
            }
        }
        Some(KeyAction::Smooth(i)) => {
            curve.set_key_smooth(i);
            changed = true;
        }
        Some(KeyAction::Linear(i)) => {
            curve.set_key_linear(i);
            changed = true;
        }
        Some(KeyAction::Flat(i)) => {
            curve.keys[i].in_tangent = 0.0;
            curve.keys[i].out_tangent = 0.0;
            changed = true;
        }
        None => {}
    }
    changed
}
