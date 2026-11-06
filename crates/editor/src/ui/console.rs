//! Console panel: captured log messages.

use bevy::log::Level;
use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;
use crate::log_capture;

pub struct ConsoleState {
    pub show_error: bool,
    pub show_warn: bool,
    pub show_info: bool,
    pub show_debug: bool,
    pub search: String,
    pub stick_to_bottom: bool,
    /// Filtered rows, rebuilt only when the log or the filters change.
    cache: Vec<log_capture::LogEntry>,
    counts: [usize; 3],
    cache_key: Option<(u64, [bool; 4], String)>,
}

impl Default for ConsoleState {
    fn default() -> Self {
        Self {
            show_error: true,
            show_warn: true,
            show_info: true,
            show_debug: false,
            search: String::new(),
            stick_to_bottom: true,
            cache: Vec::new(),
            counts: [0; 3],
            cache_key: None,
        }
    }
}

pub fn console_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let c = &mut s.console;
    let key = (log_capture::version(), [c.show_error, c.show_warn, c.show_info, c.show_debug], c.search.to_lowercase());
    if c.cache_key.as_ref() != Some(&key) {
        let entries = log_capture::entries_since(0);
        let count = |lvl: Level| entries.iter().filter(|e| e.level == lvl).count();
        c.counts = [count(Level::ERROR), count(Level::WARN), count(Level::INFO)];
        let search = &key.2;
        c.cache = entries
            .into_iter()
            .filter(|e| match e.level {
                Level::ERROR => c.show_error,
                Level::WARN => c.show_warn,
                Level::INFO => c.show_info,
                _ => c.show_debug,
            })
            .filter(|e| search.is_empty() || e.message.to_lowercase().contains(search) || e.target.to_lowercase().contains(search))
            .collect();
        c.cache_key = Some(key);
    }
    let [errors, warns, infos] = c.counts;
    ui.horizontal(|ui| {
        if ui.button("Clear").clicked() {
            log_capture::clear();
        }
        ui.toggle_value(&mut c.show_error, egui::RichText::new(format!("⛔ {errors}")).color(egui::Color32::from_rgb(230, 90, 90)));
        ui.toggle_value(&mut c.show_warn, egui::RichText::new(format!("⚠ {warns}")).color(egui::Color32::from_rgb(230, 190, 80)));
        ui.toggle_value(&mut c.show_info, format!("ℹ {infos}"));
        ui.toggle_value(&mut c.show_debug, "debug");
        ui.checkbox(&mut c.stick_to_bottom, "Auto-scroll");
        ui.add(egui::TextEdit::singleline(&mut c.search).hint_text("🔍 Filter").desired_width(f32::INFINITY));
    });
    ui.separator();
    let rows = &c.cache;
    let row_h = 18.0;
    let mut open: Option<(String, usize)> = None;
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .stick_to_bottom(c.stick_to_bottom)
        .id_salt("console_scroll")
        .show_rows(ui, row_h, rows.len(), |ui, range| {
            for e in &rows[range] {
                let color = match e.level {
                    Level::ERROR => egui::Color32::from_rgb(235, 100, 100),
                    Level::WARN => egui::Color32::from_rgb(230, 190, 80),
                    Level::INFO => egui::Color32::from_gray(210),
                    _ => egui::Color32::from_gray(140),
                };
                let first_line = e.message.lines().next().unwrap_or("");
                ui.horizontal(|ui| {
                    ui.weak(format!("{:>7.2}", e.time));
                    // Messages that name a source file get a link to it.
                    if let Some((path, line)) = super::source_links::find_location(&e.message) {
                        let hint = if line > 0 { format!("Open {path} at line {line}") } else { format!("Open {path}") };
                        if ui.small_button("📄").on_hover_text(hint).clicked() {
                            open = Some((path, line));
                        }
                    }
                    ui.label(egui::RichText::new(first_line).color(color).monospace())
                        .on_hover_text(format!("{}\n{}", e.target, e.message));
                });
            }
        });
    if let Some((written, line)) = open {
        match super::source_links::resolve(world, &written) {
            Some(path) => super::code::request_open(world, path, line),
            None => crate::state::set_status(world, format!("{written} not found in the project or the indexed sources")),
        }
    }
}
