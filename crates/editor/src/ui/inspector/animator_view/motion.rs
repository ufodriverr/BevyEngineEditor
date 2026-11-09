//! A state's Motion in the Inspector: a clip (the clip field) or a blend
//! tree (Unity's Blend Tree Inspector: Blend Type, its parameters, the
//! motions with their thresholds or positions and time scales, Automate
//! Thresholds, Compute Positions; nested trees inline), and the state's
//! animation events (Unity's Events: a time over the motion, a function
//! name, an optional argument).

use bevy_egui::egui;
use editor_runtime::animator::{AnimatorValue, BlendChild, BlendMotion, BlendTree, BlendTreeKind, ControllerState, EventArgument, StateEvent};

use super::Done;
use crate::animator_ops::ClipContext;

/// How deep the Inspector shows nested blend trees.
const MAX_DEPTH: usize = 4;
/// The events strip's markers and the playhead.
const MARKER: egui::Color32 = egui::Color32::from_rgb(240, 240, 240);
const PLAYHEAD: egui::Color32 = egui::Color32::from_rgb(60, 140, 235);

/// The parameters a blend tree can read (Float and Int), by name.
fn number_params(params: &[(String, AnimatorValue)]) -> Vec<String> {
    params.iter().filter(|(_, v)| matches!(v, AnimatorValue::Float(_) | AnimatorValue::Int(_))).map(|(n, _)| n.clone()).collect()
}

/// A new blend tree for a state (Unity's Create > New Blend Tree): 1D on the
/// first Float parameter, with the state's clip as its first motion.
fn new_tree(s: &ControllerState, params: &[(String, AnimatorValue)]) -> BlendTree {
    let numbers = number_params(params);
    let mut t = BlendTree { parameter: numbers.first().cloned().unwrap_or_default(), ..Default::default() };
    if !s.clip.trim().is_empty() {
        t.children.push(BlendChild { motion: BlendMotion::Clip(s.clip.clone()), ..Default::default() });
    }
    t
}

/// The Motion field: Clip or Blend Tree, then the clip field or the tree.
pub(super) fn motion_ui(
    ui: &mut egui::Ui,
    s: &mut ControllerState,
    id: egui::Id,
    cx: &ClipContext,
    params: &[(String, AnimatorValue)],
    done: &mut Done,
) {
    let is_tree = s.blend_tree.is_some();
    ui.horizontal(|ui| {
        ui.label("Motion").on_hover_text(
            "What it plays (Unity's Motion): a clip of any model (another model's plays on this one by its bone names), or a Blend Tree of clips weighted by parameters",
        );
        egui::ComboBox::from_id_salt(id.with("motion_kind")).selected_text(if is_tree { "Blend Tree" } else { "Clip" }).width(80.0).show_ui(
            ui,
            |ui| {
                if ui.selectable_label(!is_tree, "Clip").clicked() && is_tree {
                    s.blend_tree = None;
                    done.0 = true;
                }
                if ui.selectable_label(is_tree, "Blend Tree").on_hover_text("Several clips blended by one or two parameters").clicked() && !is_tree {
                    s.blend_tree = Some(new_tree(s, params));
                    done.0 = true;
                }
            },
        );
        if s.blend_tree.is_none() && crate::ui::clip_field::clip_field(ui, &mut s.clip, id, cx) {
            done.0 = true;
        }
    });
    if let Some(tree) = &mut s.blend_tree {
        ui.indent(id.with("tree_indent"), |ui| blend_tree_ui(ui, tree, id.with("tree"), cx, params, done, 0));
    }
}

/// A parameter picker of a blend tree.
fn param_combo(ui: &mut egui::Ui, id: egui::Id, value: &mut String, numbers: &[String], done: &mut Done) {
    let text = if value.is_empty() { "(none)".to_string() } else { value.clone() };
    egui::ComboBox::from_id_salt(id).selected_text(text).width(100.0).show_ui(ui, |ui| {
        for n in numbers {
            if ui.selectable_label(value == n, n.as_str()).clicked() && value != n {
                *value = n.clone();
                done.0 = true;
            }
        }
        if numbers.is_empty() {
            ui.weak("No Float parameter: add one in Parameters");
        }
    });
    if !value.is_empty() && !numbers.contains(value) {
        ui.colored_label(super::WARNING, "⚠").on_hover_text(format!("'{value}' is not a Float or Int parameter"));
    }
}

/// One blend tree (and its nested ones, inline).
pub(super) fn blend_tree_ui(
    ui: &mut egui::Ui,
    t: &mut BlendTree,
    id: egui::Id,
    cx: &ClipContext,
    params: &[(String, AnimatorValue)],
    done: &mut Done,
    depth: usize,
) {
    let numbers = number_params(params);
    ui.horizontal(|ui| {
        ui.label("Blend Type").on_hover_text(
            "1D: one parameter, motions on a line. 2D Simple Directional: directions (one per direction, one may sit in the middle). \
             2D Freeform Directional: directions at several speeds. 2D Freeform Cartesian: two parameters that are not a direction.",
        );
        egui::ComboBox::from_id_salt(id.with("kind")).selected_text(t.kind.label()).width(170.0).show_ui(ui, |ui| {
            for k in BlendTreeKind::ALL {
                if ui.selectable_label(t.kind == k, k.label()).clicked() && t.kind != k {
                    let was_2d = t.kind.is_2d();
                    t.kind = k;
                    // Newly 2D: the motions get places to start from.
                    if k.is_2d() && !was_2d && t.children.iter().all(|c| c.position == bevy::math::Vec2::ZERO) {
                        t.compute_positions(1.0, k != BlendTreeKind::FreeformCartesian2D);
                    }
                    done.0 = true;
                }
            }
        });
    });
    ui.horizontal(|ui| {
        ui.label(if t.kind.is_2d() { "Parameters" } else { "Parameter" });
        param_combo(ui, id.with("param_x"), &mut t.parameter, &numbers, done);
        if t.kind.is_2d() {
            param_combo(ui, id.with("param_y"), &mut t.parameter_y, &numbers, done);
        }
    });
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Motions").strong());
        ui.menu_button("+", |ui| {
            if ui.button("Add Motion Field").on_hover_text("A clip (pick it with the round button)").clicked() {
                let threshold = t.children.iter().map(|c| c.threshold).fold(None, |m: Option<f32>, x| Some(m.map_or(x, |m| m.max(x))));
                t.children.push(BlendChild { threshold: threshold.map_or(0.0, |x| x + 1.0), ..Default::default() });
                done.0 = true;
                ui.close();
            }
            if depth + 1 < MAX_DEPTH && ui.button("New Blend Tree").on_hover_text("A blend tree inside this one").clicked() {
                let nested = BlendTree { parameter: t.parameter.clone(), ..Default::default() };
                t.children.push(BlendChild { motion: BlendMotion::Tree(nested), ..Default::default() });
                done.0 = true;
                ui.close();
            }
        })
        .response
        .on_hover_text("Add a motion");
        ui.weak(if t.kind.is_2d() { "Pos X, Pos Y, time scale" } else { "threshold, time scale" });
    });
    let mut remove = None;
    let count = t.children.len();
    for i in 0..count {
        ui.push_id(("blend_child", i), |ui| {
            let c = &mut t.children[i];
            ui.horizontal(|ui| {
                match &mut c.motion {
                    BlendMotion::Clip(clip) => {
                        if crate::ui::clip_field::clip_field(ui, clip, id.with(("child_clip", i)), cx) {
                            done.0 = true;
                        }
                    }
                    BlendMotion::Tree(_) => {
                        ui.label(egui::RichText::new(format!("Blend Tree {}", i + 1)).italics());
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                if t.kind.is_2d() {
                    done.take(&ui.add(egui::DragValue::new(&mut c.position.x).speed(0.01).max_decimals(3)).on_hover_text("Pos X: where it plays alone"));
                    done.take(&ui.add(egui::DragValue::new(&mut c.position.y).speed(0.01).max_decimals(3)).on_hover_text("Pos Y"));
                } else {
                    done.take(&ui.add(egui::DragValue::new(&mut c.threshold).speed(0.01).max_decimals(3)).on_hover_text("Threshold: the parameter value where it plays alone"));
                }
                done.take(
                    &ui.add(egui::DragValue::new(&mut c.time_scale).speed(0.01).range(-10.0..=10.0).max_decimals(2).prefix("x"))
                        .on_hover_text("Time scale: how fast it plays (its length is divided by it)"),
                );
                if ui.small_button("✖").on_hover_text("Remove this motion").clicked() {
                    remove = Some(i);
                }
            });
            if let BlendMotion::Tree(nested) = &mut c.motion {
                egui::CollapsingHeader::new(format!("Blend Tree {} ({})", i + 1, nested.kind.label()))
                    .id_salt(("nested", i))
                    .default_open(true)
                    .show(ui, |ui| blend_tree_ui(ui, nested, id.with(("nested", i)), cx, params, done, depth + 1));
            }
        });
    }
    if let Some(i) = remove {
        t.children.remove(i);
        done.0 = true;
    }
    if count >= 2 {
        ui.horizontal(|ui| {
            if t.kind.is_2d() {
                if ui
                    .button("Compute Positions")
                    .on_hover_text("Spread the motions evenly around a circle (the first in the middle, except Cartesian): forward, right, back, left...")
                    .clicked()
                {
                    let radius = t.children.iter().map(|c| c.position.length()).fold(0.0f32, f32::max);
                    t.compute_positions(if radius > 1e-4 { radius } else { 1.0 }, t.kind != BlendTreeKind::FreeformCartesian2D);
                    done.0 = true;
                }
            } else if ui
                .button("Automate Thresholds")
                .on_hover_text("Spread the thresholds evenly, in list order, from the smallest to the largest (0 to 1 when they are all the same)")
                .clicked()
            {
                let min = t.children.iter().map(|c| c.threshold).fold(f32::INFINITY, f32::min);
                let max = t.children.iter().map(|c| c.threshold).fold(f32::NEG_INFINITY, f32::max);
                let (min, max) = if max > min { (min, max) } else { (0.0, 1.0) };
                t.automate_thresholds(min, max);
                done.0 = true;
            }
            compute_from_root_motion(ui, t, cx, done);
        });
    }
}

/// Unity's Compute Thresholds (1D) / Compute Positions (2D) from the
/// clips' root motion: each clip's average speed, velocity or turn rate.
fn compute_from_root_motion(ui: &mut egui::Ui, t: &mut BlendTree, cx: &ClipContext, done: &mut Done) {
    use crate::animator_ops::root_motion::{compute_positions_from, compute_thresholds};
    use editor_runtime::animator::root_motion::ThresholdSource;
    let lookup = |clip: &str| cx.motion.get(clip).copied();
    let mut result: Option<Result<usize, String>> = None;
    let title = if t.kind.is_2d() { "Positions from Root Motion" } else { "Compute Thresholds" };
    ui.menu_button(title, |ui| {
        if t.kind.is_2d() {
            if ui.button("Velocity X / Velocity Z").on_hover_text("Pos X = the clip's sideways speed, Pos Y = its forward speed").clicked() {
                result = Some(compute_positions_from(t, &lookup, ThresholdSource::VelocityX, ThresholdSource::VelocityZ));
                ui.close();
            }
            if ui.button("Angular Speed (Deg) / Speed").on_hover_text("Pos X = the clip's turn rate, Pos Y = its speed").clicked() {
                result = Some(compute_positions_from(t, &lookup, ThresholdSource::AngularSpeedDegrees, ThresholdSource::Speed));
                ui.close();
            }
        } else {
            for by in ThresholdSource::ALL {
                if ui.button(by.label()).on_hover_text("Each clip's threshold from its root motion (average over one loop)").clicked() {
                    result = Some(compute_thresholds(t, &lookup, by));
                    ui.close();
                }
            }
        }
    })
    .response
    .on_hover_text("From each clip's root motion (Unity's Compute Thresholds): its average speed, velocity or turn rate");
    let error_id = ui.id().with("root_motion_error");
    match result {
        Some(Ok(n)) => {
            ui.ctx().data_mut(|d| d.remove::<String>(error_id));
            if n > 0 {
                done.0 = true;
            }
        }
        Some(Err(e)) => ui.ctx().data_mut(|d| {
            d.insert_temp(error_id, e);
        }),
        None => {}
    }
    if let Some(e) = ui.ctx().data(|d| d.get_temp::<String>(error_id)) {
        ui.colored_label(super::WARNING, "⚠").on_hover_text(e);
    }
}

fn argument_kind(a: &EventArgument) -> &'static str {
    a.kind_name()
}

/// The state's animation events: a strip over its motion (0 = start, 1 =
/// end) with a marker per event and, while it plays, the playhead; then
/// each event's time, function and argument.
pub(super) fn events_ui(ui: &mut egui::Ui, events: &mut Vec<StateEvent>, id: egui::Id, live_time: Option<f32>, done: &mut Done) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Events").strong()).on_hover_text(
            "Unity's Animation Events: when playback passes an event's time (once per loop), the object's script gets fn on_anim_event(name, arg)",
        );
        if ui.button("+ Event").on_hover_text("Add an event (at the playhead while it plays, else halfway)").clicked() {
            let time = live_time.map_or(0.5, |t| t.rem_euclid(1.0));
            events.push(StateEvent { time, function: "NewEvent".into(), argument: EventArgument::None });
            done.0 = true;
        }
    });
    let width = ui.available_width().clamp(80.0, 600.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 14.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, egui::Color32::from_gray(45));
    let x_at = |t: f32| rect.left() + rect.width() * t.clamp(0.0, 1.0);
    for e in events.iter() {
        let x = x_at(e.time);
        painter.line_segment([egui::pos2(x, rect.top() + 1.0), egui::pos2(x, rect.bottom() - 1.0)], egui::Stroke::new(2.0f32, MARKER));
    }
    if let Some(t) = live_time {
        let x = x_at(t.rem_euclid(1.0));
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], egui::Stroke::new(1.5f32, PLAYHEAD));
        ui.ctx().request_repaint();
    }
    let mut remove = None;
    for (i, e) in events.iter_mut().enumerate() {
        ui.push_id(id.with(("event", i)), |ui| {
            ui.horizontal(|ui| {
                done.take(&ui.add(egui::Slider::new(&mut e.time, 0.0..=1.0).max_decimals(3)).on_hover_text("When: 0 = the motion's start, 1 = its end"));
                done.take(&ui.add(egui::TextEdit::singleline(&mut e.function).desired_width(100.0)).on_hover_text("The name scripts get"));
                if ui.small_button("✖").on_hover_text("Remove this event").clicked() {
                    remove = Some(i);
                }
            });
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.weak("argument");
                egui::ComboBox::from_id_salt("arg_kind").selected_text(argument_kind(&e.argument)).width(60.0).show_ui(ui, |ui| {
                    let choices = [
                        EventArgument::None,
                        EventArgument::Float(0.0),
                        EventArgument::Int(0),
                        EventArgument::String(String::new()),
                    ];
                    for choice in choices {
                        let same = argument_kind(&choice) == argument_kind(&e.argument);
                        if ui.selectable_label(same, argument_kind(&choice)).clicked() && !same {
                            e.argument = choice;
                            done.0 = true;
                        }
                    }
                });
                match &mut e.argument {
                    EventArgument::None => {}
                    EventArgument::Float(x) => {
                        done.take(&ui.add(egui::DragValue::new(x).speed(0.05).max_decimals(3)));
                    }
                    EventArgument::Int(x) => {
                        done.take(&ui.add(egui::DragValue::new(x)));
                    }
                    EventArgument::String(s) => {
                        done.take(&ui.add(egui::TextEdit::singleline(s).desired_width(100.0)));
                    }
                }
            });
        });
    }
    if let Some(i) = remove {
        events.remove(i);
        done.0 = true;
    }
}
