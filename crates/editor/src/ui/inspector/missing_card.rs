//! Components this program couldn't turn into real ones (a type of a game
//! that isn't loaded, or a value that couldn't be read), kept from the scene
//! file as text (`editor_runtime::scene_format::MissingComponents`): one
//! warning card each, like Unity's "Missing (Mono Script)". They are saved
//! back unchanged; ✖ removes one (one undo step).

use super::*;
use editor_runtime::scene_format::{MissingComponents, MissingReason};

const WARN: egui::Color32 = egui::Color32::from_rgb(235, 170, 70);

pub(super) fn missing_cards(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState, e: Entity) {
    let Some(entries) = world.get::<MissingComponents>(e).map(|m| m.entries.clone()) else { return };
    let mut remove: Option<usize> = None;
    for (i, m) in entries.iter().enumerate() {
        let id = egui::Id::new(("missing_component", e, i));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
            .show_header(ui, |ui| {
                // A component whose script was just created is not a problem: it is on its way.
                let (title, kept) = match m.reason {
                    MissingReason::NotCompiledYet => (format!("{} (not compiled yet)", m.short_name()), "It is saved with the scene under its name."),
                    MissingReason::UnknownType | MissingReason::Unreadable(_) => {
                        (format!("⚠ {} (Missing)", m.short_name()), "Kept as the file had it and saved back unchanged.")
                    }
                };
                ui.label(egui::RichText::new(title).strong().color(WARN)).on_hover_text(format!("{}\n{kept}", m.explain()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✖").on_hover_text("Remove it: it is no longer saved with the scene").clicked() {
                        remove = Some(i);
                    }
                });
            })
            .body(|ui| {
                ui.colored_label(WARN, m.explain());
                match m.reason {
                    MissingReason::NotCompiledYet => ui.weak("Its fields show here once the script is compiled (Recompile in the toolbar), with the values the script's Default gives them."),
                    MissingReason::UnknownType | MissingReason::Unreadable(_) => ui
                        .weak("Its values are kept as the file had them and saved back unchanged; open the scene in the game's own editor to edit them."),
                };
                egui::ScrollArea::vertical().id_salt(("missing_ron", e, i)).max_height(180.0).show(ui, |ui| {
                    ui.label(egui::RichText::new(&m.ron).monospace().small());
                });
                if ui.small_button("Copy").on_hover_text("Copy its saved values (RON)").clicked() {
                    ui.ctx().copy_text(format!("\"{}\": {}", m.type_path, m.ron));
                }
            });
    }
    if let Some(i) = remove {
        let short = entries[i].short_name().to_string();
        s.queue(move |w| {
            let empty = {
                let Some(mut m) = w.get_mut::<MissingComponents>(e) else { return };
                if i < m.entries.len() {
                    m.entries.remove(i);
                }
                m.entries.is_empty()
            };
            if empty {
                w.entity_mut(e).remove::<MissingComponents>();
            }
            crate::history::commit(w, &format!("Remove Missing {short}"));
        });
    }
}
