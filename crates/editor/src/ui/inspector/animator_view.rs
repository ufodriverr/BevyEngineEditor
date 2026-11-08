//! The Inspector page of an Animator Controller file (`*.animator.ron`):
//! its parameters, states (the default one marked) and transitions with
//! their conditions, as plain lists (Unity's Animator window, without the
//! graph). Every finished edit is written to the file as one undo step.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::animator::{
    AnimatorController, AnimatorLive, AnimatorParameter, AnimatorTransition, AnimatorValue, ConditionTest, ControllerState,
    TransitionCondition, TransitionFrom,
};

use crate::state::Selection;

const ERROR: egui::Color32 = egui::Color32::from_rgb(230, 110, 110);
const WARNING: egui::Color32 = egui::Color32::from_rgb(230, 180, 90);

/// A finished edit: a drag let go, a text field left (or Enter), a click.
fn finished(r: &egui::Response) -> bool {
    r.drag_stopped() || r.lost_focus() || (r.changed() && !r.dragged() && !r.has_focus())
}

/// Whether an edit made this frame is finished (then it is saved).
#[derive(Default)]
struct Done(bool);

impl Done {
    fn take(&mut self, r: &egui::Response) -> bool {
        self.0 |= finished(r);
        r.changed()
    }
}

/// Move up / down / remove, for a list row.
enum RowAction {
    Up(usize),
    Down(usize),
    Remove(usize),
}

fn apply_row_action<T>(list: &mut Vec<T>, action: Option<RowAction>, done: &mut Done) {
    match action {
        Some(RowAction::Up(i)) if i > 0 && i < list.len() => list.swap(i, i - 1),
        Some(RowAction::Down(i)) if i + 1 < list.len() => list.swap(i, i + 1),
        Some(RowAction::Remove(i)) if i < list.len() => {
            list.remove(i);
        }
        _ => return,
    }
    done.0 = true;
}

/// The ☰ menu of a row.
fn row_menu(ui: &mut egui::Ui, i: usize, count: usize, what: &str, action: &mut Option<RowAction>) {
    ui.menu_button("☰", |ui| {
        if ui.add_enabled(i > 0, egui::Button::new("Move Up")).clicked() {
            *action = Some(RowAction::Up(i));
            ui.close();
        }
        if ui.add_enabled(i + 1 < count, egui::Button::new("Move Down")).clicked() {
            *action = Some(RowAction::Down(i));
            ui.close();
        }
        if ui.button("Remove").clicked() {
            *action = Some(RowAction::Remove(i));
            ui.close();
        }
    })
    .response
    .on_hover_text(format!("Move or remove this {what}"));
}

/// A name that is not taken yet: `base`, else `base 2`, `base 3`…
fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} {n}")).find(|n| !taken(n.as_str())).unwrap_or_default()
}

pub(super) fn controller_editor(ui: &mut egui::Ui, world: &mut World, rel: &str) {
    let Some(mut c) = crate::animator_ops::current(world, rel) else {
        match crate::animator_ops::load_error(world, rel) {
            Some(err) => {
                ui.colored_label(ERROR, format!("Can't read it: {err}"));
                ui.weak("Fix it in the Code tab: it loads again when the file is saved.");
            }
            None => {
                ui.weak("Loading…");
            }
        }
        return;
    };
    let users = crate::animator_ops::users(world, rel);
    let clips = crate::animator_ops::model_clips(world, rel);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("▶ Animator Controller").strong())
            .on_hover_text("Unity's Animator Controller: an Animator component on a model object plays it");
        if !users.is_empty()
            && ui
                .small_button(format!("{} user{}", users.len(), if users.len() == 1 { "" } else { "s" }))
                .on_hover_text("Select every object whose Animator uses this controller")
                .clicked()
        {
            world.resource_mut::<Selection>().entities = users.clone();
        }
    });
    // While playing: what each user's Animator does now.
    for &e in &users {
        if let Some(live) = world.get::<AnimatorLive>(e).filter(|l| l.ready) {
            let fading = if live.crossfading { ", blending in" } else { "" };
            ui.weak(format!("{}: {} ({:.2}{fading})", crate::ops::entity_label(world, e), live.state, live.state_time));
        }
    }
    for p in c.problems() {
        ui.colored_label(WARNING, format!("⚠ {p}"));
    }
    if users.is_empty() {
        ui.weak("Drop the file on a model object (or pick it in an Animator's Controller field) to use it; its clip names then show in the lists.");
    }

    let before = c.clone();
    let mut done = Done::default();
    ui.add_space(4.0);
    parameters_ui(ui, &mut c, &mut done);
    ui.add_space(6.0);
    states_ui(ui, &mut c, &clips, &mut done);
    ui.add_space(6.0);
    transitions_ui(ui, &mut c, &mut done);
    ui.add_space(4.0);
    ui.weak("Any State transitions are checked first, then the current state's, top to bottom; the first whose conditions all hold is taken. A Trigger is used up by the transition that takes it.");

    let changed = c != before;
    if changed || (done.0 && crate::animator_ops::has_draft(world, rel)) {
        crate::animator_ops::edit(world, rel, c, done.0);
    }
}

fn kind_default(kind: &str) -> AnimatorValue {
    match kind {
        "Int" => AnimatorValue::Int(0),
        "Bool" => AnimatorValue::Bool(false),
        "Trigger" => AnimatorValue::Trigger(false),
        _ => AnimatorValue::Float(0.0),
    }
}

fn parameters_ui(ui: &mut egui::Ui, c: &mut AnimatorController, done: &mut Done) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Parameters").strong())
            .on_hover_text("Values scripts set (anim_set_float, anim_set_bool, anim_trigger) and transitions test");
        ui.menu_button("+", |ui| {
            for kind in ["Float", "Int", "Bool", "Trigger"] {
                if ui.button(kind).clicked() {
                    let name = free_name(&format!("New {kind}"), |n| c.parameter(n).is_some());
                    c.parameters.push(AnimatorParameter { name, default: kind_default(kind) });
                    done.0 = true;
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("Add a parameter");
    });
    let mut action = None;
    let mut rename: Option<(String, String)> = None;
    let count = c.parameters.len();
    for i in 0..count {
        ui.push_id(("anim_param", i), |ui| {
            ui.horizontal(|ui| {
                let p = &mut c.parameters[i];
                let mut name = p.name.clone();
                if done.take(&ui.add(egui::TextEdit::singleline(&mut name).desired_width(110.0))) {
                    rename = Some((p.name.clone(), name));
                }
                ui.weak(p.default.kind_name());
                match &mut p.default {
                    AnimatorValue::Float(v) => {
                        done.take(&ui.add(egui::DragValue::new(v).speed(0.05)).on_hover_text("Its value when the Animator starts"));
                    }
                    AnimatorValue::Int(v) => {
                        done.take(&ui.add(egui::DragValue::new(v)).on_hover_text("Its value when the Animator starts"));
                    }
                    AnimatorValue::Bool(v) => {
                        done.take(&ui.checkbox(v, "").on_hover_text("Its value when the Animator starts"));
                    }
                    AnimatorValue::Trigger(_) => {}
                }
                row_menu(ui, i, count, "parameter", &mut action);
            });
        });
    }
    if let Some((old, new)) = rename {
        c.rename_parameter(&old, &new);
    }
    apply_row_action(&mut c.parameters, action, done);
}

fn states_ui(ui: &mut egui::Ui, c: &mut AnimatorController, clips: &[String], done: &mut Done) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("States").strong()).on_hover_text("Each plays one clip of the model; the round button marks the state it starts in");
        if ui.button("+ State").on_hover_text("Add a state (then pick its clip)").clicked() {
            let name = free_name("New State", |n| c.state_index(n).is_some());
            if c.states.is_empty() {
                c.default_state = name.clone();
            }
            c.states.push(ControllerState { clip: clips.first().cloned().unwrap_or_default(), name, ..default() });
            done.0 = true;
        }
    });
    let mut action = None;
    let mut rename: Option<(String, String)> = None;
    let mut make_default: Option<String> = None;
    let count = c.states.len();
    for i in 0..count {
        let is_default = c.states[i].name == c.default_state;
        ui.push_id(("anim_state", i), |ui| {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    let s = &mut c.states[i];
                    if ui.radio(is_default, "").on_hover_text("Start in this state (Unity's default state)").clicked() && !is_default {
                        make_default = Some(s.name.clone());
                    }
                    let mut name = s.name.clone();
                    if done.take(&ui.add(egui::TextEdit::singleline(&mut name).desired_width(120.0))) {
                        rename = Some((s.name.clone(), name));
                    }
                    row_menu(ui, i, count, "state", &mut action);
                });
                ui.horizontal(|ui| {
                    let s = &mut c.states[i];
                    ui.label("Clip").on_hover_text("The model's clip: its name, or its number in the file (0, 1…)");
                    done.take(&ui.add(egui::TextEdit::singleline(&mut s.clip).desired_width(100.0)));
                    if !clips.is_empty() {
                        ui.menu_button("⏷", |ui| {
                            for clip in clips {
                                if ui.selectable_label(*clip == s.clip, clip.as_str()).clicked() {
                                    s.clip = clip.clone();
                                    done.0 = true;
                                    ui.close();
                                }
                            }
                        })
                        .response
                        .on_hover_text("The clips of the models that use this controller");
                        let known = clips.iter().any(|c| c.eq_ignore_ascii_case(s.clip.trim())) || s.clip.trim().parse::<usize>().is_ok();
                        if !known {
                            ui.colored_label(WARNING, "⚠").on_hover_text(format!("The models have no clip '{}'", s.clip));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let s = &mut c.states[i];
                    ui.label("Speed");
                    done.take(&ui.add(egui::DragValue::new(&mut s.speed).speed(0.01).max_decimals(2)));
                    done.take(&ui.checkbox(&mut s.looped, "Loop").on_hover_text("Repeat the clip; otherwise it holds its last frame"));
                });
            });
        });
    }
    if let Some(name) = make_default {
        c.default_state = name;
        done.0 = true;
    }
    if let Some((old, new)) = rename {
        c.rename_state(&old, &new);
    }
    apply_row_action(&mut c.states, action, done);
}

fn from_label(from: &TransitionFrom) -> &str {
    match from {
        TransitionFrom::AnyState => "Any State",
        TransitionFrom::State(s) => s.as_str(),
    }
}

fn transitions_ui(ui: &mut egui::Ui, c: &mut AnimatorController, done: &mut Done) {
    let state_names: Vec<String> = c.states.iter().map(|s| s.name.clone()).collect();
    let params: Vec<(String, AnimatorValue)> = c.parameters.iter().map(|p| (p.name.clone(), p.default)).collect();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Transitions").strong())
            .on_hover_text("From a state (or Any State) to a state, when all its conditions hold");
        if ui.button("+ Transition").on_hover_text("Add a transition between the first two states").clicked() {
            let from = state_names.first().cloned().map_or(TransitionFrom::AnyState, TransitionFrom::State);
            let to = state_names.get(1).or(state_names.first()).cloned().unwrap_or_default();
            let conditions = params
                .first()
                .map(|(name, kind)| vec![TransitionCondition { parameter: name.clone(), test: ConditionTest::choices(*kind)[0] }])
                .unwrap_or_default();
            c.transitions.push(AnimatorTransition { from, to, conditions, ..default() });
            done.0 = true;
        }
    });
    let mut action = None;
    let count = c.transitions.len();
    for i in 0..count {
        ui.push_id(("anim_transition", i), |ui| {
            ui.group(|ui| {
                let t = &mut c.transitions[i];
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("from").selected_text(from_label(&t.from)).width(100.0).show_ui(ui, |ui| {
                        done.take(&ui.selectable_value(&mut t.from, TransitionFrom::AnyState, "Any State"));
                        for s in &state_names {
                            done.take(&ui.selectable_value(&mut t.from, TransitionFrom::State(s.clone()), s.as_str()));
                        }
                    });
                    ui.label("➡");
                    egui::ComboBox::from_id_salt("to").selected_text(t.to.as_str()).width(100.0).show_ui(ui, |ui| {
                        for s in &state_names {
                            done.take(&ui.selectable_value(&mut t.to, s.clone(), s.as_str()));
                        }
                    });
                    row_menu(ui, i, count, "transition", &mut action);
                });
                ui.horizontal(|ui| {
                    ui.label("Fade").on_hover_text("Crossfade time in seconds (Unity's Transition Duration)");
                    done.take(&ui.add(egui::DragValue::new(&mut t.duration).speed(0.01).range(0.0..=10.0).max_decimals(2).suffix(" s")));
                    let mut has_exit = t.exit_time.is_some();
                    if done.take(&ui.checkbox(&mut has_exit, "Exit time").on_hover_text(
                        "Wait until the state's clip has played this far (1 = its end; on a looping clip 0.75 = at 75 % of a loop)",
                    )) {
                        t.exit_time = has_exit.then_some(1.0);
                    }
                    if let Some(x) = &mut t.exit_time {
                        done.take(&ui.add(egui::DragValue::new(x).speed(0.01).range(0.0..=100.0).max_decimals(2)));
                    }
                });
                if t.from == TransitionFrom::AnyState {
                    done.take(&ui.checkbox(&mut t.can_transition_to_self, "Can restart its state").on_hover_text(
                        "Unity's Can Transition To Self: also when that state already plays (it starts over)",
                    ));
                }
                conditions_ui(ui, t, &params, done);
            });
        });
    }
    apply_row_action(&mut c.transitions, action, done);
}

fn conditions_ui(ui: &mut egui::Ui, t: &mut AnimatorTransition, params: &[(String, AnimatorValue)], done: &mut Done) {
    let mut remove = None;
    for (ci, cond) in t.conditions.iter_mut().enumerate() {
        ui.push_id(("cond", ci), |ui| {
            ui.horizontal(|ui| {
                ui.weak(if ci == 0 { "if" } else { "and" });
                egui::ComboBox::from_id_salt("param").selected_text(cond.parameter.as_str()).width(90.0).show_ui(ui, |ui| {
                    for (name, kind) in params {
                        if ui.selectable_label(cond.parameter == *name, name.as_str()).clicked() {
                            cond.parameter = name.clone();
                            if !cond.test.fits(*kind) {
                                cond.test = ConditionTest::choices(*kind)[0];
                            }
                            done.0 = true;
                        }
                    }
                });
                let kind = params.iter().find(|(n, _)| *n == cond.parameter).map(|(_, k)| *k);
                let choices = kind.map(ConditionTest::choices).unwrap_or(&[]);
                egui::ComboBox::from_id_salt("test").selected_text(cond.test.label()).width(60.0).show_ui(ui, |ui| {
                    for choice in choices {
                        let same = std::mem::discriminant(choice) == std::mem::discriminant(&cond.test);
                        if ui.selectable_label(same, choice.label()).clicked() && !same {
                            cond.test = choice.with_threshold(cond.test.threshold().unwrap_or(0.0));
                            done.0 = true;
                        }
                    }
                });
                if let Some(mut x) = cond.test.threshold() {
                    let speed = if matches!(kind, Some(AnimatorValue::Int(_))) { 1.0 } else { 0.05 };
                    if done.take(&ui.add(egui::DragValue::new(&mut x).speed(speed).max_decimals(3))) {
                        cond.test = cond.test.with_threshold(x);
                    }
                }
                if ui.small_button("✖").on_hover_text("Remove this condition").clicked() {
                    remove = Some(ci);
                }
            });
        });
    }
    if let Some(ci) = remove {
        t.conditions.remove(ci);
        done.0 = true;
    }
    if ui.small_button("+ Condition").on_hover_text("Another parameter test (all must hold)").clicked() {
        let cond = match params.first() {
            Some((name, kind)) => TransitionCondition { parameter: name.clone(), test: ConditionTest::choices(*kind)[0] },
            None => TransitionCondition { parameter: String::new(), test: ConditionTest::IsTrue },
        };
        t.conditions.push(cond);
        done.0 = true;
    }
}
