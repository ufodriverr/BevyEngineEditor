//! Code Map tab: the game's plugins, the systems each one registers per
//! schedule, and the data each system reads, writes or filters by
//! (`code_map.rs`). Everything links to its line in the Code tab; clicking a
//! type shows every system that uses it.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy_egui::egui;

use super::EditorUiState;
use crate::code_map::{self, GroupKind, MapSystem};
use crate::type_uses::Access;

#[derive(Default)]
pub struct CodeMapState {
    pub filter: String,
    /// Expand / collapse every group on the next frame.
    open: Option<bool>,
    running_only: bool,
}

pub fn access_color(a: Access) -> egui::Color32 {
    match a {
        Access::Write => egui::Color32::from_rgb(240, 160, 80),
        Access::Read => egui::Color32::from_rgb(120, 180, 255),
        Access::Filter => egui::Color32::from_gray(160),
        Access::Creates => egui::Color32::from_rgb(130, 210, 130),
    }
}

/// A small filled (running) or hollow (not running) circle, painted so it
/// does not depend on the font having the glyph.
fn status_dot(ui: &mut egui::Ui, running: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    let c = rect.center();
    if running {
        ui.painter().circle_filled(c, 4.0, egui::Color32::from_rgb(110, 200, 110));
    } else {
        ui.painter().circle_stroke(c, 3.5, egui::Stroke::new(1.0f32, ui.visuals().weak_text_color()));
    }
    resp
}

enum Action {
    Open(PathBuf, usize),
    Filter(String),
}

fn matches(sys: &MapSystem, filter: &str) -> bool {
    sys.name.to_lowercase().contains(filter)
        || sys.schedule.to_lowercase().contains(filter)
        || sys.types.iter().any(|(t, _)| t.to_lowercase().contains(filter))
}

pub fn code_map_tab(ui: &mut egui::Ui, world: &mut World, s: &mut EditorUiState) {
    let Some(index) = super::code::index(world) else {
        ui.weak("Indexing the source code…");
        return;
    };
    let map = code_map::get(world, &index);
    let running = code_map::running_systems(world);
    let st = &mut s.code_map;
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut st.filter)
                .hint_text("🔍 Plugin, system, schedule or type (e.g. Player)")
                .desired_width(280.0),
        );
        if !st.filter.is_empty() && ui.small_button("✖").on_hover_text("Clear the filter").clicked() {
            st.filter.clear();
        }
        if ui.small_button("Expand all").clicked() {
            st.open = Some(true);
        }
        if ui.small_button("Collapse all").clicked() {
            st.open = Some(false);
        }
        ui.checkbox(&mut st.running_only, "Running only").on_hover_text("Only systems that are in a schedule right now");
    });
    ui.horizontal_wrapped(|ui| {
        ui.weak(format!(
            "{} plugins and fns, {} systems from the indexed source ({:.0} ms).",
            map.groups.len(),
            map.system_count,
            map.build_ms
        ));
        for (label, a) in [("writes", Access::Write), ("reads", Access::Read), ("filters by", Access::Filter)] {
            ui.colored_label(access_color(a), label);
        }
        ui.weak("⚡ Commands  🌐 World");
        status_dot(ui, true);
        ui.weak("running now");
    });
    ui.separator();
    if map.groups.is_empty() {
        ui.weak(
            "No add_systems / add_plugins calls in the indexed code. Start the editor with \
             --source <game folder> (or attach it to a game) to see the game's plugins and systems.",
        );
        return;
    }
    let filter = st.filter.to_lowercase();
    let open = st.open.take();
    let running_only = st.running_only;
    let mut action = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("code_map_scroll").show(ui, |ui| {
        for (gi, g) in map.groups.iter().enumerate() {
            let group_hit = filter.is_empty() || g.name.to_lowercase().contains(&filter);
            let systems: Vec<&MapSystem> = g
                .systems
                .iter()
                .filter(|sys| !running_only || sys.is_running(&running))
                .filter(|sys| group_hit || matches(sys, &filter))
                .collect();
            if systems.is_empty() && (!group_hit || running_only || g.plugins.is_empty()) {
                continue;
            }
            let icon = match g.kind {
                GroupKind::Plugin => "🔌",
                GroupKind::Function => "ƒ",
                GroupKind::File => "📄",
            };
            let count = if systems.len() == 1 { "1 system".to_string() } else { format!("{} systems", systems.len()) };
            let title = egui::RichText::new(format!("{icon} {}    {count}", g.name)).strong();
            let mut header = egui::CollapsingHeader::new(title).id_salt(("code_map", gi));
            if !filter.is_empty() {
                header = header.open(Some(true));
            } else if let Some(o) = open {
                header = header.open(Some(o));
            }
            header.show(ui, |ui| {
                let f = &index.files[g.at.0 as usize];
                ui.horizontal(|ui| {
                    if ui.link(format!("{}:{}", f.rel, g.at.1)).on_hover_text("Open in the Code tab").clicked() {
                        action = Some(Action::Open(f.path.clone(), g.at.1 as usize));
                    }
                    if let Some(doc) = g.doc.lines().next().filter(|d| !d.is_empty()) {
                        ui.weak(doc);
                    }
                });
                if !g.plugins.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("adds plugins:");
                        for (written, (file, line)) in &g.plugins {
                            let short = written.rsplit("::").next().unwrap_or(written);
                            let target = map.find_group(written);
                            let hint = match target {
                                Some(t) => format!("{written}\nClick: show {}", map.groups[t].name),
                                None => format!("{written}\nNot in the indexed code (engine or library plugin). Click: the add_plugins line"),
                            };
                            if ui.small_button(short).on_hover_text(hint).clicked() {
                                action = Some(match target {
                                    Some(t) => Action::Filter(map.groups[t].name.clone()),
                                    None => Action::Open(index.files[*file as usize].path.clone(), *line as usize),
                                });
                            }
                        }
                    });
                }
                egui::Grid::new(("code_map_grid", gi)).num_columns(3).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
                    for sys in systems {
                        ui.weak(&sys.schedule);
                        ui.horizontal(|ui| {
                            if sys.is_running(&running) {
                                status_dot(ui, true).on_hover_text("Running now");
                            } else {
                                status_dot(ui, false)
                                    .on_hover_text("Not in any schedule right now (not attached, or its app / state is not active)");
                            }
                            match sys.def {
                                Some((file, line)) => {
                                    let rel = &index.files[file as usize].rel;
                                    if ui.link(&sys.name).on_hover_text(format!("{rel}:{line}")).clicked() {
                                        action = Some(Action::Open(index.files[file as usize].path.clone(), line as usize));
                                    }
                                }
                                None => {
                                    ui.label(&sys.name).on_hover_text("Definition not found in the indexed code");
                                }
                            }
                            let (file, line) = sys.registered;
                            let rel = &index.files[file as usize].rel;
                            if ui.small_button("⚙").on_hover_text(format!("Registered at {rel}:{line}")).clicked() {
                                action = Some(Action::Open(index.files[file as usize].path.clone(), line as usize));
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (t, a) in &sys.types {
                                let text = egui::RichText::new(t).small().color(access_color(*a));
                                let hint = format!("{} {t}\nClick: show every system that uses {t}", a.label());
                                if ui.add(egui::Button::new(text).small()).on_hover_text(hint).clicked() {
                                    action = Some(Action::Filter(t.clone()));
                                }
                            }
                            if sys.commands {
                                ui.weak("⚡").on_hover_text("Takes Commands: spawns, despawns or inserts");
                            }
                            if sys.world {
                                ui.weak("🌐").on_hover_text("Exclusive system: full World access");
                            }
                        });
                        ui.end_row();
                    }
                });
            });
        }
    });
    match action {
        Some(Action::Open(path, line)) => super::code::request_open(world, path, line),
        Some(Action::Filter(text)) => s.code_map.filter = text,
        None => {}
    }
}
