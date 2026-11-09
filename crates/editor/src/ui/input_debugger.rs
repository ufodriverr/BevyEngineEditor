//! Window ▸ Input Debugger (Unity's Window ▸ Analysis ▸ Input Debugger):
//! what the game's devices report this frame (keyboard, mouse, each
//! gamepad's sticks, triggers and buttons) and what the project's actions
//! read from them, with the player's rebound controls.

use editor_runtime::input_actions::{InputActions, Rebinding, binding_label};

use super::*;

pub(super) fn input_debugger_tab(ui: &mut egui::Ui, world: &mut World, _s: &mut EditorUiState) {
    let devices = crate::input_debug::snapshot(world);
    let playing = *world.resource::<State<SimulationState>>().get() != SimulationState::Editing;
    let focus = world.resource::<EditorState>().game_focus;
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("input_debugger").show(ui, |ui| {
        let (text, color) = match (playing, focus) {
            (true, true) => ("The game has the input (Game view focus).", egui::Color32::from_rgb(120, 200, 120)),
            (true, false) => ("The editor has the input: click the Game view to give it to the game.", egui::Color32::from_rgb(220, 180, 90)),
            (false, _) => ("Not playing: the game reads input only in Play.", ui.visuals().weak_text_color()),
        };
        ui.colored_label(color, text);
        ui.separator();

        ui.label(egui::RichText::new("Keyboard").strong());
        ui.label(if devices.keys.is_empty() { "No key held".to_string() } else { devices.keys.join("  ") });
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Mouse").strong());
        egui::Grid::new("input_mouse").num_columns(2).striped(true).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, name: &str, value: String| {
                ui.label(name);
                ui.label(value);
                ui.end_row();
            };
            row(ui, "Buttons", if devices.mouse_buttons.is_empty() { "none".into() } else { devices.mouse_buttons.join(", ") });
            row(ui, "Position", devices.cursor.map_or("outside the window".into(), |c| format!("{:.0}, {:.0} px", c.x, c.y)));
            row(ui, "Movement", format!("{:.1}, {:.1} px", devices.mouse_motion.x, devices.mouse_motion.y));
            row(ui, "Wheel", format!("{:.1}, {:.1}", devices.scroll.x, devices.scroll.y));
        });
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Gamepads").strong());
        if devices.gamepads.is_empty() {
            ui.weak("No gamepad connected.");
        }
        for g in &devices.gamepads {
            let ids = match (g.vendor_id, g.product_id) {
                (Some(v), Some(p)) => format!(" ({v:04x}:{p:04x})"),
                _ => String::new(),
            };
            ui.label(format!("{}{ids}", g.name));
            egui::Grid::new(("input_pad", g.entity)).num_columns(2).striped(true).show(ui, |ui| {
                let row = |ui: &mut egui::Ui, name: &str, value: String| {
                    ui.label(name);
                    ui.label(value);
                    ui.end_row();
                };
                let v = |v: Vec2| format!("{:+.2}, {:+.2}", v.x, v.y);
                row(ui, "Left stick", v(g.left_stick));
                row(ui, "Right stick", v(g.right_stick));
                row(ui, "D-pad", v(g.dpad));
                row(ui, "Triggers", format!("L {:.2}  R {:.2}", g.left_trigger, g.right_trigger));
                row(ui, "Buttons", if g.buttons.is_empty() { "none".into() } else { g.buttons.join(", ") });
            });
        }
        ui.separator();
        actions_ui(ui, world);
    });
}

/// The project's actions as the game reads them (Project Settings ▸ Input
/// edits them): value, pressed, and bindings (rebound ones marked).
fn actions_ui(ui: &mut egui::Ui, world: &World) {
    let Some(actions) = world.get_resource::<InputActions>() else { return };
    ui.label(egui::RichText::new("Actions").strong()).on_hover_text("Edit them in Project Settings › Input");
    if let Rebinding::Listening(p) = actions.rebinding() {
        let part = p.part.map(|x| format!(" ({x:?})")).unwrap_or_default();
        ui.colored_label(egui::Color32::from_rgb(220, 180, 90), format!("Waiting for a press to rebind {} binding {}{part} (Escape cancels)", p.action, p.index));
    }
    egui::Grid::new("input_actions").num_columns(4).striped(true).show(ui, |ui| {
        ui.weak("Action");
        ui.weak("Value");
        ui.weak("Phase").on_hover_text("Its interactions' phase (Unity's InputAction.phase); hover a row's phase for its counts");
        ui.weak("Bindings");
        ui.end_row();
        for (i, (action, state)) in actions.settings().actions.iter().zip(actions.states()).enumerate() {
            let name = egui::RichText::new(&action.name);
            ui.label(if state.pressed { name.strong().color(egui::Color32::from_rgb(120, 200, 120)) } else { name });
            ui.label(match action.kind {
                editor_runtime::input_actions::ActionKind::Vector2 => format!("{:+.2}, {:+.2}", state.value.x, state.value.y),
                _ => format!("{:.2}", state.value.x),
            });
            let h = state.history;
            let last = h.last_performed_by.map_or(String::new(), |k| format!(", last by {}", k.label()));
            ui.label(format!("{:?}", state.phase))
                .on_hover_text(format!("started {}, performed {}, canceled {}{last}", h.started, h.performed, h.canceled));
            let project = actions.project_settings().actions.get(i);
            let bindings: Vec<String> = action
                .bindings
                .iter()
                .enumerate()
                .map(|(j, b)| {
                    let rebound = project.and_then(|p| p.bindings.get(j)).is_some_and(|original| original != b);
                    if rebound { format!("{} (rebound)", binding_label(b)) } else { binding_label(b) }
                })
                .collect();
            ui.label(bindings.join(", "));
            ui.end_row();
        }
    });
}
