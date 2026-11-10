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
    /// One row per distinct message, with a count (Unity's Collapse).
    pub collapse: bool,
    /// `seq` of the row shown in the detail pane.
    selected: Option<u64>,
    /// Filtered rows (entry, how many times it was logged), rebuilt only when
    /// the log or the filters change.
    cache: Vec<(log_capture::LogEntry, usize)>,
    counts: [usize; 3],
    cache_key: Option<(u64, [bool; 5], String)>,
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
            collapse: false,
            selected: None,
            cache: Vec::new(),
            counts: [0; 3],
            cache_key: None,
        }
    }
}

/// The log target `game_build` logs rustc's errors and warnings with.
const RUSTC_TARGET: &str = "rustc";

fn level_color(level: Level) -> egui::Color32 {
    match level {
        Level::ERROR => egui::Color32::from_rgb(235, 100, 100),
        Level::WARN => egui::Color32::from_rgb(230, 190, 80),
        Level::INFO => egui::Color32::from_gray(210),
        _ => egui::Color32::from_gray(140),
    }
}

pub fn console_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let c = &mut s.console;
    let key = (
        log_capture::version(),
        [c.show_error, c.show_warn, c.show_info, c.show_debug, c.collapse],
        c.search.to_lowercase(),
    );
    if c.cache_key.as_ref() != Some(&key) {
        let entries = log_capture::entries_since(0);
        let count = |lvl: Level| entries.iter().filter(|e| e.level == lvl).count();
        c.counts = [count(Level::ERROR), count(Level::WARN), count(Level::INFO)];
        let search = &key.2;
        let shown = entries
            .into_iter()
            .filter(|e| match e.level {
                Level::ERROR => c.show_error,
                Level::WARN => c.show_warn,
                Level::INFO => c.show_info,
                _ => c.show_debug,
            })
            .filter(|e| search.is_empty() || e.message.to_lowercase().contains(search) || e.target.to_lowercase().contains(search));
        c.cache = if c.collapse {
            // First occurrence order; the row keeps the latest time.
            let mut index: std::collections::HashMap<(Level, String, String), usize> = std::collections::HashMap::new();
            let mut rows: Vec<(log_capture::LogEntry, usize)> = Vec::new();
            for e in shown {
                let k = (e.level, e.target.clone(), e.message.clone());
                match index.get(&k) {
                    Some(&i) => {
                        rows[i].1 += 1;
                        rows[i].0.time = e.time;
                    }
                    None => {
                        index.insert(k, rows.len());
                        rows.push((e, 1));
                    }
                }
            }
            rows
        } else {
            shown.map(|e| (e, 1)).collect()
        };
        c.cache_key = Some(key);
    }
    let [errors, warns, infos] = c.counts;
    let mut prefs = world.remove_resource::<log_capture::ConsolePrefs>().unwrap_or_default();
    ui.horizontal(|ui| {
        if ui.button("Clear").clicked() {
            log_capture::clear();
            c.selected = None;
        }
        ui.toggle_value(&mut c.collapse, "Collapse").on_hover_text("One row per distinct message, with a count");
        ui.toggle_value(&mut prefs.clear_on_play, "Clear on Play").on_hover_text("Clear the log when ▶ Play starts");
        ui.toggle_value(&mut prefs.error_pause, "Error Pause").on_hover_text("Pause Play mode when an error is logged");
        ui.separator();
        ui.toggle_value(&mut c.show_error, egui::RichText::new(format!("⛔ {errors}")).color(egui::Color32::from_rgb(230, 90, 90)));
        ui.toggle_value(&mut c.show_warn, egui::RichText::new(format!("⚠ {warns}")).color(egui::Color32::from_rgb(230, 190, 80)));
        ui.toggle_value(&mut c.show_info, format!("ℹ {infos}"));
        ui.toggle_value(&mut c.show_debug, "debug");
        ui.checkbox(&mut c.stick_to_bottom, "Auto-scroll");
        ui.add(egui::TextEdit::singleline(&mut c.search).hint_text("🔍 Filter").desired_width(f32::INFINITY));
    });
    world.insert_resource(prefs);
    ui.separator();
    let rows = &c.cache;
    let row_h = 18.0;
    let mut open: Option<(String, usize)> = None;
    // A compile error's place to open in the External Script Editor: (file, line, column).
    let mut external: Option<(std::path::PathBuf, u32, u32)> = None;
    let selected = c.selected.and_then(|seq| rows.iter().find(|(e, _)| e.seq == seq)).cloned();
    let detail_h = if selected.is_some() { 120.0 } else { 0.0 };
    let mut clicked = None;
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .max_height((ui.available_height() - detail_h).max(60.0))
        .stick_to_bottom(c.stick_to_bottom)
        .id_salt("console_scroll")
        .show_rows(ui, row_h, rows.len(), |ui, range| {
            for (e, count) in &rows[range] {
                let color = level_color(e.level);
                let first_line = e.message.lines().next().unwrap_or("");
                ui.horizontal(|ui| {
                    ui.weak(format!("{:>7.2}", e.time));
                    if *count > 1 {
                        ui.label(egui::RichText::new(format!(" {count} ")).small().background_color(egui::Color32::from_gray(70)));
                    }
                    // Messages that name a source file get a link to it.
                    if let Some((path, line)) = super::source_links::find_location(&e.message) {
                        let hint = if line > 0 { format!("Open {path} at line {line}") } else { format!("Open {path}") };
                        if ui.small_button("📄").on_hover_text(hint).clicked() {
                            open = Some((path, line));
                        }
                    }
                    let mut text = egui::RichText::new(first_line).color(color).monospace();
                    if c.selected == Some(e.seq) {
                        text = text.background_color(ui.visuals().selection.bg_fill);
                    }
                    let more = if e.message.contains('\n') { " (more lines: click)" } else { "" };
                    // rustc's errors and warnings (logged by game_build with
                    // absolute paths): double-click opens the place in the
                    // External Script Editor, like Unity's Console.
                    let rust_at = if e.target == RUSTC_TARGET {
                        crate::code_errors::rust_location(&e.message).filter(|(path, _, _)| path.is_absolute())
                    } else {
                        None
                    };
                    let hover = match &rust_at {
                        Some((_, line, _)) => format!(
                            "{}{more}\nDouble-click: open line {line} in the External Script Editor (right-click: more)",
                            e.target
                        ),
                        None => format!("{}{more}", e.target),
                    };
                    let r = ui.add(egui::Label::new(text).sense(egui::Sense::click())).on_hover_text(hover);
                    // (The second click of a double-click doesn't unselect the row.)
                    if r.clicked() && !r.double_clicked() {
                        clicked = Some(e.seq);
                    }
                    if let Some(at) = &rust_at {
                        if r.double_clicked() {
                            external = Some(at.clone());
                        }
                        r.context_menu(|ui| {
                            if ui.button("Open in External Editor").clicked() {
                                external = Some(at.clone());
                                ui.close();
                            }
                            if ui.button("Show in Code Tab").clicked() {
                                open = Some((at.0.display().to_string(), at.1 as usize));
                                ui.close();
                            }
                        });
                    }
                });
            }
        });
    if let Some(seq) = clicked {
        c.selected = if c.selected == Some(seq) { None } else { Some(seq) };
    }
    // Detail pane: the whole message of the selected row.
    if let Some((e, count)) = selected {
        ui.separator();
        ui.horizontal(|ui| {
            ui.colored_label(level_color(e.level), format!("{}", e.level));
            ui.weak(format!("{} · {:.2} s{}", e.target, e.time, if count > 1 { format!(" · logged {count}×") } else { String::new() }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("Close").clicked() {
                    c.selected = None;
                }
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(format!("[{}] {}: {}", e.level, e.target, e.message));
                }
            });
        });
        egui::ScrollArea::vertical().id_salt("console_detail").auto_shrink([false, true]).show(ui, |ui| {
            let mut text = e.message.clone();
            ui.add(egui::TextEdit::multiline(&mut text).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).interactive(true));
        });
    }
    if let Some((path, line, column)) = external {
        let status = crate::external_editor::open_file(world, &path, line, column);
        crate::state::set_status(world, status);
    }
    if let Some((written, line)) = open {
        match super::source_links::resolve(world, &written) {
            Some(path) => super::code::request_open(world, path, line),
            None => crate::state::set_status(world, format!("{written} not found in the project or the indexed sources")),
        }
    }
}
