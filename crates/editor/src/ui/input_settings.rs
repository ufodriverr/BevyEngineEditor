//! Project Settings ▸ Input: the project's input actions, like Unity's Input
//! Actions editor. Each action has a name, a type and bindings; a key is set
//! by clicking it and pressing the new key (Listen), a gamepad button the
//! same way or from its list. While playing, each action shows its live
//! value (an input debugger). Interactions (Press, Hold, Tap, Slow Tap,
//! Multi Tap) go on an action (its Interactions list) or on one binding
//! (the binding's ☰ menu), with their parameters, like Unity's.

use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::prelude::*;
use bevy_egui::egui;
use editor_runtime::SimulationState;
use editor_runtime::input_actions::{
    ActionKind, Binding, InputAction, InputActions, InputDirection, InputInteraction, InputSettings, InteractionKind, PressBehavior, Stick,
};

/// The control a Listen fills: a key of an action's binding (a composite's
/// part), or a gamepad button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    action: usize,
    binding: usize,
    part: Part,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Key,
    Up,
    Down,
    Left,
    Right,
    Negative,
    Positive,
    PadButton,
}

#[derive(Default)]
pub struct InputPage {
    /// The control waiting for the next key or button pressed.
    listening: Option<Slot>,
}

const PAD_AXES: [GamepadAxis; 6] = [
    GamepadAxis::LeftStickX,
    GamepadAxis::LeftStickY,
    GamepadAxis::LeftZ,
    GamepadAxis::RightStickX,
    GamepadAxis::RightStickY,
    GamepadAxis::RightZ,
];
const MOUSE_BUTTONS: [MouseButton; 5] = [MouseButton::Left, MouseButton::Right, MouseButton::Middle, MouseButton::Back, MouseButton::Forward];
const KINDS: [ActionKind; 3] = [ActionKind::Button, ActionKind::Axis, ActionKind::Vector2];

fn kind_label(k: ActionKind) -> &'static str {
    match k {
        ActionKind::Button => "Button",
        ActionKind::Axis => "Axis",
        ActionKind::Vector2 => "Vector 2",
    }
}

/// A key as Unity shows it: "W", "1", "Space", "Left Shift".
fn key_label(k: KeyCode) -> String {
    let raw = format!("{k:?}");
    if let Some(rest) = raw.strip_prefix("Key").or_else(|| raw.strip_prefix("Digit")) {
        return rest.to_string();
    }
    for (suffix, side) in [("Left", "Left "), ("Right", "Right ")] {
        if let Some(base) = raw.strip_suffix(suffix)
            && !base.is_empty()
            && !raw.starts_with("Arrow")
        {
            return format!("{side}{base}");
        }
    }
    raw.strip_prefix("Arrow").map_or(raw.clone(), |d| format!("{d} Arrow"))
}

/// What "+ Binding" offers for an action of `kind`, most usual first.
fn new_bindings(kind: ActionKind) -> Vec<(&'static str, Binding)> {
    let wasd = Binding::Composite2d { up: KeyCode::KeyW, down: KeyCode::KeyS, left: KeyCode::KeyA, right: KeyCode::KeyD };
    match kind {
        ActionKind::Button => vec![
            ("Key", Binding::Key(KeyCode::Space)),
            ("Mouse Button", Binding::MouseButton(MouseButton::Left)),
            ("Mouse Wheel Up", Binding::MouseWheel(InputDirection::Up)),
            ("Mouse Wheel Down", Binding::MouseWheel(InputDirection::Down)),
            ("Gamepad Button", Binding::GamepadButton(GamepadButton::South)),
        ],
        ActionKind::Axis => vec![
            ("Keys: Negative / Positive", Binding::Axis1d { negative: KeyCode::KeyA, positive: KeyCode::KeyD }),
            ("Gamepad Axis", Binding::GamepadAxis(GamepadAxis::LeftStickX)),
            ("Mouse Scroll", Binding::MouseScroll),
        ],
        ActionKind::Vector2 => vec![
            ("Keys: Up / Down / Left / Right", wasd),
            ("Gamepad Stick", Binding::GamepadStick(Stick::Left)),
            ("Mouse Delta", Binding::MouseDelta),
            ("Mouse Scroll", Binding::MouseScroll),
        ],
    }
}

/// The key in a binding's `part`.
fn key_mut(b: &mut Binding, part: Part) -> Option<&mut KeyCode> {
    match (b, part) {
        (Binding::Key(k), Part::Key) => Some(k),
        (Binding::Axis1d { negative, .. }, Part::Negative) => Some(negative),
        (Binding::Axis1d { positive, .. }, Part::Positive) => Some(positive),
        (Binding::Composite2d { up, .. }, Part::Up) => Some(up),
        (Binding::Composite2d { down, .. }, Part::Down) => Some(down),
        (Binding::Composite2d { left, .. }, Part::Left) => Some(left),
        (Binding::Composite2d { right, .. }, Part::Right) => Some(right),
        _ => None,
    }
}

/// What the person pressed for the control being listened to.
fn take_listen(world: &mut World, slot: Slot) -> Option<Binding> {
    if slot.part == Part::PadButton {
        let mut pads = world.query::<&Gamepad>();
        return pads
            .iter(world)
            .find_map(|p| GamepadButton::all().into_iter().find(|b| p.just_pressed(*b)))
            .map(Binding::GamepadButton);
    }
    let key = world.get_resource::<crate::camera::EditorInput>()?.keys.get_just_pressed().next().copied()?;
    Some(Binding::Key(key))
}

/// The Input page. Returns whether an edit finished this frame.
pub(super) fn input_ui(ui: &mut egui::Ui, world: &mut World, page: &mut InputPage, c: &mut InputSettings) -> bool {
    let mut done = false;

    // A Listen in progress: the next key (or gamepad button) pressed.
    if let Some(slot) = page.listening {
        if let Some(got) = take_listen(world, slot)
            && let Some(b) = c.actions.get_mut(slot.action).and_then(|a| a.bindings.get_mut(slot.binding))
        {
            match (got, slot.part) {
                (Binding::GamepadButton(p), Part::PadButton) => *b = Binding::GamepadButton(p),
                (Binding::Key(k), part) => {
                    if let Some(key) = key_mut(b, part) {
                        *key = k;
                    }
                }
                _ => {}
            }
            page.listening = None;
            done = true;
        }
        if c.actions.get(slot.action).and_then(|a| a.bindings.get(slot.binding)).is_none() {
            page.listening = None;
        }
    }
    if let Some(_slot) = page.listening {
        // Hold the keyboard so the editor's own keys (W, F, Space…) don't act.
        let id = ui.id().with("input_listen_focus");
        ui.interact(egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::ZERO), id, egui::Sense::focusable_noninteractive());
        ui.memory_mut(|m| {
            m.request_focus(id);
            m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true });
        });
    }

    let playing = world.get_resource::<State<SimulationState>>().is_some_and(|s| *s.get() != SimulationState::Editing);
    let live = if playing { world.get_resource::<InputActions>() } else { None };

    ui.horizontal(|ui| {
        ui.label("Dead Zone").on_hover_text("Stick and axis values closer to 0 than this count as 0 (the rest is rescaled)");
        done |= super::project_settings_tab::finished(&ui.add(egui::Slider::new(&mut c.dead_zone, 0.0..=0.9).max_decimals(2)));
    });
    ui.add_space(4.0);

    let mut remove_action = None;
    let mut move_action = None;
    let count = c.actions.len();
    for (ai, action) in c.actions.iter_mut().enumerate() {
        let id = ui.id().with(("input_action", ai));
        let header = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
        header
            .show_header(ui, |ui| {
                // Fits the dock: the type, a live value while playing and the menu beside it.
                let name_width = (ui.available_width() - if live.is_some() { 190.0 } else { 120.0 }).clamp(60.0, 180.0);
                let name = ui.add(egui::TextEdit::singleline(&mut action.name).desired_width(name_width));
                done |= super::project_settings_tab::finished(&name);
                egui::ComboBox::from_id_salt(("input_kind", ai)).selected_text(kind_label(action.kind)).width(80.0).show_ui(ui, |ui| {
                    for k in KINDS {
                        if ui.selectable_value(&mut action.kind, k, kind_label(k)).clicked() {
                            done = true;
                        }
                    }
                });
                if let Some(state) = live.and_then(|l| l.get(&action.name)) {
                    let text = match action.kind {
                        ActionKind::Button => if state.pressed { "⏺ pressed".to_string() } else { "○".to_string() },
                        ActionKind::Axis => format!("{:+.2}", state.value.x),
                        ActionKind::Vector2 => format!("({:+.2}, {:+.2})", state.value.x, state.value.y),
                    };
                    let color = if state.pressed { egui::Color32::from_rgb(110, 200, 120) } else { ui.visuals().weak_text_color() };
                    ui.colored_label(color, text).on_hover_text("Its value now (while playing)");
                }
                ui.menu_button("☰", |ui| {
                    if ui.add_enabled(ai > 0, egui::Button::new("Move Up")).clicked() {
                        move_action = Some((ai, ai - 1));
                        ui.close();
                    }
                    if ui.add_enabled(ai + 1 < count, egui::Button::new("Move Down")).clicked() {
                        move_action = Some((ai, ai + 1));
                        ui.close();
                    }
                    if ui.button("Remove").clicked() {
                        remove_action = Some(ai);
                        ui.close();
                    }
                })
                .response
                .on_hover_text("Move or remove this action");
            })
            .body(|ui| {
                done |= bindings_ui(ui, ai, action, &mut page.listening);
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label("Interactions").on_hover_text(
                        "Unity's Interactions: they decide when the action is started, performed and canceled \
                         (action_performed in scripts). They read every binding without interactions of its own.",
                    );
                    if action.interactions.is_empty() {
                        ui.weak("Default: performed when pressed");
                    }
                });
                let list_id = ui.id().with(("input_interactions", ai));
                done |= interactions_ui(ui, list_id, &mut action.interactions);
                ui.menu_button("+ Interaction", |ui| {
                    if let Some(i) = interaction_picker(ui) {
                        action.interactions.push(i);
                        done = true;
                    }
                });
            });
    }
    if let Some(i) = remove_action {
        c.actions.remove(i);
        page.listening = None;
        done = true;
    }
    if let Some((a, b)) = move_action {
        c.actions.swap(a, b);
        page.listening = None;
        done = true;
    }

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui.button("+ Action").on_hover_text("A new Button action (rename it, then add bindings)").clicked() {
            let mut n = c.actions.len() + 1;
            while c.actions.iter().any(|a| a.name == format!("Action {n}")) {
                n += 1;
            }
            c.actions.push(InputAction::new(&format!("Action {n}"), ActionKind::Button, []));
            done = true;
        }
        if ui.button("Reset to Defaults").on_hover_text("Unity's default actions: Move, Look, Attack, Jump, Interact, Crouch, Sprint, Previous, Next").clicked() {
            *c = InputSettings::default();
            page.listening = None;
            done = true;
        }
    });
    ui.weak("Scripts read them by name: action_pressed(\"Jump\"), action_vector(\"Move\"); game code: Res<InputActions>.");
    done
}

/// One action's bindings. Returns whether an edit finished.
fn bindings_ui(ui: &mut egui::Ui, ai: usize, action: &mut InputAction, listening: &mut Option<Slot>) -> bool {
    let mut done = false;
    let mut remove = None;
    // Each binding's own interactions, edited here and written back below.
    let mut own: Vec<Vec<InputInteraction>> = (0..action.bindings.len()).map(|i| action.own_interactions(i).to_vec()).collect();
    let mut own_changed = false;
    for (bi, b) in action.bindings.iter_mut().enumerate() {
        ui.horizontal_wrapped(|ui| {
            let key = |ui: &mut egui::Ui, part: Part, k: KeyCode, listening: &mut Option<Slot>| {
                let slot = Slot { action: ai, binding: bi, part };
                let on = *listening == Some(slot);
                let text = if on { "Press a key…".to_string() } else { key_label(k) };
                let r = ui.add(egui::Button::new(text).selected(on).min_size(egui::vec2(40.0, 0.0)));
                if r.on_hover_text(if on { "Press the new key (click again to cancel)" } else { "Click, then press the new key" }).clicked() {
                    *listening = if on { None } else { Some(slot) };
                }
            };
            match b {
                Binding::Key(k) => {
                    ui.label("Key");
                    key(ui, Part::Key, *k, listening);
                }
                Binding::Axis1d { negative, positive } => {
                    ui.label("Keys  −");
                    key(ui, Part::Negative, *negative, listening);
                    ui.label("+");
                    key(ui, Part::Positive, *positive, listening);
                }
                Binding::Composite2d { up, down, left, right } => {
                    ui.label("Keys");
                    for (part, k, label) in
                        [(Part::Up, *up, "Up"), (Part::Down, *down, "Down"), (Part::Left, *left, "Left"), (Part::Right, *right, "Right")]
                    {
                        ui.weak(label);
                        key(ui, part, k, listening);
                    }
                }
                Binding::MouseButton(m) => {
                    ui.label("Mouse");
                    egui::ComboBox::from_id_salt(("input_mouse", ai, bi)).selected_text(format!("{m:?}")).show_ui(ui, |ui| {
                        for x in MOUSE_BUTTONS {
                            done |= ui.selectable_value(m, x, format!("{x:?}")).clicked();
                        }
                    });
                }
                Binding::GamepadButton(p) => {
                    ui.label("Gamepad");
                    egui::ComboBox::from_id_salt(("input_pad", ai, bi)).selected_text(format!("{p:?}")).show_ui(ui, |ui| {
                        for x in GamepadButton::all() {
                            done |= ui.selectable_value(p, x, format!("{x:?}")).clicked();
                        }
                    });
                    let slot = Slot { action: ai, binding: bi, part: Part::PadButton };
                    let on = *listening == Some(slot);
                    if ui
                        .add(egui::Button::new(if on { "Press a button…" } else { "Listen" }).selected(on).small())
                        .on_hover_text("Click, then press the button on a gamepad")
                        .clicked()
                    {
                        *listening = if on { None } else { Some(slot) };
                    }
                }
                Binding::GamepadAxis(axis) => {
                    ui.label("Gamepad axis");
                    egui::ComboBox::from_id_salt(("input_axis", ai, bi)).selected_text(format!("{axis:?}")).show_ui(ui, |ui| {
                        for x in PAD_AXES {
                            done |= ui.selectable_value(axis, x, format!("{x:?}")).clicked();
                        }
                    });
                }
                Binding::GamepadStick(s) => {
                    ui.label("Gamepad stick");
                    egui::ComboBox::from_id_salt(("input_stick", ai, bi)).selected_text(format!("{s:?}")).show_ui(ui, |ui| {
                        for x in [Stick::Left, Stick::Right, Stick::DPad] {
                            done |= ui.selectable_value(s, x, format!("{x:?}")).clicked();
                        }
                    });
                }
                Binding::MouseDelta => {
                    ui.label("Mouse movement").on_hover_text("Pixels this frame, y up");
                }
                Binding::MouseScroll => {
                    ui.label("Mouse wheel").on_hover_text("Lines this frame, y up (an Axis action reads the y)");
                }
                Binding::MouseWheel(dir) => {
                    ui.label("Mouse wheel").on_hover_text("Pressed on a frame the wheel turns at least half a line this way (Unity's scroll/up, scroll/down)");
                    egui::ComboBox::from_id_salt(("input_wheel", ai, bi)).selected_text(dir.label()).show_ui(ui, |ui| {
                        for x in InputDirection::ALL {
                            done |= ui.selectable_value(dir, x, x.label()).clicked();
                        }
                    });
                }
            }
            ui.menu_button("☰", |ui| {
                ui.weak("Add an interaction to this binding only:");
                if let Some(i) = interaction_picker(ui) {
                    own[bi].push(i);
                    own_changed = true;
                }
            })
            .response
            .on_hover_text("Interactions on this binding only (they replace the action's for it)");
            if ui.small_button("✖").on_hover_text("Remove this binding").clicked() {
                remove = Some(bi);
            }
        });
        if !own[bi].is_empty() {
            let id = ui.id().with(("input_binding_interactions", ai, bi));
            ui.indent(id, |ui| {
                own_changed |= interactions_ui(ui, id, &mut own[bi]);
            });
        }
    }
    if own_changed {
        for (i, list) in own.into_iter().enumerate() {
            action.set_own_interactions(i, list);
        }
        done = true;
    }
    if let Some(i) = remove {
        action.remove_binding(i);
        *listening = None;
        done = true;
    }
    ui.menu_button("+ Binding", |ui| {
        for (label, b) in new_bindings(action.kind) {
            if ui.button(label).clicked() {
                action.bindings.push(b);
                done = true;
                ui.close();
            }
        }
    });
    if action.bindings.is_empty() {
        ui.weak("No bindings: nothing drives this action yet.");
    }
    done
}

/// What each interaction does, for its menu entry and its row.
fn interaction_help(k: InteractionKind) -> &'static str {
    match k {
        InteractionKind::Default => "Performed when pressed (a value: whenever it changes); canceled when let go",
        InteractionKind::Press => "Performed when pressed, when let go, or both (Trigger Behavior)",
        InteractionKind::Hold => "Started when pressed; performed once held for the Hold Time (stays performed until let go, then canceled); canceled when let go earlier",
        InteractionKind::Tap => "Started when pressed; performed when let go within the Max Tap Duration; canceled when held longer",
        InteractionKind::SlowTap => "Started when pressed; performed when let go after at least the Min Tap Duration; canceled when let go earlier",
        InteractionKind::MultiTap => "Tap Count taps, each let go within the Max Tap Duration and pressed again within the Max Tap Spacing: a double tap. Performed on the last release, or with Hold Last Tap on the last press while it is held (double-tap-and-hold)",
    }
}

/// The "+ Interaction" menu's entries: the one clicked, with Unity's defaults.
fn interaction_picker(ui: &mut egui::Ui) -> Option<InputInteraction> {
    let mut picked = None;
    for i in InputInteraction::all_defaults() {
        if ui.button(i.kind().label()).on_hover_text(interaction_help(i.kind())).clicked() {
            picked = Some(i);
            ui.close();
        }
    }
    picked
}

/// An interaction list: each one with its parameters and ✖. Returns whether an edit finished.
fn interactions_ui(ui: &mut egui::Ui, id: egui::Id, list: &mut Vec<InputInteraction>) -> bool {
    let mut done = false;
    let mut remove = None;
    for (n, it) in list.iter_mut().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(it.kind().label()).strong()).on_hover_text(interaction_help(it.kind()));
            done |= interaction_params_ui(ui, id.with(n), it);
            if ui.small_button("✖").on_hover_text("Remove this interaction").clicked() {
                remove = Some(n);
            }
        });
    }
    if let Some(n) = remove {
        list.remove(n);
        done = true;
    }
    done
}

/// Seconds, Unity-style ("Hold Time 0.40 s").
fn seconds_ui(ui: &mut egui::Ui, label: &str, hint: &str, v: &mut f64) -> bool {
    ui.label(label).on_hover_text(hint);
    super::project_settings_tab::finished(&ui.add(egui::DragValue::new(v).range(0.01..=10.0).speed(0.01).max_decimals(2).suffix(" s")))
}

fn press_point_ui(ui: &mut egui::Ui, v: &mut f64) -> bool {
    ui.label("Press Point").on_hover_text("How far a control must go to count as pressed (0..1; a key is 1, a trigger or stick in between)");
    super::project_settings_tab::finished(&ui.add(egui::DragValue::new(v).range(0.01..=1.0).speed(0.01).max_decimals(2)))
}

/// One interaction's parameters (Unity's names). Returns whether an edit finished.
fn interaction_params_ui(ui: &mut egui::Ui, id: egui::Id, it: &mut InputInteraction) -> bool {
    let mut done = false;
    match it {
        InputInteraction::Press { press_point, behavior } => {
            ui.label("Trigger Behavior");
            let label = |b: PressBehavior| match b {
                PressBehavior::PressOnly => "Press Only",
                PressBehavior::ReleaseOnly => "Release Only",
                PressBehavior::PressAndRelease => "Press And Release",
            };
            egui::ComboBox::from_id_salt(id.with("behavior")).selected_text(label(*behavior)).show_ui(ui, |ui| {
                for b in [PressBehavior::PressOnly, PressBehavior::ReleaseOnly, PressBehavior::PressAndRelease] {
                    done |= ui.selectable_value(behavior, b, label(b)).clicked();
                }
            });
            done |= press_point_ui(ui, press_point);
        }
        InputInteraction::Hold { duration, press_point } => {
            done |= seconds_ui(ui, "Hold Time", "Held this long: performed", duration);
            done |= press_point_ui(ui, press_point);
        }
        InputInteraction::Tap { duration, press_point } => {
            done |= seconds_ui(ui, "Max Tap Duration", "Let go within this: performed; held longer: canceled", duration);
            done |= press_point_ui(ui, press_point);
        }
        InputInteraction::SlowTap { duration, press_point } => {
            done |= seconds_ui(ui, "Min Tap Duration", "Let go after at least this: performed; earlier: canceled", duration);
            done |= press_point_ui(ui, press_point);
        }
        InputInteraction::MultiTap { tap_count, tap_time, tap_delay, press_point, hold_last_tap } => {
            ui.label("Tap Count").on_hover_text("How many taps (2: a double tap)");
            done |= super::project_settings_tab::finished(&ui.add(egui::DragValue::new(tap_count).range(1..=10)));
            done |= seconds_ui(ui, "Max Tap Duration", "Each tap is let go within this", tap_time);
            done |= seconds_ui(ui, "Max Tap Spacing", "The next tap is pressed within this of the last release", tap_delay);
            done |= press_point_ui(ui, press_point);
            done |= ui
                .checkbox(hold_last_tap, "Hold Last Tap")
                .on_hover_text("Performed on the last tap's press and kept while it is held, then canceled (double-tap-and-hold, e.g. sprint); off: on its release, like Unity")
                .changed();
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_like_unity() {
        assert_eq!(key_label(KeyCode::KeyW), "W");
        assert_eq!(key_label(KeyCode::Digit1), "1");
        assert_eq!(key_label(KeyCode::Space), "Space");
        assert_eq!(key_label(KeyCode::ShiftLeft), "Left Shift");
        assert_eq!(key_label(KeyCode::ArrowUp), "Up Arrow");
    }
}
