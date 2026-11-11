//! Edit > Preferences…: the user's own settings, the same for every project
//! (Unity's Preferences window). External Tools > External Script Editor and
//! Scripts > Auto Recompile; see [`crate::external_editor`].

use bevy::prelude::*;
use bevy_egui::egui;

use crate::external_editor::{self, ExternalEditor, Preferences};

/// The window's contents (drawn in a modal by `dialogs.rs`).
pub(super) fn preferences_ui(ui: &mut egui::Ui, world: &mut World) {
    let saved = world.resource::<Preferences>().external_editor.clone();
    let mut result: Option<Result<(), String>> = None;
    ui.heading("Preferences");
    let file = external_editor::preferences_file().map(|f| f.display().to_string()).unwrap_or_default();
    ui.weak("Yours on this computer, for every project").on_hover_text(file);
    ui.add_space(6.0);

    ui.strong("External Tools");
    egui::Grid::new("preferences_external_tools").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label("External Script Editor").on_hover_text(
            "What opens the project's code: a double-click on a compile error in the Console, the Code tab's \
             Open Externally button, Assets > Open Rust Project.",
        );
        let custom_now = match &saved {
            ExternalEditor::Custom { command } => command.clone(),
            _ => String::new(),
        };
        let mut choice = saved.clone();
        let combo = egui::ComboBox::from_id_salt("preferences_external_editor")
            .selected_text(choice.label())
            .width(240.0)
            .show_ui(ui, |ui| {
                for option in [
                    ExternalEditor::VsCode,
                    ExternalEditor::Cursor,
                    ExternalEditor::SystemDefault,
                    ExternalEditor::Custom { command: custom_now.clone() },
                ] {
                    let label = option.label();
                    ui.selectable_value(&mut choice, option, label);
                }
            });
        // Where the program is, looked up only while the pointer is on the box.
        if matches!(choice, ExternalEditor::VsCode | ExternalEditor::Cursor) {
            combo.response.on_hover_ui(|ui| match external_editor::find_editor(&choice) {
                Some(program) => {
                    ui.label(format!("Starts {}", program.display()));
                }
                None => {
                    ui.colored_label(
                        egui::Color32::from_rgb(230, 110, 100),
                        format!("{} was not found: files open with the default app until it is installed", choice.label()),
                    );
                }
            });
        }
        if choice != saved {
            result = Some(external_editor::set_external_editor(world, choice.clone()));
        }
        ui.end_row();

        if let ExternalEditor::Custom { command } = &choice {
            ui.label("Command");
            // The text being typed is kept until the field is left, then saved.
            let id = egui::Id::new("preferences_custom_command");
            let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| command.clone());
            let r = ui
                .add(egui::TextEdit::singleline(&mut text).desired_width(320.0).hint_text("nvim-qt +{line} {file}"))
                .on_hover_text(
                    "{file}, {line}, {column} and {project} are replaced; double quotes group words \
                     (a path with spaces). Without {file} the file goes at the end.",
                );
            if r.changed() {
                ui.data_mut(|d| d.insert_temp(id, text.clone()));
            }
            if r.lost_focus() {
                ui.data_mut(|d| d.remove::<String>(id));
                if text != *command {
                    result = Some(external_editor::set_external_editor(world, ExternalEditor::Custom { command: text }));
                }
            }
            ui.end_row();
        }
    });

    ui.add_space(8.0);
    ui.strong("Scripts");
    // The game code's own switch (also set by editor.game_code for a session).
    let mut auto = world.resource::<crate::game_build::GameCode>().auto_recompile;
    let r = ui.checkbox(&mut auto, "Auto Recompile").on_hover_text(
        "Off (the default): your scripts compile when you press Recompile in the toolbar (Ctrl+R), so half-written \
         code is never compiled behind your back. On: the code compiles by itself whenever a file under src/ or \
         Cargo.toml is saved (while playing: when Play stops), and the editor reloads with it when you come back.",
    );
    if r.changed() {
        result = Some(external_editor::set_auto_recompile(world, auto));
    }

    if let Some(Err(e)) = result {
        crate::state::set_status(world, format!("Could not save the preferences: {e}"));
    }
}
