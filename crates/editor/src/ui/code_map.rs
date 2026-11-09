//! Code Map tab: the game's plugins, the systems each one registers per
//! schedule, and the data each system reads, writes or filters by
//! (`code_map.rs`), and each Rhai script with the objects using it, its data,
//! actions and messages. Everything links to its line in the Code tab;
//! clicking a type shows every system and script that uses it.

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
    /// Scene objects per script path, refreshed once a second.
    /// The open scene's scripted objects, refreshed once a second.
    scene: Option<(f64, std::sync::Arc<code_map::SceneScripts>)>,
}

/// Whether a script file is the one a `Script { path }` names (relative to assets/).
fn is_script_file(file: &std::path::Path, script_path: &str) -> bool {
    file.to_string_lossy().replace('\\', "/").ends_with(&format!("/{script_path}"))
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
    Select(Entity),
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
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    if s.code_map.scene.as_ref().is_none_or(|(t, _)| now - t > 1.0) {
        s.code_map.scene = Some((now, std::sync::Arc::new(code_map::SceneScripts::read(world))));
    }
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
            "{} plugins and fns, {} systems, {} scripts from the indexed source ({:.0} ms).",
            map.groups.len(),
            map.system_count,
            map.scripts.len(),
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
    if map.groups.is_empty() && map.scripts.is_empty() {
        ui.weak(
            "No add_systems / add_plugins calls or scripts in the indexed code. Start the editor with \
             --source <game folder> (or attach it to a game) to see the game's plugins and systems.",
        );
        return;
    }
    let scene = s.code_map.scene.as_ref().map(|(_, sc)| sc.clone()).unwrap_or_default();
    let users = &scene.users;
    let st = &mut s.code_map;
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
                // A big group (often a game's main plugin) reads better split by the module each system is in.
                let parts = code_map::by_part(&systems);
                if code_map::should_split(&parts) {
                    for (pi, (part, list)) in parts.iter().enumerate() {
                        let count = if list.len() == 1 { "1 system".to_string() } else { format!("{} systems", list.len()) };
                        let mut sub = egui::CollapsingHeader::new(format!("📁 {part}    {count}")).id_salt(("code_map_part", gi, pi));
                        if !filter.is_empty() {
                            sub = sub.open(Some(true));
                        } else if let Some(o) = open {
                            sub = sub.open(Some(o));
                        }
                        sub.show(ui, |ui| systems_grid(ui, ("code_map_grid", gi, pi), list, &index, &running, &mut action));
                    }
                } else {
                    systems_grid(ui, ("code_map_grid", gi, usize::MAX), &systems, &index, &running, &mut action);
                }
            });
        }
        if map.groups.is_empty() {
            ui.weak("No Rust plugins or systems in the indexed code (start the editor with --source <game folder> for a Rust game).");
        }
        if !map.scripts.is_empty() {
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Scripts").strong());
        }
        for (si, sc) in map.scripts.iter().enumerate() {
            let f = &index.files[sc.file as usize];
            let users_of: Vec<&(Entity, String)> =
                users.iter().filter(|(k, _)| is_script_file(&f.path, k)).flat_map(|(_, v)| v.iter()).collect();
            let hit = filter.is_empty()
                || f.rel.to_lowercase().contains(&filter)
                || sc.types.iter().any(|(t, _, _)| t.to_lowercase().contains(&filter))
                || sc.sends.iter().any(|x| x.to.to_lowercase().contains(&filter) || x.message.to_lowercase().contains(&filter))
                || sc.receives.iter().any(|(m, _)| m.to_lowercase().contains(&filter))
                || users_of.iter().any(|(_, n)| n.to_lowercase().contains(&filter));
            if !hit || (running_only && users_of.is_empty()) {
                continue;
            }
            let file_name = f.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let used = match users_of.len() {
                0 => "not used in this scene".to_string(),
                1 => format!("on {}", users_of[0].1),
                n => format!("on {n} objects"),
            };
            let title = egui::RichText::new(format!("📜 {file_name}    {used}")).strong();
            let mut header = egui::CollapsingHeader::new(title).id_salt(("code_map_script", si));
            if !filter.is_empty() {
                header = header.open(Some(true));
            } else if let Some(o) = open {
                header = header.open(Some(o));
            }
            header.show(ui, |ui| {
                if ui.link(&f.rel).on_hover_text("Open in the Code tab").clicked() {
                    action = Some(Action::Open(f.path.clone(), 1));
                }
                if !users_of.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("on:");
                        for (e, name) in &users_of {
                            if ui.small_button(name).on_hover_text("Select it").clicked() {
                                action = Some(Action::Select(*e));
                            }
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    ui.weak("fns:");
                    for (name, line) in &sc.callbacks {
                        let known = matches!(name.as_str(), "start" | "update" | "on_message" | "on_collision" | "on_trigger" | "on_click" | "on_value_changed" | "on_end_edit" | "on_joint_break" | "on_landed" | "on_left_ground" | "on_controller_hit" | "on_anim_event" | "on_animator_move");
                        let text = if known { egui::RichText::new(name).strong() } else { egui::RichText::new(name) };
                        let hint = if known { format!("Callback (line {line})") } else { format!("Helper fn (line {line})") };
                        if ui.link(text).on_hover_text(hint).clicked() {
                            action = Some(Action::Open(f.path.clone(), *line as usize));
                        }
                    }
                });
                if !sc.types.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("data:");
                        for (t, a, line) in &sc.types {
                            let text = egui::RichText::new(t).small().color(access_color(*a));
                            let hint = format!("{} {t} (line {line})\nClick: show everything that uses {t}", a.label());
                            if ui.add(egui::Button::new(text).small()).on_hover_text(hint).clicked() {
                                action = Some(Action::Filter(t.clone()));
                            }
                        }
                    });
                }
                if !sc.params.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("params:");
                        ui.label(sc.params.join(", "));
                    });
                }
                if !sc.actions.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("does:");
                        for (what, line) in &sc.actions {
                            if ui.link(what).on_hover_text(format!("line {line}")).clicked() {
                                action = Some(Action::Open(f.path.clone(), *line as usize));
                            }
                        }
                    });
                }
                for send in &sc.sends {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("sends:");
                        let text = if send.to == "*" {
                            format!("\"{}\" to everyone", send.message)
                        } else if send.to_name {
                            format!("\"{}\" to \"{}\"", send.message, send.to)
                        } else {
                            format!("\"{}\" to {}", send.message, send.to)
                        };
                        if ui.link(text).on_hover_text(format!("line {}", send.line)).clicked() {
                            action = Some(Action::Open(f.path.clone(), send.line as usize));
                        }
                        let (handlers, note) = code_map::deliver(&map, &index, send, &scene);
                        for (hi, line) in handlers {
                            let hf = &index.files[map.scripts[hi].file as usize];
                            let name = hf.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            ui.weak("➡");
                            if ui.link(format!("{name}:{line}")).on_hover_text("Handled here (on_message); click to open").clicked() {
                                action = Some(Action::Open(hf.path.clone(), line as usize));
                            }
                        }
                        if let Some(note) = note {
                            ui.colored_label(egui::Color32::from_rgb(230, 190, 80), format!("⚠ {note}"));
                        }
                    });
                }
                if !sc.receives.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("receives:");
                        for (msg, line) in &sc.receives {
                            let text = if msg == "*" { "any message".to_string() } else { format!("\"{msg}\"") };
                            if ui.link(text).on_hover_text(format!("on_message, line {line}")).clicked() {
                                action = Some(Action::Open(f.path.clone(), *line as usize));
                            }
                            // Scripts that send it (by name match).
                            for other in &map.scripts {
                                for x in other.sends.iter().filter(|x| msg == "*" || x.message == *msg) {
                                    let of = &index.files[other.file as usize];
                                    let name = of.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                    ui.weak("⬅");
                                    if ui.link(format!("{name}:{}", x.line)).on_hover_text(format!("sends \"{}\"", x.message)).clicked() {
                                        action = Some(Action::Open(of.path.clone(), x.line as usize));
                                    }
                                }
                            }
                        }
                    });
                }
            });
        }
    });
    match action {
        Some(Action::Open(path, line)) => super::code::request_open(world, path, line),
        Some(Action::Filter(text)) => s.code_map.filter = text,
        Some(Action::Select(e)) => world.resource_mut::<crate::state::Selection>().set(e),
        None => {}
    }
}

/// One row per system: schedule; running dot, name (opens the definition) and
/// ⚙ (opens the registration); the data it writes / reads / filters by.
fn systems_grid(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    systems: &[&MapSystem],
    index: &crate::source_index::SourceIndex,
    running: &std::collections::HashSet<String>,
    action: &mut Option<Action>,
) {
    egui::Grid::new(id).num_columns(3).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
        for sys in systems {
            ui.weak(&sys.schedule);
            ui.horizontal(|ui| {
                if sys.is_running(running) {
                    status_dot(ui, true).on_hover_text("Running now");
                } else {
                    status_dot(ui, false).on_hover_text("Not in any schedule right now (not attached, or its app / state is not active)");
                }
                match sys.def {
                    Some((file, line)) => {
                        let rel = &index.files[file as usize].rel;
                        if ui.link(&sys.name).on_hover_text(format!("{rel}:{line}")).clicked() {
                            *action = Some(Action::Open(index.files[file as usize].path.clone(), line as usize));
                        }
                    }
                    None => {
                        ui.label(&sys.name).on_hover_text("Definition not found in the indexed code");
                    }
                }
                let (file, line) = sys.registered;
                let rel = &index.files[file as usize].rel;
                if ui.small_button("⚙").on_hover_text(format!("Registered at {rel}:{line}")).clicked() {
                    *action = Some(Action::Open(index.files[file as usize].path.clone(), line as usize));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (t, a) in &sys.types {
                    let text = egui::RichText::new(t).small().color(access_color(*a));
                    let hint = format!("{} {t}\nClick: show every system that uses {t}", a.label());
                    if ui.add(egui::Button::new(text).small()).on_hover_text(hint).clicked() {
                        *action = Some(Action::Filter(t.clone()));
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
}
