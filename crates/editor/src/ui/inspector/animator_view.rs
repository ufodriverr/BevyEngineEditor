//! The Inspector page of an Animator Controller file (`*.animator.ron`):
//! its parameters, states (the default one marked) and transitions with
//! their conditions, as plain lists, with an Open Animator button for the
//! graph (`ui/animator_window.rs`). The same field UI shows a state or a
//! transition selected in the Animator window, and the window's Parameters
//! panel. Every finished edit is written to the file as one undo step.

use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::animator::{
    AnimatorController, AnimatorLive, AnimatorParameter, AnimatorParams, AnimatorTransition, AnimatorValue, ConditionTest, ControllerState,
    TransitionCondition, TransitionFrom, transition_label,
};

use crate::animator_graph::{GraphItem, GraphNode};
use crate::animator_ops::{ClipContext, check_clip};
use crate::state::Selection;

mod mask;
mod motion;

pub(crate) use mask::mask_editor;

const ERROR: egui::Color32 = egui::Color32::from_rgb(230, 110, 110);
const WARNING: egui::Color32 = egui::Color32::from_rgb(230, 180, 90);
/// Unity's orange for the default state.
const DEFAULT_STATE: egui::Color32 = egui::Color32::from_rgb(230, 140, 50);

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

/// The controller to edit, or why there is none (shown).
fn load(ui: &mut egui::Ui, world: &mut World, rel: &str) -> Option<AnimatorController> {
    let c = crate::animator_ops::current(world, rel);
    if c.is_none() {
        match crate::animator_ops::load_error(world, rel) {
            Some(err) => {
                ui.colored_label(ERROR, format!("Can't read it: {err}"));
                ui.weak("Fix it in the Code tab: it loads again when the file is saved.");
            }
            None => {
                ui.weak("Loading…");
            }
        }
    }
    c
}

/// Hand the edited controller to `animator_ops` when it changed (saved when
/// the edit is finished; a draft until then).
fn commit(world: &mut World, rel: &str, before: &AnimatorController, c: AnimatorController, done: &Done) {
    if c != *before || (done.0 && crate::animator_ops::has_draft(world, rel)) {
        crate::animator_ops::edit(world, rel, c, done.0);
    }
}

/// The controller and its layer `layer` as a controller of its own (what
/// the state and transition pages edit), or why there is none (shown).
fn load_layer(ui: &mut egui::Ui, world: &mut World, rel: &str, layer: usize) -> Option<(AnimatorController, AnimatorController)> {
    let full = load(ui, world, rel)?;
    match full.layer_controller(layer) {
        Some(view) => Some((full, view)),
        None => {
            ui.weak(format!("There is no layer {layer} any more."));
            None
        }
    }
}

/// [`commit`] for an edit of one layer.
fn commit_layer(world: &mut World, rel: &str, layer: usize, before: &AnimatorController, c: AnimatorController, done: &Done) {
    if c != *before || (done.0 && crate::animator_ops::has_draft(world, rel)) {
        crate::animator_ops::edit_layer(world, rel, layer, c, done.0, None);
    }
}

/// Layer `layer` of the Animator the Animator window shows live for `rel`.
fn live_layer(world: &World, rel: &str, layer: usize) -> Option<editor_runtime::animator::LayerLive> {
    let (shown, object) = crate::ui::animator_window::shown(world)?;
    if shown != rel {
        return None;
    }
    world.get::<AnimatorLive>(object?).filter(|l| l.ready).and_then(|l| l.layer(layer).cloned())
}

pub(super) fn controller_editor(ui: &mut egui::Ui, world: &mut World, rel: &str) {
    let Some(mut c) = load(ui, world, rel) else { return };
    let users = crate::animator_ops::users(world, rel);
    let cx = crate::animator_ops::controller_clip_context(world, rel);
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
    if ui.button("Open Animator").on_hover_text("Edit it as a graph in the Animator window (Unity's Animator window)").clicked() {
        crate::ui::animator_window::open(world, rel, None);
    }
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
        ui.weak("Drop the file on a model object (or pick it in an Animator's Controller field) to use it; its model's clips then come first in the clip picker.");
    }

    let before = c.clone();
    let mut done = Done::default();
    fix_all_ui(ui, &mut c, &cx, &mut done);
    ui.add_space(4.0);
    parameters_ui(ui, &mut c, &mut done, None, &mut None);
    ui.add_space(6.0);
    layers_summary(ui, world, rel, &c);
    states_ui(ui, rel, &mut c, &cx, &mut done);
    ui.add_space(6.0);
    transitions_ui(ui, &mut c, &mut done);
    ui.add_space(4.0);
    ui.weak("Any State transitions are checked first, then the current state's, top to bottom; the first whose conditions all hold is taken. A Trigger is used up by the transition that takes it.");
    commit(world, rel, &before, c, &done);
}

fn kind_default(kind: &str) -> AnimatorValue {
    match kind {
        "Int" => AnimatorValue::Int(0),
        "Bool" => AnimatorValue::Bool(false),
        "Trigger" => AnimatorValue::Trigger(false),
        _ => AnimatorValue::Float(0.0),
    }
}

/// The value field of a parameter: its default, or its live value while an
/// Animator runs (`live`: then a change goes to `live_set`, not the file).
fn value_ui(ui: &mut egui::Ui, value: &mut AnimatorValue, live: bool, done: &mut Done) -> bool {
    let hint = if live { "Its value now (set it on the running Animator)" } else { "Its value when the Animator starts" };
    match value {
        AnimatorValue::Float(v) => done.take(&ui.add(egui::DragValue::new(v).speed(0.05).max_decimals(3)).on_hover_text(hint)),
        AnimatorValue::Int(v) => done.take(&ui.add(egui::DragValue::new(v)).on_hover_text(hint)),
        AnimatorValue::Bool(v) => done.take(&ui.checkbox(v, "").on_hover_text(hint)),
        AnimatorValue::Trigger(v) if live => {
            let r = ui.radio(*v, "").on_hover_text("Set the trigger (a transition that tests it uses it up); click again to reset it");
            if r.clicked() {
                *v = !*v;
                return true;
            }
            false
        }
        AnimatorValue::Trigger(_) => false,
    }
}

/// The parameter list. With `live` values (an Animator runs) the value
/// column shows them, and a change is put in `live_set` for the caller to
/// send to that Animator.
fn parameters_ui(
    ui: &mut egui::Ui,
    c: &mut AnimatorController,
    done: &mut Done,
    live: Option<&AnimatorParams>,
    live_set: &mut Option<(String, AnimatorValue)>,
) {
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
    if live.is_some() {
        ui.weak("Live: the values of the running Animator");
    }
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
                match live {
                    Some(values) => {
                        let mut v = values.get(&p.name).filter(|v| v.same_kind(p.default)).unwrap_or(p.default);
                        let mut ignored = Done::default();
                        if value_ui(ui, &mut v, true, &mut ignored) {
                            *live_set = Some((p.name.clone(), v));
                        }
                    }
                    None => {
                        value_ui(ui, &mut p.default, false, done);
                    }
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

/// The clip field id of state `i` of the controller `rel` (the same in the
/// Inspector's list and on the state's own page; the picker hands its pick
/// back by it).
fn motion_id(rel: &str, layer: usize, i: usize, name: &str) -> egui::Id {
    egui::Id::new(("state_motion", rel, layer, i, name))
}

/// The controller's layers over the Base Layer, one line each, with a
/// button that shows the layer in the Animator window (where its states,
/// weight, blending and mask are edited).
fn layers_summary(ui: &mut egui::Ui, world: &mut World, rel: &str, c: &AnimatorController) {
    if c.layers.is_empty() {
        return;
    }
    ui.label(egui::RichText::new("Layers").strong())
        .on_hover_text("Unity's Animator layers: each runs its own states over the Base Layer (below), by its weight, on its mask's bones");
    for (i, l) in c.layers.iter().enumerate() {
        ui.horizontal(|ui| {
            let mask = if l.mask.is_empty() { "all bones".to_string() } else { l.mask.rsplit('/').next().unwrap_or(&l.mask).to_string() };
            ui.label(format!("{} {}", i + 1, l.name));
            ui.weak(format!("{:.2} {:?}, {mask}, {} states", l.weight, l.blending, l.states.len()));
            if ui.small_button("Open").on_hover_text("Show this layer in the Animator window").clicked() {
                crate::ui::animator_window::open_layer(world, rel, None, i + 1);
            }
        });
    }
    ui.add_space(4.0);
    ui.label(egui::RichText::new(format!("{} (below)", editor_runtime::animator::BASE_LAYER)).strong());
}

/// The plain clip names the models using the controller don't have, all
/// turned into references at once (see `animator_ops::check_clip`).
fn fix_all_ui(ui: &mut egui::Ui, c: &mut AnimatorController, cx: &ClipContext, done: &mut Done) {
    let fixes: Vec<(usize, String)> =
        c.states
            .iter()
            .enumerate()
            .filter(|(_, s)| s.blend_tree.is_none())
            .filter_map(|(i, s)| check_clip(&s.clip, &cx.own, &cx.all)?.fix.map(|f| (i, f)))
            .collect();
    if fixes.is_empty() {
        return;
    }
    let n = fixes.len();
    let label = format!("Fix {n} clip name{}", if n == 1 { "" } else { "s" });
    if ui
        .button(label)
        .on_hover_text("Turn the clip names the objects' models don't have into references to the model that has them (a reference plays on any model)")
        .clicked()
    {
        for (i, fix) in fixes {
            c.states[i].clip = fix;
        }
        done.0 = true;
    }
}

/// A state's Motion (the clip field, `ui/clip_field.rs`, or a blend tree),
/// Speed, Loop and its animation events (`live_time`: how far it has played
/// while it runs, for the events' playhead).
#[allow(clippy::too_many_arguments)]
fn state_body(
    ui: &mut egui::Ui,
    s: &mut ControllerState,
    motion_id: egui::Id,
    cx: &ClipContext,
    params: &[(String, AnimatorValue)],
    live_time: Option<f32>,
    done: &mut Done,
) {
    motion::motion_ui(ui, s, motion_id, cx, params, done);
    ui.horizontal(|ui| {
        ui.label("Speed");
        done.take(&ui.add(egui::DragValue::new(&mut s.speed).speed(0.01).max_decimals(2)));
        done.take(&ui.checkbox(&mut s.looped, "Loop").on_hover_text("Repeat the motion; otherwise it holds its last frame"));
    });
    root_motion_ui(ui, &mut s.root_motion, motion_id.with("root_motion"), done);
    motion::events_ui(ui, &mut s.events, motion_id.with("events"), live_time, done);
}

/// Unity's Bake Into Pose options of a state's clips (its blend tree's
/// too): what of the root bone's motion stays in the animation when the
/// object's Animator applies root motion.
fn root_motion_ui(ui: &mut egui::Ui, b: &mut editor_runtime::animator::RootMotionBake, id: egui::Id, done: &mut Done) {
    let title = if b.is_default() { "Root Motion".to_string() } else { "Root Motion (baked parts)".to_string() };
    egui::CollapsingHeader::new(title).id_salt(id).default_open(false).show(ui, |ui| {
        ui.weak(
            "Used when the object's Animator has Apply Root Motion (Base Layer only). A part baked into the pose stays in \
             the animation and does not move the object; the others move the object and the bone stays with it.",
        );
        done.take(
            &ui.checkbox(&mut b.rotation, "Rotation: Bake Into Pose")
                .on_hover_text("Unity's Root Transform Rotation: keep the clip's turn in the pose; the object does not turn"),
        );
        done.take(
            &ui.checkbox(&mut b.position_y, "Position (Y): Bake Into Pose")
                .on_hover_text("Unity's Root Transform Position (Y): keep up and down (a walk's bob, a jump) in the pose; the object stays at its height"),
        );
        done.take(
            &ui.checkbox(&mut b.position_xz, "Position (XZ): Bake Into Pose")
                .on_hover_text("Unity's Root Transform Position (XZ): keep the move along the ground in the pose; the object stays where it is"),
        );
    });
}

fn states_ui(ui: &mut egui::Ui, rel: &str, c: &mut AnimatorController, cx: &ClipContext, done: &mut Done) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("States").strong()).on_hover_text("Each plays one clip of the model; the round button marks the state it starts in");
        if ui.button("+ State").on_hover_text("Add a state (then pick its clip)").clicked() {
            let name = free_name("New State", |n| c.state_index(n).is_some());
            if c.states.is_empty() {
                c.default_state = name.clone();
            }
            // The first clip of the objects' model, by reference (pick another with ☉).
            let clip = cx.own.first().and_then(|m| m.clips.as_ref()?.first().map(|first| crate::animator_ops::clip_ref(&m.path, first)));
            c.states.push(ControllerState { clip: clip.unwrap_or_default(), name, ..default() });
            done.0 = true;
        }
    });
    let mut action = None;
    let mut rename: Option<(String, String)> = None;
    let mut make_default: Option<String> = None;
    let count = c.states.len();
    let params: Vec<(String, AnimatorValue)> = c.parameters.iter().map(|p| (p.name.clone(), p.default)).collect();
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
                let id = motion_id(rel, 0, i, &c.states[i].name);
                state_body(ui, &mut c.states[i], id, cx, &params, None, done);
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

/// A transition's timing (Unity's Settings): Has Exit Time, Exit Time,
/// Transition Duration, Can Transition To Self (Any State only).
fn transition_settings(ui: &mut egui::Ui, t: &mut AnimatorTransition, done: &mut Done) {
    ui.horizontal_wrapped(|ui| {
        let mut has_exit = t.exit_time.is_some();
        if done.take(&ui.checkbox(&mut has_exit, "Has Exit Time").on_hover_text(
            "Wait until the state's clip has played this far (1 = its end; on a looping clip 0.75 = at 75 % of a loop)",
        )) {
            t.exit_time = has_exit.then_some(0.75);
        }
        if let Some(x) = &mut t.exit_time {
            ui.label("Exit Time");
            done.take(&ui.add(egui::DragValue::new(x).speed(0.01).range(0.0..=100.0).max_decimals(2)));
        }
    });
    ui.horizontal(|ui| {
        ui.label("Transition Duration").on_hover_text("Crossfade time in seconds");
        done.take(&ui.add(egui::DragValue::new(&mut t.duration).speed(0.01).range(0.0..=10.0).max_decimals(2).suffix(" s")));
    });
    if t.from == TransitionFrom::AnyState {
        done.take(&ui.checkbox(&mut t.can_transition_to_self, "Can Transition To Self").on_hover_text(
            "Also when that state already plays (it starts over)",
        ));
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
                transition_settings(ui, t, done);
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

// --- The Animator window's pieces --------------------------------------------

/// The Animator window's Parameters panel for the controller `rel`; with
/// `live` (an object whose Animator runs it) the values are that
/// Animator's, and a change is sent to it like a script's `anim_set_*`.
pub(crate) fn parameters_panel(ui: &mut egui::Ui, world: &mut World, rel: &str, live: Option<Entity>) {
    let Some(mut c) = crate::animator_ops::current(world, rel) else { return };
    let values = live.and_then(|e| world.get::<AnimatorLive>(e)).filter(|l| l.ready).map(|l| l.parameters.clone());
    let before = c.clone();
    let mut done = Done::default();
    let mut live_set = None;
    parameters_ui(ui, &mut c, &mut done, values.as_ref(), &mut live_set);
    if let (Some(e), Some((name, value))) = (live.filter(|_| values.is_some()), live_set) {
        crate::animator_ops::set_live_parameter(world, e, &name, value);
    }
    commit(world, rel, &before, c, &done);
}

/// The Inspector for a state selected in the Animator window: its name,
/// Motion, Speed, Loop and its transitions.
pub(crate) fn state_page(ui: &mut egui::Ui, world: &mut World, rel: &str, layer: usize, name: &str) {
    let Some((full, mut c)) = load_layer(ui, world, rel, layer) else { return };
    let Some(i) = c.state_index(name) else {
        ui.weak(format!("There is no state '{name}' any more."));
        return;
    };
    let cx = crate::animator_ops::controller_clip_context(world, rel);
    let before = c.clone();
    let mut done = Done::default();
    let file = rel.rsplit('/').next().unwrap_or(rel);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("State").strong().size(15.0));
        ui.weak(file).on_hover_text(rel);
        if layer > 0 {
            ui.weak(format!("· {}", full.layer_name(layer).unwrap_or("?"))).on_hover_text("Its layer");
        }
    });
    if c.default_state == name {
        ui.colored_label(DEFAULT_STATE, "Layer Default State").on_hover_text("The Animator starts in it");
    } else if ui.button("Set as Layer Default State").on_hover_text("Start in this state").clicked() {
        // (Laid-out nodes stay where they are drawn: the layout centers on the default state.)
        crate::animator_graph::pin_layout(&mut c);
        c.default_state = name.to_string();
        done.0 = true;
    }
    // The name is typed into a buffer and applied when the field is left
    // (each keystroke would rename through other states' names).
    let mut renamed: Option<String> = None;
    ui.horizontal(|ui| {
        ui.label("Name");
        let id = ui.id().with(("animator_state_name", rel, name));
        let mut text = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| name.to_string());
        let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(160.0));
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, text.clone()));
        }
        if r.lost_focus() {
            ui.data_mut(|d| d.remove::<String>(id));
            let text = text.trim().to_string();
            if !text.is_empty() && text != name && c.state_index(&text).is_none() {
                renamed = Some(text);
                done.0 = true;
            }
        }
        if c.state_index(text.trim()).is_some_and(|k| k != i) {
            ui.colored_label(WARNING, "⚠").on_hover_text("Another state has this name");
        }
    });
    let params: Vec<(String, AnimatorValue)> = c.parameters.iter().map(|p| (p.name.clone(), p.default)).collect();
    let live_time = live_layer(world, rel, layer).filter(|l| l.state == name).map(|l| l.state_time);
    state_body(ui, &mut c.states[i], motion_id(rel, layer, i, name), &cx, &params, live_time, &mut done);
    ui.separator();
    ui.label(egui::RichText::new("Transitions").strong()).on_hover_text("Leaving this state, checked top to bottom (after Any State's)");
    let own: Vec<usize> =
        c.transitions.iter().enumerate().filter(|(_, t)| t.from == TransitionFrom::State(name.to_string())).map(|(i, _)| i).collect();
    if own.is_empty() {
        ui.weak("None yet: right-click the state in the Animator window, Make Transition, then click the state to go to.");
    }
    let mut select: Option<GraphItem> = None;
    let mut remove: Option<usize> = None;
    for &ti in &own {
        ui.push_id(("state_transition", ti), |ui| {
            ui.horizontal(|ui| {
                let t = &c.transitions[ti];
                if ui.link(transition_label(t)).on_hover_text("Select it (its settings and conditions)").clicked() {
                    select = Some(GraphItem::Arrow { from: t.from.clone(), to: t.to.clone() });
                }
                if !t.conditions.is_empty() {
                    ui.weak(format!("{} condition{}", t.conditions.len(), if t.conditions.len() == 1 { "" } else { "s" }));
                }
                if ui.small_button("✖").on_hover_text("Delete this transition").clicked() {
                    remove = Some(ti);
                }
            });
        });
    }
    if let Some(ti) = remove {
        c.transitions.remove(ti);
        done.0 = true;
    }
    if let Some(new) = renamed {
        let old = c.states[i].name.clone();
        c.rename_state(&old, &new);
        crate::ui::animator_window::state_renamed(world, &old, &new);
    }
    commit_layer(world, rel, layer, &before, c, &done);
    if let Some(item) = select {
        crate::ui::animator_window::select(world, item);
    }
}

/// The Inspector for an arrow selected in the Animator window: each of its
/// transitions (usually one) with its settings and conditions.
pub(crate) fn arrow_page(ui: &mut egui::Ui, world: &mut World, rel: &str, layer: usize, from: &TransitionFrom, to: &str) {
    let Some((_, mut c)) = load_layer(ui, world, rel, layer) else { return };
    let indices: Vec<usize> = c.transitions.iter().enumerate().filter(|(_, t)| t.from == *from && t.to == to).map(|(i, _)| i).collect();
    let label = format!("{} -> {to}", from_label(from));
    if indices.is_empty() {
        ui.weak(format!("There is no transition {label} any more."));
        return;
    }
    let params: Vec<(String, AnimatorValue)> = c.parameters.iter().map(|p| (p.name.clone(), p.default)).collect();
    let before = c.clone();
    let mut done = Done::default();
    ui.label(egui::RichText::new(format!("Transition  {label}")).strong().size(15.0));
    ui.horizontal(|ui| {
        ui.label("From");
        ui.strong(from_label(from));
        ui.label("To");
        ui.strong(to);
    });
    if indices.len() > 1 {
        ui.weak(format!("{} transitions: the first whose conditions all hold is taken.", indices.len()));
    }
    let mut remove = None;
    for (k, &ti) in indices.iter().enumerate() {
        ui.push_id(("arrow_transition", ti), |ui| {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    if indices.len() > 1 {
                        ui.strong(format!("Transition {}", k + 1));
                    }
                    if ui.small_button("✖").on_hover_text("Delete this transition").clicked() {
                        remove = Some(ti);
                    }
                });
                let t = &mut c.transitions[ti];
                transition_settings(ui, t, &mut done);
                ui.label("Conditions").on_hover_text("All must hold; none: only the exit time decides");
                conditions_ui(ui, t, &params, &mut done);
            });
        });
    }
    if let Some(ti) = remove {
        c.transitions.remove(ti);
        done.0 = true;
    }
    commit_layer(world, rel, layer, &before, c, &done);
}

/// The Inspector for Entry, Any State or Exit selected in the Animator window.
pub(crate) fn special_node_page(ui: &mut egui::Ui, node: &GraphNode) {
    ui.label(egui::RichText::new(node.label()).strong().size(15.0));
    ui.weak(match node {
        GraphNode::Entry => "Where the Animator starts: it goes to the Layer Default State (orange). Right-click a state: Set as Layer Default State.",
        GraphNode::AnyState => "Its transitions are checked first, whatever state plays. Right-click it: Make Transition.",
        GraphNode::Exit => "Leaves the state machine (used by sub-state machines in Unity; nothing goes here yet).",
        GraphNode::State(_) => "",
    });
}
