//! A project's first build, on screen: the stock editor is building the
//! project's own editor and nothing of the project can be used meanwhile,
//! so the whole window is covered like a loading screen (not lines in the
//! Console). A recompile after that shows in the toolbar's Recompile button
//! (`bars::recompile_button`) and the status bar; the editor stays usable.

use bevy::prelude::*;
use bevy_egui::egui;

use crate::game_build::{self, CompileProgress};

/// "0:42 · 3 crates compiled" (the time as minutes:seconds, the count once there is one).
pub fn progress_line(progress: &CompileProgress) -> String {
    let time = format!("{}:{:02}", progress.seconds / 60, progress.seconds % 60);
    match progress.crates {
        0 => time,
        1 => format!("{time} · 1 crate compiled"),
        n => format!("{time} · {n} crates compiled"),
    }
}

/// Draw it (after the editor's own panels, before the dialogs' turn is over).
pub fn show(ctx: &egui::Context, world: &World) {
    let Some(progress) = game_build::first_build_progress(world) else { return };
    loading_screen(ctx, &progress);
    // The seconds tick also while nothing else changes on screen.
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
}

/// A project's first build: the editor behind is of no use yet.
fn loading_screen(ctx: &egui::Context, progress: &CompileProgress) {
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::new("compile_loading_screen")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        // Covers the editor and takes its clicks.
        let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
        ui.painter().rect_filled(rect, 0.0, egui::Color32::from_rgba_unmultiplied(18, 20, 24, 235));
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(rect.center(), egui::vec2(520.0, 220.0))));
        inner.vertical_centered(|ui| {
            ui.add(egui::Spinner::new().size(40.0));
            ui.add_space(14.0);
            ui.label(egui::RichText::new("Building your project").size(24.0).strong());
            ui.add_space(4.0);
            ui.label(egui::RichText::new(progress_line(progress)).size(16.0).monospace());
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new(
                    "The project's Rust code is being compiled. The editor opens it by itself when this is done.\n\
                     A project's first build takes the longest; after that a changed script compiles in seconds.",
                )
                .weak(),
            );
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_progress_line_reads_as_a_clock_and_a_count() {
        let at = |seconds, crates| progress_line(&CompileProgress { seconds, crates });
        assert_eq!(at(7, 0), "0:07");
        assert_eq!(at(42, 1), "0:42 · 1 crate compiled");
        assert_eq!(at(605, 12), "10:05 · 12 crates compiled");
    }
}
