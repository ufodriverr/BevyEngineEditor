//! Gradient fields in the Inspector, for every component that uses
//! `editor_runtime::curves`:
//!
//! - [`Gradient`]: a bar of the colours over a checkerboard (alpha shows);
//!   a click opens the Gradient Editor window.
//! - [`MinMaxGradient`] (Unity's MinMaxGradient): one or two colour buttons
//!   or gradient bars by mode; ▾ picks the mode.
//!
//! The Gradient Editor (one at a time, as Unity's): alpha keys above the bar,
//! colour keys below it. Drag a key to move it, click it to edit its colour
//! or alpha and location, double-click next to the bar to add a key there;
//! Delete removes the selected key (one of each kind stays). Mode Blend /
//! Fixed, and presets.

use std::any::{Any, TypeId};

use bevy::prelude::*;
use bevy::reflect::PartialReflect;
use bevy_egui::egui;
use bevy_inspector_egui::inspector_egui_impls::InspectorEguiImpl;
use bevy_inspector_egui::reflect_inspector::{InspectorUi, ProjectorReflect};
use editor_runtime::curves::{Gradient, GradientAlphaKey, GradientColorKey, GradientMode, GradientValueMode, MinMaxGradient};

/// Install the widgets (the types are registered here if no plugin did yet).
pub fn register(registry: &mut bevy::reflect::TypeRegistry) {
    registry.register::<Gradient>();
    registry.register::<MinMaxGradient>();
    if let Some(reg) = registry.get_mut(TypeId::of::<Gradient>()) {
        reg.insert(InspectorEguiImpl::new(gradient_mut, gradient_readonly, many));
    }
    if let Some(reg) = registry.get_mut(TypeId::of::<MinMaxGradient>()) {
        reg.insert(InspectorEguiImpl::new(min_max_mut, min_max_readonly, many));
    }
}

const OPEN_KEY: &str = "gradient_editor_open";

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

fn gradient_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) -> bool {
    value.downcast_mut::<Gradient>().is_some_and(|g| gradient_ui(ui, g, id))
}

fn gradient_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, _: egui::Id, _: InspectorUi<'_, '_>) {
    if let Some(g) = value.downcast_ref::<Gradient>() {
        gradient_bar(ui, g, egui::vec2(120.0, 16.0), egui::Sense::hover());
    }
}

fn min_max_mut(value: &mut dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) -> bool {
    value.downcast_mut::<MinMaxGradient>().is_some_and(|v| min_max_gradient_ui(ui, v, id))
}

fn min_max_readonly(value: &dyn Any, ui: &mut egui::Ui, _: &dyn Any, id: egui::Id, _: InspectorUi<'_, '_>) {
    if let Some(v) = value.downcast_ref::<MinMaxGradient>() {
        let mut copy = v.clone();
        ui.add_enabled_ui(false, |ui| min_max_gradient_ui(ui, &mut copy, id));
    }
}

fn many(_: &mut egui::Ui, _: &dyn Any, _: egui::Id, _: InspectorUi<'_, '_>, _: &mut [&mut dyn PartialReflect], _: &dyn ProjectorReflect) -> bool {
    false
}

/// A linear colour as egui's (sRGB, unmultiplied alpha).
fn to_egui(c: LinearRgba) -> egui::Color32 {
    let s = Color::from(c).to_srgba();
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    egui::Color32::from_rgba_unmultiplied(b(s.red), b(s.green), b(s.blue), b(c.alpha))
}

/// A colour button for a Bevy colour (sRGB with alpha).
fn color_button(ui: &mut egui::Ui, color: &mut Color) -> bool {
    let s = color.to_srgba();
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut rgba = [b(s.red), b(s.green), b(s.blue), b(s.alpha)];
    let changed = ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed();
    if changed {
        *color = Color::srgba_u8(rgba[0], rgba[1], rgba[2], rgba[3]);
    }
    changed
}

/// The gradient drawn over a checkerboard.
fn gradient_bar(ui: &mut egui::Ui, g: &Gradient, size: egui::Vec2, sense: egui::Sense) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, sense);
    paint_gradient(&ui.painter_at(rect), rect, g);
    response
}

fn paint_gradient(painter: &egui::Painter, rect: egui::Rect, g: &Gradient) {
    let cell = (rect.height() / 2.0).max(3.0);
    let (light, dark) = (egui::Color32::from_gray(200), egui::Color32::from_gray(140));
    let cols = (rect.width() / cell).ceil() as i32;
    for cx in 0..cols {
        for cy in 0..2 {
            let min = rect.min + egui::vec2(cx as f32 * cell, cy as f32 * cell);
            let r = egui::Rect::from_min_size(min, egui::vec2(cell, cell)).intersect(rect);
            painter.rect_filled(r, 0.0, if (cx + cy) % 2 == 0 { light } else { dark });
        }
    }
    const N: usize = 64;
    let w = rect.width() / N as f32;
    for i in 0..N {
        let t = (i as f32 + 0.5) / N as f32;
        let r = egui::Rect::from_min_size(egui::pos2(rect.left() + i as f32 * w, rect.top()), egui::vec2(w + 0.5, rect.height()));
        painter.rect_filled(r.intersect(rect), 0.0, to_egui(g.evaluate(t)));
    }
    painter.rect_stroke(rect, 1.0, egui::Stroke::new(1.0_f32, egui::Color32::from_gray(90)), egui::StrokeKind::Inside);
}

/// A Gradient field: its bar; a click opens the Gradient Editor.
pub fn gradient_ui(ui: &mut egui::Ui, g: &mut Gradient, id: egui::Id) -> bool {
    let r = gradient_bar(ui, g, egui::vec2(120.0, 16.0), egui::Sense::click());
    if r.on_hover_text("Click to edit the gradient").clicked() {
        set_open(ui.ctx(), Some(id));
    }
    open_id(ui.ctx()) == Some(id) && gradient_window(ui.ctx(), id, g)
}

/// A MinMaxGradient's row: colour buttons or gradient bars, and the mode menu.
pub fn min_max_gradient_ui(ui: &mut egui::Ui, v: &mut MinMaxGradient, id: egui::Id) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        match v {
            MinMaxGradient::Color(c) => changed |= color_button(ui, c),
            MinMaxGradient::RandomBetweenTwoColors { min, max } => {
                changed |= color_button(ui, min);
                changed |= color_button(ui, max);
            }
            MinMaxGradient::Gradient(g) | MinMaxGradient::RandomColor(g) => changed |= gradient_ui(ui, g, id.with("gradient")),
            MinMaxGradient::RandomBetweenTwoGradients { min, max } => {
                ui.vertical(|ui| {
                    changed |= gradient_ui(ui, min, id.with("min"));
                    changed |= gradient_ui(ui, max, id.with("max"));
                });
            }
        }
        let current = v.mode();
        ui.menu_button("⏷", |ui| {
            for mode in GradientValueMode::ALL {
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
    changed
}

/// Which key of the Gradient Editor is selected.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Selected {
    Color(usize),
    Alpha(usize),
}

fn presets() -> [(&'static str, Gradient); 5] {
    let srgb = Color::srgb;
    [
        ("White", Gradient::default()),
        ("Fade Out", Gradient::new(&[(0.0, Color::WHITE), (1.0, Color::WHITE)], &[(0.0, 1.0), (1.0, 0.0)])),
        ("Fade In-Out", Gradient::new(&[(0.0, Color::WHITE), (1.0, Color::WHITE)], &[(0.0, 0.0), (0.2, 1.0), (0.8, 1.0), (1.0, 0.0)])),
        (
            "Fire",
            Gradient::new(&[(0.0, srgb(1.0, 0.95, 0.6)), (0.4, srgb(1.0, 0.5, 0.1)), (1.0, srgb(0.5, 0.05, 0.02))], &[(0.0, 1.0), (0.7, 0.8), (1.0, 0.0)]),
        ),
        (
            "Rainbow",
            Gradient::new(
                &[(0.0, srgb(1.0, 0.0, 0.0)), (0.33, srgb(1.0, 1.0, 0.0)), (0.5, srgb(0.0, 1.0, 0.0)), (0.66, srgb(0.0, 0.5, 1.0)), (1.0, srgb(0.6, 0.0, 1.0))],
                &[(0.0, 1.0), (1.0, 1.0)],
            ),
        ),
    ]
}

/// The Gradient Editor for the field `id` (while it is the open one). True when edited.
fn gradient_window(ctx: &egui::Context, id: egui::Id, g: &mut Gradient) -> bool {
    let mut open = true;
    let mut changed = false;
    let selected_id = id.with("gradient_editor_selected");
    egui::Window::new("Gradient Editor")
        .id(id.with("gradient_editor_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(380.0)
        .show(ctx, |ui| {
            let mut selected: Option<Selected> = ui.data(|d| d.get_temp(selected_id));
            ui.horizontal(|ui| {
                ui.label("Mode");
                for (mode, name) in [(GradientMode::Blend, "Blend"), (GradientMode::Fixed, "Fixed")] {
                    if ui.selectable_label(g.mode == mode, name).clicked() && g.mode != mode {
                        g.mode = mode;
                        changed = true;
                    }
                }
            });
            ui.weak("Alpha keys above, colour keys below. Double-click beside the bar to add a key.");
            changed |= gradient_strip(ui, id, g, &mut selected);
            ui.separator();
            match selected {
                Some(Selected::Color(i)) if i < g.color_keys.len() => {
                    ui.horizontal(|ui| {
                        ui.label("Color");
                        changed |= color_button(ui, &mut g.color_keys[i].color);
                        ui.label("Location %");
                        let mut pct = g.color_keys[i].time * 100.0;
                        if ui.add(egui::DragValue::new(&mut pct).speed(0.5).range(0.0..=100.0).max_decimals(1)).changed() {
                            g.color_keys[i].time = pct / 100.0;
                            changed = true;
                        }
                        if ui.add_enabled(g.color_keys.len() > 1, egui::Button::new("Delete")).clicked() {
                            g.color_keys.remove(i);
                            selected = None;
                            changed = true;
                        }
                    });
                }
                Some(Selected::Alpha(i)) if i < g.alpha_keys.len() => {
                    ui.horizontal(|ui| {
                        ui.label("Alpha");
                        changed |= ui.add(egui::Slider::new(&mut g.alpha_keys[i].alpha, 0.0..=1.0)).changed();
                        ui.label("Location %");
                        let mut pct = g.alpha_keys[i].time * 100.0;
                        if ui.add(egui::DragValue::new(&mut pct).speed(0.5).range(0.0..=100.0).max_decimals(1)).changed() {
                            g.alpha_keys[i].time = pct / 100.0;
                            changed = true;
                        }
                        if ui.add_enabled(g.alpha_keys.len() > 1, egui::Button::new("Delete")).clicked() {
                            g.alpha_keys.remove(i);
                            selected = None;
                            changed = true;
                        }
                    });
                }
                _ => {
                    ui.weak("Click a key to edit it.");
                }
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label("Presets:");
                for (name, preset) in presets() {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(48.0, 14.0), egui::Sense::click());
                    paint_gradient(&ui.painter_at(rect), rect, &preset);
                    if r.on_hover_text(name).clicked() {
                        *g = preset;
                        selected = None;
                        changed = true;
                    }
                }
            });
            if changed {
                // Keep the keys in order; follow the selected one if it moved past another.
                let key = match selected {
                    Some(Selected::Color(i)) => g.color_keys.get(i).copied().map(|k| (true, k.time)),
                    Some(Selected::Alpha(i)) => g.alpha_keys.get(i).copied().map(|k| (false, k.time)),
                    None => None,
                };
                g.sort();
                selected = key.and_then(|(color, t)| {
                    if color {
                        g.color_keys.iter().position(|k| k.time == t).map(Selected::Color)
                    } else {
                        g.alpha_keys.iter().position(|k| k.time == t).map(Selected::Alpha)
                    }
                });
            }
            ui.data_mut(|d| match selected {
                Some(s) => {
                    d.insert_temp(selected_id, s);
                }
                None => {
                    d.remove::<Selected>(selected_id);
                }
            });
        });
    if !open {
        set_open(ctx, None);
    }
    changed
}

/// The big bar with its key markers (alpha above, colour below).
fn gradient_strip(ui: &mut egui::Ui, id: egui::Id, g: &mut Gradient, selected: &mut Option<Selected>) -> bool {
    let mut changed = false;
    let width = 360.0;
    let (outer, background) = ui.allocate_exact_size(egui::vec2(width, 64.0), egui::Sense::click());
    let bar = egui::Rect::from_min_size(outer.min + egui::vec2(0.0, 18.0), egui::vec2(width, 28.0));
    let painter = ui.painter_at(outer.expand(4.0));
    paint_gradient(&painter, bar, g);
    let x_of = |t: f32| bar.left() + t.clamp(0.0, 1.0) * bar.width();
    let t_of = |x: f32| ((x - bar.left()) / bar.width()).clamp(0.0, 1.0);
    let marker = |painter: &egui::Painter, at: egui::Pos2, up: bool, fill: egui::Color32, chosen: bool| {
        let tip = if up { egui::vec2(0.0, 6.0) } else { egui::vec2(0.0, -6.0) };
        let body = egui::Rect::from_center_size(at - tip * 0.5, egui::vec2(10.0, 10.0));
        painter.add(egui::Shape::convex_polygon(
            vec![at + tip * 0.5, body.center() + egui::vec2(-5.0, 0.0), body.center() + egui::vec2(5.0, 0.0)],
            fill,
            egui::Stroke::NONE,
        ));
        painter.rect(
            body,
            1.0,
            fill,
            egui::Stroke::new(if chosen { 2.0_f32 } else { 1.0 }, if chosen { egui::Color32::WHITE } else { egui::Color32::from_gray(60) }),
            egui::StrokeKind::Outside,
        );
    };
    // Alpha keys (above the bar).
    for i in 0..g.alpha_keys.len() {
        let at = egui::pos2(x_of(g.alpha_keys[i].time), bar.top() - 2.0);
        let r = ui.interact(egui::Rect::from_center_size(at - egui::vec2(0.0, 8.0), egui::vec2(12.0, 14.0)), id.with(("alpha_key", i)), egui::Sense::click_and_drag());
        if r.clicked() || r.drag_started() {
            *selected = Some(Selected::Alpha(i));
        }
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            g.alpha_keys[i].time = t_of(p.x);
            changed = true;
        }
        let a = (g.alpha_keys[i].alpha.clamp(0.0, 1.0) * 255.0) as u8;
        marker(&painter, at - egui::vec2(0.0, 6.0), false, egui::Color32::from_gray(a), *selected == Some(Selected::Alpha(i)));
    }
    // Colour keys (below the bar).
    for i in 0..g.color_keys.len() {
        let at = egui::pos2(x_of(g.color_keys[i].time), bar.bottom() + 2.0);
        let r = ui.interact(egui::Rect::from_center_size(at + egui::vec2(0.0, 8.0), egui::vec2(12.0, 14.0)), id.with(("color_key", i)), egui::Sense::click_and_drag());
        if r.clicked() || r.drag_started() {
            *selected = Some(Selected::Color(i));
        }
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            g.color_keys[i].time = t_of(p.x);
            changed = true;
        }
        let c = to_egui(g.color_keys[i].color.to_linear().with_alpha(1.0));
        marker(&painter, at + egui::vec2(0.0, 6.0), true, c, *selected == Some(Selected::Color(i)));
    }
    // Double-click above the bar: an alpha key; below it: a colour key (the gradient's value there).
    if background.double_clicked()
        && let Some(p) = background.interact_pointer_pos()
    {
        let t = t_of(p.x);
        let now = g.evaluate(t);
        if p.y < bar.center().y {
            g.alpha_keys.push(GradientAlphaKey { time: t, alpha: now.alpha });
            *selected = Some(Selected::Alpha(g.alpha_keys.len() - 1));
        } else {
            g.color_keys.push(GradientColorKey { time: t, color: Color::from(now.with_alpha(1.0)) });
            *selected = Some(Selected::Color(g.color_keys.len() - 1));
        }
        changed = true;
    }
    changed
}
