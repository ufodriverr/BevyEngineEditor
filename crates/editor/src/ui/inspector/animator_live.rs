//! The Animator's live card (`AnimatorLive`) as tables, like Unity's
//! Animator window while playing: the parameters (name, type, value; editable
//! while it runs, sent like a script's set), then per layer its weight,
//! state, normalized time, the crossfade (from which state, how far) and
//! the current state's clips with their blend weights as bars; root motion
//! last.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::animator::{AnimatorLive, AnimatorValue};

/// A weight as a small bar with its value.
fn bar(ui: &mut egui::Ui, weight: f32, text: String, width: f32) -> egui::Response {
    ui.add(egui::ProgressBar::new(weight.clamp(0.0, 1.0)).desired_width(width).text(text))
}

/// Draw the card. Parameter edits go to the running Animator.
pub(super) fn live_card(ui: &mut egui::Ui, world: &mut World, e: Entity) {
    let Some(live) = world.get::<AnimatorLive>(e).cloned() else { return };
    if !live.ready {
        ui.weak("Not running: Play, or turn on the Animator's Preview.");
        return;
    }
    // Parameters (Unity's Parameters tab).
    let mut sets: Vec<(String, AnimatorValue)> = Vec::new();
    ui.label(egui::RichText::new("Parameters").strong());
    if live.parameters.values.is_empty() {
        ui.weak("None.");
    }
    egui::Grid::new(("animator_live_parameters", e)).num_columns(3).striped(true).spacing([12.0, 2.0]).show(ui, |ui| {
        for v in &live.parameters.values {
            ui.label(v.name.as_str());
            ui.weak(v.value.kind_name());
            let mut value = v.value;
            let changed = match &mut value {
                AnimatorValue::Float(x) => ui.add(egui::DragValue::new(x).speed(0.01).max_decimals(3)).changed(),
                AnimatorValue::Int(x) => ui.add(egui::DragValue::new(x)).changed(),
                AnimatorValue::Bool(b) => ui.checkbox(b, "").changed(),
                AnimatorValue::Trigger(b) => {
                    let set = *b;
                    let r = ui.add_enabled(!set, egui::Button::new(if set { "set" } else { "Trigger" }).small());
                    let clicked = r.on_hover_text("Set the trigger: a transition that tests it uses it up").clicked();
                    if clicked {
                        *b = true;
                    }
                    clicked
                }
            };
            if changed {
                sets.push((v.name.clone(), value));
            }
            ui.end_row();
        }
    });
    for (name, value) in sets {
        crate::animator_ops::set_live_parameter(world, e, &name, value);
    }
    // Layers.
    ui.add_space(4.0);
    ui.label(egui::RichText::new("Layers").strong());
    egui::Grid::new(("animator_live_layers", e)).num_columns(5).striped(true).spacing([12.0, 2.0]).show(ui, |ui| {
        ui.weak("Layer");
        ui.weak("Weight");
        ui.weak("State");
        ui.weak("Time").on_hover_text("Normalized time: 1 = one pass of the motion (2.5 = halfway through the third loop)");
        ui.weak("Transition");
        ui.end_row();
        for l in &live.layers {
            ui.label(l.name.as_str());
            bar(ui, l.weight, format!("{:.2}", l.weight), 56.0);
            ui.label(egui::RichText::new(l.state.as_str()).strong());
            ui.label(format!("{:.2}", l.state_time));
            if l.crossfading {
                let from = if l.from_state.is_empty() { "?" } else { l.from_state.as_str() };
                bar(ui, l.transition_progress, format!("{from} -> {}", l.state), 150.0)
                    .on_hover_text(format!("Crossfading from {from} into {}: {:.0}% done", l.state, l.transition_progress * 100.0));
            } else {
                ui.weak("-");
            }
            ui.end_row();
        }
    });
    // Blend trees: the current state's clips and their weights.
    for l in live.layers.iter().filter(|l| l.blend.len() > 1) {
        ui.add_space(2.0);
        ui.weak(format!("{} · {}: blend", l.name, l.state));
        egui::Grid::new(("animator_live_blend", e, l.name.as_str())).num_columns(2).spacing([12.0, 1.0]).show(ui, |ui| {
            for b in &l.blend {
                ui.label(crate::animator_ops::clip_label(&b.clip)).on_hover_text(b.clip.as_str());
                bar(ui, b.weight, format!("{:.2}", b.weight), 120.0);
                ui.end_row();
            }
        });
    }
    // Root motion.
    let rm = &live.root_motion;
    if !rm.bone.is_empty() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Root motion").strong());
            ui.label(editor_runtime::ik::bones::bone_name(&rm.bone)).on_hover_text(rm.bone.as_str());
            let v = rm.velocity;
            ui.weak(format!("({:.2}, {:.2}, {:.2}) per s · turn {:.1}° per s", v.x, v.y, v.z, rm.angular_speed_degrees));
        });
    } else if !rm.problem.is_empty() {
        ui.colored_label(egui::Color32::from_rgb(230, 180, 90), format!("No root motion: {}", rm.problem));
    }
}
